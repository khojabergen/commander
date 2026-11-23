//! Known server host keys, one per host and port.

use crate::{Error, Result};
use rusqlite::{Connection, OptionalExtension, params};
use russh::keys::{HashAlg, PublicKey};

/// Outcome of comparing a server key with the stored one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyCheck {
    /// The stored key matches.
    Known,
    /// Nothing is stored for this host and port.
    Unknown {
        fingerprint: String,
        key_type: String,
    },
    /// A different key is stored.
    Mismatch {
        stored_fingerprint: String,
        new_fingerprint: String,
    },
}

/// SHA256 fingerprint in OpenSSH form, `SHA256:...`.
pub fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

/// Compares `key` with the key stored for `host`:`port`.
pub fn check(conn: &Connection, host: &str, port: u16, key: &PublicKey) -> Result<HostKeyCheck> {
    let stored: Option<String> = conn
        .query_row(
            "SELECT fingerprint FROM known_hosts WHERE host = ?1 AND port = ?2",
            params![host, port],
            |r| r.get(0),
        )
        .optional()?;
    let fingerprint = fingerprint(key);
    Ok(match stored {
        None => HostKeyCheck::Unknown {
            fingerprint,
            key_type: key.algorithm().to_string(),
        },
        Some(stored) if stored == fingerprint => HostKeyCheck::Known,
        Some(stored_fingerprint) => HostKeyCheck::Mismatch {
            stored_fingerprint,
            new_fingerprint: fingerprint,
        },
    })
}

/// Stores `key` for `host`:`port`, replacing any previous key.
pub fn remember(conn: &Connection, host: &str, port: u16, key: &PublicKey) -> Result<()> {
    let public_key = key.to_openssh().map_err(|e| Error::Key(e.to_string()))?;
    conn.execute(
        "INSERT INTO known_hosts (host, port, key_type, public_key, fingerprint)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (host, port) DO UPDATE SET key_type = excluded.key_type,
         public_key = excluded.public_key, fingerprint = excluded.fingerprint,
         first_seen = unixepoch()",
        params![
            host,
            port,
            key.algorithm().to_string(),
            public_key,
            fingerprint(key)
        ],
    )?;
    Ok(())
}
