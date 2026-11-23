//! The live link between `commander-mcp` and a running Commander window. The window listens on
//! 127.0.0.1 and writes its port and a fresh token to [`FILE`] next to the database; the MCP server
//! connects, says [`Event::Hello`] with the token, mirrors every call as JSON lines and reads
//! Stop, Approve and Deny answers back. Without the file or the window, nothing is mirrored.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

/// How long a new connection has to say hello with the token, and how long that line may be.
const HELLO_WAIT: Duration = Duration::from_secs(5);
const HELLO_MAX: u64 = 1024;

/// File name, next to the database, that a running window writes and removes on exit.
pub const FILE: &str = "mcp-live.json";

/// Settings key of the approval mode: `"auto"` runs calls at once, anything else (the default)
/// makes each changing call wait for the user in the window.
pub const MODE_KEY: &str = "mcp.mode";

/// Where the window listens, and the token the MCP server must say first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveFile {
    pub port: u16,
    pub token: String,
}

/// One JSON line of the live link. `Hello`, `Start`, `Output` and `End` flow from the MCP server
/// to the window; `Stop`, `Approve` and `Deny` flow back. `id` numbers the calls of one MCP
/// server process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Event {
    Hello {
        token: String,
    },
    /// A call began; with `approval` it waits for `Approve` or `Deny` before it runs.
    Start {
        id: u64,
        host_id: String,
        host: String,
        tool: String,
        /// The command line, or the path(s) a file tool works on.
        detail: String,
        /// What Claude says the call does and why.
        explanation: Option<String>,
        approval: bool,
    },
    /// A piece of a running command's output; `err` for stderr.
    Output {
        id: u64,
        err: bool,
        data: String,
    },
    /// The call ended; `outcome` is the word the call log records, such as `exit 0` or `declined`.
    End {
        id: u64,
        outcome: String,
        error: Option<String>,
        ms: u64,
    },
    /// The window's reply to a `Hello` with the right token, so a client knows it reached
    /// Commander and not some other program that took the port.
    Welcome,
    Stop {
        id: u64,
    },
    Approve {
        id: u64,
    },
    Deny {
        id: u64,
        note: Option<String>,
    },
}

/// What the window shows: an event of MCP server connection `conn`, or `None` when that server
/// went away.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Activity {
    pub conn: u64,
    pub event: Option<Event>,
}

/// The answer lines of the MCP servers connected to the window, by connection number.
#[derive(Clone, Default)]
pub struct Links(Arc<Mutex<HashMap<u64, mpsc::UnboundedSender<String>>>>);

impl Links {
    /// Sends `answer` (Stop, Approve or Deny) to connection `conn`; false when it is gone or
    /// `answer` is not an answer.
    pub fn answer(&self, conn: u64, answer: &Event) -> bool {
        let is_answer = matches!(
            answer,
            Event::Stop { .. } | Event::Approve { .. } | Event::Deny { .. }
        );
        let Ok(mut line) = serde_json::to_string(answer) else {
            return false;
        };
        line.push('\n');
        is_answer
            && lock(&self.0)
                .get(&conn)
                .is_some_and(|tx| tx.send(line).is_ok())
    }
}

/// The two halves of a connection to a window that answered `Hello` with `Welcome`.
pub type Opened = (Lines<BufReader<OwnedReadHalf>>, OwnedWriteHalf);

/// Connects to the window named by `file` and says hello; `None` unless it answers `Welcome`
/// within `wait` for each step.
pub async fn open(file: &LiveFile, wait: Duration) -> Option<Opened> {
    let connecting = TcpStream::connect(("127.0.0.1", file.port));
    let stream = tokio::time::timeout(wait, connecting).await.ok()?.ok()?;
    let (read, mut write) = stream.into_split();
    let hello = Event::Hello {
        token: file.token.clone(),
    };
    let mut line = serde_json::to_string(&hello).ok()?;
    line.push('\n');
    write.write_all(line.as_bytes()).await.ok()?;
    let mut lines = BufReader::new(read).lines();
    let answer = tokio::time::timeout(wait, lines.next_line())
        .await
        .ok()?
        .ok()??;
    match serde_json::from_str(&answer) {
        Ok(Event::Welcome) => Some((lines, write)),
        _ => None,
    }
}

/// The window's port and token as `file` holds them, if it can be read.
pub async fn read_file(file: &Path) -> Option<LiveFile> {
    let text = tokio::fs::read_to_string(file).await.ok()?;
    serde_json::from_str(&text).ok()
}

/// Listens on a free 127.0.0.1 port and writes it with a fresh random token to `file`. Fails
/// with `AddrInUse`, leaving `file` alone, while another window still answers there.
pub async fn listen(file: &Path) -> io::Result<(TcpListener, String)> {
    if let Some(other) = read_file(file).await
        && open(&other, HELLO_WAIT).await.is_some()
    {
        let message = "another Commander window already shows Claude Code's calls";
        return Err(io::Error::new(io::ErrorKind::AddrInUse, message));
    }
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let token = uuid::Uuid::new_v4().to_string();
    let port = listener.local_addr()?.port();
    let text = serde_json::to_string(&LiveFile {
        port,
        token: token.clone(),
    })?;
    tokio::fs::write(file, text).await?;
    Ok((listener, token))
}

/// Removes `file` when it still names `token`, i.e. when no newer window took it over.
pub fn release(file: &Path, token: &str) {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let named = serde_json::from_str::<LiveFile>(&text).is_ok_and(|f| f.token == token);
    if named {
        let _ = std::fs::remove_file(file);
    }
}

