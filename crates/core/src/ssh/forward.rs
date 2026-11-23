//! Local port forwarding: listeners whose connections run through direct-tcpip (or, to a Unix
//! socket, direct-streamlocal) channels of one dedicated SSH connection per host.

use super::{
    CLOSED, Client, Db, Event, ExecResult, Link, Purpose, Target, collect, direct_tcpip, lock,
    session,
};
use crate::model::Forward;
use crate::{Error, Result, sftp};
use russh::Channel;
use russh::client::{Handle, Msg};
use std::fmt;
use std::io::{self, ErrorKind};
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::net::{TcpListener, TcpSocket};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;
use zeroize::Zeroizing;

/// A dedicated SSH connection that carries the forwards of one host. Dropping it closes the
/// connection; forwards started on it stop passing traffic.
pub struct Tunnel {
    handle: Arc<OnceLock<Arc<Handle<Client>>>>,
    _close: oneshot::Sender<()>,
}

impl Tunnel {
    /// Connects in a background task exactly like a terminal session, host key and auth prompts
    /// included, but opens no channel. Events arrive on the returned receiver: `Connected` once
    /// forwards can start, `Closed` when the connection ends. Must be called inside a tokio runtime.
    pub fn start(target: Target, db: Db) -> (Self, mpsc::Receiver<Event>) {
        let (close, closed) = oneshot::channel();
        let (events, events_rx) = mpsc::channel(16);
        let handle = Arc::new(OnceLock::new());
        let slot = handle.clone();
        tokio::spawn(async move {
            let reason = run(target, db, &events, &slot, closed)
                .await
                .unwrap_or_else(|e| e.to_string());
            let _ = events.send(Event::Closed(reason)).await;
        });
        let tunnel = Self {
            handle,
            _close: close,
        };
        (tunnel, events_rx)
    }

    fn connected(&self) -> Result<Arc<Handle<Client>>> {
        let handle = self.handle.get().cloned();
        handle.ok_or(Error::Invalid("the tunnel is not connected yet"))
    }

    /// Runs `command` on an exec channel of this connection, writing `stdin` and then EOF to it if
    /// given. Output is capped like [`super::exec`]; past `timeout` the command gets TERM and its
    /// channel is closed, and dropping the future does the same. All of `stdin` is written before
    /// any output is read, so it must be small, such as a password line.
    pub async fn exec(
        &self,
        command: &str,
        stdin: Option<Zeroizing<Vec<u8>>>,
        timeout: Option<Duration>,
    ) -> Result<ExecResult> {
        let channel = session(&*self.connected()?, Purpose::Exec(command.into())).await?;
        collect(channel, stdin, timeout, None).await
    }

    /// Starts the `sftp` subsystem on this connection.
    pub async fn sftp(&self) -> Result<sftp::Remote> {
        let handle = self.connected()?;
        let channel = session(&handle, Purpose::Sftp).await?;
        sftp::Remote::start(&handle, channel).await
    }
}

async fn run(
    target: Target,
    db: Db,
    events: &mpsc::Sender<Event>,
    slot: &OnceLock<Arc<Handle<Client>>>,
    mut closed: oneshot::Receiver<()>,
) -> Result<String> {
    let mut link = tokio::select! {
        link = Link::connect(&target, db, events) => link?,
        _ = &mut closed => return Ok(CLOSED.into()),
    };
    let _ = slot.set(link.handle.clone());
    let _ = events.send(Event::Connected).await;
    let reason = tokio::select! {
        _ = closed => CLOSED.into(),
        reason = link.ended() => reason,
    };
    link.close().await;
    Ok(reason)
}

/// Where a forward sends its connections, as the server sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destination {
    Tcp(String, u16),
    /// A Unix socket path on the server.
    Socket(String),
}

impl Destination {
    async fn open(&self, handle: &Handle<Client>) -> Result<Channel<Msg>> {
        match self {
            Self::Tcp(host, port) => direct_tcpip(handle, host, *port).await,
            Self::Socket(path) => Ok(handle.channel_open_direct_streamlocal(path).await?),
        }
    }
}

impl fmt::Display for Destination {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tcp(host, port) => write!(f, "{host}:{port}"),
            Self::Socket(path) => f.write_str(path),
        }
    }
}

/// A running local forward. Dropping it stops it like [`Local::stop`], without waiting.
pub struct Local {
    port: u16,
    connections: Arc<AtomicUsize>,
    error: Arc<Mutex<Option<String>>>,
    listener: JoinSet<()>,
}

