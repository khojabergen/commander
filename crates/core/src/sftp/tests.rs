use super::transfer::{CONCURRENT, Queue};
use super::*;
use crate::ssh::tests::{ACCEPT_ONCE, PASSWORD, WAIT, password_target, serve_sftp, temp_db, trust};
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::Path;
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWriteExt, DuplexStream, ReadBuf};
use tokio::sync::Semaphore;
use tokio::time::timeout;

/// A stand-in remote source: local files whose content flows only once a gate permit is free.
#[derive(Clone)]
struct Gated(Arc<Semaphore>);

impl Fs for Gated {
    type File = DuplexStream;

    async fn stat(&self, path: &str) -> Result<Entry> {
        Local.stat(path).await
    }

    async fn list(&self, path: &str) -> Result<Vec<Entry>> {
        Local.list(path).await
    }

    async fn mkdir(&self, _: &str) -> Result<()> {
        Err(Error::Invalid("read-only"))
    }

    async fn remove(&self, _: &str) -> Result<()> {
        Err(Error::Invalid("read-only"))
    }

    async fn open(&self, path: &str) -> Result<Self::File> {
        let data = tokio::fs::read(path).await?;
        let (reader, mut feeder) = tokio::io::duplex(1024);
        let gate = self.0.clone();
        tokio::spawn(async move {
            gate.acquire().await.unwrap().forget();
            let _ = feeder.write_all(&data).await;
        });
        Ok(reader)
    }

    async fn create(&self, _: &str) -> Result<Self::File> {
        Err(Error::Invalid("read-only"))
    }

    async fn replace(&self, _: &str, _: &str) -> Result<()> {
        Err(Error::Invalid("read-only"))
    }

    fn join(&self, dir: &str, name: &str) -> Result<String> {
        Local.join(dir, name)
    }
}

struct Broken;

struct BrokenFile {
    sent: bool,
}

