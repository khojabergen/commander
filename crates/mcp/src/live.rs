//! The MCP server's side of the live link to a running Commander window
//! ([`commander_core::live`]): mirrors calls there and waits for its answers. Without the window
//! every call here is a cheap no-op, so the tools run as they always did.

use commander_core::live::{self, Event};
use commander_core::ssh::OUTPUT_CAP;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

/// How long a call waits, per step, for the window to accept and welcome a connection before it
/// runs without it.
const CONNECT_TIMEOUT: Duration = Duration::from_millis(300);

/// What the window answered about one call.
#[derive(Debug, PartialEq, Eq)]
pub enum Answer {
    Approve,
    Deny(Option<String>),
    Stop,
}

type Waiting = Arc<Mutex<HashMap<u64, UnboundedSender<Answer>>>>;

/// The link to the window, opened on the first call that finds its file and reopened after the
/// window restarts. Cheap to clone.
#[derive(Clone)]
pub struct Live(Arc<Inner>);

struct Inner {
    file: PathBuf,
    next: AtomicU64,
    link: tokio::sync::Mutex<Option<Link>>,
}

/// One connection: lines queued for its writer task, whether it still works, and the calls
/// waiting for an answer on it.
struct Link {
    lines: UnboundedSender<String>,
    alive: Arc<AtomicBool>,
    waiting: Waiting,
}

impl Live {
    /// A link that looks for the window's port and token in `file`.
    pub fn new(file: PathBuf) -> Self {
        Self(Arc::new(Inner {
            file,
            next: AtomicU64::new(0),
            link: tokio::sync::Mutex::new(None),
        }))
    }

    /// Announces a call to the window, if there is one. With `approval` the window shows Run and
    /// Deny for it.
    pub async fn begin(
        &self,
        host_id: &str,
        host: &str,
        tool: &str,
        detail: &str,
        explanation: Option<&str>,
        approval: bool,
    ) -> Call {
        let Some((lines, waiting, alive)) = self.link().await else {
            return Call::offline();
        };
        let id = self.0.next.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = mpsc::unbounded_channel();
        lock(&waiting).insert(id, tx);
        if !alive.load(Ordering::Relaxed) {
            lock(&waiting).remove(&id);
            return Call::offline();
        }
        let start = Event::Start {
            id,
            host_id: host_id.into(),
            host: host.into(),
            tool: tool.into(),
            detail: detail.into(),
            explanation: explanation.map(Into::into),
            approval,
        };
        if !send(&lines, &start) {
            lock(&waiting).remove(&id);
            return Call::offline();
        }
        Call {
            id: Some(id),
            lines: Some(lines),
            answers: Some(rx),
            waiting: Some(waiting),
            ended: false,
        }
    }

    /// The working connection, opening a new one when there is none or the old one died.
    async fn link(&self) -> Option<(UnboundedSender<String>, Waiting, Arc<AtomicBool>)> {
        let mut link = self.0.link.lock().await;
        if !link
            .as_ref()
            .is_some_and(|l| l.alive.load(Ordering::Relaxed))
        {
            *link = self.connect().await;
        }
        let l = link.as_ref()?;
        Some((l.lines.clone(), l.waiting.clone(), l.alive.clone()))
    }

    async fn connect(&self) -> Option<Link> {
        let file = live::read_file(&self.0.file).await?;
        let (mut read, mut write) = live::open(&file, CONNECT_TIMEOUT).await?;
        let (lines, mut queue) = mpsc::unbounded_channel::<String>();
        let alive = Arc::new(AtomicBool::new(true));
        let waiting = Waiting::default();

        let writer_alive = alive.clone();
        tokio::spawn(async move {
            while let Some(line) = queue.recv().await {
                if write.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
            }
            writer_alive.store(false, Ordering::Relaxed);
        });
        let (reader_alive, answers) = (alive.clone(), waiting.clone());
        tokio::spawn(async move {
            while let Ok(Some(line)) = read.next_line().await {
                let (id, answer) = match serde_json::from_str(&line) {
                    Ok(Event::Stop { id }) => (id, Answer::Stop),
                    Ok(Event::Approve { id }) => (id, Answer::Approve),
                    Ok(Event::Deny { id, note }) => (id, Answer::Deny(note)),
                    _ => continue,
                };
                if let Some(tx) = lock(&answers).get(&id) {
                    let _ = tx.send(answer);
                }
            }
            reader_alive.store(false, Ordering::Relaxed);
            lock(&answers).clear();
        });
        Some(Link {
            lines,
            alive,
            waiting,
        })
    }
}

/// One call as the window sees it. Dropped without [`Call::end`], e.g. when Claude Code cancels
/// the request, it tells the window the call was cancelled.
pub struct Call {
    id: Option<u64>,
    lines: Option<UnboundedSender<String>>,
    answers: Option<UnboundedReceiver<Answer>>,
    waiting: Option<Waiting>,
    ended: bool,
}

