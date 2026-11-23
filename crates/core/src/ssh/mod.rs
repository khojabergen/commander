//! SSH terminal sessions: connect, check the host key, authenticate, run a shell; and one-off
//! commands through [`exec`].
//!
//! Whatever the core cannot decide on its own (an unknown or changed host key, a missing or
//! rejected secret) is sent to the owner as an [`Event`] carrying a oneshot [`Reply`], so no
//! thread ever blocks while the user decides. [`exec`] has no owner to ask and refuses instead.
//!
//! A host with a jump host is reached through a direct-tcpip channel of a connection to the jump
//! host, which is checked and authenticated the same way first.

pub mod forward;
#[cfg(test)]
pub(crate) mod tests;

use crate::db::known_hosts::{self, HostKeyCheck};
use crate::db::{hosts, keys};
use crate::model::{AuthKind, Host};
use crate::{Error, Result, Vault};
use rusqlite::Connection;
use russh::client::{self, AuthResult, DisconnectReason, Handle, KeyboardInteractiveAuthResponse};
use russh::keys::{PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate, decode_secret_key};
use russh::{Channel, ChannelMsg, ChannelWriteHalf, Disconnect, MethodKind, Sig};
use serde::Serialize;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, DuplexStream};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinSet;
use tokio::time::Instant;
use zeroize::Zeroizing;

const KEEPALIVE: Duration = Duration::from_secs(30);
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const DISCONNECT_GRACE: Duration = Duration::from_secs(2);
const PIPE_BUFFER: usize = 64 * 1024;
const MAX_ATTEMPTS: usize = 3;
pub(crate) const CLOSED: &str = "Session closed";
/// Bytes of stdout, and separately of stderr, that [`exec`] keeps.
pub const OUTPUT_CAP: usize = 1 << 20;
const TRUNCATED: &str = "\n[truncated]";

/// Database shared between the app and running sessions (known hosts).
pub type Db = Arc<Mutex<Connection>>;

/// Answer channel carried by [`Event::HostKey`] and [`Event::Prompt`].
pub type Reply<T> = oneshot::Sender<T>;

type KeySecret = (Zeroizing<String>, Option<Zeroizing<String>>);

/// Where and how to connect, with secrets already decrypted.
pub struct Target {
    address: String,
    port: u16,
    username: String,
    password: Option<Zeroizing<String>>,
    key: Option<KeySecret>,
    /// The name and settings of the jump host the target is reached through.
    jump: Option<Box<(String, Target)>>,
}

impl Target {
    /// Connection settings of a saved host: its key when it uses key auth, its stored password,
    /// and the same for its jump host. A jump host that has a jump host itself is refused.
    pub fn from_host(conn: &Connection, vault: &Vault, id: &str) -> Result<Self> {
        let host = hosts::get(conn, id)?;
        let mut target = Self::saved(conn, vault, &host)?;
        if let Some(jump_id) = &host.jump_host_id {
            let jump = hosts::get(conn, jump_id)?;
            if jump.jump_host_id.is_some() {
                return Err(Error::Invalid(hosts::NESTED_JUMP));
            }
            let settings = Self::saved(conn, vault, &jump)?;
            target.jump = Some(Box::new((jump.name, settings)));
        }
        Ok(target)
    }

    fn saved(conn: &Connection, vault: &Vault, host: &Host) -> Result<Self> {
        if host.username.is_empty() {
            return Err(Error::Invalid("set a username for this host first"));
        }
        let key = match (host.auth_kind, &host.key_id) {
            (AuthKind::Key, Some(key_id)) => Some(keys::secret(conn, vault, key_id)?),
            _ => None,
        };
        Ok(Self {
            password: hosts::password(conn, vault, &host.id)?,
            address: host.address.clone(),
            port: host.port,
            username: host.username.clone(),
            key,
            jump: None,
        })
    }

