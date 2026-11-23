/// Errors returned by the core crate.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("keychain error: {0}")]
    Keyring(#[from] keyring::Error),
    #[error("could not decrypt a stored secret")]
    Crypto,
    /// The OS keychain has no vault key, but the database holds secrets encrypted with one.
    #[error("the vault key is missing from the OS keychain; open the Commander app to start fresh")]
    KeyMissing,
    #[error("invalid key: {0}")]
    Key(String),
    #[error("{0}")]
    Invalid(&'static str),
    #[error("not found")]
    NotFound,
    #[error("'{0}' is not a valid file name on this computer")]
    Name(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Ssh(String),
    /// Replacing a file removed the old one, but the new one could not take its place and was
    /// left at `kept`.
    #[error("{reason}; the old file is gone, the new one was kept as '{kept}'")]
    Kept { reason: String, kept: String },
    /// Authentication failed or was cancelled.
    #[error("{0}")]
    Auth(String),
    /// A connection that may not ask met an unknown or changed host key.
    #[error("connect once from the Commander app to trust this host")]
    Untrusted,
    /// A connection that may not ask had no secret, or the server refused it.
    #[error("add a password or key for this host in the Commander app")]
    NoSecret,
    /// A remote command ran past its time limit; its channel was closed.
    #[error("the command timed out after {0:?}")]
    Timeout(std::time::Duration),
    /// MySQL's own message, as the server or the client library put it.
    #[error("{0}")]
    Mysql(String),
    /// PostgreSQL's own message with its DETAIL and HINT, or the client library's.
    #[error("{0}")]
    Postgres(String),
    /// An export or import check failed; the reason names each failed check, with MySQL's own
    /// messages as they came.
    #[error("{0}")]
    Check(String),
}

impl From<mysql_async::Error> for Error {
    fn from(e: mysql_async::Error) -> Self {
        Self::Mysql(match e {
            // `ERROR 1045 (28000): Access denied …`, as MySQL's own client prints it.
            mysql_async::Error::Server(e) => e.to_string(),
            e => e.to_string(),
        })
    }
}

impl From<tokio_postgres::Error> for Error {
    fn from(e: tokio_postgres::Error) -> Self {
        use std::error::Error as _;
        Self::Postgres(match (e.as_db_error(), e.source()) {
            // `ERROR: …`, then `DETAIL: …` and `HINT: …` lines, as psql prints them.
            (Some(db), _) => db.to_string(),
            (None, Some(cause)) => format!("{e}: {cause}"),
            (None, None) => e.to_string(),
        })
    }
}

impl From<russh::Error> for Error {
    fn from(e: russh::Error) -> Self {
        Self::Ssh(e.to_string())
    }
}

impl From<russh_sftp::client::error::Error> for Error {
    fn from(e: russh_sftp::client::error::Error) -> Self {
        Self::Ssh(match e {
            russh_sftp::client::error::Error::Status(status)
                if !status.error_message.is_empty() =>
            {
                status.error_message
            }
            e => e.to_string(),
        })
    }
}

/// Result alias for the core crate.
pub type Result<T> = std::result::Result<T, Error>;
