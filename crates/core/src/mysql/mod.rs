//! MySQL and MariaDB: where a saved connection points, and [`DbSession`], a small connection pool
//! that reaches the server directly or through an SSH tunnel.

use crate::db::{Connection, db_connections};
use crate::model::DbVia;
use crate::ssh::forward::{Destination, Local, Tunnel};
use crate::ssh::{CLOSED, CONNECT_TIMEOUT, Db, Event, Target};
use crate::{Error, Result, Vault};
use mysql_async::prelude::Queryable;
use mysql_async::{OptsBuilder, Pool, PoolConstraints, PoolOpts};
use serde::Serialize;
use std::fmt;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tools::shell_quote;
use zeroize::Zeroizing;

pub mod browse;
pub mod ddl;
pub mod dump;
pub mod edit;
pub mod export;
pub mod sql;
pub mod tools;

const DEFAULT_PORT: u16 = 3306;
const POOL_SIZE: PoolConstraints = PoolConstraints::new(0, 3).unwrap();
/// Where MySQL and MariaDB put their socket, in the order `Auto` tries them.
const SOCKETS: &str =
    "/run/mysqld/mysqld.sock /var/run/mysqld/mysqld.sock /var/lib/mysql/mysql.sock /tmp/mysql.sock";
/// For each command run on the server, channel open included.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// MySQL's ER_ACCESS_DENIED_ERROR.
const ACCESS_DENIED: u16 = 1045;
/// Removes `NO_BACKSLASH_ESCAPES` from the session's sql_mode, so the backslash escapes in the
/// SQL text built by [`sql`] mean what they say, and adds `STRICT_ALL_TABLES` once, so a value
/// that doesn't fit its column is refused instead of cut or coerced. No stray comma is left.
const SESSION_SQL_MODE: &str = "SET SESSION sql_mode = TRIM(BOTH ',' FROM CONCAT(\
     REPLACE(REPLACE(CONCAT(',', @@SESSION.sql_mode, ','), ',NO_BACKSLASH_ESCAPES,', ','), \
     ',STRICT_ALL_TABLES,', ','), 'STRICT_ALL_TABLES'))";
pub(crate) const SOCKET_NEEDS_SSH: &str = "socket paths work only through SSH";
const SOCKET_HINT: &str =
    "phpMyAdmin may log in through the server's socket: set the socket path in this connection";
const WARM_UP_HINT: &str =
    "MySQL 8 may need one login through the server's own client or phpMyAdmin after a restart";
const TCP_HINT: &str = ", or set the endpoint to 127.0.0.1:3306";

/// Where MySQL listens, as the machine that connects to it sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    /// `127.0.0.1:3306`. Through SSH, when that cannot be reached or MySQL refuses the account
    /// there, the server's MySQL socket at the usual paths is tried next.
    Auto,
    Tcp(String, u16),
    /// A Unix socket path on the server; only reachable through SSH.
    Socket(String),
}

impl Endpoint {
    /// Parses the endpoint field of a saved connection: empty for [`Endpoint::Auto`], an absolute
    /// path for a socket, else `host` or `host:port`, with an IPv6 address in brackets.
    pub fn parse(input: &str) -> Result<Endpoint> {
        Self::parse_with(input, DEFAULT_PORT)
    }

    /// [`Endpoint::parse`], with `default_port` for a host given alone.
    pub fn parse_with(input: &str, default_port: u16) -> Result<Endpoint> {
        let input = input.trim();
        if input.is_empty() {
            return Ok(Self::Auto);
        }
        if input.starts_with('/') {
            return Ok(Self::Socket(input.into()));
        }
        let usage = || Error::Invalid("enter host, host:port or a socket path");
        let (host, port) = match input.strip_prefix('[') {
            Some(bracketed) => match bracketed.split_once(']').ok_or_else(usage)? {
                (host, "") => (host, None),
                (host, tail) => (host, Some(tail.strip_prefix(':').ok_or_else(usage)?)),
            },
            None => match input.split_once(':') {
                Some((host, port)) if !port.contains(':') => (host, Some(port)),
                _ => (input, None),
            },
        };
        if host.is_empty() {
            return Err(usage());
        }
        let port = match port {
            None => default_port,
            Some(port) => port
                .parse()
                .ok()
                .filter(|port| *port != 0)
                .ok_or(Error::Invalid("port must be between 1 and 65535"))?,
        };
        Ok(Self::Tcp(host.into(), port))
    }