    /// Parses a quick-connect string `user@host` or `user@host:port`; IPv6 goes in brackets.
    pub fn parse(input: &str) -> Result<Self> {
        let usage = || Error::Invalid("enter user@host or user@host:port");
        let (username, rest) = input
            .trim()
            .rsplit_once('@')
            .filter(|(user, _)| !user.is_empty())
            .ok_or_else(usage)?;
        let (address, port) = match rest.strip_prefix('[') {
            Some(bracketed) => {
                let (address, tail) = bracketed.split_once(']').ok_or_else(usage)?;
                match tail {
                    "" => (address, None),
                    tail => (address, Some(tail.strip_prefix(':').ok_or_else(usage)?)),
                }
            }
            None => match rest.split_once(':') {
                Some((address, port)) if !port.contains(':') => (address, Some(port)),
                _ => (rest, None),
            },
        };
        if address.is_empty() {
            return Err(usage());
        }
        let port = match port {
            None => 22,
            Some(port) => port
                .parse()
                .ok()
                .filter(|port| *port != 0)
                .ok_or(Error::Invalid("port must be between 1 and 65535"))?,
        };
        Ok(Self {
            address: address.into(),
            port,
            username: username.into(),
            password: None,
            key: None,
            jump: None,
        })
    }

    fn endpoint(&self) -> String {
        format!("{}:{}", self.address, self.port)
    }
}

/// The owner's decision on a host key. A changed key goes through only with both flags set,
/// which replaces the stored key.
#[derive(Debug, Clone, Copy)]
pub struct HostKeyAnswer {
    pub accept: bool,
    pub remember: bool,
}

/// What a prompt asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PromptKind {
    Password,
    Passphrase,
    KeyboardInteractive,
}

/// Something a session reports to its owner.
pub enum Event {
    /// The server key is unknown or changed; dropping `reply` rejects it. `jump` names the jump
    /// host when the key is the jump host's.
    HostKey {
        host: String,
        port: u16,
        key_type: String,
        check: HostKeyCheck,
        jump: Option<String>,
        reply: Reply<HostKeyAnswer>,
    },
    /// A secret or a server question; reply `None` to cancel. `jump` names the jump host when
    /// the question is about it.
    Prompt {
        kind: PromptKind,
        prompt: String,
        jump: Option<String>,
        reply: Reply<Option<String>>,
    },
    /// The shell is open.
    Connected,
    /// Raw terminal output.
    Data(Vec<u8>),
    /// The session ended; always the last event.
    Closed(String),
}

enum Input {
    Data(Vec<u8>),
    Resize(u32, u32),
    Close,
}

/// A running session. Dropping it closes the connection like [`Session::close`].
pub struct Session {
    input: mpsc::UnboundedSender<Input>,
}

impl Session {
    /// Connects in a background task. Events arrive on the returned receiver, which ends once the
    /// task and its connection are gone. Must be called inside a tokio runtime.
    pub fn start(target: Target, db: Db, cols: u32, rows: u32) -> (Self, mpsc::Receiver<Event>) {
        let (input, input_rx) = mpsc::unbounded_channel();
        let (events, events_rx) = mpsc::channel(256);
        tokio::spawn(async move {
            let reason = run(target, db, (cols, rows), &events, input_rx)
                .await
                .unwrap_or_else(|e| e.to_string());
            let _ = events.send(Event::Closed(reason)).await;
        });
        (Self { input }, events_rx)
    }

    /// Sends keyboard input to the shell.
    pub fn write(&self, data: Vec<u8>) {
        let _ = self.input.send(Input::Data(data));
    }

    /// Changes the terminal size.
    pub fn resize(&self, cols: u32, rows: u32) {
        let _ = self.input.send(Input::Resize(cols, rows));
    }

    /// Closes the shell and the connection.
    pub fn close(&self) {
        let _ = self.input.send(Input::Close);
    }
}

