//! Export of a database to a `.sql` file on this computer with MySQL's own dump tool: on the
//! server through SSH, or here for a direct connection. The file takes its name only once every
//! check in [`check_export`] holds; otherwise it is deleted, and temporary files go on both sides
//! whatever happens, cancel included. PostgreSQL's export shares the steps that don't depend on
//! the engine: the temporary files, running the tool, the download and the hash.

use super::DbHandle;
use super::dump::{self, DumpSummary};
use super::sql::quote_ident;
use super::tools::{self, Include, Tools, shell_quote};
use crate::sftp::{self, Direction};
use crate::ssh::forward::Tunnel;
use crate::{Error, Result, Zeroizing};
use mysql_async::prelude::Queryable;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;
use uuid::Uuid;

/// The prefix of the file written and checked next to the destination; its name is ASCII, since
/// mysqldump on Windows reads its arguments in the ANSI code page.
const TEMP_PREFIX: &str = ".commander-export-";
/// For each short command on the server.
const STEP_TIMEOUT: Duration = Duration::from_secs(120);
/// How often a running local dump reports the size of its file.
const TICK: Duration = Duration::from_millis(500);
const MKTEMP: &str = "sh -c 'umask 077; mktemp \"$HOME/.commander-dump-XXXXXX\"'";
const NO_TUNNEL: &str = "this connection has no SSH tunnel";
/// How the dump tools start the error lines they print themselves.
const TOOL_PREFIXES: [&str; 2] = ["mysqldump:", "mariadb-dump:"];
/// MySQL's access-denied errors for a database, a table command and a privilege.
const ACCESS_DENIED: [u16; 3] = [1044, 1142, 1227];
const UNREADABLE: &str = "this account can't read some routines, triggers or events of this \
                          database; export without them or use another account";
/// The account as `information_schema` names grantees: `'user'@'host'`.
const GRANTEE: &str = "CONCAT('''', SUBSTRING_INDEX(CURRENT_USER(), '@', 1), '''@''', \
                       SUBSTRING_INDEX(CURRENT_USER(), '@', -1), '''')";

/// Objects a dump can leave out when the account can't read them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Routines,
    Triggers,
    Events,
}

/// What a database holds, as the server lists it to this account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Objects {
    /// Everything but views, so a MariaDB sequence, which the dump scan doesn't count as a table,
    /// fails the export by name instead of going unchecked.
    pub tables: Vec<String>,
    pub views: Vec<String>,
    pub routines: u32,
    pub triggers: u32,
    pub events: u32,
}

/// What [`preflight`] found before an export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Preflight {
    pub objects: Objects,
    /// Kinds of objects this account can't read, which a dump would leave out with only a
    /// comment.
    pub unreadable: Vec<Kind>,
}

/// A step of an export or import.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    Backup,
    Dump,
    Download,
    Fix,
    Upload,
    Import,
    Check,
}

/// How far a stage got, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Progress {
    pub stage: Stage,
    pub done: u64,
    pub total: Option<u64>,
}

/// A finished export that passed every check, with what the engine's dump scan found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExportReport<S = DumpSummary> {
    pub path: PathBuf,
    pub bytes: u64,
    /// SHA-256 of the file, lowercase hex.
    pub sha256: String,
    pub summary: S,
}

