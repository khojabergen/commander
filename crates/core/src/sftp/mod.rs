//! SFTP: a dedicated SSH connection per SFTP tab running the `sftp` subsystem, the local
//! filesystem in the same shape, and the transfer queue between the two.

pub mod local;
#[cfg(test)]
mod tests;
pub mod transfer;

pub use local::Local;
pub use transfer::{Direction, State, Transfer};

use crate::ssh::{self, CLOSED, Client as SshClient, Db, Event, Link, Purpose, Target};
use crate::{Error, Result};
use russh::Channel;
use russh::client::{Handle, Msg};
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::client::fs::{File, Metadata};
use russh_sftp::client::{RawSftpSession, SftpSession};
use russh_sftp::protocol::{Packet, StatusCode};
use serde::Serialize;
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};
use transfer::Queue;
use uuid::Uuid;

/// How long closing waits for cancelled transfers to remove their partial files.
const CLEANUP: Duration = Duration::from_secs(3);
/// The OpenSSH extension that renames over an existing file in one step.
const POSIX_RENAME: &str = "posix-rename@openssh.com";

/// A file or directory as both panes list it. `is_dir` and `size` follow symlinks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    /// Dot files, and on Windows files with the hidden attribute.
    pub hidden: bool,
    pub size: u64,
    /// Seconds since the Unix epoch.
    pub modified: Option<i64>,
    /// Unix permission bits, where the filesystem has them.
    pub permissions: Option<u32>,
}

/// A filesystem that transfers read from and write to.
pub trait Fs: Send + Sync {
    /// An open file.
    type File: AsyncRead + AsyncWrite + Unpin + Send;

    /// Describes `path`.
    fn stat(&self, path: &str) -> impl Future<Output = Result<Entry>> + Send;

    /// The entries of a directory.
    fn list(&self, path: &str) -> impl Future<Output = Result<Vec<Entry>>> + Send;

    /// Creates a directory; fails if something exists at `path`.
    fn mkdir(&self, path: &str) -> impl Future<Output = Result<()>> + Send;

    /// Removes a file, a symlink (not its target), or a directory with everything in it.
    fn remove(&self, path: &str) -> impl Future<Output = Result<()>> + Send;

    /// Opens a file for reading.
    fn open(&self, path: &str) -> impl Future<Output = Result<Self::File>> + Send;

    /// Creates a file for writing, truncating an existing one.
    fn create(&self, path: &str) -> impl Future<Output = Result<Self::File>> + Send;

    /// Moves the file at `from` to `to`, replacing a file there. Fails with [`Error::Kept`] when
    /// the old file is already gone but `from` could not take its place.
    fn replace(&self, from: &str, to: &str) -> impl Future<Output = Result<()>> + Send;

    /// The path of `name` inside `dir`; fails if `name` is not a single valid name here.
    fn join(&self, dir: &str, name: &str) -> Result<String>;
}

/// File operations on a connected [`Sftp`]; cheap to clone.
#[derive(Clone)]
pub struct Remote {
    sftp: Arc<SftpSession>,
    /// A second `sftp` channel that sends [`POSIX_RENAME`], which [`SftpSession`] cannot;
    /// `None` when the server does not offer it.
    renamer: Option<Arc<RawSftpSession>>,
}

impl Remote {
    /// Starts SFTP on `channel`, a session channel of `handle` with the `sftp` subsystem running.
    pub(crate) async fn start(handle: &Handle<SshClient>, channel: Channel<Msg>) -> Result<Self> {
        let (sftp, renamer) =
            tokio::join!(SftpSession::new(channel.into_stream()), renamer(handle));
        Ok(Self {
            sftp: Arc::new(sftp?),
            renamer: renamer.map(Arc::new),
        })
    }