impl AsyncRead for BrokenFile {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if std::mem::replace(&mut self.sent, true) {
            return Poll::Ready(Err(io::Error::other("connection lost")));
        }
        buf.put_slice(b"the first half");
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for BrokenFile {
    fn poll_write(self: Pin<&mut Self>, _: &mut Context<'_>, _: &[u8]) -> Poll<io::Result<usize>> {
        Poll::Ready(Err(io::ErrorKind::Unsupported.into()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

impl Fs for Broken {
    type File = BrokenFile;

    async fn stat(&self, path: &str) -> Result<Entry> {
        Local.stat(path).await
    }

    async fn list(&self, _: &str) -> Result<Vec<Entry>> {
        Ok(Vec::new())
    }

    async fn mkdir(&self, _: &str) -> Result<()> {
        Err(Error::Invalid("read-only"))
    }

    async fn remove(&self, _: &str) -> Result<()> {
        Err(Error::Invalid("read-only"))
    }

    async fn open(&self, _: &str) -> Result<Self::File> {
        Ok(BrokenFile { sent: false })
    }

    async fn create(&self, _: &str) -> Result<Self::File> {
        Err(Error::Invalid("read-only"))
    }

    async fn replace(&self, _: &str, _: &str) -> Result<()> {
        Err(Error::Invalid("read-only"))
    }

    fn join(&self, dir: &str, name: &str) -> Result<String> {
        Local.join(dir, name)
    }
}

/// A stand-in remote target whose replace removes the old file, then fails to move the new one.
struct Stranding;

impl Fs for Stranding {
    type File = tokio::fs::File;

    async fn stat(&self, path: &str) -> Result<Entry> {
        Local.stat(path).await
    }

    async fn list(&self, path: &str) -> Result<Vec<Entry>> {
        Local.list(path).await
    }

    async fn mkdir(&self, path: &str) -> Result<()> {
        Local.mkdir(path).await
    }

    async fn remove(&self, path: &str) -> Result<()> {
        Local.remove(path).await
    }

    async fn open(&self, path: &str) -> Result<Self::File> {
        Local.open(path).await
    }

    async fn create(&self, path: &str) -> Result<Self::File> {
        Local.create(path).await
    }

    async fn replace(&self, from: &str, to: &str) -> Result<()> {
        Local.remove(to).await?;
        let reason = "quota exceeded".into();
        Err(Error::Kept {
            reason,
            kept: from.into(),
        })
    }

    fn join(&self, dir: &str, name: &str) -> Result<String> {
        Local.join(dir, name)
    }
}

/// Every update a queue reported, with the latest state of each transfer.
struct Log {
    updates: mpsc::UnboundedReceiver<Transfer>,
    latest: HashMap<Uuid, Transfer>,
    started: HashSet<Uuid>,
    peak: usize,
}

impl Log {
    fn new() -> (Self, impl Fn(&Transfer) + Send + Sync + 'static) {
        let (tx, updates) = mpsc::unbounded_channel();
        let log = Self {
            updates,
            latest: HashMap::new(),
            started: HashSet::new(),
            peak: 0,
        };
        (log, move |transfer: &Transfer| {
            let _ = tx.send(transfer.clone());
        })
    }

    async fn until(&mut self, id: Uuid, reached: impl Fn(&State) -> bool) -> Transfer {
        timeout(WAIT, async {
            while !self.latest.get(&id).is_some_and(|t| reached(&t.state)) {
                let transfer = self.updates.recv().await.expect("queue is gone");
                if transfer.state == State::Running {
                    self.started.insert(transfer.id);
                }
                self.latest.insert(transfer.id, transfer);
                let running = self.latest.values().filter(|t| t.state == State::Running);
                self.peak = self.peak.max(running.count());
            }
            self.latest[&id].clone()
        })
        .await
        .expect("transfer did not reach the expected state")
    }
}

fn running(state: &State) -> bool {
    *state == State::Running
}

fn done(state: &State) -> bool {
    *state == State::Done
}

fn cancelled(state: &State) -> bool {
    *state == State::Cancelled
}

#[tokio::test]
async fn queue_runs_two_at_a_time_cancels_and_records_failures() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name).to_string_lossy().into_owned();
    for name in ["a", "b", "c"] {
        std::fs::write(path(name), name.repeat(1000)).unwrap();
    }
    let gate = Gated(Arc::new(Semaphore::new(0)));
    let (mut log, notify) = Log::new();
    let queue = Queue::new(notify);
    let download = |name: &str| {
        let (to, from) = (path(&format!("{name}.out")), path(name));
        queue.start(gate.clone(), Direction::Download, to, from)
    };
    let [a, b, c] = ["a", "b", "c"].map(download);

    log.until(a, running).await;
    log.until(b, running).await;
    timeout(WAIT, async {
        while !Path::new(&path("a.out.part")).exists() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the first download did not create its file");
    let queued = queue.list().into_iter().find(|t| t.id == c).unwrap();
    assert_eq!(queued.state, State::Queued);

    queue.cancel(c);
    log.until(c, cancelled).await;
    assert!(
        !log.started.contains(&c),
        "a cancelled queued transfer never runs"
    );

    queue.cancel(a);
    log.until(a, cancelled).await;
    assert!(
        !Path::new(&path("a.out.part")).exists() && !Path::new(&path("a.out")).exists(),
        "the partial file is removed"
    );

    gate.0.add_permits(10);
    let finished = log.until(b, done).await;
    assert_eq!((finished.bytes_done, finished.bytes_total), (1000, 1000));
    assert_eq!(std::fs::read(path("b.out")).unwrap(), b"b".repeat(1000));
    assert_eq!(log.peak, CONCURRENT);

    let missing = download("missing");
    let failed = log.until(missing, |s| matches!(s, State::Failed(_))).await;
    assert!(matches!(failed.state, State::Failed(reason) if !reason.is_empty()));
}

#[tokio::test]
async fn failed_download_keeps_the_existing_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name).to_string_lossy().into_owned();
    std::fs::write(path("source"), b"the first half and the rest").unwrap();
    std::fs::write(path("target"), b"old").unwrap();
    let (mut log, notify) = Log::new();
    let queue = Queue::new(notify);

    let id = queue.start(Broken, Direction::Download, path("target"), path("source"));
    let failed = log.until(id, |s| matches!(s, State::Failed(_))).await;
    assert_eq!(failed.state, State::Failed("connection lost".into()));
    assert_eq!(std::fs::read(path("target")).unwrap(), b"old");
    assert!(!Path::new(&path("target.part")).exists());
}

#[tokio::test]
async fn failed_replace_after_removing_the_target_keeps_the_new_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name).to_string_lossy().into_owned();
    std::fs::write(path("source"), b"new").unwrap();
    std::fs::write(path("target"), b"old").unwrap();
    let (mut log, notify) = Log::new();
    let queue = Queue::new(notify);

    let id = queue.start(Stranding, Direction::Upload, path("source"), path("target"));
    let failed = log.until(id, |s| matches!(s, State::Failed(_))).await;
    assert!(matches!(failed.state, State::Failed(reason) if reason.contains("target.part")));
    assert_eq!(std::fs::read(path("target.part")).unwrap(), b"new");
}

#[tokio::test]
async fn sftp_lists_and_round_trips_files_and_trees() {
    let served = tempfile::tempdir().unwrap();
    let port = serve_sftp(served.path()).await;
    let (_db_dir, db) = temp_db();
    let (mut log, notify) = Log::new();
    let (sftp, mut events) = Sftp::start(password_target(port, Some(PASSWORD)), db, notify);
    timeout(WAIT, async {
        loop {
            match events.recv().await.expect("events ended early") {
                Event::HostKey { reply, .. } => {
                    let _ = reply.send(ACCEPT_ONCE);
                }
                Event::Connected => break,
                Event::Closed(reason) => panic!("closed: {reason}"),
                _ => {}
            }
        }
    })
    .await
    .expect("SFTP did not connect");
    let remote = sftp.remote().unwrap();
    assert_eq!(remote.home().await.unwrap(), "/");

    let local = tempfile::tempdir().unwrap();
    let at = |rel: &str| local.path().join(rel).to_string_lossy().into_owned();
    let big: Vec<u8> = (0..300_000u32).map(|i| (i * 7 % 251) as u8).collect();
    std::fs::create_dir_all(at("tree/sub/empty")).unwrap();
    std::fs::write(at("tree/big.bin"), &big).unwrap();
    std::fs::write(at("tree/sub/note.txt"), b"hello").unwrap();

    let upload = sftp.transfer(Direction::Upload, at("tree"), "/tree".into());
    let uploaded = log.until(upload.unwrap(), done).await;
    assert_eq!(uploaded.bytes_total, 300_005);
    let server_side = served.path().join("tree");
    assert_eq!(std::fs::read(server_side.join("big.bin")).unwrap(), big);
    assert_eq!(
        std::fs::read(server_side.join("sub/note.txt")).unwrap(),
        b"hello"
    );
    assert!(server_side.join("sub/empty").is_dir());

    let mut listed = remote.list("/tree").await.unwrap();
    listed.sort_by(|a, b| a.name.cmp(&b.name));
    let listed: Vec<_> = listed
        .iter()
        .map(|e| {
            (
                e.name.as_str(),
                e.path.as_str(),
                e.is_dir,
                e.is_dir || e.size == 300_000,
            )
        })
        .collect();
    assert_eq!(
        listed,
        [
            ("big.bin", "/tree/big.bin", false, true),
            ("sub", "/tree/sub", true, true)
        ]
    );

    std::fs::write(at("copy.bin"), b"old").unwrap();
    let download = sftp.transfer(Direction::Download, at("copy.bin"), "/tree/big.bin".into());
    log.until(download.unwrap(), done).await;
    assert_eq!(std::fs::read(at("copy.bin")).unwrap(), big);
    assert!(!Path::new(&at("copy.bin.part")).exists());

    let download = sftp.transfer(Direction::Download, at("copy"), "/tree".into());
    log.until(download.unwrap(), done).await;
    assert_eq!(std::fs::read(at("copy/sub/note.txt")).unwrap(), b"hello");
    assert!(Path::new(&at("copy/sub/empty")).is_dir());

    assert!(remote.renamer.is_some(), "the server offers posix-rename");
    std::fs::write(at("note.txt"), b"replaced").unwrap();
    let upload = sftp.transfer(
        Direction::Upload,
        at("note.txt"),
        "/tree/sub/note.txt".into(),
    );
    log.until(upload.unwrap(), done).await;
    let note = std::fs::read(server_side.join("sub/note.txt")).unwrap();
    assert_eq!(note, b"replaced");

    remote.mkdir("/tree/new").await.unwrap();
    remote.rename("/tree/new", "/tree/renamed").await.unwrap();
    assert!(server_side.join("renamed").is_dir());
    remote.remove("/tree").await.unwrap();
    assert!(!server_side.exists());

    std::fs::write(at("huge.bin"), vec![0; 32 << 20]).unwrap();
    let upload = sftp.transfer(Direction::Upload, at("huge.bin"), "/huge.bin".into());
    let partial = served.path().join("huge.bin.part");
    timeout(WAIT, async {
        while !partial.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the upload did not create its file");
    sftp.close();
    let reason = timeout(WAIT, async {
        let mut reason = None;
        while let Some(event) = events.recv().await {
            if let Event::Closed(text) = event {
                reason = Some(text);
            }
        }
        reason
    })
    .await
    .expect("SFTP tasks did not end");
    assert_eq!(reason.as_deref(), Some(CLOSED));
    log.until(upload.unwrap(), cancelled).await;
    assert!(!partial.exists(), "closing removes the partial upload");
}

#[tokio::test]
async fn client_round_trips_text() {
    let served = tempfile::tempdir().unwrap();
    let port = serve_sftp(served.path()).await;
    let (_db_dir, db) = temp_db();
    trust(&db, port);
    let client = Client::open(&password_target(port, Some(PASSWORD)), db)
        .await
        .unwrap();

    client.write_text("/note.txt", "hello world").await.unwrap();
    assert_eq!(
        std::fs::read_to_string(served.path().join("note.txt")).unwrap(),
        "hello world"
    );
    let read = |max| client.read_text("/note.txt", max);
    assert_eq!(read(1024).await.unwrap(), "hello world");
    assert_eq!(read(5).await.unwrap(), "hello\n[truncated]");
    client.close().await;
}

#[test]
fn local_names_from_a_server_cannot_leave_the_target_directory() {
    let dir = if cfg!(windows) { r"C:\dl" } else { "/dl" };
    for name in ["", ".", "..", "../x", "a/b", "/etc/x"] {
        assert!(Local.join(dir, name).is_err(), "{name:?} was accepted");
    }
    assert!(Local.join(dir, "notes.v2.txt").is_ok());
    if cfg!(windows) {
        for name in [
            r"..\x",
            "C:x",
            "report:2024.txt",
            "a?b",
            "trailing.",
            "NUL",
            "com1.txt",
        ] {
            assert!(Local.join(dir, name).is_err(), "{name:?} was accepted");
        }
    }
}