/// Lists the tables and views of `db` with `SHOW FULL TABLES`, counts its routines, triggers and
/// events in `information_schema`, and finds which of those this account can't read: events when
/// `SHOW EVENTS` is denied, routines when a definition is hidden, triggers without the `TRIGGER`
/// privilege on the database, since MySQL then hides them without an error.
pub async fn preflight(h: &DbHandle, db: &str) -> Result<Preflight> {
    let mut conn = h.pool().get_conn().await?;
    let mut objects = Objects::default();
    let listed: Vec<(String, String)> = conn
        .query(format!("SHOW FULL TABLES FROM {}", quote_ident(db)))
        .await?;
    for (name, kind) in listed {
        match kind.as_str() {
            "VIEW" => objects.views.push(name),
            _ => objects.tables.push(name),
        }
    }
    let mut unreadable = Vec::new();

    let hidden: Vec<i64> = conn
        .exec(
            "SELECT ROUTINE_DEFINITION IS NULL FROM information_schema.ROUTINES \
             WHERE ROUTINE_SCHEMA = ?",
            (db,),
        )
        .await?;
    objects.routines = hidden.len() as u32;
    if hidden.iter().any(|&hidden| hidden != 0) {
        unreadable.push(Kind::Routines);
    }

    let triggers: Option<u32> = conn
        .exec_first(
            "SELECT COUNT(*) FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = ?",
            (db,),
        )
        .await?;
    objects.triggers = triggers.unwrap_or(0);
    let granted: Option<u32> = conn
        .exec_first(
            format!(
                "SELECT (SELECT COUNT(*) FROM information_schema.USER_PRIVILEGES \
                 WHERE GRANTEE = {GRANTEE} AND PRIVILEGE_TYPE = 'TRIGGER') + \
                 (SELECT COUNT(*) FROM information_schema.SCHEMA_PRIVILEGES \
                 WHERE GRANTEE = {GRANTEE} AND PRIVILEGE_TYPE = 'TRIGGER' AND ? LIKE TABLE_SCHEMA)"
            ),
            (db,),
        )
        .await?;
    if granted.unwrap_or(0) == 0 {
        unreadable.push(Kind::Triggers);
    }

    let events: std::result::Result<Vec<mysql_async::Row>, _> = conn
        .query(format!("SHOW EVENTS FROM {}", quote_ident(db)))
        .await;
    match events {
        Ok(events) => objects.events = events.len() as u32,
        Err(mysql_async::Error::Server(e)) if ACCESS_DENIED.contains(&e.code) => {
            unreadable.push(Kind::Events)
        }
        Err(e) => return Err(e.into()),
    }
    Ok(Preflight {
        objects,
        unreadable,
    })
}

/// Dumps `db` into `dest`. `skip` must cover every kind [`preflight`] finds unreadable, and only
/// those kinds are left out: a kind in `skip` this account can read is dumped and checked. Through
/// SSH the tool writes a 0600 temporary file in the server user's home, which is hashed, downloaded
/// to `.commander-export-<uuid>.tmp` next to `dest` and removed; for a direct connection the local
/// tool writes that file itself. It replaces `dest` only when [`check_export`] passes. Dropping
/// the future stops the tool and removes the temporary files on both sides.
pub async fn export(
    h: &DbHandle,
    db: &str,
    dest: &Path,
    skip: &[Kind],
    progress: &(dyn Fn(Progress) + Send + Sync),
) -> Result<ExportReport> {
    let checked = preflight(h, db).await?;
    if checked.unreadable.iter().any(|kind| !skip.contains(kind)) {
        return Err(Error::Invalid(UNREADABLE));
    }
    let skip: Vec<Kind> = checked.unreadable.clone();
    let tools = tools::find_tools(h).await?;
    let include = Include {
        routines: !skip.contains(&Kind::Routines),
        triggers: !skip.contains(&Kind::Triggers),
        events: !skip.contains(&Kind::Events),
    };
    let temp = LocalTemp::next_to(dest);
    progress(Progress {
        stage: Stage::Dump,
        done: 0,
        total: None,
    });
    let job = Job {
        h,
        tools: &tools,
        db,
        include,
        local: &temp.path,
        progress,
    };
    let dumped = match h.tunnel() {
        Some(_) => job.remote().await?,
        None => job.local().await?,
    };
    progress(Progress {
        stage: Stage::Check,
        done: 0,
        total: None,
    });
    let (temp, read) = verify(temp, |input| dump::scan(input)).await?;
    let checks = check_export(
        &checked.objects,
        &skip,
        &read.summary,
        dumped.exit,
        &dumped.stderr,
        &read.sha256,
        dumped.remote_sha.as_deref(),
    );
    checks.map_err(Error::Check)?;
    temp.rename(dest)?;
    Ok(ExportReport {
        path: dest.into(),
        bytes: read.bytes,
        sha256: read.sha256,
        summary: read.summary,
    })
}

