//! The tools. Each call on a host resolves it, opens its own connection that asks nobody
//! anything, does one thing, closes, and appends one line to the call log.

use crate::live::{Answer, Live, Mirror};
use commander_core::db::{Connection, groups, hosts, settings};
use commander_core::live::MODE_KEY;
use commander_core::model::Host;
use commander_core::sftp::{Client, Direction, Fs};
use commander_core::ssh::{self, Db, Target};
use commander_core::{Error, Vault};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{ServerHandler, schemars, tool, tool_handler, tool_router};
use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

const READ_ONLY: &str = "Commander MCP is in read-only mode";
const STOPPED: &str = "Stopped by the user in Commander";
const DECLINED: &str = "The user declined this in Commander";
const EXPIRED: &str = "Not approved within 10 minutes";
const NEEDS_APP: &str =
    "Step-by-step mode: open Commander to approve this, or switch to Auto in Commander's Settings";
/// How long a changing call waits for Run or Deny in step-by-step mode.
const APPROVAL_WAIT: Duration = Duration::from_secs(600);
const DEFAULT_TIMEOUT_SEC: u64 = 60;
const DEFAULT_MAX_BYTES: usize = 256 * 1024;

/// The MCP server over Commander's database and vault.
pub struct Commander {
    db: Db,
    vault: Vault,
    read_only: bool,
    log: PathBuf,
    live: Live,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct RunCommand {
    /// Host id, or exact host name (case-insensitive), as list_hosts shows them.
    host: String,
    /// Command line for the host's login shell. It runs without a TTY, so it must not wait for input.
    command: String,
    /// One or two sentences for the user: what this does and why.
    explanation: String,
    /// Seconds before the command is stopped; 60 when left out.
    timeout_sec: Option<u64>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ReadFile {
    /// Host id, or exact host name (case-insensitive), as list_hosts shows them.
    host: String,
    /// Remote file path; relative paths start in the login directory.
    path: String,
    /// Bytes to read at most; 262144 (256 KiB) when left out, never more than 1048576 (1 MiB).
    max_bytes: Option<usize>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct WriteFile {
    /// Host id, or exact host name (case-insensitive), as list_hosts shows them.
    host: String,
    /// Remote file path; an existing file is replaced.
    path: String,
    /// The whole new text of the file.
    content: String,
    /// One or two sentences for the user: what this does and why.
    explanation: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ListDir {
    /// Host id, or exact host name (case-insensitive), as list_hosts shows them.
    host: String,
    /// Remote directory path; "." is the login directory.
    path: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct Upload {
    /// Host id, or exact host name (case-insensitive), as list_hosts shows them.
    host: String,
    /// Absolute path of the file or directory on this computer.
    local_path: String,
    /// Remote path the item gets, not its parent directory; an existing file is replaced.
    remote_path: String,
    /// One or two sentences for the user: what this does and why.
    explanation: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct Download {
    /// Host id, or exact host name (case-insensitive), as list_hosts shows them.
    host: String,
    /// Remote path of the file or directory.
    remote_path: String,
    /// Absolute path the item gets on this computer, not its parent directory; an existing file is replaced.
    local_path: String,
}

#[derive(Serialize)]
struct HostRow {
    id: String,
    name: String,
    user: String,
    address: String,
    port: u16,
    group: Option<String>,
}

/// A failed call: the tool error text and the word the call log records instead of it.
#[derive(Debug)]
struct Failure {
    kind: &'static str,
    message: String,
}

impl From<Error> for Failure {
    fn from(e: Error) -> Self {
        let kind = match e {
            Error::Untrusted => "untrusted-host",
            Error::NoSecret => "no-secret",
            Error::Timeout(_) => "timeout",
            Error::NotFound => "not-found",
            Error::Io(_) => "io",
            Error::Ssh(_) | Error::Auth(_) => "ssh",
            _ => "error",
        };
        let message = e.to_string();
        Self { kind, message }
    }
}

type Done = Result<(String, String), Error>;

#[tool_router]
impl Commander {
    #[tool(
        description = "List the hosts saved in Commander: id, name, user, address, port and group. Never returns passwords or keys."
    )]
    async fn list_hosts(&self) -> Result<String, String> {
        let started = Instant::now();
        let listed = self.host_rows().map(|rows| (rows, "ok".into()));
        self.finish("list_hosts", "-", started, listed.map_err(Failure::from))
    }

    #[tool(
        description = "Run a shell command on a saved host without a TTY and return JSON {stdout, stderr, exit_code}. Each stream is capped at 1 MB; after timeout_sec (default 60) the command gets TERM and the channel closes, so a command that ignores TERM may keep running on the host."
    )]
    async fn run_command(&self, Parameters(p): Parameters<RunCommand>) -> Result<String, String> {
        let limit = Duration::from_secs(p.timeout_sec.unwrap_or(DEFAULT_TIMEOUT_SEC));
        let (command, explained) = (&p.command, Some(p.explanation.as_str()));
        self.on_host(
            "run_command",
            &p.host,
            true,
            command,
            explained,
            async |target, db, mut mirror| -> Done {
                let mut tap = |err: bool, data: &[u8]| mirror.output(err, data);
                let ran = ssh::exec(&target, db, command, limit, Some(&mut tap)).await?;
                let outcome = match ran.exit_code {
                    Some(code) => format!("exit {code}"),
                    None => "exit none".into(),
                };
                Ok((serde_json::to_string(&ran)?, outcome))
            },
        )
        .await
    }

    #[tool(
        description = "Read a text file on a saved host over SFTP. Returns at most max_bytes (default 256 KiB, at most 1 MiB) with a trailing [truncated] line when the file is longer; invalid UTF-8 is replaced."
    )]
    async fn read_file(&self, Parameters(p): Parameters<ReadFile>) -> Result<String, String> {
        let max = p
            .max_bytes
            .unwrap_or(DEFAULT_MAX_BYTES)
            .min(ssh::OUTPUT_CAP);
        self.on_host(
            "read_file",
            &p.host,
            false,
            &p.path,
            None,
            async |target, db, _| -> Done {
                let client = Client::open(&target, db).await?;
                let text = client.read_text(&p.path, max).await;
                client.close().await;
                Ok((text?, "ok".into()))
            },
        )
        .await
    }