async fn run(
    target: Target,
    db: Db,
    (cols, rows): (u32, u32),
    events: &mpsc::Sender<Event>,
    mut input: mpsc::UnboundedReceiver<Input>,
) -> Result<String> {
    let opening = Link::open(&target, db, events, Purpose::Shell(cols, rows));
    tokio::pin!(opening);
    let mut resized = None;
    let (mut conn, channel) = loop {
        tokio::select! {
            opened = &mut opening => break opened?,
            input = input.recv() => match input {
                Some(Input::Data(_)) => {}
                Some(resize @ Input::Resize(..)) => resized = Some(resize),
                Some(Input::Close) | None => return Ok(CLOSED.into()),
            },
        }
    };

    // Writes wait for the server's window, so they run apart from the reads that let it grow.
    let (mut read, write) = channel.split();
    let (writes, mut queue) = mpsc::unbounded_channel();
    let writer = conn.tasks.spawn(async move {
        while let Some(input) = queue.recv().await {
            let sent = match input {
                Input::Data(data) => write.data_bytes(data).await,
                Input::Resize(cols, rows) => write.window_change(cols, rows, 0, 0).await,
                Input::Close => break,
            };
            if sent.is_err() {
                break;
            }
        }
    });
    if let Some(resize) = resized {
        let _ = writes.send(resize);
    }
    let _ = events.send(Event::Connected).await;

    let mut exit = None;
    let reason = loop {
        tokio::select! {
            msg = read.wait() => match msg {
                Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                    if events.send(Event::Data(data.to_vec())).await.is_err() {
                        break CLOSED.into();
                    }
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => {
                    exit = Some(format!("Shell exited with code {exit_status}"));
                }
                Some(ChannelMsg::ExitSignal { signal_name, .. }) => {
                    exit = Some(format!("Shell terminated by signal {signal_name:?}"));
                }
                Some(ChannelMsg::Failure) => break "The server refused to start a shell".into(),
                Some(ChannelMsg::Close) | None => {
                    break exit
                        .or_else(|| conn.lost())
                        .unwrap_or_else(|| "Connection closed".into());
                }
                Some(_) => {}
            },
            input = input.recv() => match input {
                Some(Input::Close) | None => break CLOSED.into(),
                Some(input) => {
                    let _ = writes.send(input);
                }
            },
        }
    };
    drop(read);
    writer.abort();
    conn.close().await;
    Ok(reason)
}

/// What the session channel of a connection is opened for.
pub(crate) enum Purpose {
    /// A login shell on a pty of this many columns and rows.
    Shell(u32, u32),
    /// The `sftp` subsystem.
    Sftp,
    /// One command, without a pty.
    Exec(String),
}

/// What a command run by [`exec`] printed, each stream cut at [`OUTPUT_CAP`] bytes with a
/// trailing `[truncated]` line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExecResult {
    pub stdout: String,
    pub stderr: String,
    /// `None` when the command ended without an exit status, e.g. killed by a signal.
    pub exit_code: Option<u32>,
}

/// Something shown each piece of a command's output as it arrives: `true` for stderr.
pub type Tap<'a> = &'a mut (dyn FnMut(bool, &[u8]) + Send);

/// Runs `command` on `target` over an exec channel without a pty, stopping it after `timeout`.
/// Nobody is asked anything: an unknown or changed host key fails with [`Error::Untrusted`] and is
/// never stored, a missing or rejected secret with [`Error::NoSecret`]. `tap` sees the output
/// while it arrives, uncapped; the result is capped as usual.
pub async fn exec(
    target: &Target,
    db: Db,
    command: &str,
    timeout: Duration,
    tap: Option<Tap<'_>>,
) -> Result<ExecResult> {
    let (link, channel) = open_quietly(target, db, Purpose::Exec(command.into())).await?;
    let ran = collect(channel, None, Some(timeout), tap).await;
    link.close().await;
    ran
}