/// Whether an export passed: exit code 0 and no error on stderr, the `-- Dump completed` footer,
/// the server's SHA-256 (through SSH) equal to the local one, exactly the tables and views
/// listed before the dump, as many routines, triggers and events as `information_schema` counted
/// unless their kind is in `skip`, and no "insufficient privileges" comment. The error names every
/// failed check, one per line.
pub fn check_export(
    objects: &Objects,
    skip: &[Kind],
    summary: &DumpSummary,
    exit: Option<u32>,
    stderr: &str,
    local_sha: &str,
    remote_sha: Option<&str>,
) -> std::result::Result<(), String> {
    let mut failed: Vec<String> = dump_failed(exit, stderr).into_iter().collect();
    if !summary.completed {
        failed.push("the file does not end with mysqldump's \"-- Dump completed\" line".into());
    }
    if remote_sha.is_some_and(|sha| !sha.eq_ignore_ascii_case(local_sha)) {
        failed.push("the downloaded file differs from the dump on the server (SHA-256)".into());
    }
    compare(&mut failed, "tables", &objects.tables, &summary.tables);
    compare(&mut failed, "views", &objects.views, &summary.views);
    let counts = [
        (Kind::Routines, objects.routines, summary.routines),
        (Kind::Triggers, objects.triggers, summary.triggers),
        (Kind::Events, objects.events, summary.events),
    ];
    for (kind, listed, found) in counts {
        if !skip.contains(&kind) && listed != found {
            let kind = format!("{kind:?}").to_lowercase();
            failed.push(format!(
                "the database has {listed} {kind}, the file {found}"
            ));
        }
    }
    if !summary.missing_privileges.is_empty() {
        let left_out = summary.missing_privileges.join("; ");
        failed.push(format!(
            "mysqldump left out what this account can't read: {left_out}"
        ));
    }
    match failed.is_empty() {
        true => Ok(()),
        false => Err(failed.join("\n")),
    }
}

/// Why the dump tool failed: its exit code, and the lines it printed itself that are not
/// warnings. Other stderr lines, such as a login shell's on the server, don't count.
fn dump_failed(exit: Option<u32>, stderr: &str) -> Option<String> {
    let own_error = |line: &&str| {
        let said = TOOL_PREFIXES
            .iter()
            .find_map(|tool| line.strip_prefix(tool));
        let Some(said) = said.map(|said| said.trim_start().to_ascii_lowercase()) else {
            return false;
        };
        let warnings = ["[warning]", "warning", "deprecated program name"];
        !warnings.iter().any(|warning| said.starts_with(warning))
    };
    let errors: Vec<&str> = stderr.lines().map(str::trim).filter(own_error).collect();
    let exit = match exit {
        Some(0) => None,
        Some(code) => Some(format!("mysqldump exited with code {code}")),
        None => Some("mysqldump was stopped before it finished".into()),
    };
    let reasons: Vec<String> = exit
        .into_iter()
        .chain(errors.into_iter().map(String::from))
        .collect();
    (!reasons.is_empty()).then(|| reasons.join("\n"))
}

/// Adds to `failed` what is `listed` but not `found`, and the other way round.
pub(crate) fn compare(failed: &mut Vec<String>, what: &str, listed: &[String], found: &[String]) {
    let listed: BTreeSet<&str> = listed.iter().map(String::as_str).collect();
    let found: BTreeSet<&str> = found.iter().map(String::as_str).collect();
    let missing: Vec<&str> = listed.difference(&found).copied().collect();
    if !missing.is_empty() {
        failed.push(format!(
            "{what} missing from the file: {}",
            missing.join(", ")
        ));
    }
    let extra: Vec<&str> = found.difference(&listed).copied().collect();
    if !extra.is_empty() {
        failed.push(format!(
            "{what} in the file but not in the database: {}",
            extra.join(", ")
        ));
    }
}

/// What the dump tool reported.
pub(crate) struct Dumped {
    pub(crate) exit: Option<u32>,
    pub(crate) stderr: String,
    /// SHA-256 of the dump on the server, through SSH.
    pub(crate) remote_sha: Option<String>,
}

/// Reads why a dump tool failed from its exit code and stderr; `None` when it didn't.
pub(crate) type Failed = fn(Option<u32>, &str) -> Option<String>;

/// What the shared export steps need from a database session.
pub(crate) trait Session: Clone + Send + Sync + 'static {
    /// The SSH connection the session goes through, kept open while a clone of it lives.
    fn tunnel(&self) -> Option<&Tunnel>;
    fn password(&self) -> Option<&Zeroizing<String>>;
}