    /// The TCP endpoint `Auto` tries first.
    fn default_tcp() -> Self {
        Self::Tcp("127.0.0.1".into(), DEFAULT_PORT)
    }

    /// Where a forward to this endpoint goes; `Auto` stands for its first try.
    pub(crate) fn destination(&self) -> Destination {
        match self {
            Self::Auto => Destination::Tcp("127.0.0.1".into(), DEFAULT_PORT),
            Self::Tcp(host, port) => Destination::Tcp(host.clone(), *port),
            Self::Socket(path) => Destination::Socket(path.clone()),
        }
    }
}

impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.destination().fmt(f)
    }
}

/// Which server family answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Flavor {
    Mysql,
    Mariadb,
    Postgres,
}

/// What the server said about itself once logged in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ServerInfo {
    pub flavor: Flavor,
    /// Major, minor and patch of `VERSION()`.
    pub version: (u32, u32, u32),
    /// `CURRENT_USER()`: the account the server matched, as `user@host`.
    pub current_user: String,
}

/// The family of a server from its `VERSION()` string.
pub fn parse_flavor(version: &str) -> Flavor {
    match version.to_ascii_lowercase().contains("mariadb") {
        true => Flavor::Mariadb,
        false => Flavor::Mysql,
    }
}

/// The first three numbers in `version`, 0 for each one missing.
pub(crate) fn parse_version(version: &str) -> (u32, u32, u32) {
    let mut parts = version
        .split(|c: char| !c.is_ascii_digit())
        .map(|part| part.parse().unwrap_or(0));
    let mut next = || parts.next().unwrap_or(0);
    (next(), next(), next())
}

/// Where and how a saved database connection logs in, with its secrets decrypted.
pub struct DbTarget {
    /// The SSH host to go through; `None` connects directly.
    ssh: Option<Target>,
    endpoint: Endpoint,
    user: String,
    password: Option<Zeroizing<String>>,
}

impl DbTarget {
    /// Settings of a saved connection, and of its SSH host when it goes through one.
    pub fn from_saved(conn: &Connection, vault: &Vault, id: &str) -> Result<DbTarget> {
        let saved = db_connections::get(conn, id)?;
        let ssh = saved.host_id.as_deref().filter(|_| saved.via == DbVia::Ssh);
        Ok(Self {
            ssh: ssh
                .map(|host| Target::from_host(conn, vault, host))
                .transpose()?,
            endpoint: Endpoint::parse(&saved.endpoint)?,
            user: saved.username,
            password: db_connections::password(conn, vault, id)?,
        })
    }
}

/// A logged-in pool and how it reaches the server; cheap to clone. The tunnel and the forward
/// stay open while any clone lives.
#[derive(Clone)]
pub struct DbHandle(Arc<Inner>);

struct Inner {
    pool: Pool,
    server: ServerInfo,
    tunnel: Option<Tunnel>,
    _forward: Option<Local>,
    endpoint: Endpoint,
    user: String,
    password: Option<Zeroizing<String>>,
}

impl DbHandle {
    /// At most three connections, charset `utf8mb4`, and affected-row counts that include rows
    /// matched but left unchanged.
    pub fn pool(&self) -> &Pool {
        &self.0.pool
    }

    pub fn server(&self) -> &ServerInfo {
        &self.0.server
    }

    /// The SSH connection the pool goes through, which can also run commands and SFTP.
    pub fn tunnel(&self) -> Option<&Tunnel> {
        self.0.tunnel.as_ref()
    }

    /// The endpoint as resolved for this session, never [`Endpoint::Auto`]; as the server sees it
    /// when going through SSH.
    pub fn endpoint(&self) -> &Endpoint {
        &self.0.endpoint
    }

    pub fn user(&self) -> &str {
        &self.0.user
    }

    pub fn password(&self) -> Option<&Zeroizing<String>> {
        self.0.password.as_ref()
    }
}

