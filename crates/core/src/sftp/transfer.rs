//! The transfer queue of one SFTP connection: uploads and downloads of files and directory trees,
//! at most [`CONCURRENT`] at a time, with throttled progress and prompt cancellation. Files are
//! written next to their destination as `<name>.part` and renamed over it once complete.

use super::{Fs, Local};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Semaphore, watch};
use uuid::Uuid;

/// Transfers that run at the same time on one connection; the rest wait in order.
pub const CONCURRENT: usize = 2;
const CHUNK: usize = 128 * 1024;
const THROTTLE: Duration = Duration::from_millis(100);

/// Which way a transfer copies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Upload,
    Download,
}

/// Where a transfer stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", content = "reason", rename_all = "lowercase")]
pub enum State {
    Queued,
    Running,
    Done,
    Failed(String),
    Cancelled,
}

/// A transfer as its owner sees it.
#[derive(Debug, Clone, Serialize)]
pub struct Transfer {
    pub id: Uuid,
    pub direction: Direction,
    pub local_path: String,
    pub remote_path: String,
    #[serde(flatten)]
    pub state: State,
    pub bytes_done: u64,
    /// Size of every file in the tree, known once the transfer has walked it.
    pub bytes_total: u64,
    /// Source path of the file being copied.
    pub current_file: String,
}

/// The transfers of one connection. Dropping it cancels every transfer that has not finished.
pub struct Queue {
    shared: Arc<Shared>,
}

struct Shared {
    slots: Semaphore,
    jobs: Mutex<Vec<(Transfer, watch::Sender<bool>)>>,
    notify: Box<dyn Fn(&Transfer) + Send + Sync>,
    /// Transfer tasks that have not ended yet, cleanup included.
    tasks: watch::Sender<usize>,
}

impl Queue {
    /// An empty queue that reports every change of a transfer to `notify`.
    pub fn new(notify: impl Fn(&Transfer) + Send + Sync + 'static) -> Self {
        let shared = Shared {
            slots: Semaphore::new(CONCURRENT),
            jobs: Mutex::default(),
            notify: Box::new(notify),
            tasks: watch::Sender::new(0),
        };
        Self {
            shared: Arc::new(shared),
        }
    }

    /// Queues a copy between `local_path` and `remote_path` on `remote`, both naming the item
    /// itself. Must be called inside a tokio runtime.
    pub fn start<R: Fs + 'static>(
        &self,
        remote: R,
        direction: Direction,
        local_path: String,
        remote_path: String,
    ) -> Uuid {
        let id = Uuid::new_v4();
        let transfer = Transfer {
            id,
            direction,
            local_path: local_path.clone(),
            remote_path: remote_path.clone(),
            state: State::Queued,
            bytes_done: 0,
            bytes_total: 0,
            current_file: String::new(),
        };
        let (cancel, cancelled) = watch::channel(false);
        lock(&self.shared.jobs).push((transfer.clone(), cancel));
        (self.shared.notify)(&transfer);
        let shared = self.shared.clone();
        shared.tasks.send_modify(|tasks| *tasks += 1);
        tokio::spawn(async move {
            let paths = (local_path.as_str(), remote_path.as_str());
            run(&shared, id, &remote, direction, paths, cancelled).await;
            shared.tasks.send_modify(|tasks| *tasks -= 1);
        });
        id
    }

    /// A future that cancels every transfer and resolves once all transfer tasks have ended,
    /// their partial files removed. Nothing happens until it is polled, so the connection can
    /// keep it to run just before it closes.
    pub fn shutdown(&self) -> impl Future<Output = ()> + Send + 'static {
        let shared = self.shared.clone();
        async move {
            shared.cancel_all();
            let _ = shared.tasks.subscribe().wait_for(|tasks| *tasks == 0).await;
        }
    }

    /// Cancels a queued or running transfer; finished and unknown ones are left alone.
    pub fn cancel(&self, id: Uuid) {
        if let Some((_, cancel)) = lock(&self.shared.jobs).iter().find(|(t, _)| t.id == id) {
            cancel.send_replace(true);
        }
    }

    /// Every transfer, oldest first.
    pub fn list(&self) -> Vec<Transfer> {
        let jobs = lock(&self.shared.jobs);
        jobs.iter().map(|(transfer, _)| transfer.clone()).collect()
    }
}

impl Drop for Queue {
    fn drop(&mut self) {
        self.shared.cancel_all();
    }
}

impl Shared {
    fn cancel_all(&self) {
        for (_, cancel) in lock(&self.jobs).iter() {
            cancel.send_replace(true);
        }
    }

    fn update(&self, id: Uuid, change: impl FnOnce(&mut Transfer)) {
        let mut jobs = lock(&self.jobs);
        let Some((transfer, _)) = jobs.iter_mut().find(|(t, _)| t.id == id) else {
            return;
        };
        change(transfer);
        let transfer = transfer.clone();
        drop(jobs);
        (self.notify)(&transfer);
    }
}