impl Session for DbHandle {
    fn tunnel(&self) -> Option<&Tunnel> {
        DbHandle::tunnel(self)
    }

    fn password(&self) -> Option<&Zeroizing<String>> {
        DbHandle::password(self)
    }
}

/// One dump of `db` into `local`.
struct Job<'a> {
    h: &'a DbHandle,
    tools: &'a Tools,
    db: &'a str,
    include: Include,
    local: &'a Path,
    progress: &'a (dyn Fn(Progress) + Send + Sync),
}

impl Job<'_> {
    fn args(&self, result_file: &str) -> Result<Vec<String>> {
        let h = self.h;
        tools::dump_args(
            self.tools,
            h.server(),
            h.endpoint(),
            h.user(),
            self.db,
            self.include,
            result_file,
        )
    }

    async fn remote(&self) -> Result<Dumped> {
        let script = |path: &str| {
            let args = self.args(path)?;
            Ok(tools::remote_script(&self.tools.dump.path, &args, None))
        };
        dump_on_server(self.h, script, self.local, self.progress, dump_failed).await
    }

    async fn local(&self) -> Result<Dumped> {
        let password = self.h.password().map(|p| p.as_str());
        let command = |name: &str| {
            let args = self.args(name)?;
            Ok(tools::local_command(&self.tools.dump.path, &args, password))
        };
        dump_here(command, self.local, self.progress, dump_failed).await
    }
}

/// Dumps into a temporary file on the server with the command `script` makes for its path, which
/// reads the password from the first line of stdin, hashes the file there and downloads it to
/// `local`. Fails with the tool's own error, as `failed` reads it, before anything is downloaded.
/// The server file is removed in every case.
pub(crate) async fn dump_on_server<H: Session>(
    h: &H,
    script: impl FnOnce(&str) -> Result<String>,
    local: &Path,
    progress: &(dyn Fn(Progress) + Send + Sync),
    failed: Failed,
) -> Result<Dumped> {
    // Detached, so a file made while the export is being dropped still gets its guard.
    let made = tokio::spawn(RemoteTemp::create(h.clone()));
    let temp = made.await.map_err(std::io::Error::other)??;
    let path = temp.path.clone().unwrap_or_default();
    let dumped = match script(&path) {
        Ok(script) => server_steps(h, &script, &path, local, progress, failed).await,
        Err(e) => Err(e),
    };
    temp.remove().await;
    dumped
}

async fn server_steps<H: Session>(
    h: &H,
    script: &str,
    path: &str,
    local: &Path,
    progress: &(dyn Fn(Progress) + Send + Sync),
    failed: Failed,
) -> Result<Dumped> {
    let tunnel = h.tunnel().ok_or(Error::Invalid(NO_TUNNEL))?;
    let ran = tunnel
        .exec(script, Some(password_line(h.password())), None)
        .await?;
    if let Some(reason) = failed(ran.exit_code, &ran.stderr) {
        return Err(Error::Check(reason));
    }
    let quoted = shell_quote(path);
    let hash = format!("sha256sum {quoted} 2>/dev/null || shasum -a 256 {quoted}");
    let hash = format!("sh -c {}", shell_quote(&hash));
    let hashed = tunnel.exec(&hash, None, Some(STEP_TIMEOUT)).await?;
    let Some(sha) = remote_sha(&hashed.stdout) else {
        let reason = hashed.stderr.trim();
        return Err(Error::Ssh(format!(
            "could not hash the dump on the server: {reason}"
        )));
    };
    let local = local.to_string_lossy().into_owned();
    let on_bytes = |done, total| {
        let total = Some(total);
        progress(Progress {
            stage: Stage::Download,
            done,
            total,
        })
    };
    let remote = tunnel.sftp().await?;
    sftp::copy(remote, Direction::Download, local, path.into(), on_bytes).await?;
    Ok(Dumped {
        exit: ran.exit_code,
        stderr: ran.stderr,
        remote_sha: Some(sha),
    })
}