    /// Renames or moves a file or directory.
    pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
        Ok(self.sftp.rename(from, to).await?)
    }

    /// The absolute, normalized form of `path`.
    pub async fn realpath(&self, path: &str) -> Result<String> {
        Ok(self.sftp.canonicalize(path).await?)
    }

    /// The directory the server starts in, usually the user's home.
    pub async fn home(&self) -> Result<String> {
        self.realpath(".").await
    }

    async fn entry(&self, name: String, path: String, attrs: Metadata) -> Entry {
        let is_symlink = attrs.file_type().is_symlink();
        let attrs = match is_symlink {
            true => self.sftp.metadata(path.as_str()).await.unwrap_or(attrs),
            false => attrs,
        };
        Entry {
            hidden: name.starts_with('.'),
            is_dir: attrs.file_type().is_dir(),
            is_symlink,
            size: attrs.size.unwrap_or(0),
            modified: attrs.mtime.map(i64::from),
            permissions: attrs.permissions.map(|mode| mode & 0o7777),
            name,
            path,
        }
    }
}

impl Fs for Remote {
    type File = File;

    async fn stat(&self, path: &str) -> Result<Entry> {
        let attrs = self.sftp.symlink_metadata(path).await?;
        let name = path.rsplit('/').find(|part| !part.is_empty());
        let name = name.unwrap_or(path).to_string();
        Ok(self.entry(name, path.into(), attrs).await)
    }

    async fn list(&self, path: &str) -> Result<Vec<Entry>> {
        let mut entries = Vec::new();
        for item in self.sftp.read_dir(path).await? {
            let path = self.join(path, &item.file_name())?;
            entries.push(self.entry(item.file_name(), path, item.metadata()).await);
        }
        Ok(entries)
    }

    async fn mkdir(&self, path: &str) -> Result<()> {
        Ok(self.sftp.create_dir(path).await?)
    }

    async fn remove(&self, path: &str) -> Result<()> {
        let is_dir = self.sftp.symlink_metadata(path).await?.file_type().is_dir();
        let mut pending = vec![(path.to_string(), is_dir)];
        let mut dirs = Vec::new();
        while let Some((path, is_dir)) = pending.pop() {
            if !is_dir {
                self.sftp.remove_file(path).await?;
                continue;
            }
            for entry in self.list(&path).await? {
                pending.push((entry.path, entry.is_dir && !entry.is_symlink));
            }
            dirs.push(path);
        }
        for dir in dirs.into_iter().rev() {
            self.sftp.remove_dir(dir).await?;
        }
        Ok(())
    }

    async fn open(&self, path: &str) -> Result<File> {
        Ok(self.sftp.open(path).await?)
    }

    async fn create(&self, path: &str) -> Result<File> {
        Ok(self.sftp.create(path).await?)
    }

    async fn replace(&self, from: &str, to: &str) -> Result<()> {
        if let Some(renamer) = &self.renamer {
            return Ok(posix_rename(renamer, from, to).await?);
        }
        // A plain SFTP rename fails on an existing target, so without posix-rename it goes first.
        match self.sftp.rename(from, to).await {
            Ok(()) => Ok(()),
            Err(_) if self.stat(to).await.is_ok_and(|existing| !existing.is_dir) => {
                self.sftp.remove_file(to).await?;
                self.sftp.rename(from, to).await.map_err(|e| Error::Kept {
                    reason: Error::from(e).to_string(),
                    kept: from.into(),
                })
            }
            Err(e) => Err(e.into()),
        }
    }

    fn join(&self, dir: &str, name: &str) -> Result<String> {
        Ok(match dir.ends_with('/') {
            true => format!("{dir}{name}"),
            false => format!("{dir}/{name}"),
        })
    }
}

/// Opens a second `sftp` channel for [`POSIX_RENAME`] if the server offers it.
async fn renamer(handle: &Handle<SshClient>) -> Option<RawSftpSession> {
    let open = async {
        let channel = ssh::session(handle, Purpose::Sftp).await.ok()?;
        let renamer = RawSftpSession::new(channel.into_stream());
        let version = renamer.init().await.ok()?;
        let offered = version
            .extensions
            .get(POSIX_RENAME)
            .is_some_and(|v| v == "1");
        offered.then_some(renamer)
    };
    tokio::time::timeout(ssh::CONNECT_TIMEOUT, open)
        .await
        .ok()
        .flatten()
}

