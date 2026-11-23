//! PostgreSQL: [`PgSession`] logs in to one database directly or through an SSH tunnel, then keeps
//! one client per database it is asked about, since PostgreSQL cannot query across databases.

use crate::db::{Connection, db_connections};
use crate::model::DbVia;
use crate::mysql::{Endpoint, Flavor, ServerInfo, ended, tunnel_up};
use crate::ssh::forward::{Local, Tunnel};
use crate::ssh::{CLOSED, CONNECT_TIMEOUT, Db, Event, Target};
use crate::{Error, Result, Vault};
use std::sync::{Arc, OnceLock};
use tokio::sync::{Mutex, OwnedMutexGuard, mpsc, oneshot};
use tokio_postgres::types::ToSql;
use tokio_postgres::{Client, Config, NoTls};
use zeroize::Zeroizing;

pub mod browse;
pub mod ddl;
pub mod dump;
pub mod edit;
pub mod export;
pub mod sql;
pub mod tools;

pub const DEFAULT_PORT: u16 = 5432;
/// The database a connection logs in to when its own field is empty.
const LOGIN_DATABASE: &str = "postgres";
/// Clients kept open per session; the least recently used one is closed first.
const CLIENTS: usize = 4;
pub(crate) const NO_SOCKET: &str =
    "PostgreSQL is reached over TCP: enter host:port, or leave it empty for 127.0.0.1:5432";
const TLS_HINT: &str = "Commander talks to PostgreSQL without TLS: connect through SSH";
/// Run on every new client, so every value's text, keys included, reads back exactly: all float
/// digits, ISO dates and intervals. `SET` beats database and role settings, and unlike startup
/// options a pooler such as PgBouncer passes it on.
const SESSION_SETTINGS: &str =
    "SET extra_float_digits = 3; SET DateStyle = ISO; SET IntervalStyle = postgres";

/// Where and how a saved PostgreSQL connection logs in, with its secrets decrypted.
pub struct PgTarget {
    /// The SSH host to go through; `None` connects directly.
    ssh: Option<Target>,
    endpoint: Endpoint,
    user: String,
    password: Option<Zeroizing<String>>,
    /// Never empty.
    database: String,
}

impl PgTarget {
    /// Settings of a saved connection, and of its SSH host when it goes through one.
    pub fn from_saved(conn: &Connection, vault: &Vault, id: &str) -> Result<PgTarget> {
        let saved = db_connections::get(conn, id)?;
        let ssh = saved.host_id.as_deref().filter(|_| saved.via == DbVia::Ssh);
        Ok(Self {
            ssh: ssh
                .map(|host| Target::from_host(conn, vault, host))
                .transpose()?,
            endpoint: Endpoint::parse_with(&saved.endpoint, DEFAULT_PORT)?,
            user: saved.username,
            password: db_connections::password(conn, vault, id)?,
            database: match saved.database.is_empty() {
                true => LOGIN_DATABASE.into(),
                false => saved.database,
            },
        })
    }
}

/// A logged-in session's clients and how they reach the server; cheap to clone. The tunnel and
/// the forward stay open while any clone lives.
#[derive(Clone)]
pub struct PgHandle(Arc<Inner>);

struct Inner {
    server: ServerInfo,
    /// The database the session logged in to.
    login: String,
    /// Where each client connects: the local forward, or the server itself.
    host: String,
    port: u16,
    user: String,
    password: Option<Zeroizing<String>>,
    /// Where the server listens, as the machine running its tools sees it: the server itself
    /// through SSH. Always [`Endpoint::Tcp`].
    endpoint: Endpoint,
    /// By database, the most recently used last.
    clients: Mutex<Vec<(String, Arc<Mutex<Client>>)>>,
    tunnel: Option<Tunnel>,
    _forward: Option<Local>,
}

impl PgHandle {
    pub fn server(&self) -> &ServerInfo {
        &self.0.server
    }

    /// The database the session logged in to, where server-wide statements run.
    pub fn login_database(&self) -> &str {
        &self.0.login
    }