/// Runs the tool `command` makes for the name of `local`, in the folder of `local`, reporting the
/// size of its file as it grows; fails with the tool's own error, as `failed` reads it.
pub(crate) async fn dump_here(
    command: impl FnOnce(&str) -> Result<tokio::process::Command>,
    local: &Path,
    progress: &(dyn Fn(Progress) + Send + Sync),
    failed: Failed,
) -> Result<Dumped> {
    let dir = local.parent().unwrap_or(Path::new("."));
    let name = local.file_name().unwrap_or_default().to_string_lossy();
    let mut command = command(&name)?;
    // The dump tools on Windows read their arguments in the ANSI code page, which may lack
    // letters of the folder's name; as the working directory the folder can have any name, and
    // the file's own name is ASCII.
    command.current_dir(dir);
    let output = command.output();
    tokio::pin!(output);
    let mut tick = tokio::time::interval(TICK);
    let output = loop {
        tokio::select! {
            output = &mut output => break output?,
            _ = tick.tick() => {
                let done = std::fs::metadata(local).map_or(0, |m| m.len());
                progress(Progress { stage: Stage::Dump, done, total: None });
            }
        }
    };
    let dumped = Dumped {
        exit: output.status.code().map(|code| code as u32),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        remote_sha: None,
    };
    if let Some(reason) = failed(dumped.exit, &dumped.stderr) {
        return Err(Error::Check(reason));
    }
    Ok(dumped)
}

/// The password and a line break, for a remote script to read from stdin.
fn password_line(password: Option<&Zeroizing<String>>) -> Zeroizing<Vec<u8>> {
    let password = password.map_or("", |p| p.as_str());
    let mut line = Zeroizing::new(Vec::with_capacity(password.len() + 1));
    line.extend_from_slice(password.as_bytes());
    line.push(b'\n');
    line
}

/// The path `mktemp` printed: its last non-empty line, since a login shell may print first.
fn temp_path(stdout: &str) -> Option<String> {
    let line = stdout
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())?;
    let made = line.starts_with('/') && line.contains("/.commander-dump-");
    made.then(|| line.into())
}

/// The digest `sha256sum` or `shasum -a 256` printed, lowercase.
fn remote_sha(stdout: &str) -> Option<String> {
    let line = stdout
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())?;
    // `sha256sum` marks a file name it had to escape with a leading backslash.
    let sha = line.trim_start_matches('\\').split_whitespace().next()?;
    let valid = sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit());
    valid.then(|| sha.to_ascii_lowercase())
}

/// The server's temporary dump file; removed when dropped unless [`RemoteTemp::remove`] ran.
struct RemoteTemp<H: Session> {
    h: H,
    path: Option<String>,
}

impl<H: Session> RemoteTemp<H> {
    /// Makes the file with `mktemp`, mode 0600.
    async fn create(h: H) -> Result<Self> {
        let tunnel = h.tunnel().ok_or(Error::Invalid(NO_TUNNEL))?;
        let made = tunnel.exec(MKTEMP, None, Some(STEP_TIMEOUT)).await?;
        let Some(path) = temp_path(&made.stdout) else {
            let reason = made.stderr.trim();
            let reason = format!("could not create a temporary file on the server: {reason}");
            return Err(Error::Ssh(reason));
        };
        Ok(Self {
            h,
            path: Some(path),
        })
    }

    async fn remove(mut self) {
        let Some(path) = self.path.take() else {
            return;
        };
        let h = self.h.clone();
        // Detached, so dropping the export during the round trip doesn't stop the removal.
        let _ = tokio::spawn(async move { remove_remote(&h, &path).await }).await;
    }
}

impl<H: Session> Drop for RemoteTemp<H> {
    fn drop(&mut self) {
        let (Some(path), Ok(runtime)) = (self.path.take(), tokio::runtime::Handle::try_current())
        else {
            return;
        };
        let h = self.h.clone();
        runtime.spawn(async move { remove_remote(&h, &path).await });
    }
}

async fn remove_remote<H: Session>(h: &H, path: &str) {
    if let Some(tunnel) = h.tunnel() {
        let rm = format!("rm -f {}", shell_quote(path));
        let _ = tunnel.exec(&rm, None, Some(STEP_TIMEOUT)).await;
    }
}

/// A file being written next to the destination; removed when dropped unless renamed.
pub(crate) struct LocalTemp {
    pub(crate) path: PathBuf,
    kept: bool,
}

impl LocalTemp {
    fn new(path: PathBuf) -> Self {
        Self { path, kept: false }
    }

