//! Hosts from an OpenSSH client config (`~/.ssh/config`).

use crate::db::{hosts, keys};
use crate::model::{AuthKind, HostInput};
use crate::{Result, Vault};
use rusqlite::Connection;
use russh::keys::PrivateKey;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// One concrete host alias of the config with the settings that apply to it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Entry {
    pub alias: String,
    /// `HostName`, or the alias when the config has none.
    pub host_name: String,
    pub user: Option<String>,
    pub port: u16,
    /// The first `IdentityFile` as written, with `~` not yet expanded.
    pub identity_file: Option<String>,
    /// The first hop of `ProxyJump`, as `alias` or `user@host[:port]`.
    pub proxy_jump: Option<String>,
}

/// Parses config text into one entry per alias, in the order the aliases first appear.
/// Patterns with `*` or `?`, negated patterns, `Match` blocks and `Include` are skipped. Like
/// OpenSSH, the first value of a keyword wins when several `Host` blocks name the same alias.
pub fn parse(text: &str) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (keyword, rest) = line
            .split_once(|c: char| c.is_whitespace() || c == '=')
            .unwrap_or((line, ""));
        let rest = rest.trim_start();
        let args = args(rest.strip_prefix('=').unwrap_or(rest));
        let keyword = keyword.to_ascii_lowercase();
        if keyword == "host" {
            current.clear();
            for alias in args {
                if alias.contains(['*', '?']) || alias.starts_with('!') {
                    continue;
                }
                let index = entries.iter().position(|e| e.alias == alias);
                current.push(index.unwrap_or_else(|| {
                    entries.push(Entry {
                        alias,
                        ..Entry::default()
                    });
                    entries.len() - 1
                }));
            }
            continue;
        }
        if keyword == "match" {
            current.clear();
        }
        let Some(value) = args.into_iter().next() else {
            continue;
        };
        for &index in &current {
            let entry = &mut entries[index];
            match keyword.as_str() {
                "hostname" if entry.host_name.is_empty() => entry.host_name = value.clone(),
                "user" if entry.user.is_none() => entry.user = Some(value.clone()),
                "port" if entry.port == 0 => entry.port = value.parse().unwrap_or(0),
                "identityfile" if entry.identity_file.is_none() => {
                    entry.identity_file = Some(value.clone());
                }
                "proxyjump" if entry.proxy_jump.is_none() => {
                    let hop = value.split(',').next().filter(|hop| hop != &"none");
                    entry.proxy_jump = hop.map(Into::into);
                }
                _ => {}
            }
        }
    }
    for entry in &mut entries {
        if entry.host_name.is_empty() {
            entry.host_name = entry.alias.clone();
        }
        entry.host_name = entry.host_name.replace("%h", &entry.alias);
        if entry.port == 0 {
            entry.port = 22;
        }
    }
    entries
}

/// The arguments of a keyword: split at whitespace, with "double-quoted" parts kept whole.
fn args(value: &str) -> Vec<String> {
    let parts = value.split('"').enumerate();
    parts
        .flat_map(|(index, part)| match index % 2 {
            1 => vec![part.to_string()],
            _ => part.split_whitespace().map(Into::into).collect(),
        })
        .collect()
}

/// `path` with a leading `~` replaced by `home`.
fn expand(path: &str, home: &Path) -> PathBuf {
    match path.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            home.join(rest.trim_start_matches(['/', '\\']))
        }
        _ => PathBuf::from(path),
    }
}

/// An entry with what importing it would meet.
#[derive(Debug, Serialize)]
pub struct Preview {
    #[serde(flatten)]
    pub entry: Entry,
    /// A host with the alias as its name exists already, so the entry would be skipped.
    pub exists: bool,
    /// The identity file can be read.
    pub key_found: bool,
}

/// The entries of the config text with their [`Preview`] flags; `~` stands for `home`.
pub fn preview(conn: &Connection, text: &str, home: &Path) -> Result<Vec<Preview>> {
    let names: HashSet<String> = hosts::list(conn)?.into_iter().map(|h| h.name).collect();
    let readable = |file: &str| std::fs::read_to_string(expand(file, home)).is_ok();
    let preview = |entry: Entry| Preview {
        exists: names.contains(&entry.alias),
        key_found: entry.identity_file.as_deref().is_some_and(readable),
        entry,
    };
    Ok(parse(text).into_iter().map(preview).collect())
}