    #[tool(
        description = "Create or replace a text file on a saved host over SFTP with the given content."
    )]
    async fn write_file(&self, Parameters(p): Parameters<WriteFile>) -> Result<String, String> {
        let explained = Some(p.explanation.as_str());
        self.on_host(
            "write_file",
            &p.host,
            true,
            &p.path,
            explained,
            async |target, db, _| -> Done {
                let client = Client::open(&target, db).await?;
                let written = client.write_text(&p.path, &p.content).await;
                client.close().await;
                written?;
                let text = format!("wrote {} bytes to {}", p.content.len(), p.path);
                Ok((text, "ok".into()))
            },
        )
        .await
    }

    #[tool(
        description = "List a directory on a saved host over SFTP as JSON entries {name, path, is_dir, is_symlink, hidden, size, modified, permissions}; modified is Unix seconds."
    )]
    async fn list_dir(&self, Parameters(p): Parameters<ListDir>) -> Result<String, String> {
        self.on_host(
            "list_dir",
            &p.host,
            false,
            &p.path,
            None,
            async |target, db, _| -> Done {
                let client = Client::open(&target, db).await?;
                let listed = client.remote().list(&p.path).await;
                client.close().await;
                let mut entries = listed?;
                entries.sort_by(|a, b| a.name.cmp(&b.name));
                Ok((serde_json::to_string(&entries)?, "ok".into()))
            },
        )
        .await
    }

    #[tool(
        description = "Upload a file or a whole directory from this computer to a saved host over SFTP. Both paths name the item itself; local_path must be absolute."
    )]
    async fn upload(&self, Parameters(p): Parameters<Upload>) -> Result<String, String> {
        let Upload {
            host,
            local_path,
            remote_path,
            explanation,
        } = p;
        let detail = format!("{local_path} -> {remote_path}");
        let explained = Some(explanation.as_str());
        self.on_host(
            "upload",
            &host,
            true,
            &detail,
            explained,
            async |target, db, _| -> Done {
                let local_path = absolute(local_path)?;
                let client = Client::open(&target, db).await?;
                let copied = client
                    .transfer(Direction::Upload, local_path, remote_path)
                    .await;
                client.close().await;
                Ok((format!("uploaded {} bytes", copied?), "ok".into()))
            },
        )
        .await
    }

    #[tool(
        description = "Download a file or a whole directory from a saved host to this computer over SFTP. Both paths name the item itself; local_path must be absolute."
    )]
    async fn download(&self, Parameters(p): Parameters<Download>) -> Result<String, String> {
        let Download {
            host,
            remote_path,
            local_path,
        } = p;
        let detail = format!("{remote_path} -> {local_path}");
        self.on_host(
            "download",
            &host,
            false,
            &detail,
            None,
            async |target, db, _| -> Done {
                let local_path = absolute(local_path)?;
                let client = Client::open(&target, db).await?;
                let copied = client
                    .transfer(Direction::Download, local_path, remote_path)
                    .await;
                client.close().await;
                Ok((format!("downloaded {} bytes", copied?), "ok".into()))
            },
        )
        .await
    }
}