/// An open database connection. Dropping it closes the pool, the forward and the tunnel.
pub struct DbSession {
    handle: Arc<OnceLock<DbHandle>>,
    _close: oneshot::Sender<()>,
}

impl DbSession {
    /// Connects in a background task. Through SSH it first opens a [`Tunnel`], relaying its host
    /// key and auth questions, then forwards an ephemeral port on 127.0.0.1 to the endpoint on the
    /// server (see [`Endpoint::Auto`]). `Connected` comes once MySQL accepted the login, and
    /// `Closed` with the reason, MySQL's own message on a failed login or the tunnel's when the
    /// endpoint could not be reached, is always last. Must be called inside a tokio runtime.
    pub fn start(target: DbTarget, db: Db) -> (DbSession, mpsc::Receiver<Event>) {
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
        let session = Self {
            handle,
            _close: close,
        };
        (session, events_rx)
    }

    /// The logged-in pool; fails until `Connected`.
    pub fn handle(&self) -> Result<DbHandle> {
        let handle = self.handle.get().cloned();
        handle.ok_or(Error::Invalid("the database is not connected yet"))
    }
}

async fn run(
    target: DbTarget,
    db: Db,
    events: &mpsc::Sender<Event>,
    slot: &OnceLock<DbHandle>,
    mut closed: oneshot::Receiver<()>,
) -> Result<String> {
    let DbTarget {
        ssh,
        endpoint,
        user,
        password,
    } = target;
    let (tunnel, mut relayed) = match ssh {
        None => (None, None),
        Some(target) => match tunnel_up(target, db, events, &mut closed).await {
            Ok((tunnel, relayed)) => (Some(tunnel), Some(relayed)),
            Err(reason) => return Ok(reason),
        },
    };

    let login = Login {
        tunnel: tunnel.as_ref(),
        user: &user,
        password: password.as_ref(),
    };
    let connected = tokio::select! {
        connected = login.connect(endpoint) => connected,
        _ = &mut closed => return Ok(CLOSED.into()),
    };
    let Connected {
        pool,
        forward,
        server,
        endpoint,
    } = match connected {
        Ok(connected) => connected,
        Err(refused) => return Ok(refused.reason),
    };

    let _ = slot.set(DbHandle(Arc::new(Inner {
        pool: pool.clone(),
        server,
        tunnel,
        _forward: forward,
        endpoint,
        user,
        password,
    })));
    let _ = events.send(Event::Connected).await;
    let reason = tokio::select! {
        _ = closed => CLOSED.into(),
        reason = ended(relayed.as_mut()) => reason,
    };
    let _ = pool.disconnect().await;
    Ok(reason)
}

/// Starts a [`Tunnel`] to `target` and relays its host key and auth questions until it is up.
/// `Err` carries the reason when it closed first or the session was dropped.
pub(crate) async fn tunnel_up(
    target: Target,
    db: Db,
    events: &mpsc::Sender<Event>,
    closed: &mut oneshot::Receiver<()>,
) -> std::result::Result<(Tunnel, mpsc::Receiver<Event>), String> {
    let (tunnel, mut relayed) = Tunnel::start(target, db);
    loop {
        tokio::select! {
            event = relayed.recv() => match event {
                Some(Event::Connected) => return Ok((tunnel, relayed)),
                Some(Event::Closed(reason)) => return Err(reason),
                Some(question) => {
                    let _ = events.send(question).await;
                }
                None => return Err(CLOSED.into()),
            },
            _ = &mut *closed => return Err(CLOSED.into()),
        }
    }
}

/// What a login needs besides the endpoint.
struct Login<'a> {
    /// Through SSH when given.
    tunnel: Option<&'a Tunnel>,
    user: &'a str,
    password: Option<&'a Zeroizing<String>>,
}

/// A login that got through.
struct Connected {
    pool: Pool,
    forward: Option<Local>,
    server: ServerInfo,
    /// Never [`Endpoint::Auto`].
    endpoint: Endpoint,
}

/// Why a login attempt failed.
#[derive(Debug)]
struct Refused {
    /// What the user sees: the forward's own error when the tunnel could not reach the endpoint,
    /// else MySQL's message, with a hint where one helps.
    reason: String,
    /// The tunnel could not reach the endpoint.
    unreachable: bool,
    /// MySQL's error code, when the server answered.
    code: Option<u16>,
}

