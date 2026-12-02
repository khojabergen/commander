use commander_core::Vault;
use commander_core::db::Connection;
use commander_core::model::Forward;
use commander_core::mysql::DbSession;
use commander_core::postgres::PgSession;
use commander_core::pty::Shell;
use commander_core::sftp::Sftp;
use commander_core::ssh::forward::{Local, Tunnel};
use commander_core::ssh::{Db, HostKeyAnswer, Reply, Session};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use uuid::Uuid;

/// State shared by all commands: the database connection, the vault, the open terminal, local
/// shell, SFTP, forwarding and database connections, and the port forwarding rules that are
/// running.
pub struct AppState {
    db: Db,
    /// Encrypts and decrypts the `*_enc` columns.
    pub vault: Vault,
    sessions: Mutex<HashMap<Uuid, SessionHandle>>,
    forwards: Mutex<Forwards>,
    jobs: Mutex<HashMap<Uuid, Abort>>,
}

/// Stops a running export or import of a database session.
pub type Abort = Box<dyn Fn() + Send + Sync>;

/// An open session and the questions it is waiting on.
pub struct SessionHandle {
    pub conn: Conn,
    pub host_key: Option<Reply<HostKeyAnswer>>,
    pub prompt: Option<Reply<Option<String>>>,
}

/// What a session runs. All kinds share one registry so host key and auth answers reach any.
pub enum Conn {
    Terminal(Session),
    /// A shell on this computer, shown like a terminal.
    Shell(Shell),
    Sftp(Sftp),
    /// The dedicated connection that carries the port forwards of a host.
    Tunnel(Tunnel),
    /// A database tab, through its own tunnel when the connection uses SSH.
    Database(Database),
}

/// A database tab's session, by engine.
pub enum Database {
    /// A MySQL or MariaDB pool.
    Mysql(DbSession),
    /// One PostgreSQL client per database.
    Postgres(PgSession),
}

/// Port forwarding at run time; a stopped rule has no entry. Lock it before `sessions` when both
/// are needed.
#[derive(Default)]
pub struct Forwards {
    /// Host id to the registry id of the host's forwarding connection and whether it is up.
    pub tunnels: HashMap<String, (Uuid, bool)>,
    /// Rule id to the rule as it was started and what it is doing.
    pub rules: HashMap<String, (Forward, Running)>,
}

/// What a rule that is not stopped is doing.
pub enum Running {
    /// Waiting for the host's forwarding connection.
    Starting,
    Active(Local),
    Failed(String),
}

impl AppState {
    /// Wraps an open connection and an unlocked vault.
    pub fn new(db: Connection, vault: Vault) -> Self {
        Self {
            db: Arc::new(Mutex::new(db)),
            vault,
            sessions: Mutex::default(),
            forwards: Mutex::default(),
            jobs: Mutex::default(),
        }
    }

    /// Locks the database connection.
    pub fn db(&self) -> MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The database handle that sessions keep for known-hosts checks.
    pub fn shared_db(&self) -> Db {
        self.db.clone()
    }

    /// Locks the registry of open sessions of every kind.
    pub fn sessions(&self) -> MutexGuard<'_, HashMap<Uuid, SessionHandle>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Locks the port forwarding state.
    pub fn forwards(&self) -> MutexGuard<'_, Forwards> {
        self.forwards.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Locks the running exports and imports, by database session id.
    pub fn jobs(&self) -> MutexGuard<'_, HashMap<Uuid, Abort>> {
        self.jobs.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