/// What an import did, by alias.
#[derive(Debug, Default, Serialize)]
pub struct Outcome {
    pub created: Vec<String>,
    /// Aliases that a saved host is already named after.
    pub skipped: Vec<String>,
    /// What the user should know about the created hosts.
    pub notes: Vec<String>,
}

/// Creates a host in `group_id` for each of the `aliases` found in the config text, in config
/// order, named after its alias. A readable identity file becomes the host's key, reusing a
/// stored key with the same fingerprint; without one the password is asked when connecting.
/// `ProxyJump` becomes the jump host when its first hop names a host created here or saved
/// before. Aliases that a saved host is named after are skipped.
pub fn apply(
    conn: &Connection,
    vault: &Vault,
    text: &str,
    home: &Path,
    aliases: &[String],
    group_id: Option<&str>,
) -> Result<Outcome> {
    let mut outcome = Outcome::default();
    let mut ids: HashMap<String, String> = hosts::list(conn)?
        .into_iter()
        .map(|h| (h.name, h.id))
        .collect();
    let mut jumps = Vec::new();
    for entry in parse(text) {
        if !aliases.contains(&entry.alias) {
            continue;
        }
        if ids.contains_key(&entry.alias) {
            outcome.skipped.push(entry.alias);
            continue;
        }
        let key_id = match &entry.identity_file {
            Some(file) => {
                let path = expand(file, home);
                import_key(conn, vault, &path, &entry.alias, &mut outcome.notes)?
            }
            None => None,
        };
        let input = HostInput {
            group_id: group_id.map(Into::into),
            name: entry.alias.clone(),
            address: entry.host_name,
            port: entry.port,
            username: entry.user.unwrap_or_default(),
            auth_kind: match key_id {
                Some(_) => AuthKind::Key,
                None => AuthKind::Password,
            },
            key_id,
            color: None,
            jump_host_id: None,
        };
        let host = hosts::create(conn, &input)?;
        ids.insert(entry.alias.clone(), host.id.clone());
        if let Some(hop) = entry.proxy_jump {
            jumps.push((host.id, input, hop));
        }
        outcome.created.push(entry.alias);
    }
    for (id, mut input, hop) in jumps {
        let alias = input.name.clone();
        let host = hop.rsplit_once('@').map_or(hop.as_str(), |(_, host)| host);
        let host = host.split_once(':').map_or(host, |(host, _)| host);
        let Some(jump) = ids.get(host) else {
            let note = format!("{alias}: jump host {hop} is not a saved host, so it was left out");
            outcome.notes.push(note);
            continue;
        };
        input.jump_host_id = Some(jump.clone());
        if let Err(e) = hosts::update(conn, &id, &input) {
            let note = format!("{alias}: {e}, so jump host {hop} was left out");
            outcome.notes.push(note);
        }
    }
    Ok(outcome)
}