async fn posix_rename(
    renamer: &RawSftpSession,
    from: &str,
    to: &str,
) -> std::result::Result<(), SftpError> {
    let data = russh_sftp::ser::to_bytes(&(from, to))?.to_vec();
    match renamer.extended(POSIX_RENAME, data).await? {
        Packet::Status(status) if status.status_code == StatusCode::Ok => Ok(()),
        Packet::Status(status) => Err(status.into()),
        _ => Err(SftpError::UnexpectedPacket),
    }
}

/// An SFTP connection and its transfer queue. Dropping it closes the connection, cancels the
/// transfers and ends every task it started.
pub struct Sftp {
    remote: Arc<OnceLock<Remote>>,
    queue: Queue,
    _close: oneshot::Sender<()>,
}

impl Sftp {
    /// Connects in a background task exactly like a terminal session, host key and auth prompts
    /// included, then starts the `sftp` subsystem. Connection events arrive on the returned
    /// receiver; every transfer change goes to `on_transfer`. Must be called inside a tokio runtime.
    pub fn start(
        target: Target,
        db: Db,
        on_transfer: impl Fn(&Transfer) + Send + Sync + 'static,
    ) -> (Self, mpsc::Receiver<Event>) {
        let (close, closed) = oneshot::channel();
        let (events, events_rx) = mpsc::channel(16);
        let remote = Arc::new(OnceLock::new());
        let slot = remote.clone();
        let queue = Queue::new(on_transfer);
        let shutdown = queue.shutdown();
        tokio::spawn(async move {
            let reason = run(target, db, &events, &slot, closed, shutdown)
                .await
                .unwrap_or_else(|e| e.to_string());
            let _ = events.send(Event::Closed(reason)).await;
        });
        let sftp = Self {
            remote,
            queue,
            _close: close,
        };
        (sftp, events_rx)
    }

    /// Remote file operations; fails until the connection is up.
    pub fn remote(&self) -> Result<Remote> {
        let remote = self.remote.get().cloned();
        remote.ok_or(Error::Invalid("SFTP is not connected yet"))
    }

    /// Queues an upload or download of a file or a directory tree. Both paths name the item
    /// itself, not its parent. Each file is written to `<name>.part` and replaces the file at the
    /// destination only once complete. A download fails up front if its local name is not valid
    /// here.
    pub fn transfer(
        &self,
        direction: Direction,
        local_path: String,
        remote_path: String,
    ) -> Result<Uuid> {
        let remote = self.remote()?;
        start(&self.queue, remote, direction, local_path, remote_path)
    }

    /// Cancels a queued or running transfer; unknown ids are ignored.
    pub fn cancel(&self, id: Uuid) {
        self.queue.cancel(id);
    }

    /// Every transfer of this connection, oldest first.
    pub fn transfers(&self) -> Vec<Transfer> {
        self.queue.list()
    }

    /// Closes the connection; same as dropping it.
    pub fn close(self) {}
}

fn start(
    queue: &Queue,
    remote: Remote,
    direction: Direction,
    local_path: String,
    remote_path: String,
) -> Result<Uuid> {
    if direction == Direction::Download {
        let name = Path::new(&local_path).file_name().unwrap_or_default();
        local::check_name(&name.to_string_lossy())?;
    }
    Ok(queue.start(remote, direction, local_path, remote_path))
}

/// An SFTP connection for one-off file operations that asks nobody anything: an unknown or
/// changed host key or a missing secret fails [`Client::open`] like [`ssh::exec`].
pub struct Client {
    link: Link,
    remote: Remote,
}

