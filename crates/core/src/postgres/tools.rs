//! PostgreSQL's own command-line tools: finding `pg_dump` and `psql` on this computer or on the
//! server, and the exact command lines that start them. The password never goes on a command
//! line: it reaches the tool as `PGPASSWORD`, read from stdin on the server, and the account's
//! password file and service file are kept out of the way.

use super::{NO_SOCKET, PgHandle};
use crate::mysql::tools::{Tool, Tools, shell_quote, version_of};
use crate::mysql::{Endpoint, Flavor, ServerInfo};
use crate::ssh::forward::Tunnel;
use crate::{Error, Result};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

const NOT_FOUND: &str = "PostgreSQL tools not found: install the PostgreSQL client (pg_dump and \
                         psql), or set the PostgreSQL tools folder in Settings";
const NOT_IN_DIR: &str = "pg_dump and psql are not in the PostgreSQL tools folder set in Settings";
const NOT_ON_SERVER: &str =
    "the server has no pg_dump and psql; install the PostgreSQL client there";
const NO_DATABASE: &str = "enter a database name";
/// For the search on the server.
const FIND_TIMEOUT: Duration = Duration::from_secs(20);
/// Prints `folder<TAB>pg_dump --version<TAB>psql --version` for each folder on the server that has
/// both: PATH's, and the versioned ones of Debian's and the PGDG packages.
const FIND_SCRIPT: &str = "for p in \"$(command -v pg_dump)\" /usr/lib/postgresql/*/bin/pg_dump \
     /usr/pgsql-*/bin/pg_dump; do d=${p%/*}; \
     [ -x \"$p\" ] && [ -x \"$d/psql\" ] || continue; \
     printf '%s\\t%s\\t%s\\n' \"$d\" \"$(\"$p\" --version 2>&1 | head -n 1)\" \
     \"$(\"$d/psql\" --version 2>&1 | head -n 1)\"; done";
/// A password file that can't exist, so libpq never reads the account's `~/.pgpass`.
const NO_PASSFILE_UNIX: &str = "/dev/null/none";
#[cfg(windows)]
const NO_PASSFILE: &str = r"NUL\none";
#[cfg(not(windows))]
const NO_PASSFILE: &str = NO_PASSFILE_UNIX;

/// libpq settings the environment may carry that would send the connection or the password
/// elsewhere or set the session up differently: a service, a host address that beats the URI's
/// host, and server options. The URI sets host, port, user and database itself.
const CLEARED: [&str; 4] = ["PGSERVICE", "PGSERVICEFILE", "PGHOSTADDR", "PGOPTIONS"];
const NON_ASCII_PASSWORD: &str = "pg_dump on Windows can't take a password with letters outside \
                                  plain ASCII: connect through SSH, or use an ASCII password";

/// The PostgreSQL tools folder from Settings; `None` searches PATH and the usual install folders.
static LOCAL_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

/// The version `pg_dump --version` or `psql --version` printed, such as
/// `pg_dump (PostgreSQL) 18.7` or `psql (PostgreSQL) 16.10 (Ubuntu 16.10-0ubuntu0.24.04.1)`.
pub fn parse_version(output: &str) -> Option<(Flavor, (u32, u32, u32))> {
    output.lines().find_map(|line| {
        let word = line
            .split_once("(PostgreSQL) ")?
            .1
            .split_whitespace()
            .next()?;
        let version = crate::mysql::parse_version(word);
        let valid = word.starts_with(|c: char| c.is_ascii_digit()) && version.0 > 0;
        valid.then_some((Flavor::Postgres, version))
    })
}

/// Sets the PostgreSQL tools folder from Settings that [`find_tools`] searches for a direct
/// connection.
pub fn set_local_dir(dir: Option<PathBuf>) {
    *LOCAL_DIR.lock().unwrap_or_else(PoisonError::into_inner) = dir;
}

