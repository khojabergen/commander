//! Saved database connections. The password is stored encrypted and only exposed as
//! `has_password`.

use super::{found, new_id};
use crate::model::{DbConnection, DbConnectionInput, DbEngine, DbVia};
use crate::mysql::{Endpoint, SOCKET_NEEDS_SSH};
use crate::postgres;
use crate::{Error, Result, Vault};
use rusqlite::{Connection, OptionalExtension, Row, params};
use zeroize::Zeroizing;

const COLUMNS: &str = "id, name, engine, via, host_id, endpoint, username, \"database\",
    password_enc IS NOT NULL, color, created_at, updated_at";

fn from_row(r: &Row) -> rusqlite::Result<DbConnection> {
    Ok(DbConnection {
        id: r.get(0)?,
        name: r.get(1)?,
        engine: r.get(2)?,
        via: r.get(3)?,
        host_id: r.get(4)?,
        endpoint: r.get(5)?,
        username: r.get(6)?,
        database: r.get(7)?,
        has_password: r.get(8)?,
        color: r.get(9)?,
        created_at: r.get(10)?,
        updated_at: r.get(11)?,
    })
}

/// All saved connections ordered by name.
pub fn list(conn: &Connection) -> Result<Vec<DbConnection>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM db_connections ORDER BY name COLLATE NOCASE"
    ))?;
    let rows = stmt.query_map([], from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// One saved connection by id.
pub fn get(conn: &Connection, id: &str) -> Result<DbConnection> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM db_connections WHERE id = ?1"),
        [id],
        from_row,
    )
    .optional()?
    .ok_or(Error::NotFound)
}

/// Creates a connection without a password; see [`set_password`].
pub fn create(conn: &Connection, input: &DbConnectionInput) -> Result<DbConnection> {
    let id = new_id();
    write(
        conn,
        "INSERT INTO db_connections (id, name, via, host_id, endpoint, username, color, engine,
             \"database\")
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        &id,
        input,
    )?;
    get(conn, &id)
}

/// Replaces the editable fields of a connection.
pub fn update(conn: &Connection, id: &str, input: &DbConnectionInput) -> Result<DbConnection> {
    found(write(
        conn,
        "UPDATE db_connections SET name = ?2, via = ?3, host_id = ?4, endpoint = ?5,
         username = ?6, color = ?7, engine = ?8, \"database\" = ?9, updated_at = unixepoch()
         WHERE id = ?1",
        id,
        input,
    )?)?;
    get(conn, id)
}

fn write(conn: &Connection, sql: &str, id: &str, input: &DbConnectionInput) -> Result<usize> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(Error::Invalid("name is required"));
    }
    let username = input.username.trim();
    if username.is_empty() {
        return Err(Error::Invalid("the database user is required"));
    }
    match (input.via, &input.host_id) {
        (DbVia::Ssh, None) => return Err(Error::Invalid("choose the SSH host to connect through")),
        (DbVia::Direct, Some(_)) => {
            return Err(Error::Invalid(
                "a direct connection goes through no SSH host",
            ));
        }
        _ => {}
    }
    let endpoint = input.endpoint.trim();
    match (input.engine, input.via, Endpoint::parse(endpoint)?) {
        (DbEngine::Postgres, _, Endpoint::Socket(_)) => {
            return Err(Error::Invalid(postgres::NO_SOCKET));
        }
        (_, DbVia::Direct, Endpoint::Socket(_)) => return Err(Error::Invalid(SOCKET_NEEDS_SSH)),
        _ => {}
    }
    let database = match input.engine {
        DbEngine::Mysql => "",
        DbEngine::Postgres => input.database.trim(),
    };
    Ok(conn.execute(
        sql,
        params![
            id,
            name,
            input.via,
            input.host_id,
            endpoint,
            username,
            input.color,
            input.engine,
            database
        ],
    )?)
}

/// Deletes a connection.
pub fn delete(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM db_connections WHERE id = ?1", [id])?;
    Ok(())
}

/// Encrypts and stores the password of a connection.
pub fn set_password(conn: &Connection, vault: &Vault, id: &str, password: &str) -> Result<()> {
    let blob = vault.encrypt("db_connections", "password_enc", id, password.as_bytes())?;
    found(conn.execute(
        "UPDATE db_connections SET password_enc = ?2, updated_at = unixepoch() WHERE id = ?1",
        params![id, blob],
    )?)
}

/// Removes the stored password of a connection.
pub fn clear_password(conn: &Connection, id: &str) -> Result<()> {
    found(conn.execute(
        "UPDATE db_connections SET password_enc = NULL, updated_at = unixepoch() WHERE id = ?1",
        [id],
    )?)
}