#[tool_handler(
    name = "commander",
    instructions = "Commander is the user's SSH client. These tools work on the hosts saved in it, signing in with the passwords and keys kept in its encrypted vault; no secret is ever returned. Start with list_hosts and address a host by its id or exact name. run_command runs one non-interactive command (no TTY) and returns stdout, stderr and the exit code, stopped after timeout_sec (60 by default), each stream capped at 1 MB. read_file and write_file move text over SFTP, list_dir lists a remote directory, upload and download copy files or whole directories between this computer and the host (both paths name the item itself, local paths absolute). A host whose key is not trusted yet, or that has no stored password or key, fails with a message saying what the user has to do in the Commander app; tell the user rather than retrying. With COMMANDER_MCP_READ_ONLY=1, run_command, write_file and upload are refused. Those three changing calls take an explanation for the user; in step-by-step mode, the default, the user approves each one in the Commander window before it runs, and a declined call returns the user's note: follow it and do not resend the same call."
)]
impl ServerHandler for Commander {}

impl Commander {
    /// A server over an open database. With `read_only`, calls that change a host are refused.
    /// Every call is appended to the file at `log` and mirrored to the window through `live`.
    pub fn new(conn: Connection, vault: Vault, read_only: bool, log: PathBuf, live: Live) -> Self {
        Self {
            db: Arc::new(Mutex::new(conn)),
            vault,
            read_only,
            log,
            live,
        }
    }