impl Client {
    /// Connects and starts the `sftp` subsystem.
    pub async fn open(target: &Target, db: Db) -> Result<Self> {
        let (link, channel) = ssh::open_quietly(target, db, Purpose::Sftp).await?;
        let remote = Remote::start(&link.handle, channel).await?;
        Ok(Self { link, remote })
    }

    /// Remote file operations.
    pub fn remote(&self) -> &Remote {
        &self.remote
    }

    /// The first `max_bytes` of a file as text, invalid UTF-8 replaced, with a trailing
    /// `[truncated]` line when the file is longer.
    pub async fn read_text(&self, path: &str, max_bytes: usize) -> Result<String> {
        let file = self.remote.open(path).await?;
        let mut bytes = Vec::new();
        let limit = (max_bytes as u64).saturating_add(1);
        file.take(limit).read_to_end(&mut bytes).await?;
        let truncated = bytes.len() > max_bytes;
        bytes.truncate(max_bytes);
        Ok(ssh::text(&bytes, truncated))
    }

    /// Creates or replaces a file with `content`.
    pub async fn write_text(&self, path: &str, content: &str) -> Result<()> {
        let mut file = self.remote.create(path).await?;
        file.write_all(content.as_bytes()).await?;
        Ok(file.shutdown().await?)
    }

    /// Copies a file or directory tree through the transfer queue and waits for it; both paths
    /// name the item itself. Returns the bytes copied.
    pub async fn transfer(
        &self,
        direction: Direction,
        local_path: String,
        remote_path: String,
    ) -> Result<u64> {
        let remote = self.remote.clone();
        copy(remote, direction, local_path, remote_path, |_, _| {}).await
    }

    /// Disconnects.
    pub async fn close(self) {
        self.link.close().await;
    }
}

/// Copies a file or directory tree through a transfer queue of its own and waits for it; both
/// paths name the item itself. `on_bytes(done, total)` follows the copy. Returns the bytes
/// copied. Dropping the future cancels the copy, which removes its `.part` file.
pub(crate) async fn copy(
    remote: Remote,
    direction: Direction,
    local_path: String,
    remote_path: String,
    on_bytes: impl Fn(u64, u64),
) -> Result<u64> {
    let (updates, mut updated) = mpsc::unbounded_channel();
    let queue = Queue::new(move |t: &Transfer| {
        let _ = updates.send((t.state.clone(), t.bytes_done, t.bytes_total));
    });
    start(&queue, remote, direction, local_path, remote_path)?;
    loop {
        match updated.recv().await {
            Some((State::Done, bytes, _)) => return Ok(bytes),
            Some((State::Failed(reason), ..)) => return Err(Error::Ssh(reason)),
            Some((State::Queued | State::Running, done, total)) => on_bytes(done, total),
            Some((State::Cancelled, ..)) | None => {
                return Err(Error::Invalid("the transfer was cancelled"));
            }
        }
    }
}

async fn run(
    target: Target,
    db: Db,
    events: &mpsc::Sender<Event>,
    slot: &OnceLock<Remote>,
    mut closed: oneshot::Receiver<()>,
    shutdown: impl Future<Output = ()>,
) -> Result<String> {
    let (mut link, channel) = tokio::select! {
        opened = Link::open(&target, db, events, Purpose::Sftp) => opened?,
        _ = &mut closed => return Ok(CLOSED.into()),
    };
    let remote = tokio::select! {
        remote = Remote::start(&link.handle, channel) => Some(remote),
        _ = &mut closed => None,
    };
    let reason = match remote {
        Some(Ok(remote)) => {
            let _ = slot.set(remote);
            let _ = events.send(Event::Connected).await;
            tokio::select! {
                _ = closed => {
                    let _ = tokio::time::timeout(CLEANUP, shutdown).await;
                    CLOSED.into()
                }
                reason = link.ended() => reason,
            }
        }
        Some(Err(e)) => format!("Could not start SFTP: {e}"),
        None => CLOSED.into(),
    };
    link.close().await;
    Ok(reason)
}