/// Writes `stdin` and then EOF to the exec channel of a started command, if given, and gathers
/// what the command prints until it ends, showing each non-empty piece to `tap` first. Past
/// `timeout` the command gets TERM and its channel is closed; the same happens, without waiting,
/// when the future is dropped before the end.
pub(crate) async fn collect(
    channel: Channel<client::Msg>,
    stdin: Option<Zeroizing<Vec<u8>>>,
    timeout: Option<Duration>,
    mut tap: Option<Tap<'_>>,
) -> Result<ExecResult> {
    let (mut read, write) = channel.split();
    let mut stop = Stop(Some(write));
    let (mut stdout, mut stderr, mut exit_code) = (Capped::default(), Capped::default(), None);
    let run = async {
        if let (Some(stdin), Some(write)) = (&stdin, &stop.0) {
            write.data(&stdin[..]).await?;
            write.eof().await?;
        }
        while let Some(msg) = read.wait().await {
            match msg {
                ChannelMsg::Data { data } => {
                    if let Some(tap) = tap.as_mut().filter(|_| !data.is_empty()) {
                        tap(false, &data);
                    }
                    stdout.push(&data);
                }
                ChannelMsg::ExtendedData { data, ext: 1 } => {
                    if let Some(tap) = tap.as_mut().filter(|_| !data.is_empty()) {
                        tap(true, &data);
                    }
                    stderr.push(&data);
                }
                ChannelMsg::ExitStatus { exit_status } => exit_code = Some(exit_status),
                ChannelMsg::Failure => {
                    return Err(Error::Ssh("The server refused to run the command".into()));
                }
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        Ok(())
    };
    let ran = match timeout {
        Some(limit) => tokio::time::timeout(limit, run).await,
        None => Ok(run.await),
    };
    let write = stop.0.take();
    if let (Err(_), Some(write)) = (&ran, write) {
        let _ = write.signal(Sig::TERM).await;
        let _ = write.close().await;
    }
    ran.map_err(|_| Error::Timeout(timeout.unwrap_or_default()))??;
    Ok(ExecResult {
        stdout: stdout.text(),
        stderr: stderr.text(),
        exit_code,
    })
}

/// The write half of an exec channel whose command is still running: dropping it sends TERM and
/// closes the channel.
struct Stop(Option<ChannelWriteHalf<client::Msg>>);

impl Drop for Stop {
    fn drop(&mut self) {
        let Some(write) = self.0.take() else { return };
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _ = write.signal(Sig::TERM).await;
                let _ = write.close().await;
            });
        }
    }
}

#[derive(Default)]
struct Capped {
    bytes: Vec<u8>,
    truncated: bool,
}

impl Capped {
    fn push(&mut self, data: &[u8]) {
        let room = OUTPUT_CAP - self.bytes.len();
        self.truncated |= data.len() > room;
        self.bytes.extend_from_slice(&data[..data.len().min(room)]);
    }

    fn text(self) -> String {
        text(&self.bytes, self.truncated)
    }
}

/// `bytes` as text, invalid UTF-8 replaced, with a `[truncated]` line when more was cut off.
pub(crate) fn text(bytes: &[u8], truncated: bool) -> String {
    let mut text = String::from_utf8_lossy(bytes).into_owned();
    if truncated {
        text.push_str(TRUNCATED);
    }
    text
}

/// Opens a link like [`Link::open`] with nobody to ask: an unknown or changed host key is
/// rejected (never stored) as [`Error::Untrusted`], any prompt as [`Error::NoSecret`].
pub(crate) async fn open_quietly(
    target: &Target,
    db: Db,
    purpose: Purpose,
) -> Result<(Link, Channel<client::Msg>)> {
    let (events, mut asked) = mpsc::channel(1);
    let opening = Link::open(target, db, &events, purpose);
    tokio::pin!(opening);
    let mut untrusted = false;
    // Dropping a question drops its reply, which refuses it.
    let opened = loop {
        tokio::select! {
            opened = &mut opening => break opened,
            Some(event) = asked.recv() => untrusted |= matches!(event, Event::HostKey { .. }),
        }
    };
    opened.map_err(|e| match e {
        _ if untrusted => Error::Untrusted,
        Error::Auth(_) => Error::NoSecret,
        e => e,
    })
}

/// An authenticated connection: russh's handle and the tasks that carry its traffic.
pub(crate) struct Link {
    pub(crate) handle: Arc<Handle<Client>>,
    tasks: JoinSet<()>,
    lost: Arc<Mutex<Option<String>>>,
    gone: oneshot::Receiver<()>,
    /// The connection to the jump host this one runs through.
    jump: Option<Box<Link>>,
}