    /// The SSH connection the session goes through, which can also run commands and SFTP.
    pub fn tunnel(&self) -> Option<&Tunnel> {
        self.0.tunnel.as_ref()
    }

    /// Where PostgreSQL listens, as its tools see it: on the server when going through SSH.
    pub fn endpoint(&self) -> &Endpoint {
        &self.0.endpoint
    }

    pub fn user(&self) -> &str {
        &self.0.user
    }

    pub fn password(&self) -> Option<&Zeroizing<String>> {
        self.0.password.as_ref()
    }

    /// The client for `db`, opened on first use and opened again when its connection dropped. At
    /// most [`CLIENTS`] stay open. Other calls for `db` wait while the guard lives, so a
    /// transaction never shares its connection.
    pub async fn client(&self, db: &str) -> Result<OwnedMutexGuard<Client>> {
        let slot = {
            let mut clients = self.0.clients.lock().await;
            let slot = match clients.iter().position(|(name, _)| name == db) {
                Some(at) => clients.remove(at).1,
                None => Arc::new(Mutex::new(self.connect(db).await?)),
            };
            clients.push((db.into(), slot.clone()));
            if clients.len() > CLIENTS {
                clients.remove(0);
            }
            slot
        };
        let mut client = slot.lock_owned().await;
        if client.is_closed() {
            *client = self.connect(db).await?;
        }
        Ok(client)
    }

    /// Closes the client for `db`, if one is open, so the database can be dropped.
    pub(crate) async fn forget(&self, db: &str) {
        self.0.clients.lock().await.retain(|(name, _)| name != db);
    }

    async fn connect(&self, db: &str) -> Result<Client> {
        let Inner {
            host,
            port,
            user,
            password,
            ..
        } = &*self.0;
        let connecting = connect(host, *port, user, password.as_ref(), db);
        match tokio::time::timeout(CONNECT_TIMEOUT, connecting).await {
            Ok(connected) => connected,
            Err(_) => Err(Error::Postgres(format!("Timed out connecting to {db}"))),
        }
    }
}

/// An open PostgreSQL session. Dropping it closes its clients, the forward and the tunnel.
pub struct PgSession {
    handle: Arc<OnceLock<PgHandle>>,
    _close: oneshot::Sender<()>,
}