async fn run<R: Fs>(
    shared: &Shared,
    id: Uuid,
    remote: &R,
    direction: Direction,
    (local_path, remote_path): (&str, &str),
    mut cancel: watch::Receiver<bool>,
) {
    let _slot = tokio::select! {
        biased;
        () = cancelled(&mut cancel) => {
            shared.update(id, |t| t.state = State::Cancelled);
            return;
        }
        slot = shared.slots.acquire() => slot,
    };
    shared.update(id, |t| t.state = State::Running);
    let mut copy = Copy {
        shared,
        id,
        cancel,
        done: 0,
        file: String::new(),
        reported: None,
        partial: None,
    };
    let result = match direction {
        Direction::Upload => copy.tree(&Local, remote, local_path, remote_path).await,
        Direction::Download => copy.tree(remote, &Local, remote_path, local_path).await,
    };
    let state = match result {
        Ok(()) => State::Done,
        Err(_) if *copy.cancel.borrow() => State::Cancelled,
        Err(e) => State::Failed(e.to_string()),
    };
    if let Some(partial) = copy.partial.take() {
        let _ = match direction {
            Direction::Upload => remote.remove(&partial).await,
            Direction::Download => Local.remove(&partial).await,
        };
    }
    let done = copy.done;
    shared.update(id, |t| {
        t.state = state;
        t.bytes_done = done;
    });
}

async fn cancelled(cancel: &mut watch::Receiver<bool>) {
    let _ = cancel.wait_for(|cancelled| *cancelled).await;
}

/// Runs one step of a transfer unless it is cancelled first.
async fn step<T>(
    cancel: &mut watch::Receiver<bool>,
    work: impl Future<Output = Result<T>>,
) -> Result<T> {
    tokio::select! {
        biased;
        () = cancelled(cancel) => Err(Error::Invalid("cancelled")),
        result = work => result,
    }
}

struct Copy<'a> {
    shared: &'a Shared,
    id: Uuid,
    cancel: watch::Receiver<bool>,
    done: u64,
    file: String,
    reported: Option<Instant>,
    /// The `.part` file being written, removed if the transfer does not finish.
    partial: Option<String>,
}

impl Copy<'_> {
    async fn tree<S: Fs, D: Fs>(&mut self, src: &S, dst: &D, from: &str, to: &str) -> Result<()> {
        let root = step(&mut self.cancel, src.stat(from)).await?;
        let mut items = vec![(root, to.to_string())];
        let mut next = 0;
        while let Some((entry, dest)) = items.get(next) {
            next += 1;
            if !entry.is_dir {
                continue;
            }
            let (path, dest) = (entry.path.clone(), dest.clone());
            for entry in step(&mut self.cancel, src.list(&path)).await? {
                // Linked directories are skipped so a link loop cannot recurse forever.
                if !(entry.is_dir && entry.is_symlink) {
                    let dest = dst.join(&dest, &entry.name)?;
                    items.push((entry, dest));
                }
            }
        }
        let total = items.iter().filter(|(e, _)| !e.is_dir).map(|(e, _)| e.size);
        let total = total.sum();
        self.shared.update(self.id, |t| t.bytes_total = total);

        let mut buf = vec![0; CHUNK];
        for (entry, dest) in items {
            if entry.is_dir {
                if let Err(e) = step(&mut self.cancel, dst.mkdir(&dest)).await
                    && !dst.stat(&dest).await.is_ok_and(|existing| existing.is_dir)
                {
                    return Err(e);
                }
                continue;
            }
            self.file = entry.path;
            self.report();
            let mut reader = step(&mut self.cancel, src.open(&self.file)).await?;
            let part = format!("{dest}.part");
            // Never interrupted, so a cancelled transfer always knows whether there is a file to remove.
            let mut writer = dst.create(&part).await?;
            self.partial = Some(part.clone());
            loop {
                let read = async { reader.read(&mut buf).await.map_err(Error::from) };
                let read = step(&mut self.cancel, read).await?;
                if read == 0 {
                    break;
                }
                let write = async { writer.write_all(&buf[..read]).await.map_err(Error::from) };
                step(&mut self.cancel, write).await?;
                self.done += read as u64;
                self.report();
            }
            let close = async { writer.shutdown().await.map_err(Error::from) };
            step(&mut self.cancel, close).await?;
            drop(writer);
            // Not interrupted either: the old file goes only once the new one is complete.
            let replaced = dst.replace(&part, &dest).await;
            // Once the old file is gone the `.part` is the only copy left, so it stays.
            if matches!(replaced, Ok(()) | Err(Error::Kept { .. })) {
                self.partial = None;
            }
            replaced?;
        }
        Ok(())
    }

    fn report(&mut self) {
        if self.reported.is_some_and(|at| at.elapsed() < THROTTLE) {
            return;
        }
        self.reported = Some(Instant::now());
        let (done, file) = (self.done, self.file.clone());
        self.shared.update(self.id, |t| {
            t.bytes_done = done;
            t.current_file = file;
        });
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