/// Decrypted password of a connection, if one is stored.
pub fn password(conn: &Connection, vault: &Vault, id: &str) -> Result<Option<Zeroizing<String>>> {
    let blob: Option<Vec<u8>> = conn
        .query_row(
            "SELECT password_enc FROM db_connections WHERE id = ?1",
            [id],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Error::NotFound)?;
    blob.map(|b| vault.decrypt_string("db_connections", "password_enc", id, &b))
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{has_secrets, hosts, open};
    use crate::model::{AuthKind, HostInput};

    fn host(conn: &Connection) -> String {
        let input = HostInput {
            group_id: None,
            name: "web".into(),
            address: "10.0.0.5".into(),
            port: 22,
            username: "root".into(),
            auth_kind: AuthKind::Password,
            key_id: None,
            color: None,
            jump_host_id: None,
        };
        hosts::create(conn, &input).unwrap().id
    }

    fn input(via: DbVia, host_id: Option<&str>, endpoint: &str) -> DbConnectionInput {
        DbConnectionInput {
            name: "app".into(),
            engine: DbEngine::Mysql,
            via,
            host_id: host_id.map(Into::into),
            endpoint: endpoint.into(),
            username: "app".into(),
            database: String::new(),
            color: None,
        }
    }

    #[test]
    fn postgres_keeps_its_login_database_and_takes_no_socket() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open(&dir.path().join("t.db")).unwrap();
        let host_id = host(&conn);
        let postgres = |endpoint: &str, database: &str| DbConnectionInput {
            engine: DbEngine::Postgres,
            database: database.into(),
            ..input(DbVia::Ssh, Some(&host_id), endpoint)
        };

        let saved = create(&conn, &postgres("", " shop ")).unwrap();
        assert_eq!(saved.engine, DbEngine::Postgres);
        assert_eq!(saved.database, "shop");
        assert_eq!(get(&conn, &saved.id).unwrap(), saved);
        let refused = create(&conn, &postgres("/var/run/postgresql/.s.PGSQL.5432", ""));
        assert!(matches!(refused, Err(Error::Invalid(_))));

        let mysql = DbConnectionInput {
            database: "ignored".into(),
            ..input(DbVia::Direct, None, "")
        };
        let saved = update(&conn, &saved.id, &mysql).unwrap();
        assert_eq!(
            (saved.engine, saved.database.as_str()),
            (DbEngine::Mysql, "")
        );
    }

    #[test]
    fn crud_and_password() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open(&dir.path().join("t.db")).unwrap();
        let vault = Vault::new([2; 32]);
        let host_id = host(&conn);

        let saved = create(&conn, &input(DbVia::Ssh, Some(&host_id), "")).unwrap();
        assert_eq!(get(&conn, &saved.id).unwrap(), saved);
        assert_eq!(saved.via, DbVia::Ssh);
        assert_eq!(saved.host_id.as_deref(), Some(host_id.as_str()));
        assert_eq!(saved.endpoint, "");
        assert!(!saved.has_password);
        assert!(!has_secrets(&conn).unwrap());

        set_password(&conn, &vault, &saved.id, "s3cr3t").unwrap();
        assert!(get(&conn, &saved.id).unwrap().has_password);
        assert_eq!(
            password(&conn, &vault, &saved.id)
                .unwrap()
                .unwrap()
                .as_str(),
            "s3cr3t"
        );
        let stored: Vec<u8> = conn
            .query_row(
                "SELECT password_enc FROM db_connections WHERE id = ?1",
                [&saved.id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!stored.windows(6).any(|w| w == b"s3cr3t"));
        assert!(
            has_secrets(&conn).unwrap(),
            "a lost vault key must be noticed"
        );
        clear_password(&conn, &saved.id).unwrap();
        assert!(password(&conn, &vault, &saved.id).unwrap().is_none());

        let mut renamed = input(DbVia::Ssh, Some(&host_id), "127.0.0.1:3307");
        renamed.name = "app-prod".into();
        let updated = update(&conn, &saved.id, &renamed).unwrap();
        assert_eq!(
            (updated.name.as_str(), updated.endpoint.as_str()),
            ("app-prod", "127.0.0.1:3307")
        );
        assert_eq!(list(&conn).unwrap(), vec![updated]);

        delete(&conn, &saved.id).unwrap();
        assert!(matches!(get(&conn, &saved.id), Err(Error::NotFound)));
        assert!(matches!(
            update(&conn, &saved.id, &renamed),
            Err(Error::NotFound)
        ));

        let socket = input(DbVia::Ssh, Some(&host_id), "/run/mysqld/mysqld.sock");
        let cascaded = create(&conn, &socket).unwrap();
        hosts::delete(&conn, &host_id).unwrap();
        assert!(matches!(get(&conn, &cascaded.id), Err(Error::NotFound)));
    }

    #[test]
    fn direct_needs_no_host_and_ssh_needs_one() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open(&dir.path().join("t.db")).unwrap();
        let host_id = host(&conn);
        let refused =
            |input: DbConnectionInput| matches!(create(&conn, &input), Err(Error::Invalid(_)));

        assert!(refused(input(DbVia::Direct, Some(&host_id), "")));
        assert!(refused(input(DbVia::Ssh, None, "")));
        assert!(refused(input(DbVia::Direct, None, "/tmp/mysql.sock")));
        assert!(refused(input(DbVia::Direct, None, "db.local:0")));
        let local = create(&conn, &input(DbVia::Direct, None, "127.0.0.1:3307")).unwrap();
        assert_eq!((local.via, local.host_id), (DbVia::Direct, None));
    }
}