/// The PostgreSQL tools folder from Settings, if one is set.
pub fn local_dir() -> Option<PathBuf> {
    LOCAL_DIR
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// The tools on this computer: in `dir` only when given, else the newest `pg_dump` with a `psql`
/// next to it on PATH and in the usual install folders. When none work but one was there and
/// failed to run, that failure is the error.
pub fn find_local(dir: Option<&Path>) -> Result<Tools> {
    let dirs = match dir {
        Some(dir) => vec![dir.to_path_buf()],
        None => search_dirs(),
    };
    let mut broken = None;
    let mut newest: Option<Tools> = None;
    for dir in &dirs {
        match pair(dir) {
            Ok(Some(found))
                if newest
                    .as_ref()
                    .is_none_or(|n| found.dump.version > n.dump.version) =>
            {
                newest = Some(found)
            }
            Ok(_) => {}
            Err(e) => {
                broken.get_or_insert(e);
            }
        }
    }
    newest.ok_or_else(|| {
        broken.unwrap_or(Error::Invalid(match dir {
            Some(_) => NOT_IN_DIR,
            None => NOT_FOUND,
        }))
    })
}

/// `pg_dump` and `psql` in `dir`, if both are there.
fn pair(dir: &Path) -> Result<Option<Tools>> {
    let tool = |name| version_of(dir, name, &["--version"], parse_version);
    let Some(dump) = tool("pg_dump")? else {
        return Ok(None);
    };
    Ok(tool("psql")?.map(|client| Tools { dump, client }))
}

/// PATH, then where the EDB installer, Postgres.app and Homebrew put the tools.
fn search_dirs() -> Vec<PathBuf> {
    let path = std::env::var_os("PATH");
    let mut dirs: Vec<PathBuf> =
        path.map_or_else(Vec::new, |p| std::env::split_paths(&p).collect());
    #[cfg(windows)]
    for root in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(std::env::var_os)
    {
        let root = PathBuf::from(root).join("PostgreSQL");
        dirs.extend(crate::mysql::tools::install_dirs(&root, ""));
    }
    #[cfg(target_os = "macos")]
    {
        use crate::mysql::tools::install_dirs;
        dirs.extend(
            [
                "/opt/homebrew/bin",
                "/usr/local/bin",
                "/opt/homebrew/opt/libpq/bin",
                "/usr/local/opt/libpq/bin",
            ]
            .map(PathBuf::from),
        );
        let app = Path::new("/Applications/Postgres.app/Contents/Versions");
        dirs.extend(install_dirs(app, ""));
        for root in ["/opt/homebrew/opt", "/usr/local/opt"].map(Path::new) {
            dirs.extend(install_dirs(root, "postgresql"));
        }
    }
    dirs
}

/// The newest `pg_dump` with a `psql` next to it on the server.
pub async fn find_remote(t: &Tunnel) -> Result<Tools> {
    let command = format!("sh -c {}", shell_quote(FIND_SCRIPT));
    let ran = t.exec(&command, None, Some(FIND_TIMEOUT)).await?;
    pick_remote(&ran.stdout)
}

/// The pair [`find_remote`] takes from what [`FIND_SCRIPT`] printed.
fn pick_remote(listing: &str) -> Result<Tools> {
    let found = listing.lines().filter_map(|line| {
        let mut parts = line.splitn(3, '\t');
        let (dir, dump, client) = (parts.next()?, parts.next()?, parts.next()?);
        let tool = |name: &str, said: &str| {
            let (flavor, version) = parse_version(said)?;
            let path = format!("{dir}/{name}");
            Some(Tool {
                path,
                flavor,
                version,
            })
        };
        Some(Tools {
            dump: tool("pg_dump", dump)?,
            client: tool("psql", client)?,
        })
    });
    let newest = found.max_by_key(|tools| tools.dump.version);
    newest.ok_or(Error::Invalid(NOT_ON_SERVER))
}

/// The tools an export of `h` runs: on the server through SSH, else on this computer from the
/// folder set with [`set_local_dir`] or the usual places.
pub async fn find_tools(h: &PgHandle) -> Result<Tools> {
    match h.tunnel() {
        Some(tunnel) => find_remote(tunnel).await,
        None => {
            let dir = local_dir();
            let found = tokio::task::spawn_blocking(move || find_local(dir.as_deref()));
            found.await.map_err(std::io::Error::other)?
        }
    }
}

/// The major version: the first number from PostgreSQL 10 on, the first two before.
fn major(version: (u32, u32, u32)) -> (u32, u32) {
    match version.0 >= 10 {
        true => (version.0, 0),
        false => (version.0, version.1),
    }
}

fn shown((first, second): (u32, u32)) -> String {
    match first >= 10 {
        true => first.to_string(),
        false => format!("{first}.{second}"),
    }
}

/// Refuses a `pg_dump` older than the server's major version before it runs, since pg_dump
/// refuses such a server itself; `here` is a tool on this computer, which Settings can replace.
pub fn check_version(tools: &Tools, server: &ServerInfo, here: bool) -> Result<()> {
    let (tool, needed) = (tools.dump.version, major(server.version));
    if major(tool) >= needed {
        return Ok(());
    }
    let (needed, (a, b, c)) = (shown(needed), tool);
    let tool = match a >= 10 {
        true => format!("{a}.{b}"),
        false => format!("{a}.{b}.{c}"),
    };
    let place = match here {
        true => "on this computer, or set the PostgreSQL tools folder in Settings",
        false => "on the server",
    };
    Err(Error::Check(format!(
        "pg_dump {tool} is older than the server's PostgreSQL {needed}: install pg_dump {needed} \
         or newer {place}"
    )))
}

/// Refuses, before anything runs, what [`check_version`] and [`check_password`] refuse for an
/// export of `h` with `tools`.
pub fn check(tools: &Tools, h: &PgHandle) -> Result<()> {
    let here = h.tunnel().is_none();
    check_version(tools, h.server(), here)?;
    let password = h.password().map(|p| p.as_str());
    check_password(password, here && cfg!(windows))
}

/// Refuses a password that isn't ASCII for a `pg_dump` on this computer under Windows: libpq
/// there reads `PGPASSWORD` in the ANSI code page, so the server would get other bytes than the
/// password's UTF-8 and only say the password is wrong.
fn check_password(password: Option<&str>, local_windows: bool) -> Result<()> {
    match local_windows && password.is_some_and(|p| !p.is_ascii()) {
        true => Err(Error::Invalid(NON_ASCII_PASSWORD)),
        false => Ok(()),
    }
}

/// The arguments of a plain-format dump of `db` into `file`, with its own `DROP … IF EXISTS`
/// before each object so an import replaces what the file holds, and in UTF-8 whatever the
/// database's encoding.
pub fn dump_args(endpoint: &Endpoint, user: &str, db: &str, file: &str) -> Result<Vec<String>> {
    if db.is_empty() {
        return Err(Error::Invalid(NO_DATABASE));
    }
    let mut args: Vec<String> = [
        "--format=plain",
        "--no-password",
        "--clean",
        "--if-exists",
        "--encoding=UTF8",
    ]
    .map(String::from)
    .into();
    args.push(format!("--file={file}"));
    args.push(format!("--dbname={}", uri(endpoint, user, db)?));
    Ok(args)
}

/// The connection as a URI with every name percent-encoded, so it is plain ASCII: pg_dump on
/// Windows reads its arguments in the ANSI code page, which may lack a name's letters, and a
/// database name can't be taken for an option or a connection string.
fn uri(endpoint: &Endpoint, user: &str, db: &str) -> Result<String> {
    let Endpoint::Tcp(host, port) = endpoint else {
        return Err(Error::Invalid(NO_SOCKET));
    };
    let host = match host.contains(':') {
        true => format!("[{host}]"),
        false => encode(host),
    };
    Ok(format!(
        "postgresql://{}@{host}:{port}/{}",
        encode(user),
        encode(db)
    ))
}

fn encode(s: &str) -> String {
    let byte = |b: u8| match b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
        true => char::from(b).to_string(),
        false => format!("%{b:02X}"),
    };
    s.bytes().map(byte).collect()
}