impl Refused {
    fn other(e: Error) -> Self {
        Self {
            reason: e.to_string(),
            unreachable: false,
            code: None,
        }
    }

    /// Whether `Auto` tries the server's socket after its TCP attempt failed this way: TCP could
    /// not be reached, or MySQL refused the account, which may match only through the socket.
    fn try_socket(&self) -> bool {
        self.unreachable || self.code == Some(ACCESS_DENIED)
    }

    /// Adds `hint` when MySQL refused the account.
    fn hinted(mut self, hint: &str) -> Self {
        if self.reason.contains("Access denied") {
            self.reason = format!("{}. {hint}", self.reason);
        }
        self
    }
}

/// Why `Auto` failed after trying both 127.0.0.1:3306 (`tcp`) and the server's socket at
/// `socket`: each endpoint with its own reason, the forward's errors already naming theirs.
fn auto_refused(tcp: Refused, socket: &str, refused: Refused) -> Refused {
    let named = |at: &str, refused: &Refused| match refused.unreachable {
        true => refused.reason.clone(),
        false => format!("{at}: {}", refused.reason),
    };
    let tcp = named(&Endpoint::default_tcp().to_string(), &tcp);
    let refused = refused.hinted(WARM_UP_HINT);
    Refused {
        reason: format!("{tcp}; {}", named(socket, &refused)),
        ..refused
    }
}

impl Login<'_> {
    /// Logs in at `endpoint`. `Auto` is 127.0.0.1:3306 and, through SSH, then the server's socket
    /// when [`Refused::try_socket`] says so; an explicit endpoint is used as given.
    async fn connect(&self, endpoint: Endpoint) -> std::result::Result<Connected, Refused> {
        let (Some(tunnel), Endpoint::Auto) = (self.tunnel, &endpoint) else {
            let hint = match &endpoint {
                Endpoint::Socket(_) => format!("{WARM_UP_HINT}{TCP_HINT}"),
                _ => SOCKET_HINT.into(),
            };
            let endpoint = match endpoint {
                Endpoint::Auto => Endpoint::default_tcp(),
                endpoint => endpoint,
            };
            return match self.attempt(endpoint).await {
                Err(refused) if self.tunnel.is_some() => Err(refused.hinted(&hint)),
                attempt => attempt,
            };
        };
        let refused = match self.attempt(Endpoint::default_tcp()).await {
            Err(refused) if refused.try_socket() => refused,
            tcp => return tcp.map_err(|refused| refused.hinted(SOCKET_HINT)),
        };
        let Some(socket) = find_socket(tunnel).await else {
            return Err(refused.hinted(SOCKET_HINT));
        };
        let at = socket.to_string();
        let attempt = self.attempt(socket).await;
        attempt.map_err(|socket_refused| auto_refused(refused, &at, socket_refused))
    }

    /// One login at a resolved endpoint, through a fresh forward when going through SSH, given up
    /// after [`CONNECT_TIMEOUT`].
    async fn attempt(&self, endpoint: Endpoint) -> std::result::Result<Connected, Refused> {
        let (forward, host, port) = match (self.tunnel, &endpoint) {
            (Some(tunnel), _) => {
                if let Endpoint::Socket(path) = &endpoint {
                    self.warm_up(tunnel, path).await;
                }
                let to = endpoint.destination();
                let forward = Local::open(tunnel, "127.0.0.1", 0, to, || {});
                let forward = forward.map_err(Refused::other)?;
                let port = forward.port();
                (Some(forward), "127.0.0.1".to_string(), port)
            }
            (None, Endpoint::Tcp(host, port)) => (None, host.clone(), *port),
            (None, _) => return Err(Refused::other(Error::Invalid(SOCKET_NEEDS_SSH))),
        };
        let opts = OptsBuilder::default()
            .ip_or_hostname(host)
            .tcp_port(port)
            .user(Some(self.user))
            .pass(self.password.map(|p| p.as_str()))
            // Never swap the TCP connection for a socket on this computer with the same path.
            .prefer_socket(false)
            .client_found_rows(true)
            .setup(vec!["SET NAMES utf8mb4", SESSION_SQL_MODE])
            .pool_opts(PoolOpts::default().with_constraints(POOL_SIZE));
        let pool = Pool::new(opts);
        let failure = match tokio::time::timeout(CONNECT_TIMEOUT, login(&pool)).await {
            Ok(Ok(server)) => {
                return Ok(Connected {
                    pool,
                    forward,
                    server,
                    endpoint,
                });
            }
            Ok(Err(e)) => Some(e),
            Err(_) => None,
        };
        let refused = match (forward.as_ref().and_then(Local::error), failure) {
            (Some(error), _) => Refused {
                reason: error,
                unreachable: true,
                code: None,
            },
            (None, Some(e)) => Refused {
                code: match &e {
                    mysql_async::Error::Server(e) => Some(e.code),
                    _ => None,
                },
                reason: Error::from(e).to_string(),
                unreachable: false,
            },
            (None, None) => {
                Refused::other(Error::Mysql(format!("Timed out connecting to {endpoint}")))
            }
        };
        Err(refused)
    }

    /// Logs the user in once with the server's own client over `socket`, so MySQL 8 caches the
    /// account: a forwarded login looks like TCP to the client library but like a socket to the
    /// server, and the two cannot agree on the full `caching_sha2_password` exchange. Best effort:
    /// nothing is reported when no client exists or the login fails; the real login says why.
    async fn warm_up(&self, tunnel: &Tunnel, socket: &str) {
        let password = self.password.map_or("", |p| p.as_str());
        let mut stdin = Zeroizing::new(Vec::with_capacity(password.len() + 1));
        stdin.extend_from_slice(password.as_bytes());
        stdin.push(b'\n');
        let command = format!("sh -c {}", shell_quote(&warm_up_script(socket, self.user)));
        let warm = tunnel.exec(&command, Some(stdin), None);
        let _ = tokio::time::timeout(PROBE_TIMEOUT, warm).await;
    }
}

