//! SQLite storage: opening, migrations and one repo module per table.

pub mod db_connections;
pub mod forwards;
pub mod groups;
pub mod hosts;
pub mod keys;
pub mod known_hosts;
pub mod local_sessions;
pub mod settings;
pub mod snippets;

pub use rusqlite::Connection;

use crate::model::{AuthKind, DbEngine, DbVia, KeyKind};
use crate::{Error, Result};
use directories::ProjectDirs;
use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use std::path::{Path, PathBuf};

const MIGRATIONS: &[&str] = &[
    include_str!("migrations/001_init.sql"),
    include_str!("migrations/002_known_hosts.sql"),
    include_str!("migrations/003_last_connected.sql"),
    include_str!("migrations/004_forwards.sql"),
    include_str!("migrations/005_snippets.sql"),
    include_str!("migrations/006_db_connections.sql"),
    include_str!("migrations/007_db_engine.sql"),
    include_str!("migrations/008_local_sessions.sql"),
];

/// Database file in the per-user app data dir.
pub fn default_path() -> Result<PathBuf> {
    let dirs = ProjectDirs::from("com", "commander", "Commander")
        .ok_or_else(|| std::io::Error::other("no home directory"))?;
    Ok(dirs.data_dir().join("commander.db"))
}

/// Opens or creates the database at `path` and applies pending migrations.
pub fn open(path: &Path) -> Result<Connection> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut conn = Connection::open(path)?;
    conn.pragma_update(None, "foreign_keys", true)?;
    migrate(&mut conn)?;
    Ok(conn)
}

/// Whether any password, private key or passphrase is stored encrypted.
pub fn has_secrets(conn: &Connection) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM hosts WHERE password_enc IS NOT NULL)
             OR EXISTS (SELECT 1 FROM db_connections WHERE password_enc IS NOT NULL)
             OR EXISTS (SELECT 1 FROM keys)",
        [],
        |r| r.get(0),
    )?)
}

/// Forgets every stored secret, for when the vault key is lost: clears host and database
/// passwords and deletes keys, whose private half cannot be kept without it. Hosts that used a
/// key keep key auth with no key set.
pub fn clear_secrets(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "BEGIN;
         UPDATE hosts SET password_enc = NULL;
         UPDATE db_connections SET password_enc = NULL;
         DELETE FROM keys;
         COMMIT;",
    )?;
    Ok(())
}

fn migrate(conn: &mut Connection) -> Result<()> {
    let version: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    for (sql, next) in MIGRATIONS.iter().zip(1u32..).skip(version as usize) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", next)?;
        tx.commit()?;
    }
    Ok(())
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn found(changed: usize) -> Result<()> {
    if changed == 0 {
        Err(Error::NotFound)
    } else {
        Ok(())
    }
}

impl ToSql for AuthKind {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(match self {
            AuthKind::Password => "password",
            AuthKind::Key => "key",
        }
        .into())
    }
}

impl FromSql for AuthKind {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value.as_str()? {
            "password" => Ok(AuthKind::Password),
            "key" => Ok(AuthKind::Key),
            _ => Err(FromSqlError::InvalidType),
        }
    }
}

impl ToSql for DbVia {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(match self {
            DbVia::Ssh => "ssh",
            DbVia::Direct => "direct",
        }
        .into())
    }
}

impl FromSql for DbVia {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value.as_str()? {
            "ssh" => Ok(DbVia::Ssh),
            "direct" => Ok(DbVia::Direct),
            _ => Err(FromSqlError::InvalidType),
        }
    }
}

impl ToSql for DbEngine {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(match self {
            DbEngine::Mysql => "mysql",
            DbEngine::Postgres => "postgres",
        }
        .into())
    }
}

impl FromSql for DbEngine {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value.as_str()? {
            "mysql" => Ok(DbEngine::Mysql),
            "postgres" => Ok(DbEngine::Postgres),
            _ => Err(FromSqlError::InvalidType),
        }
    }
}

impl ToSql for KeyKind {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(match self {
            KeyKind::Ed25519 => "ed25519",
            KeyKind::Rsa => "rsa",
            KeyKind::Ecdsa => "ecdsa",
        }
        .into())
    }
}

impl FromSql for KeyKind {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value.as_str()? {
            "ed25519" => Ok(KeyKind::Ed25519),
            "rsa" => Ok(KeyKind::Rsa),
            "ecdsa" => Ok(KeyKind::Ecdsa),
            _ => Err(FromSqlError::InvalidType),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrations_apply_and_are_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("commander.db");
        let version = |conn: &Connection| -> usize {
            conn.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
                .unwrap() as usize
        };

        let conn = open(&path).unwrap();
        assert_eq!(version(&conn), MIGRATIONS.len());
        settings::set(&conn, "theme", &serde_json::json!("dark")).unwrap();
        drop(conn);

        let conn = open(&path).unwrap();
        assert_eq!(version(&conn), MIGRATIONS.len());
        assert_eq!(settings::get_all(&conn).unwrap()["theme"], "dark");
        let tables: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name IN ('hosts', 'groups', 'keys', 'settings')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(tables, 4);

        let input = |name: &str, command: &str| crate::model::SnippetInput {
            name: name.into(),
            command: command.into(),
        };
        let logs = snippets::create(&conn, &input(" logs ", "tail -f app.log\n")).unwrap();
        let disk = snippets::create(&conn, &input("disk", "df -h")).unwrap();
        assert_eq!((logs.sort, disk.sort), (0, 1));
        assert_eq!(
            (logs.name.as_str(), logs.command.as_str()),
            ("logs", "tail -f app.log")
        );
        let changed = snippets::update(&conn, &logs.id, &input("logs", "journalctl -f")).unwrap();
        assert_eq!(changed.command, "journalctl -f");
        assert!(matches!(
            snippets::create(&conn, &input("empty", " ")),
            Err(Error::Invalid(_))
        ));
        snippets::delete(&conn, &disk.id).unwrap();
        assert_eq!(snippets::list(&conn).unwrap(), vec![changed]);
    }

    #[test]
    fn migration_007_keeps_saved_connections_as_mysql() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = Connection::open(dir.path().join("t.db")).unwrap();
        for sql in &MIGRATIONS[..6] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 6).unwrap();
        conn.execute(
            "INSERT INTO db_connections (id, name, via, endpoint, username)
             VALUES ('c1', 'local', 'direct', '127.0.0.1:3306', 'root')",
            [],
        )
        .unwrap();

        migrate(&mut conn).unwrap();
        let saved = db_connections::get(&conn, "c1").unwrap();
        assert_eq!(saved.engine, DbEngine::Mysql);
        assert_eq!(saved.database, "");
        assert_eq!(saved.endpoint, "127.0.0.1:3306");
        let wrong = conn.execute("UPDATE db_connections SET engine = 'oracle'", []);
        assert!(wrong.is_err(), "the engine is checked");
    }
}