impl Local {
    /// Starts a forwarding rule: [`Local::open`] on its bind address and port to its target.
    pub fn start(
        rule: &Forward,
        tunnel: &Tunnel,
        on_change: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self> {
        let to = Destination::Tcp(rule.target_host.clone(), rule.target_port);
        Self::open(tunnel, &rule.bind_addr, rule.bind_port, to, on_change)
    }

    /// Listens on `bind_addr:bind_port`, or a free port the system picks when `bind_port` is 0,
    /// and sends each accepted connection through `tunnel` to `to`, copying both ways until either
    /// side closes. `on_change` runs whenever a connection opens, reaches `to` or fails to (see
    /// [`Local::error`]), or closes. Fails if the tunnel is not connected yet or the port is taken.
    /// Must be called inside a tokio runtime.
    pub fn open(
        tunnel: &Tunnel,
        bind_addr: &str,
        bind_port: u16,
        to: Destination,
        on_change: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self> {
        let handle = tunnel.connected()?;
        let listener = listen(bind_addr, bind_port).map_err(|e| match e.kind() {
            ErrorKind::AddrInUse => Error::Ssh(format!("port {bind_port} is already in use")),
            _ => Error::Ssh(format!("Could not listen on {bind_addr}:{bind_port}: {e}")),
        })?;
        let port = listener.local_addr()?.port();
        let connections = Arc::new(AtomicUsize::new(0));
        let error = Arc::default();
        let counter = Counter {
            open: connections.clone(),
            error: Arc::clone(&error),
            on_change: Arc::new(on_change),
        };
        let mut tasks = JoinSet::new();
        tasks.spawn(accept(listener, handle, to, counter));
        Ok(Self {
            port,
            connections,
            error,
            listener: tasks,
        })
    }

    /// The port the listener is bound to.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Connections open right now.
    pub fn connections(&self) -> usize {
        self.connections.load(Ordering::Relaxed)
    }

    /// Why the last connection could not reach the target through the tunnel, until one does.
    pub fn error(&self) -> Option<String> {
        lock(&self.error).clone()
    }

    /// Closes the listener and every connection, and waits until the port is free.
    pub async fn stop(mut self) {
        self.listener.abort_all();
        while self.listener.join_next().await.is_some() {}
    }
}

/// Binds like tokio's `TcpListener::bind`, but without waiting: the address is an IP or a name the
/// system resolves at once, such as `localhost`.
fn listen(addr: &str, port: u16) -> io::Result<TcpListener> {
    let addr = (addr, port).to_socket_addrs()?.next();
    let addr = addr.ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "no such address"))?;
    let socket = match addr {
        SocketAddr::V4(_) => TcpSocket::new_v4()?,
        SocketAddr::V6(_) => TcpSocket::new_v6()?,
    };
    // Lets a restart take the port while closed connections linger on Unix; on Windows the same
    // option would let another program share the port.
    #[cfg(not(windows))]
    socket.set_reuseaddr(true)?;
    socket.bind(addr)?;
    socket.listen(1024)
}

/// Accepts connections until aborted; dropping it drops their tasks too, which aborts them.
async fn accept(
    listener: TcpListener,
    handle: Arc<Handle<Client>>,
    to: Destination,
    counter: Counter,
) {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((mut socket, _)) = accepted else {
                    // Out of file handles and the like; retrying at once would spin.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                };
                let (handle, to, open) = (handle.clone(), to.clone(), counter.open());
                connections.spawn(async move {
                    let _ = socket.set_nodelay(true);
                    let channel = to.open(&handle).await;
                    let error = channel.as_ref().err();
                    let error = error.map(|e| format!("Could not reach {to}: {e}"));
                    *lock(&open.0.error) = error;
                    (open.0.on_change)();
                    if let Ok(channel) = channel {
                        let mut channel = channel.into_stream();
                        let _ = tokio::io::copy_bidirectional(&mut socket, &mut channel).await;
                    }
                });
            }
            Some(_) = connections.join_next() => {}
        }
    }
}

#[derive(Clone)]
struct Counter {
    open: Arc<AtomicUsize>,
    error: Arc<Mutex<Option<String>>>,
    on_change: Arc<dyn Fn() + Send + Sync>,
}

impl Counter {
    fn open(&self) -> Open {
        self.open.fetch_add(1, Ordering::Relaxed);
        (self.on_change)();
        Open(self.clone())
    }
}

/// Counts one connection for as long as it lives.
struct Open(Counter);

impl Drop for Open {
    fn drop(&mut self) {
        self.0.open.fetch_sub(1, Ordering::Relaxed);
        (self.0.on_change)();
    }
}