impl Call {
    fn offline() -> Self {
        Self {
            id: None,
            lines: None,
            answers: None,
            waiting: None,
            ended: false,
        }
    }

    /// The window's next answer; `None` when there is no window or it went away.
    pub async fn answer(&mut self) -> Option<Answer> {
        self.answers.as_mut()?.recv().await
    }

    /// Resolves when the window asks to stop this call; never without a window.
    pub async fn stopped(&mut self) {
        while let Some(answers) = self.answers.as_mut() {
            match answers.recv().await {
                Some(Answer::Stop) => return,
                Some(_) => {}
                None => self.answers = None,
            }
        }
        std::future::pending().await
    }

    /// What a running command's output goes through on its way to the window.
    pub fn mirror(&self) -> Mirror {
        Mirror {
            id: self.id,
            lines: self.lines.clone(),
            carry: [Vec::new(), Vec::new()],
            sent: [0, 0],
        }
    }

    /// Tells the window the call ended with `outcome`, the word the call log records.
    pub fn end(mut self, outcome: &str, error: Option<&str>, ms: u64) {
        self.ended = true;
        self.send_end(outcome, error, ms);
    }

    fn send_end(&self, outcome: &str, error: Option<&str>, ms: u64) {
        if let (Some(id), Some(lines)) = (self.id, &self.lines) {
            let end = Event::End {
                id,
                outcome: outcome.into(),
                error: error.map(Into::into),
                ms,
            };
            send(lines, &end);
        }
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        if !self.ended {
            self.send_end("cancelled", Some("Cancelled by Claude Code"), 0);
        }
        if let (Some(id), Some(waiting)) = (self.id, &self.waiting) {
            lock(waiting).remove(&id);
        }
    }
}

/// Sends a running command's output to the window, each stream cut at [`OUTPUT_CAP`] bytes like
/// the result, and never splitting a UTF-8 character between two lines.
pub struct Mirror {
    id: Option<u64>,
    lines: Option<UnboundedSender<String>>,
    carry: [Vec<u8>; 2],
    sent: [usize; 2],
}

impl Mirror {
    /// Shows `data`, printed to stderr when `err`.
    pub fn output(&mut self, err: bool, data: &[u8]) {
        let (Some(id), Some(lines)) = (self.id, &self.lines) else {
            return;
        };
        let i = usize::from(err);
        let room = OUTPUT_CAP - self.sent[i];
        if room == 0 {
            return;
        }
        let kept = &data[..data.len().min(room)];
        self.sent[i] += kept.len();
        let mut text = complete_utf8(&mut self.carry[i], kept);
        if kept.len() < data.len() {
            text.push_str("\n[truncated]\n");
        }
        if !text.is_empty() {
            send(
                lines,
                &Event::Output {
                    id,
                    err,
                    data: text,
                },
            );
        }
    }
}

/// `bytes` after `carry` as text, keeping an incomplete UTF-8 character at the end in `carry` for
/// the next piece; other invalid bytes are replaced.
fn complete_utf8(carry: &mut Vec<u8>, bytes: &[u8]) -> String {
    carry.extend_from_slice(bytes);
    let len = carry.len();
    let mut keep = 0;
    for back in 1..=len.min(3) {
        let byte = carry[len - back];
        if byte & 0xC0 == 0x80 {
            continue;
        }
        let needed = match byte {
            0xF8.. => 1,
            0xF0.. => 4,
            0xE0.. => 3,
            0xC0.. => 2,
            _ => 1,
        };
        if needed > back {
            keep = back;
        }
        break;
    }
    let rest = carry.split_off(len - keep);
    let text = String::from_utf8_lossy(carry).into_owned();
    *carry = rest;
    text
}

/// Queues `event` as one JSON line; false when the connection is gone.
fn send(lines: &UnboundedSender<String>, event: &Event) -> bool {
    let Ok(mut line) = serde_json::to_string(event) else {
        return false;
    };
    line.push('\n');
    lines.send(line).is_ok()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_characters_are_never_split() {
        let mut carry = Vec::new();
        let e_acute = "é".as_bytes();
        assert_eq!(complete_utf8(&mut carry, b"ok "), "ok ");
        assert_eq!(complete_utf8(&mut carry, &e_acute[..1]), "");
        assert_eq!(complete_utf8(&mut carry, &e_acute[1..]), "é");
        let kazakh = "қ".as_bytes();
        assert_eq!(complete_utf8(&mut carry, &[b'a', kazakh[0]]), "a");
        assert_eq!(complete_utf8(&mut carry, &kazakh[1..]), "қ");
        assert_eq!(complete_utf8(&mut carry, &[0xFF, b'z']), "\u{FFFD}z");
        assert!(carry.is_empty());
    }
}