impl Link {
    /// Connects, checks the host key and authenticates, through the target's jump host when it
    /// has one. Fails after [`CONNECT_TIMEOUT`] without progress; the clock stops while the owner
    /// is asked.
    pub(crate) async fn connect(
        target: &Target,
        db: Db,
        events: &mpsc::Sender<Event>,
    ) -> Result<Self> {
        let (asking, mut asked) = watch::channel(false);
        let owner = Owner {
            events: events.clone(),
            asking,
            jump: None,
        };
        let connecting = async {
            let jump = match target.jump.as_deref() {
                Some((name, settings)) => {
                    let owner = Owner {
                        jump: Some(name.clone()),
                        ..owner.clone()
                    };
                    Some(dial(settings, None, db.clone(), &owner).await?)
                }
                None => None,
            };
            dial(target, jump, db, &owner).await
        };
        tokio::pin!(connecting);
        let timer = tokio::time::sleep(CONNECT_TIMEOUT);
        tokio::pin!(timer);
        loop {
            tokio::select! {
                connected = &mut connecting => return connected,
                Ok(()) = asked.changed() => timer.as_mut().reset(Instant::now() + CONNECT_TIMEOUT),
                () = &mut timer, if !*asked.borrow() => return Err(timed_out(target)),
            }
        }
    }

    /// Connects like [`Link::connect`] and opens a session channel for `purpose`.
    pub(crate) async fn open(
        target: &Target,
        db: Db,
        events: &mpsc::Sender<Event>,
        purpose: Purpose,
    ) -> Result<(Self, Channel<client::Msg>)> {
        let link = Self::connect(target, db, events).await?;
        let channel = tokio::time::timeout(CONNECT_TIMEOUT, session(&link.handle, purpose))
            .await
            .map_err(|_| timed_out(target))??;
        Ok((link, channel))
    }

    fn lost(&self) -> Option<String> {
        lock(&self.lost).take()
    }

    /// Waits until the server or the network ends the connection and says why.
    pub(crate) async fn ended(&mut self) -> String {
        let _ = (&mut self.gone).await;
        self.lost().unwrap_or_else(|| "Connection closed".into())
    }

    /// Disconnects, then closes the jump connection, giving the tasks a moment to end; dropping
    /// aborts whatever is left.
    pub(crate) async fn close(mut self) {
        let _ = tokio::time::timeout(DISCONNECT_GRACE, async {
            let _ = self
                .handle
                .disconnect(Disconnect::ByApplication, "", "en")
                .await;
            while self.tasks.join_next().await.is_some() {}
        })
        .await;
        if let Some(jump) = self.jump.take() {
            Box::pin(jump.close()).await;
        }
    }
}

/// Opens a session channel on a connection for `purpose`.
pub(crate) async fn session(
    handle: &Handle<Client>,
    purpose: Purpose,
) -> Result<Channel<client::Msg>> {
    let mut channel = handle.channel_open_session().await?;
    match purpose {
        Purpose::Shell(cols, rows) => {
            channel
                .request_pty(false, "xterm-256color", cols, rows, 0, 0, &[])
                .await?;
            channel.request_shell(true).await?;
        }
        Purpose::Sftp => {
            channel.request_subsystem(true, "sftp").await?;
            loop {
                match channel.wait().await {
                    Some(ChannelMsg::Success) => break,
                    Some(ChannelMsg::Failure | ChannelMsg::Close) | None => {
                        return Err(Error::Ssh("The server refused to start SFTP".into()));
                    }
                    Some(_) => {}
                }
            }
        }
        Purpose::Exec(command) => channel.exec(true, command).await?,
    }
    Ok(channel)
}

fn timed_out(target: &Target) -> Error {
    Error::Ssh(format!("Timed out connecting to {}", target.endpoint()))
}

/// Opens a channel to `host:port` as the server sees it.
async fn direct_tcpip(
    handle: &Handle<Client>,
    host: &str,
    port: u16,
) -> Result<Channel<client::Msg>> {
    let channel = handle
        .channel_open_direct_tcpip(host, port.into(), "127.0.0.1", 0)
        .await?;
    Ok(channel)
}