    /// A new, unique name next to `dest`.
    pub(crate) fn next_to(dest: &Path) -> Self {
        let folder = dest.parent().filter(|dir| !dir.as_os_str().is_empty());
        let name = format!("{TEMP_PREFIX}{}.tmp", Uuid::new_v4().simple());
        Self::new(folder.unwrap_or(Path::new(".")).join(name))
    }

    pub(crate) fn rename(mut self, dest: &Path) -> Result<()> {
        std::fs::rename(&self.path, dest)?;
        self.kept = true;
        Ok(())
    }
}

impl Drop for LocalTemp {
    fn drop(&mut self) {
        if self.kept || std::fs::remove_file(&self.path).is_ok() {
            return;
        }
        // Not there yet or still open: a cancelled download may still rename its `.part` into
        // place, and a tool that was just killed may hold the file on Windows for a moment. The
        // name is unique, so trying for a few seconds can't touch another export's file.
        let path = std::mem::take(&mut self.path);
        std::thread::spawn(move || {
            for _ in 0..50 {
                std::thread::sleep(Duration::from_millis(100));
                if std::fs::remove_file(&path).is_ok() {
                    return;
                }
            }
        });
    }
}

/// What reading the finished file found, `summary` from the engine's dump scan.
pub(crate) struct Verified<S> {
    pub(crate) bytes: u64,
    pub(crate) sha256: String,
    pub(crate) summary: S,
}

/// Hashes the file and runs `scan` over it in one pass on a blocking thread. The thread owns
/// `temp` until it is done, so a dropped export removes the file only once the thread has closed
/// it.
pub(crate) async fn verify<S: Send + 'static>(
    temp: LocalTemp,
    scan: impl FnOnce(&mut dyn BufRead) -> Result<S> + Send + 'static,
) -> Result<(LocalTemp, Verified<S>)> {
    let read = tokio::task::spawn_blocking(move || {
        let temp = temp;
        let mut file = Hashing {
            file: std::fs::File::open(&temp.path)?,
            sha: Sha256::new(),
            bytes: 0,
        };
        let summary = scan(&mut BufReader::with_capacity(1 << 16, &mut file))?;
        let sha256 = file
            .sha
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let bytes = file.bytes;
        Ok::<_, Error>((
            temp,
            Verified {
                bytes,
                sha256,
                summary,
            },
        ))
    });
    read.await.map_err(std::io::Error::other)?
}

/// A file that hashes what is read from it.
struct Hashing {
    file: std::fs::File,
    sha: Sha256,
    bytes: u64,
}

