//! Data types shared with the frontend. None of them carries a secret in plain form.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// How a host authenticates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthKind {
    Password,
    Key,
}

/// A saved host; `has_password` replaces the encrypted password.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Host {
    pub id: String,
    pub group_id: Option<String>,
    pub name: String,
    pub address: String,
    pub port: u16,
    pub username: String,
    pub auth_kind: AuthKind,
    pub key_id: Option<String>,
    pub color: Option<String>,
    pub has_password: bool,
    /// The host this one is reached through, if any.
    pub jump_host_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    /// UTC time in ISO 8601 of the last session that got through, if any.
    pub last_connected_at: Option<String>,
}

/// Editable host fields for create and update.
#[derive(Debug, Clone, Deserialize)]
pub struct HostInput {
    pub group_id: Option<String>,
    pub name: String,
    pub address: String,
    pub port: u16,
    pub username: String,
    pub auth_kind: AuthKind,
    pub key_id: Option<String>,
    pub color: Option<String>,
    pub jump_host_id: Option<String>,
}

/// A local port forwarding rule: connections to `bind_addr:bind_port` on this computer reach
/// `target_host:target_port` as the host sees it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Forward {
    pub id: String,
    pub host_id: String,
    pub name: String,
    pub bind_addr: String,
    pub bind_port: u16,
    pub target_host: String,
    pub target_port: u16,
    pub auto_start: bool,
    pub sort: i64,
}

/// Editable fields of a forwarding rule for create and update.
#[derive(Debug, Clone, Deserialize)]
pub struct ForwardInput {
    pub name: String,
    pub bind_addr: String,
    pub bind_port: u16,
    pub target_host: String,
    pub target_port: u16,
    pub auto_start: bool,
}

/// How a saved database connection reaches the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DbVia {
    /// Through a saved SSH host, to an endpoint as the server sees it.
    Ssh,
    /// Straight from this computer.
    Direct,
}

/// Which kind of server a saved database connection talks to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DbEngine {
    /// MySQL or MariaDB.
    Mysql,
    Postgres,
}

/// A saved database connection; `has_password` replaces the encrypted password.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DbConnection {
    pub id: String,
    pub name: String,
    pub engine: DbEngine,
    pub via: DbVia,
    /// The SSH host when `via` is `Ssh`.
    pub host_id: Option<String>,
    /// Empty for auto, else `host[:port]` or, through SSH only, a socket path; see
    /// [`crate::mysql::Endpoint`].
    pub endpoint: String,
    pub username: String,
    /// PostgreSQL only: the database to log in to, empty for `postgres`.
    pub database: String,
    pub has_password: bool,
    pub color: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Editable fields of a database connection for create and update.
#[derive(Debug, Clone, Deserialize)]
pub struct DbConnectionInput {
    pub name: String,
    pub engine: DbEngine,
    pub via: DbVia,
    pub host_id: Option<String>,
    pub endpoint: String,
    pub username: String,
    /// Kept for PostgreSQL only.
    pub database: String,
    pub color: Option<String>,
}

/// A saved command that can be typed into a terminal.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Snippet {
    pub id: String,
    pub name: String,
    pub command: String,
    pub sort: i64,
}

/// Editable fields of a snippet for create and update.
#[derive(Debug, Clone, Deserialize)]
pub struct SnippetInput {
    pub name: String,
    pub command: String,
}

/// A saved shell on this computer, started in `folder`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LocalSession {
    pub id: String,
    pub folder: String,
    pub name: String,
    /// Typed into the shell once it starts; empty for the shell alone.
    pub command: String,
}

/// Editable fields of a local session for create and update.
#[derive(Debug, Clone, Deserialize)]
pub struct LocalSessionInput {
    pub folder: String,
    pub name: String,
    pub command: String,
}

/// A flat host group.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Group {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
}

/// Private key algorithm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyKind {
    Ed25519,
    Rsa,
    Ecdsa,
}

/// A stored private key, described by its public half only.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SshKey {
    pub id: String,
    pub name: String,
    pub kind: KeyKind,
    pub public_key: String,
    pub fingerprint: String,
    pub has_passphrase: bool,
}

/// App settings as key to JSON value.
pub type Settings = BTreeMap<String, serde_json::Value>;