/// The `sh` script that logs `user` in once over `socket` with `mariadb`, or `mysql` when there is
/// no `mariadb`, reading the password from the first line of stdin so it never shows on a command
/// line. `--no-defaults` comes first so an option file on the server can't override the password
/// or the socket.
fn warm_up_script(socket: &str, user: &str) -> String {
    format!(
        "IFS= read -r MYSQL_PWD; export MYSQL_PWD; client=mysql; \
         command -v mariadb >/dev/null && client=mariadb; \
         exec \"$client\" --no-defaults --protocol=SOCKET -S {} -u {} -e 'SELECT 1'",
        shell_quote(socket),
        shell_quote(user)
    )
}

/// The first MySQL socket at the usual paths on the server, if any.
async fn find_socket(tunnel: &Tunnel) -> Option<Endpoint> {
    let probe = format!(
        "sh -c 'for s in {SOCKETS}; do if [ -S \"$s\" ]; then echo \"$s\"; exit 0; fi; done'"
    );
    let ran = tokio::time::timeout(PROBE_TIMEOUT, tunnel.exec(&probe, None, None)).await;
    socket_in(&ran.ok()?.ok()?.stdout)
}

/// The socket the probe printed: its last non-empty line, since a login shell may print first.
fn socket_in(stdout: &str) -> Option<Endpoint> {
    let line = stdout
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())?;
    line.starts_with('/').then(|| Endpoint::Socket(line.into()))
}

async fn login(pool: &Pool) -> std::result::Result<ServerInfo, mysql_async::Error> {
    let mut conn = pool.get_conn().await?;
    let row: Option<(String, String)> =
        conn.query_first("SELECT VERSION(), CURRENT_USER()").await?;
    let (version, current_user) = row.unwrap_or_default();
    Ok(ServerInfo {
        flavor: parse_flavor(&version),
        version: parse_version(&version),
        current_user,
    })
}

/// Waits until the tunnel ends and says why; a direct connection has none and waits forever.
pub(crate) async fn ended(relayed: Option<&mut mpsc::Receiver<Event>>) -> String {
    let Some(relayed) = relayed else {
        return std::future::pending().await;
    };
    while let Some(event) = relayed.recv().await {
        if let Event::Closed(reason) = event {
            return reason;
        }
    }
    "Connection closed".into()
}

#[cfg(test)]
mod tests;