/// The `sh -c '…'` command that runs `program` with `args` on the server after reading the
/// password from the first line of stdin into `PGPASSWORD`, with no password file and without
/// [`CLEARED`].
pub fn remote_script(program: &str, args: &[String]) -> String {
    let mut script = format!(
        "IFS= read -r PGPASSWORD; export PGPASSWORD; PGPASSFILE={NO_PASSFILE_UNIX}; \
         export PGPASSFILE; unset {}; exec {}",
        CLEARED.join(" "),
        shell_quote(program)
    );
    for arg in args {
        script.push(' ');
        script += &shell_quote(arg);
    }
    format!("sh -c {}", shell_quote(&script))
}

/// Starts `program` on this computer as MySQL's tools start: argv, never a shell, output captured,
/// killed when dropped. The password goes in as `PGPASSWORD` (removed from the inherited
/// environment without one), with no password file and without [`CLEARED`].
pub fn local_command(
    program: &str,
    args: &[String],
    password: Option<&str>,
) -> tokio::process::Command {
    let mut command = crate::mysql::tools::local_command(program, args, None);
    match password {
        Some(password) => command.env("PGPASSWORD", password),
        None => command.env_remove("PGPASSWORD"),
    };
    command.env("PGPASSFILE", NO_PASSFILE);
    for variable in CLEARED {
        command.env_remove(variable);
    }
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools(version: (u32, u32, u32)) -> Tools {
        let tool = |path: &str| Tool {
            path: path.into(),
            flavor: Flavor::Postgres,
            version,
        };
        Tools {
            dump: tool("pg_dump"),
            client: tool("psql"),
        }
    }

    fn server(version: (u32, u32, u32)) -> ServerInfo {
        ServerInfo {
            flavor: Flavor::Postgres,
            version,
            current_user: "app".into(),
        }
    }

    #[test]
    fn versions() {
        let pg = |v| Some((Flavor::Postgres, v));
        assert_eq!(parse_version("pg_dump (PostgreSQL) 18.7"), pg((18, 7, 0)));
        assert_eq!(
            parse_version("psql (PostgreSQL) 16.10 (Ubuntu 16.10-0ubuntu0.24.04.1)"),
            pg((16, 10, 0))
        );
        assert_eq!(parse_version("pg_dump (PostgreSQL) 9.6.24"), pg((9, 6, 24)));
        assert_eq!(
            parse_version("pg_dump (PostgreSQL) 17beta1"),
            pg((17, 0, 0))
        );
        assert_eq!(parse_version("sh: pg_dump: not found"), None);
        assert_eq!(parse_version("mysqldump  Ver 8.0.44 for Win64"), None);
    }

    #[test]
    fn an_older_pg_dump_is_refused() {
        let ok = |tool, server_version| check_version(&tools(tool), &server(server_version), true);
        assert!(ok((18, 7, 0), (18, 7, 0)).is_ok());
        assert!(ok((18, 1, 0), (17, 6, 0)).is_ok());
        assert!(
            ok((18, 0, 0), (18, 7, 0)).is_ok(),
            "a minor release is no matter"
        );
        assert!(ok((10, 0, 0), (9, 6, 24)).is_ok());
        assert!(ok((9, 6, 0), (9, 5, 3)).is_ok());
        assert!(ok((9, 5, 9), (9, 6, 0)).is_err());
        match ok((16, 10, 0), (18, 7, 0)) {
            Err(Error::Check(reason)) => assert_eq!(
                reason,
                "pg_dump 16.10 is older than the server's PostgreSQL 18: install pg_dump 18 or \
                 newer on this computer, or set the PostgreSQL tools folder in Settings"
            ),
            other => panic!("{other:?}"),
        }
        let remote = check_version(&tools((9, 6, 24)), &server((13, 2, 0)), false);
        let reason = remote.unwrap_err().to_string();
        assert!(reason.starts_with("pg_dump 9.6.24 is older"), "{reason}");
        assert!(
            reason.ends_with("pg_dump 13 or newer on the server"),
            "{reason}"
        );
    }

    #[test]
    fn dump_flags() {
        let tcp = Endpoint::Tcp("127.0.0.1".into(), 5432);
        let args = dump_args(&tcp, "app", "shop", "/home/u/.commander-dump-ab12").unwrap();
        assert_eq!(
            args,
            [
                "--format=plain",
                "--no-password",
                "--clean",
                "--if-exists",
                "--encoding=UTF8",
                "--file=/home/u/.commander-dump-ab12",
                "--dbname=postgresql://app@127.0.0.1:5432/shop",
            ]
        );
        let odd = dump_args(&tcp, "ад мин@x", "-d host=evil дамп/x", "f").unwrap();
        assert_eq!(
            odd.last().unwrap(),
            "--dbname=postgresql://%D0%B0%D0%B4%20%D0%BC%D0%B8%D0%BD%40x@127.0.0.1:5432/\
             -d%20host%3Devil%20%D0%B4%D0%B0%D0%BC%D0%BF%2Fx"
        );
        assert!(odd.iter().all(|arg| arg.is_ascii()));
        let v6 = Endpoint::Tcp("::1".into(), 5433);
        let args = dump_args(&v6, "app", "shop", "f").unwrap();
        assert_eq!(
            args.last().unwrap(),
            "--dbname=postgresql://app@[::1]:5433/shop"
        );
        assert!(matches!(
            dump_args(&tcp, "app", "", "f"),
            Err(Error::Invalid(_))
        ));
        let socket = Endpoint::Socket("/run/postgresql".into());
        assert!(matches!(
            dump_args(&socket, "app", "shop", "f"),
            Err(Error::Invalid(_))
        ));
    }

    #[test]
    fn the_password_stays_off_the_command_line() {
        let script = remote_script("/usr/bin/pg_dump", &["--file=/home/u/a b".into()]);
        assert_eq!(
            script,
            r#"sh -c 'IFS= read -r PGPASSWORD; export PGPASSWORD; PGPASSFILE=/dev/null/none; export PGPASSFILE; unset PGSERVICE PGSERVICEFILE PGHOSTADDR PGOPTIONS; exec '"'"'/usr/bin/pg_dump'"'"' '"'"'--file=/home/u/a b'"'"''"#
        );

        let program = r"C:\Program Files\PostgreSQL\18\bin\pg_dump.exe";
        let arg = "--file=.commander-export-1.tmp";
        let c = local_command(program, &[arg.into()], Some("pw"));
        let c = c.as_std();
        assert_eq!(c.get_program(), program);
        assert_eq!(c.get_args().collect::<Vec<_>>(), [arg]);
        let env = |key: &str| {
            let found = c.get_envs().find(|(k, _)| *k == key);
            found.map(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
        };
        assert_eq!(env("PGPASSWORD"), Some(Some("pw".into())));
        assert_eq!(env("PGPASSFILE"), Some(Some(NO_PASSFILE.into())));
        for cleared in ["PGSERVICE", "PGSERVICEFILE", "PGHOSTADDR", "PGOPTIONS"] {
            assert_eq!(env(cleared), Some(None), "{cleared} removed, not inherited");
        }
        let none = local_command(program, &[], None);
        let pwd = none.as_std().get_envs().find(|(k, _)| *k == "PGPASSWORD");
        assert_eq!(pwd, Some(("PGPASSWORD".as_ref(), None)));
    }

    #[test]
    fn a_non_ascii_password_is_refused_for_pg_dump_on_windows() {
        let refused = |password: Option<&str>, local_windows| {
            matches!(
                check_password(password, local_windows),
                Err(Error::Invalid(_))
            )
        };
        assert!(refused(Some("пароль"), true));
        assert!(refused(Some("pässword"), true));
        assert!(!refused(Some("p@ss w0rd!"), true));
        assert!(!refused(None, true));
        assert!(
            !refused(Some("пароль"), false),
            "on the server or another system"
        );
    }

    #[test]
    fn the_newest_remote_pair_wins() {
        let listing = "Welcome to db-1\n\
            /usr/bin\tpg_dump (PostgreSQL) 14.13 (Ubuntu 14.13-0ubuntu0.22.04.1)\tpsql (PostgreSQL) 14.13\n\
            /usr/lib/postgresql/17/bin\tpg_dump (PostgreSQL) 17.6\tpsql (PostgreSQL) 17.6\n\
            /usr/lib/postgresql/16/bin\tpg_dump (PostgreSQL) 16.10\tpsql (PostgreSQL) 16.10\n";
        let found = pick_remote(listing).unwrap();
        assert_eq!(found.dump.path, "/usr/lib/postgresql/17/bin/pg_dump");
        assert_eq!(found.client.path, "/usr/lib/postgresql/17/bin/psql");
        assert_eq!(found.dump.version, (17, 6, 0));
        assert!(pick_remote("").is_err());
        assert!(pick_remote("/usr/bin\tsh: pg_dump: not found\tpsql (PostgreSQL) 14.1\n").is_err());
    }

    #[test]
    fn a_tool_that_does_not_run_is_named() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["pg_dump", "psql"] {
            let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
            std::fs::write(dir.path().join(file), "not a program").unwrap();
        }
        let reason = find_local(Some(dir.path())).unwrap_err().to_string();
        assert!(
            reason.contains("pg_dump") && reason.contains("was found but"),
            "{reason}"
        );
        let empty = tempfile::tempdir().unwrap();
        let missing = find_local(Some(empty.path()));
        assert!(matches!(missing, Err(Error::Invalid(NOT_IN_DIR))));
    }
}