/// The id of the key in `path`, imported unless a key with its fingerprint is stored already;
/// `None` with a note when the file is not a usable key.
fn import_key(
    conn: &Connection,
    vault: &Vault,
    path: &Path,
    alias: &str,
    notes: &mut Vec<String>,
) -> Result<Option<String>> {
    let shown = path.display();
    let password = "the password will be asked when connecting";
    let Ok(text) = std::fs::read_to_string(path) else {
        notes.push(format!("{alias}: {shown} could not be read; {password}"));
        return Ok(None);
    };
    let name = path
        .file_name()
        .map_or(alias.into(), |n| n.to_string_lossy());
    let parsed = match keys::parse(vault, &name, &text, None) {
        Ok(parsed) => parsed,
        Err(e) => {
            notes.push(format!(
                "{alias}: {shown} is not a usable key ({e}); {password}"
            ));
            return Ok(None);
        }
    };
    let stored = keys::list(conn)?;
    let key = match stored
        .into_iter()
        .find(|k| k.fingerprint == parsed.fingerprint())
    {
        Some(key) => key,
        None => keys::insert(conn, parsed)?,
    };
    if !key.has_passphrase && PrivateKey::from_openssh(&text).is_ok_and(|k| k.is_encrypted()) {
        let note = "is encrypted; its passphrase will be asked when connecting";
        notes.push(format!("{alias}: key {} {note}", key.name));
    }
    Ok(Some(key.id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::KeyKind;

    const CONFIG: &str = "# personal
Include ~/.ssh/config.d/*

Host web web-1
    HostName 10.0.0.5
    User deploy
    Port 2222
    IdentityFile ~/.ssh/id_web
    IdentityFile ~/.ssh/id_other

host db
  hostname=db.internal
  user = postgres
  PROXYJUMP admin@bastion:2200,other
  identityfile \"~/.ssh/my key\"

Host *.prod staging-?
    User nobody

Host bastion !blocked
    # no HostName: the alias is the address
    Port nope

Match host web
    User ignored

Host web
    User late
    HostName late.example
";

    #[test]
    fn parses_aliases_keywords_and_both_forms() {
        let entry = |alias: &str,
                     host_name: &str,
                     user: Option<&str>,
                     port,
                     key: Option<&str>,
                     jump: Option<&str>| Entry {
            alias: alias.into(),
            host_name: host_name.into(),
            user: user.map(Into::into),
            port,
            identity_file: key.map(Into::into),
            proxy_jump: jump.map(Into::into),
        };
        let web = |alias| {
            entry(
                alias,
                "10.0.0.5",
                Some("deploy"),
                2222,
                Some("~/.ssh/id_web"),
                None,
            )
        };
        assert_eq!(
            parse(CONFIG),
            vec![
                web("web"),
                web("web-1"),
                entry(
                    "db",
                    "db.internal",
                    Some("postgres"),
                    22,
                    Some("~/.ssh/my key"),
                    Some("admin@bastion:2200")
                ),
                entry("bastion", "bastion", None, 22, None, None),
            ]
        );
    }

    #[test]
    fn apply_creates_hosts_with_keys_and_jumps() {
        let home = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&home.path().join("t.db")).unwrap();
        let vault = Vault::new([6; 32]);
        let stored = keys::generate(&vault, "laptop", KeyKind::Ed25519, None).unwrap();
        let stored = keys::insert(&conn, stored).unwrap();
        let (text, _) = keys::secret(&conn, &vault, &stored.id).unwrap();
        std::fs::create_dir(home.path().join(".ssh")).unwrap();
        std::fs::write(home.path().join(".ssh").join("id_web"), text.as_bytes()).unwrap();
        let old = HostInput {
            group_id: None,
            name: "bastion".into(),
            address: "10.0.0.1".into(),
            port: 22,
            username: String::new(),
            auth_kind: AuthKind::Password,
            key_id: None,
            color: None,
            jump_host_id: None,
        };
        let bastion = hosts::create(&conn, &old).unwrap();

        let flags: Vec<_> = preview(&conn, CONFIG, home.path())
            .unwrap()
            .into_iter()
            .map(|p| (p.entry.alias, p.exists, p.key_found))
            .collect();
        assert_eq!(flags[0], ("web".into(), false, true));
        assert_eq!(flags[2], ("db".into(), false, false));
        assert_eq!(flags[3], ("bastion".into(), true, false));

        let selected = ["db", "web", "bastion"].map(String::from);
        let outcome = apply(&conn, &vault, CONFIG, home.path(), &selected, None).unwrap();
        assert_eq!(outcome.created, ["web", "db"]);
        assert_eq!(outcome.skipped, ["bastion"]);
        assert_eq!(outcome.notes.len(), 1, "{:?}", outcome.notes);
        assert!(outcome.notes[0].starts_with("db: "), "{:?}", outcome.notes);

        let saved = hosts::list(&conn).unwrap();
        let host = |name: &str| saved.iter().find(|h| h.name == name).unwrap();
        assert_eq!(host("web").auth_kind, AuthKind::Key);
        assert_eq!(host("web").key_id.as_ref(), Some(&stored.id));
        assert_eq!(
            keys::list(&conn).unwrap().len(),
            1,
            "same fingerprint is linked"
        );
        assert_eq!(host("db").auth_kind, AuthKind::Password);
        assert_eq!(host("db").jump_host_id.as_ref(), Some(&bastion.id));
        assert_eq!(host("db").username, "postgres");
    }
}