/// Accepts MCP servers on `listener` until it fails, hands their events to `show` and keeps
/// their answer lines in `links`. A connection that does not start with the token is dropped.
pub async fn serve(
    listener: TcpListener,
    token: String,
    links: Links,
    show: impl Fn(Activity) + Clone + Send + 'static,
) {
    let mut next = 0;
    while let Ok((stream, _)) = listener.accept().await {
        next += 1;
        let (token, links, show) = (token.clone(), links.clone(), show.clone());
        tokio::spawn(connection(next, stream, token, links, show));
    }
}

async fn connection(
    conn: u64,
    stream: TcpStream,
    token: String,
    links: Links,
    show: impl Fn(Activity),
) {
    let (read, mut write) = stream.into_split();
    let mut read = BufReader::new(read);
    let mut hello = String::new();
    let mut limited = (&mut read).take(HELLO_MAX);
    let said = tokio::time::timeout(HELLO_WAIT, limited.read_line(&mut hello)).await;
    if !matches!(said, Ok(Ok(_))) {
        return;
    }
    match serde_json::from_str(&hello) {
        Ok(Event::Hello { token: said }) if said == token => {}
        _ => return,
    }
    let (tx, mut answers) = mpsc::unbounded_channel::<String>();
    let _ = tx.send("{\"t\":\"welcome\"}\n".into());
    lock(&links.0).insert(conn, tx);
    let writer = tokio::spawn(async move {
        while let Some(line) = answers.recv().await {
            if write.write_all(line.as_bytes()).await.is_err() {
                break;
            }
        }
    });
    let mut lines = read.lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if let Ok(event @ (Event::Start { .. } | Event::Output { .. } | Event::End { .. })) =
            serde_json::from_str(&line)
        {
            show(Activity {
                conn,
                event: Some(event),
            });
        }
    }
    lock(&links.0).remove(&conn);
    writer.abort();
    show(Activity { conn, event: None });
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn window(dir: &Path) -> (u16, Links, mpsc::UnboundedReceiver<Activity>) {
        let file = dir.join(FILE);
        let (listener, token) = listen(&file).await.unwrap();
        let written: LiveFile =
            serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
        assert_eq!(written.token, token);
        let (links, (tx, rx)) = (Links::default(), mpsc::unbounded_channel());
        let show = move |activity| {
            let _ = tx.send(activity);
        };
        tokio::spawn(serve(listener, token, links.clone(), show));
        (written.port, links, rx)
    }

    fn start(id: u64) -> Event {
        Event::Start {
            id,
            host_id: "h1".into(),
            host: "web".into(),
            tool: "run_command".into(),
            detail: "uptime".into(),
            explanation: None,
            approval: true,
        }
    }

    async fn say(stream: &mut TcpStream, event: &Event) {
        let mut line = serde_json::to_string(event).unwrap();
        line.push('\n');
        stream.write_all(line.as_bytes()).await.unwrap();
    }

    #[tokio::test]
    async fn a_second_window_leaves_the_first_alone() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        let stale = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = stale.local_addr().unwrap().port();
        drop(stale);
        let left = LiveFile {
            port,
            token: "crashed".into(),
        };
        std::fs::write(&file, serde_json::to_string(&left).unwrap()).unwrap();

        let (listener, token) = listen(&file).await.unwrap();
        tokio::spawn(serve(listener, token.clone(), Links::default(), |_| {}));
        assert!(listen(&file).await.is_err());

        release(&file, "another-window");
        assert!(file.exists());
        release(&file, &token);
        assert!(!file.exists());
    }

    #[tokio::test]
    async fn a_wrong_token_is_dropped_unheard() {
        let dir = tempfile::tempdir().unwrap();
        let (port, links, mut shown) = window(dir.path()).await;
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();

        say(
            &mut stream,
            &Event::Hello {
                token: "guess".into(),
            },
        )
        .await;
        say(&mut stream, &start(1)).await;

        let mut rest = Vec::new();
        let closed = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut rest));
        assert_eq!(closed.await.unwrap().unwrap(), 0);
        assert!(shown.try_recv().is_err());
        assert!(!links.answer(1, &Event::Stop { id: 1 }));
    }

    #[tokio::test]
    async fn events_reach_the_window_and_answers_go_back() {
        let dir = tempfile::tempdir().unwrap();
        let (port, links, mut shown) = window(dir.path()).await;
        let token: LiveFile =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join(FILE)).unwrap()).unwrap();
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();

        say(&mut stream, &Event::Hello { token: token.token }).await;
        say(&mut stream, &start(7)).await;
        let seen = shown.recv().await.unwrap();
        assert_eq!(
            seen,
            Activity {
                conn: 1,
                event: Some(start(7))
            }
        );

        assert!(!links.answer(1, &start(8)));
        assert!(links.answer(1, &Event::Approve { id: 7 }));
        let mut reader = BufReader::new(&mut stream);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        assert_eq!(line, "{\"t\":\"welcome\"}\n");
        line.clear();
        reader.read_line(&mut line).await.unwrap();
        assert_eq!(line, "{\"t\":\"approve\",\"id\":7}\n");

        drop(stream);
        let gone = shown.recv().await.unwrap();
        assert_eq!(
            gone,
            Activity {
                conn: 1,
                event: None
            }
        );
        assert!(!links.answer(1, &Event::Stop { id: 7 }));
    }

    #[test]
    fn events_are_tagged_json_lines() {
        let line = serde_json::to_string(&Event::Deny {
            id: 3,
            note: Some("use rsync".into()),
        })
        .unwrap();
        assert_eq!(line, r#"{"t":"deny","id":3,"note":"use rsync"}"#);
        let back: Event = serde_json::from_str(r#"{"t":"approve","id":9}"#).unwrap();
        assert_eq!(back, Event::Approve { id: 9 });
    }
}