impl Read for Hashing {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let read = self.file.read(buf)?;
        self.sha.update(&buf[..read]);
        self.bytes += read as u64;
        Ok(read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

    fn objects() -> Objects {
        Objects {
            tables: vec!["users".into(), "keyless".into()],
            views: vec!["active_users".into()],
            routines: 1,
            triggers: 1,
            events: 1,
        }
    }

    fn summary() -> DumpSummary {
        DumpSummary {
            tables: vec!["keyless".into(), "users".into()],
            views: vec!["active_users".into()],
            routines: 1,
            triggers: 1,
            events: 1,
            completed: true,
            ..DumpSummary::default()
        }
    }

    fn check(
        summary: &DumpSummary,
        skip: &[Kind],
        exit: Option<u32>,
        stderr: &str,
        remote: Option<&str>,
    ) -> std::result::Result<(), String> {
        check_export(&objects(), skip, summary, exit, stderr, SHA, remote)
    }

    #[test]
    fn export_checks() {
        let good = summary();
        assert_eq!(check(&good, &[], Some(0), "", Some(SHA)), Ok(()));
        assert_eq!(check(&good, &[], Some(0), "", None), Ok(()), "direct");
        let warned = "mysqldump: [Warning] Using a password on the command line interface can be insecure.\n\
                      mysqldump: Deprecated program name. It will be removed in a future release, use '/usr/bin/mariadb-dump' instead\n";
        assert_eq!(check(&good, &[], Some(0), warned, Some(SHA)), Ok(()));
        let shell = "stty: 'standard input': Inappropriate ioctl for device\n\
                     bash: warning: setlocale: LC_ALL: cannot change locale (en_US.UTF-8)\n\
                     mariadb-dump: [Warning] something harmless\n";
        assert_eq!(
            check(&good, &[], Some(0), shell, Some(SHA)),
            Ok(()),
            "a login shell's noise is not the tool's error"
        );

        let failed = |result: std::result::Result<(), String>, what: &str| {
            let reason = result.expect_err(what);
            assert!(!reason.is_empty(), "{what}");
            reason
        };
        let maria = "mariadb-dump: Got error: 2002: \"Can't connect\" when trying to connect";
        failed(
            check(&good, &[], Some(0), maria, Some(SHA)),
            "mariadb-dump error",
        );
        failed(check(&good, &[], Some(2), "", Some(SHA)), "exit 2");
        failed(check(&good, &[], None, "", Some(SHA)), "killed");
        let denied = "mysqldump: Got error: 1044: Access denied for user 'app'@'localhost' to database 'shop' when selecting the database";
        let reason = failed(check(&good, &[], Some(0), denied, Some(SHA)), "stderr");
        assert!(
            reason.contains(denied),
            "MySQL's message verbatim: {reason}"
        );
        let tablespaces = "mysqldump: Error: 'Access denied; you need (at least one of) the PROCESS privilege(s) for this operation' when trying to dump tablespaces";
        failed(
            check(&good, &[], Some(0), tablespaces, Some(SHA)),
            "error at exit 0",
        );

        let unfinished = DumpSummary {
            completed: false,
            ..summary()
        };
        failed(check(&unfinished, &[], Some(0), "", Some(SHA)), "no footer");
        let missing_table = DumpSummary {
            tables: vec!["users".into()],
            ..summary()
        };
        let reason = failed(check(&missing_table, &[], Some(0), "", Some(SHA)), "table");
        assert!(reason.contains("keyless"), "{reason}");
        let extra_table = DumpSummary {
            tables: vec!["keyless".into(), "users".into(), "tmp".into()],
            ..summary()
        };
        failed(
            check(&extra_table, &[], Some(0), "", Some(SHA)),
            "extra table",
        );
        let missing_view = DumpSummary {
            views: vec![],
            ..summary()
        };
        failed(check(&missing_view, &[], Some(0), "", Some(SHA)), "view");
        let no_routines = DumpSummary {
            routines: 0,
            ..summary()
        };
        failed(check(&no_routines, &[], Some(0), "", Some(SHA)), "routines");
        for (kind, summary) in [
            (
                Kind::Triggers,
                DumpSummary {
                    triggers: 0,
                    ..summary()
                },
            ),
            (
                Kind::Events,
                DumpSummary {
                    events: 0,
                    ..summary()
                },
            ),
        ] {
            failed(check(&summary, &[], Some(0), "", Some(SHA)), "counts");
            assert_eq!(check(&summary, &[kind], Some(0), "", Some(SHA)), Ok(()));
        }
        let unreadable = DumpSummary {
            missing_privileges: vec!["insufficient privileges to SHOW CREATE PROCEDURE `p`".into()],
            ..summary()
        };
        failed(
            check(&unreadable, &[], Some(0), "", Some(SHA)),
            "privileges",
        );
        let other = SHA.replace('9', "8");
        failed(check(&good, &[], Some(0), "", Some(&other)), "sha");

        assert_eq!(
            check(&no_routines, &[Kind::Routines], Some(0), "", Some(SHA)),
            Ok(())
        );
    }

    #[test]
    fn a_dropped_temp_file_goes_even_when_it_appears_later() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".commander-export-late.tmp");
        drop(LocalTemp::new(path.clone()));
        std::thread::sleep(Duration::from_millis(300));
        std::fs::write(&path, "renamed into place after the cancel").unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        assert!(!path.exists());
    }

    #[test]
    fn remote_output_is_read_past_login_noise() {
        assert_eq!(
            temp_path("Welcome\n/home/u/.commander-dump-a1B2c3\n").unwrap(),
            "/home/u/.commander-dump-a1B2c3"
        );
        assert!(temp_path("mktemp: failed to create file").is_none());
        let line = format!("{SHA}  /home/u/.commander-dump-a1B2c3\n");
        assert_eq!(remote_sha(&format!("motd\n{line}")).unwrap(), SHA);
        assert_eq!(remote_sha(&format!("\\{line}")).unwrap(), SHA);
        assert!(remote_sha("sha256sum: not found").is_none());
    }
}