    /// Whether changing calls wait for the user: the default, unless the window's Settings say
    /// Auto. Read on every call, so a switch applies to the next one.
    fn step_by_step(&self) -> bool {
        let all = settings::get_all(&self.conn()).unwrap_or_default();
        all.get(MODE_KEY).and_then(|v| v.as_str()) != Some("auto")
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn host_rows(&self) -> Result<String, Error> {
        let conn = self.conn();
        let groups = groups::list(&conn)?;
        let group_of = |id: &Option<String>| {
            let group = groups.iter().find(|g| Some(&g.id) == id.as_ref());
            group.map(|g| g.name.clone())
        };
        let rows: Vec<HostRow> = hosts::list(&conn)?
            .into_iter()
            .map(|h| HostRow {
                group: group_of(&h.group_id),
                id: h.id,
                name: h.name,
                user: h.username,
                address: h.address,
                port: h.port,
            })
            .collect();
        Ok(serde_json::to_string(&rows)?)
    }

    /// Runs one call on a host: refuses it in read-only mode when it `writes`, resolves the
    /// host, shows it in the window (`detail` and `explanation` say what it does), waits there for
    /// Run when it `writes` in step-by-step mode, runs `work` on its connection settings until it
    /// ends or the window stops it, records the connection on success and logs the call. `work`
    /// returns the tool text and the outcome the log records.
    async fn on_host(
        &self,
        tool: &str,
        wanted: &str,
        writes: bool,
        detail: &str,
        explanation: Option<&str>,
        work: impl AsyncFnOnce(Target, Db, Mirror) -> Done,
    ) -> Result<String, String> {
        let started = Instant::now();
        let mut name = wanted.to_string();
        let mut call = None;
        let result = async {
            if writes && self.read_only {
                return Err(failure("read-only", READ_ONLY));
            }
            let (id, target) = {
                let conn = self.conn();
                let host = find_host(&conn, wanted)?;
                let target = Target::from_host(&conn, &self.vault, &host.id)?;
                name = host.name;
                (host.id, target)
            };
            let approval = writes && self.step_by_step();
            let live = self
                .live
                .begin(&id, &name, tool, detail, explanation, approval);
            let call = call.insert(live.await);
            if approval {
                match tokio::time::timeout(APPROVAL_WAIT, call.answer()).await {
                    Ok(Some(Answer::Approve)) => {}
                    Ok(Some(Answer::Deny(Some(note)))) if !note.trim().is_empty() => {
                        let message = format!("{DECLINED}: {}", note.trim());
                        return Err(Failure {
                            kind: "declined",
                            message,
                        });
                    }
                    Ok(Some(_)) => return Err(failure("declined", DECLINED)),
                    Ok(None) => return Err(failure("needs-app", NEEDS_APP)),
                    Err(_) => return Err(failure("expired", EXPIRED)),
                }
            }
            let running = work(target, self.db.clone(), call.mirror());
            // write_file replaces the file in place, so stopping it midway would leave it cut short.
            let done = match tool {
                "write_file" => running.await?,
                _ => tokio::select! {
                    done = running => done?,
                    () = call.stopped() => return Err(failure("stopped", STOPPED)),
                },
            };
            let _ = hosts::touch_connected(&self.conn(), &id);
            Ok(done)
        }
        .await;
        if let Some(call) = call {
            let (outcome, error) = match &result {
                Ok((_, outcome)) => (outcome.as_str(), None),
                Err(f) => (f.kind, Some(f.message.as_str())),
            };
            let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            call.end(outcome, error, ms);
        }
        self.finish(tool, &name, started, result)
    }

    /// Appends the call to the log, never with its arguments or output, and returns its result.
    fn finish(
        &self,
        tool: &str,
        host: &str,
        started: Instant,
        result: Result<(String, String), Failure>,
    ) -> Result<String, String> {
        let outcome = match &result {
            Ok((_, outcome)) => outcome.as_str(),
            Err(failure) => failure.kind,
        };
        let now: String = self
            .conn()
            .query_row("SELECT strftime('%Y-%m-%dT%H:%M:%fZ', 'now')", [], |r| {
                r.get(0)
            })
            .unwrap_or_default();
        let host = host.replace(['\t', '\r', '\n'], " ");
        let ms = started.elapsed().as_millis();
        let line = format!("{now}\t{tool}\t{host}\t{ms} ms\t{outcome}\n");
        let logged = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log)
            .and_then(|mut file| file.write_all(line.as_bytes()));
        if let Err(e) = logged {
            eprintln!("commander-mcp: could not write {}: {e}", self.log.display());
        }
        result.map(|(text, _)| text).map_err(|f| f.message)
    }
}

/// The host whose id is `wanted`, or else the only host named `wanted`, ignoring case.
fn find_host(conn: &Connection, wanted: &str) -> Result<Host, Failure> {
    let wanted = wanted.trim();
    let mut all = hosts::list(conn)?;
    if let Some(at) = all.iter().position(|h| h.id == wanted) {
        return Ok(all.swap_remove(at));
    }
    let lower = wanted.to_lowercase();
    all.retain(|h| h.name.to_lowercase() == lower);
    match all.len() {
        1 => Ok(all.swap_remove(0)),
        0 => Err(Failure {
            kind: "unknown-host",
            message: format!("no saved host has the id or name '{wanted}'; call list_hosts"),
        }),
        count => {
            let matches: Vec<String> = all
                .iter()
                .map(|h| {
                    let (id, user, address) = (&h.id, &h.username, &h.address);
                    format!("{} (id {id}, {user}@{address}:{})", h.name, h.port)
                })
                .collect();
            Err(Failure {
                kind: "ambiguous-host",
                message: format!(
                    "{count} hosts are named '{wanted}': {}; pass one of these ids instead",
                    matches.join(", ")
                ),
            })
        }
    }
}