impl PgSession {
    /// Connects in a background task. Through SSH it first opens a [`Tunnel`], relaying its host
    /// key and auth questions, then forwards an ephemeral port on 127.0.0.1 to the endpoint on the
    /// server (`Auto` is 127.0.0.1:5432). `Connected` comes once PostgreSQL accepted the login,
    /// and `Closed` with the reason, PostgreSQL's own message on a failed login or the tunnel's
    /// when the endpoint could not be reached, is always last. Must be called inside a tokio
    /// runtime.
    pub fn start(target: PgTarget, db: Db) -> (PgSession, mpsc::Receiver<Event>) {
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

    /// The logged-in session; fails until `Connected`.
    pub fn handle(&self) -> Result<PgHandle> {
        let handle = self.handle.get().cloned();
        handle.ok_or(Error::Invalid("the database is not connected yet"))
    }
}

async fn run(
    target: PgTarget,
    db: Db,
    events: &mpsc::Sender<Event>,
    slot: &OnceLock<PgHandle>,
    mut closed: oneshot::Receiver<()>,
) -> Result<String> {
    let PgTarget {
        ssh,
        endpoint,
        user,
        password,
        database,
    } = target;
    let (tunnel, mut relayed) = match ssh {
        None => (None, None),
        Some(target) => match tunnel_up(target, db, events, &mut closed).await {
            Ok((tunnel, relayed)) => (Some(tunnel), Some(relayed)),
            Err(reason) => return Ok(reason),
        },
    };
    let endpoint = match endpoint {
        Endpoint::Auto => Endpoint::Tcp("127.0.0.1".into(), DEFAULT_PORT),
        Endpoint::Socket(_) => return Err(Error::Invalid(NO_SOCKET)),
        endpoint => endpoint,
    };
    let (forward, host, port) = match (&tunnel, &endpoint) {
        (Some(tunnel), _) => {
            let forward = Local::open(tunnel, "127.0.0.1", 0, endpoint.destination(), || {})?;
            let port = forward.port();
            (Some(forward), "127.0.0.1".to_string(), port)
        }
        (None, Endpoint::Tcp(host, port)) => (None, host.clone(), *port),
        (None, _) => return Err(Error::Invalid(NO_SOCKET)),
    };

    let login = async {
        let client = connect(&host, port, &user, password.as_ref(), &database).await?;
        let server = server_info(&client).await?;
        Ok::<_, Error>((client, server))
    };
    let attempt = tokio::select! {
        attempt = tokio::time::timeout(CONNECT_TIMEOUT, login) => attempt,
        _ = &mut closed => return Ok(CLOSED.into()),
    };
    let (client, server) = match attempt {
        Ok(Ok(logged_in)) => logged_in,
        Ok(Err(e)) => {
            return Ok(match forward.as_ref().and_then(Local::error) {
                Some(unreachable) => unreachable,
                None => refused(e.to_string(), tunnel.is_some()),
            });
        }
        Err(_) => return Ok(format!("Timed out connecting to {endpoint}")),
    };

    let clients = vec![(database.clone(), Arc::new(Mutex::new(client)))];
    let handle = PgHandle(Arc::new(Inner {
        server,
        login: database,
        host,
        port,
        user,
        password,
        endpoint,
        clients: Mutex::new(clients),
        tunnel,
        _forward: forward,
    }));
    let _ = slot.set(handle.clone());
    let _ = events.send(Event::Connected).await;
    let reason = tokio::select! {
        _ = closed => CLOSED.into(),
        reason = ended(relayed.as_mut()) => reason,
    };
    handle.0.clients.lock().await.clear();
    Ok(reason)
}

/// PostgreSQL's reason for a failed login, with a hint when a direct connection met a server that
/// only accepts TLS.
fn refused(reason: String, through_ssh: bool) -> String {
    let needs_tls = reason.contains("no encryption") || reason.contains("SSL off");
    match needs_tls && !through_ssh {
        true => format!("{reason}\n{TLS_HINT}"),
        false => reason,
    }
}

/// Logs in to `db`; the connection runs in a background task until the client is dropped.
async fn connect(
    host: &str,
    port: u16,
    user: &str,
    password: Option<&Zeroizing<String>>,
    db: &str,
) -> Result<Client> {
    let mut config = Config::new();
    config
        .host(host)
        .port(port)
        .user(user)
        .dbname(db)
        .application_name("Commander")
        .connect_timeout(CONNECT_TIMEOUT);
    if let Some(password) = password {
        config.password(password.as_bytes());
    }
    let (client, connection) = config.connect(NoTls).await?;
    tokio::spawn(connection);
    client.batch_execute(SESSION_SETTINGS).await?;
    Ok(client)
}

impl crate::mysql::export::Session for PgHandle {
    fn tunnel(&self) -> Option<&Tunnel> {
        PgHandle::tunnel(self)
    }

    fn password(&self) -> Option<&Zeroizing<String>> {
        PgHandle::password(self)
    }
}

/// Text parameters as tokio-postgres takes them.
pub(crate) fn bind(params: &[Option<String>]) -> Vec<&(dyn ToSql + Sync)> {
    params.iter().map(|p| p as _).collect()
}

async fn server_info(client: &Client) -> Result<ServerInfo> {
    let row = client
        .query_one(
            "SELECT current_setting('server_version_num'), current_user::text",
            &[],
        )
        .await?;
    let number: String = row.try_get(0)?;
    Ok(ServerInfo {
        flavor: Flavor::Postgres,
        version: parse_version(number.trim().parse().unwrap_or(0)),
        current_user: row.try_get(1)?,
    })
}

/// Major, minor and patch from `server_version_num`: 180007 is 18.7, 90624 is 9.6.24.
fn parse_version(number: u32) -> (u32, u32, u32) {
    match number >= 100_000 {
        true => (number / 10_000, number % 10_000, 0),
        false => (number / 10_000, number / 100 % 100, number % 100),
    }
}

#[cfg(test)]
mod tests;