/// Runs the SSH handshake and authentication with `target` over a TCP connection, or over a
/// direct-tcpip channel of `jump` when given.
async fn dial(target: &Target, jump: Option<Link>, db: Db, owner: &Owner) -> Result<Link> {
    let endpoint = target.endpoint();
    // russh's own task cannot be aborted; it ends once this pump, its only way to the socket, is gone.
    let (stream, pipe) = tokio::io::duplex(PIPE_BUFFER);
    let lost = Arc::new(Mutex::new(None));
    let mut tasks = JoinSet::new();
    match &jump {
        Some(jump) => {
            let channel = direct_tcpip(&jump.handle, &target.address, target.port)
                .await
                .map_err(|e| {
                    Error::Ssh(format!("The jump host could not reach {endpoint}: {e}"))
                })?;
            tasks.spawn(pump(channel.into_stream(), pipe, lost.clone()));
        }
        None => {
            let tcp = TcpStream::connect((target.address.as_str(), target.port))
                .await
                .map_err(|e| Error::Ssh(format!("Could not connect to {endpoint}: {e}")))?;
            let _ = tcp.set_nodelay(true);
            tasks.spawn(pump(tcp, pipe, lost.clone()));
        }
    }
    let config = Arc::new(client::Config {
        keepalive_interval: Some(KEEPALIVE),
        ..Default::default()
    });
    let (alive, gone) = oneshot::channel();
    let client = Client {
        host: target.address.clone(),
        port: target.port,
        db,
        owner: owner.clone(),
        lost: lost.clone(),
        _alive: alive,
    };
    let mut handle = client::connect_stream(config, stream, client).await?;
    authenticate(&mut handle, target, owner).await?;
    Ok(Link {
        handle: Arc::new(handle),
        tasks,
        lost,
        gone,
        jump: jump.map(Box::new),
    })
}

async fn pump(
    mut socket: impl AsyncRead + AsyncWrite + Unpin,
    mut pipe: DuplexStream,
    lost: Arc<Mutex<Option<String>>>,
) {
    if let Err(e) = tokio::io::copy_bidirectional(&mut socket, &mut pipe).await {
        lock(&lost).get_or_insert(format!("Connection lost: {e}"));
    }
}

async fn authenticate(handle: &mut Handle<Client>, target: &Target, owner: &Owner) -> Result<()> {
    let user = target.username.as_str();
    let mut methods = match handle.authenticate_none(user).await? {
        AuthResult::Success => return Ok(()),
        AuthResult::Failure {
            remaining_methods, ..
        } => remaining_methods,
    };

    if let Some(secret) = &target.key
        && methods.contains(&MethodKind::PublicKey)
    {
        let key = load_key(secret, owner).await?;
        let hash = handle.best_supported_rsa_hash().await?.flatten();
        let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
        match handle.authenticate_publickey(user, key).await? {
            AuthResult::Success => return Ok(()),
            AuthResult::Failure {
                remaining_methods, ..
            } => methods = remaining_methods,
        }
    }

    let mut attempts = 0;
    let mut stored = target.password.clone();
    while methods.contains(&MethodKind::Password) && attempts < MAX_ATTEMPTS {
        attempts += 1;
        let password = match stored.take() {
            Some(password) => password,
            None => {
                let prompt = format!("Password for {user}@{}", target.address);
                owner.prompt(PromptKind::Password, prompt).await?
            }
        };
        match handle
            .authenticate_password(user, password.as_str())
            .await?
        {
            AuthResult::Success => return Ok(()),
            AuthResult::Failure {
                remaining_methods, ..
            } => methods = remaining_methods,
        }
    }

    while methods.contains(&MethodKind::KeyboardInteractive) && attempts < MAX_ATTEMPTS {
        attempts += 1;
        let mut response = handle
            .authenticate_keyboard_interactive_start(user, None)
            .await?;
        loop {
            match response {
                KeyboardInteractiveAuthResponse::Success => return Ok(()),
                KeyboardInteractiveAuthResponse::Failure {
                    remaining_methods, ..
                } => {
                    methods = remaining_methods;
                    break;
                }
                KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                    let mut answers = Vec::with_capacity(prompts.len());
                    for prompt in prompts {
                        let asks_password =
                            !prompt.echo && prompt.prompt.to_lowercase().contains("password");
                        let mut answer = match stored.take_if(|_| asks_password) {
                            Some(password) => password,
                            None => {
                                owner
                                    .prompt(PromptKind::KeyboardInteractive, prompt.prompt)
                                    .await?
                            }
                        };
                        answers.push(std::mem::take(&mut *answer));
                    }
                    response = handle
                        .authenticate_keyboard_interactive_respond(answers)
                        .await?;
                }
            }
        }
    }

    Err(Error::Auth(if attempts == MAX_ATTEMPTS {
        format!("Authentication failed after {MAX_ATTEMPTS} attempts")
    } else {
        "Authentication failed: the server accepts none of the available methods".into()
    }))
}