fn failure(kind: &'static str, message: &str) -> Failure {
    Failure {
        kind,
        message: message.into(),
    }
}

fn absolute(path: String) -> Result<String, Error> {
    match Path::new(&path).is_absolute() {
        true => Ok(path),
        false => Err(Error::Invalid(
            "local_path must be an absolute path on this computer",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use commander_core::db::{self, settings};
    use commander_core::live::{self, Event, LiveFile};
    use commander_core::model::{AuthKind, HostInput};
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::sync::mpsc;

    fn server(read_only: bool) -> (tempfile::TempDir, Commander) {
        let dir = tempfile::tempdir().unwrap();
        let conn = db::open(&dir.path().join("t.db")).unwrap();
        let log = dir.path().join("mcp.log");
        let live = Live::new(dir.path().join(live::FILE));
        (
            dir,
            Commander::new(conn, Vault::new([7; 32]), read_only, log, live),
        )
    }

    /// A stand-in for the Commander window: writes the live file into `dir`, accepts one MCP
    /// connection, welcomes it, answers each Start with `reply` (a `Welcome` reply stands for
    /// hanging up), and hands on every event it reads.
    async fn window(dir: &Path, reply: fn(u64) -> Option<Event>) -> mpsc::UnboundedReceiver<Event> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let file = LiveFile {
            port,
            token: "t0k".into(),
        };
        std::fs::write(dir.join(live::FILE), serde_json::to_string(&file).unwrap()).unwrap();
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (read, mut write) = stream.into_split();
            let mut lines = BufReader::new(read).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let event: Event = serde_json::from_str(&line).unwrap();
                if let Event::Hello { .. } = &event {
                    write.write_all(b"{\"t\":\"welcome\"}\n").await.unwrap();
                }
                if let Event::Start { id, .. } = &event
                    && let Some(answer) = reply(*id)
                {
                    if answer == Event::Welcome {
                        break;
                    }
                    let mut out = serde_json::to_string(&answer).unwrap();
                    out.push('\n');
                    write.write_all(out.as_bytes()).await.unwrap();
                }
                if tx.send(event).is_err() {
                    break;
                }
            }
        });
        rx
    }

    /// The events the window saw, up to and including the first `End`.
    async fn until_end(rx: &mut mpsc::UnboundedReceiver<Event>) -> Vec<Event> {
        let mut seen = Vec::new();
        loop {
            let wait = tokio::time::timeout(Duration::from_secs(5), rx.recv());
            let event = wait.await.unwrap().unwrap();
            let end = matches!(event, Event::End { .. });
            seen.push(event);
            if end {
                return seen;
            }
        }
    }

    fn saved_host(server: &Commander, name: &str) -> Host {
        let host = add(server, name);
        hosts::set_password(&server.conn(), &server.vault, &host.id, "pw").unwrap();
        host
    }

    fn auto(server: &Commander) {
        let mode = serde_json::json!("auto");
        settings::set(&server.conn(), live::MODE_KEY, &mode).unwrap();
    }

    fn last_log_outcome(dir: &tempfile::TempDir) -> String {
        let log = std::fs::read_to_string(dir.path().join("mcp.log")).unwrap();
        let line = log.lines().last().unwrap();
        line.rsplit('\t').next().unwrap().to_string()
    }

    #[tokio::test]
    async fn live_mirrors_a_call() {
        let (dir, server) = server(false);
        let host = saved_host(&server, "web");
        auto(&server);
        let mut rx = window(dir.path(), |_| None).await;
        let work = async |_, _, mut mirror: Mirror| -> Done {
            mirror.output(false, b"hi\n");
            Ok(("{}".into(), "exit 0".into()))
        };

        let explained = Some("Say hi.");
        let result = server
            .on_host("run_command", "web", true, "echo hi", explained, work)
            .await;

        assert_eq!(result, Ok("{}".into()));
        let seen = until_end(&mut rx).await;
        assert_eq!(
            seen[0],
            Event::Hello {
                token: "t0k".into()
            }
        );
        let start = Event::Start {
            id: 1,
            host_id: host.id,
            host: "web".into(),
            tool: "run_command".into(),
            detail: "echo hi".into(),
            explanation: Some("Say hi.".into()),
            approval: false,
        };
        assert_eq!(seen[1], start);
        let output = Event::Output {
            id: 1,
            err: false,
            data: "hi\n".into(),
        };
        assert_eq!(seen[2], output);
        assert!(
            matches!(&seen[3], Event::End { id: 1, outcome, error: None, .. } if outcome == "exit 0")
        );
    }

    #[tokio::test]
    async fn step_mode_runs_only_after_approve() {
        let (dir, server) = server(false);
        saved_host(&server, "web");
        let mut rx = window(dir.path(), |id| Some(Event::Approve { id })).await;
        let ran = AtomicBool::new(false);
        let work = async |_, _, _| -> Done {
            ran.store(true, Ordering::SeqCst);
            Ok(("wrote".into(), "ok".into()))
        };

        let explained = Some("Set the banner.");
        let result = server
            .on_host("write_file", "web", true, "/etc/motd", explained, work)
            .await;

        assert_eq!(result, Ok("wrote".into()));
        assert!(ran.load(Ordering::SeqCst));
        let seen = until_end(&mut rx).await;
        assert!(matches!(seen[1], Event::Start { approval: true, .. }));
    }

    #[tokio::test]
    async fn step_mode_deny_returns_the_note_and_runs_nothing() {
        let (dir, server) = server(false);
        saved_host(&server, "web");
        let deny = |id| {
            let note = Some("use rsync".into());
            Some(Event::Deny { id, note })
        };
        let _rx = window(dir.path(), deny).await;
        let ran = AtomicBool::new(false);
        let work = async |_, _, _| -> Done {
            ran.store(true, Ordering::SeqCst);
            Ok(("uploaded".into(), "ok".into()))
        };

        let result = server
            .on_host("upload", "web", true, "/a -> /b", Some("Copy it."), work)
            .await;

        assert_eq!(result, Err(format!("{DECLINED}: use rsync")));
        assert!(!ran.load(Ordering::SeqCst));
        assert_eq!(last_log_outcome(&dir), "declined");
    }

    #[tokio::test]
    async fn step_mode_without_the_window_refuses_changes_but_reads() {
        let (dir, server) = server(false);
        saved_host(&server, "web");
        let ran = AtomicBool::new(false);
        let work = async |_, _, _| -> Done {
            ran.store(true, Ordering::SeqCst);
            Ok(("done".into(), "ok".into()))
        };

        let explained = Some("Clean up.");
        let changed = server
            .on_host("run_command", "web", true, "rm -r /tmp/x", explained, work)
            .await;
        assert_eq!(changed, Err(NEEDS_APP.into()));
        assert!(!ran.load(Ordering::SeqCst));
        assert_eq!(last_log_outcome(&dir), "needs-app");

        let read = async |_, _, _| -> Done { Ok(("text".into(), "ok".into())) };
        let result = server
            .on_host("read_file", "web", false, "/etc/hosts", None, read)
            .await;
        assert_eq!(result, Ok("text".into()));
    }

    #[tokio::test]
    async fn the_window_going_away_while_a_call_waits_refuses_it() {
        let (dir, server) = server(false);
        saved_host(&server, "web");
        let _rx = window(dir.path(), |_| Some(Event::Welcome)).await;
        let ran = AtomicBool::new(false);
        let work = async |_, _, _| -> Done {
            ran.store(true, Ordering::SeqCst);
            Ok(("done".into(), "exit 0".into()))
        };

        let result = server
            .on_host("run_command", "web", true, "reboot", Some("Restart."), work)
            .await;

        assert_eq!(result, Err(NEEDS_APP.into()));
        assert!(!ran.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn a_port_that_never_welcomes_is_no_window() {
        let (dir, server) = server(false);
        saved_host(&server, "web");
        let squatter = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = squatter.local_addr().unwrap().port();
        let file = LiveFile {
            port,
            token: "t0k".into(),
        };
        std::fs::write(
            dir.path().join(live::FILE),
            serde_json::to_string(&file).unwrap(),
        )
        .unwrap();
        tokio::spawn(async move {
            let (_held, _) = squatter.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(60)).await;
        });
        let started = Instant::now();
        let work = async |_, _, _| -> Done { Ok(("done".into(), "exit 0".into())) };

        let result = server
            .on_host("run_command", "web", true, "uptime", Some("Check."), work)
            .await;

        assert_eq!(result, Err(NEEDS_APP.into()));
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[tokio::test]
    async fn stop_does_not_cut_a_file_write_short() {
        let (dir, server) = server(false);
        saved_host(&server, "web");
        auto(&server);
        let _rx = window(dir.path(), |id| Some(Event::Stop { id })).await;
        let work = async |_, _, _| -> Done {
            tokio::time::sleep(Duration::from_millis(200)).await;
            Ok(("wrote 5 bytes".into(), "ok".into()))
        };

        let result = server
            .on_host("write_file", "web", true, "/etc/motd", Some("Set."), work)
            .await;

        assert_eq!(result, Ok("wrote 5 bytes".into()));
    }

    #[tokio::test]
    async fn stop_ends_a_running_call() {
        let (dir, server) = server(false);
        saved_host(&server, "web");
        auto(&server);
        let mut rx = window(dir.path(), |id| Some(Event::Stop { id })).await;
        let work = async |_, _, _| -> Done {
            tokio::time::sleep(Duration::from_secs(30)).await;
            Ok(("late".into(), "exit 0".into()))
        };

        let result = server
            .on_host("run_command", "web", true, "sleep 30", Some("Wait."), work)
            .await;

        assert_eq!(result, Err(STOPPED.into()));
        assert_eq!(last_log_outcome(&dir), "stopped");
        let seen = until_end(&mut rx).await;
        assert!(matches!(&seen[2], Event::End { outcome, .. } if outcome == "stopped"));
    }

    fn add(server: &Commander, name: &str) -> Host {
        let input = HostInput {
            group_id: None,
            name: name.into(),
            address: "10.0.0.5".into(),
            port: 22,
            username: "root".into(),
            auth_kind: AuthKind::Password,
            key_id: None,
            color: None,
            jump_host_id: None,
        };
        hosts::create(&server.conn(), &input).unwrap()
    }

    #[tokio::test]
    async fn read_only_mode_refuses_changes_and_logs_no_command_text() {
        let (dir, server) = server(true);
        add(&server, "web");
        let refused = [
            server
                .run_command(Parameters(RunCommand {
                    host: "web".into(),
                    command: "echo top-secret".into(),
                    explanation: "Print it.".into(),
                    timeout_sec: None,
                }))
                .await,
            server
                .write_file(Parameters(WriteFile {
                    host: "web".into(),
                    path: "/etc/motd".into(),
                    content: "x".into(),
                    explanation: "Set it.".into(),
                }))
                .await,
            server
                .upload(Parameters(Upload {
                    host: "web".into(),
                    local_path: "/x".into(),
                    remote_path: "/x".into(),
                    explanation: "Copy it.".into(),
                }))
                .await,
        ];
        for result in refused {
            assert_eq!(result, Err(READ_ONLY.into()));
        }
        let listed = server.list_hosts().await.unwrap();
        assert!(listed.contains(r#""name":"web""#), "{listed}");

        let log = std::fs::read_to_string(dir.path().join("mcp.log")).unwrap();
        assert_eq!(log.lines().count(), 4, "{log}");
        assert!(
            log.lines()
                .take(3)
                .all(|line| line.ends_with("\tread-only"))
        );
        assert!(!log.contains("top-secret"));
    }

    #[test]
    fn hosts_are_found_by_id_or_name_ignoring_case() {
        let (_dir, server) = server(false);
        let db = add(&server, "DB");
        let web = ["web", "Web"].map(|name| add(&server, name));
        let conn = server.conn();

        assert_eq!(find_host(&conn, "db").unwrap().id, db.id);
        assert_eq!(find_host(&conn, &web[1].id).unwrap().id, web[1].id);
        let ambiguous = find_host(&conn, "WEB").unwrap_err();
        assert_eq!(ambiguous.kind, "ambiguous-host");
        assert!(web.iter().all(|h| ambiguous.message.contains(&h.id)));
        assert_eq!(find_host(&conn, "mail").unwrap_err().kind, "unknown-host");
    }
}