async fn load_key(secret: &KeySecret, owner: &Owner) -> Result<PrivateKey> {
    let (text, mut passphrase) = secret.clone();
    let mut attempts = 0;
    loop {
        let (key_text, key_passphrase) = (text.clone(), passphrase.clone());
        let decoded = tokio::task::spawn_blocking(move || {
            decode_secret_key(&key_text, key_passphrase.as_deref().map(String::as_str))
        })
        .await
        .map_err(|e| Error::Ssh(e.to_string()))?;
        match decoded {
            Ok(key) => return Ok(key),
            Err(e) if attempts == MAX_ATTEMPTS => {
                return Err(Error::Key(format!("could not unlock the key: {e}")));
            }
            Err(_) => {
                let prompt = if passphrase.is_some() {
                    "Wrong passphrase, try again"
                } else {
                    "Passphrase for the private key"
                };
                attempts += 1;
                passphrase = Some(owner.prompt(PromptKind::Passphrase, prompt.into()).await?);
            }
        }
    }
}

#[derive(Clone)]
struct Owner {
    events: mpsc::Sender<Event>,
    asking: watch::Sender<bool>,
    /// Name of the jump host this owner is asked about.
    jump: Option<String>,
}

impl Owner {
    async fn ask<T>(&self, question: impl FnOnce(Reply<T>) -> Event) -> Option<T> {
        let (reply, answer) = oneshot::channel();
        self.asking.send_replace(true);
        let answer = match self.events.send(question(reply)).await {
            Ok(()) => answer.await.ok(),
            Err(_) => None,
        };
        self.asking.send_replace(false);
        answer
    }

    async fn prompt(&self, kind: PromptKind, prompt: String) -> Result<Zeroizing<String>> {
        self.ask(|reply| Event::Prompt {
            kind,
            prompt,
            jump: self.jump.clone(),
            reply,
        })
        .await
        .flatten()
        .map(Zeroizing::new)
        .ok_or_else(|| Error::Auth("Authentication cancelled".into()))
    }
}

pub(crate) struct Client {
    host: String,
    port: u16,
    db: Db,
    owner: Owner,
    lost: Arc<Mutex<Option<String>>>,
    // Dropped with the handler when the russh task ends, which resolves `Link::gone`.
    _alive: oneshot::Sender<()>,
}

impl client::Handler for Client {
    type Error = Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool> {
        let key = key.public_key();
        let check = known_hosts::check(&lock(&self.db), &self.host, self.port, &key)?;
        if check == HostKeyCheck::Known {
            return Ok(true);
        }
        let changed = matches!(check, HostKeyCheck::Mismatch { .. });
        let answer = self
            .owner
            .ask(|reply| Event::HostKey {
                host: self.host.clone(),
                port: self.port,
                key_type: key.algorithm().to_string(),
                check,
                jump: self.owner.jump.clone(),
                reply,
            })
            .await;
        match answer {
            Some(HostKeyAnswer {
                accept: true,
                remember,
            }) if remember || !changed => {
                if remember {
                    known_hosts::remember(&lock(&self.db), &self.host, self.port, &key)?;
                }
                Ok(true)
            }
            _ if changed => Err(Error::Ssh(
                "The server's host key has changed; connection refused".into(),
            )),
            _ => Err(Error::Ssh("Host key rejected".into())),
        }
    }

    async fn disconnected(&mut self, reason: DisconnectReason<Error>) -> Result<()> {
        let reason = match reason {
            DisconnectReason::ReceivedDisconnect(info) if !info.message.is_empty() => {
                format!("Disconnected by the server: {}", info.message)
            }
            DisconnectReason::ReceivedDisconnect(_) => "Disconnected by the server".into(),
            DisconnectReason::Error(e) => format!("Connection lost: {e}"),
        };
        lock(&self.lost).get_or_insert(reason);
        Ok(())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
