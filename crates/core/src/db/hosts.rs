//! Hosts repo. The password is stored encrypted and only exposed as `has_password`.

use super::{found, new_id};
use crate::model::{AuthKind, Host, HostInput};
use crate::{Error, Result, Vault};
use rusqlite::{Connection, OptionalExtension, Row, params};
use zeroize::Zeroizing;

const COLUMNS: &str = "id, group_id, name, address, port, username, auth_kind, key_id, color,
    password_enc IS NOT NULL, created_at, updated_at, last_connected_at, jump_host_id";

/// Why a host cannot go through a jump host that has a jump host itself.
pub(crate) const NESTED_JUMP: &str = "nested jump hosts are not supported";

fn from_row(r: &Row) -> rusqlite::Result<Host> {
    Ok(Host {
        id: r.get(0)?,
        group_id: r.get(1)?,
        name: r.get(2)?,
        address: r.get(3)?,
        port: r.get(4)?,
        username: r.get(5)?,
        auth_kind: r.get(6)?,
        key_id: r.get(7)?,
        color: r.get(8)?,
        has_password: r.get(9)?,
        created_at: r.get(10)?,
        updated_at: r.get(11)?,
        last_connected_at: r.get(12)?,
        jump_host_id: r.get(13)?,
    })
}

/// All hosts ordered by name.
pub fn list(conn: &Connection) -> Result<Vec<Host>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM hosts ORDER BY name COLLATE NOCASE"
    ))?;
    let rows = stmt.query_map([], from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// One host by id.
pub fn get(conn: &Connection, id: &str) -> Result<Host> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM hosts WHERE id = ?1"),
        [id],
        from_row,
    )
    .optional()?
    .ok_or(Error::NotFound)
}

/// Creates a host without a password; see [`set_password`].
pub fn create(conn: &Connection, input: &HostInput) -> Result<Host> {
    let id = new_id();
    write(
        conn,
        "INSERT INTO hosts (id, group_id, name, address, port, username, auth_kind, key_id, color,
         jump_host_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        &id,
        input,
    )?;
    get(conn, &id)
}

/// Replaces the editable fields of a host.
pub fn update(conn: &Connection, id: &str, input: &HostInput) -> Result<Host> {
    found(write(
        conn,
        "UPDATE hosts SET group_id = ?2, name = ?3, address = ?4, port = ?5, username = ?6,
         auth_kind = ?7, key_id = ?8, color = ?9, jump_host_id = ?10, updated_at = unixepoch()
         WHERE id = ?1",
        id,
        input,
    )?)?;
    get(conn, id)
}

fn write(conn: &Connection, sql: &str, id: &str, input: &HostInput) -> Result<usize> {
    let address = input.address.trim();
    if address.is_empty() {
        return Err(Error::Invalid("address is required"));
    }
    if input.port == 0 {
        return Err(Error::Invalid("port must be between 1 and 65535"));
    }
    if input.auth_kind == AuthKind::Key && input.key_id.is_none() {
        return Err(Error::Invalid("choose a key for key authentication"));
    }
    if let Some(jump) = &input.jump_host_id {
        if jump == id {
            return Err(Error::Invalid("a host cannot be its own jump host"));
        }
        let nested: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM hosts
             WHERE (id = ?1 AND jump_host_id IS NOT NULL) OR jump_host_id = ?2)",
            [jump, id],
            |r| r.get(0),
        )?;
        if nested {
            return Err(Error::Invalid(NESTED_JUMP));
        }
    }
    let name = match input.name.trim() {
        "" => address,
        name => name,
    };
    Ok(conn.execute(
        sql,
        params![
            id,
            input.group_id,
            name,
            address,
            input.port,
            input.username.trim(),
            input.auth_kind,
            input.key_id,
            input.color,
            input.jump_host_id
        ],
    )?)
}

/// Records that a session to the host just got through.
pub fn touch_connected(conn: &Connection, id: &str) -> Result<()> {
    found(conn.execute(
        "UPDATE hosts SET last_connected_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now') WHERE id = ?1",
        [id],
    )?)
}

/// Deletes a host.
pub fn delete(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM hosts WHERE id = ?1", [id])?;
    Ok(())
}

/// Encrypts and stores the password of a host.
pub fn set_password(conn: &Connection, vault: &Vault, id: &str, password: &str) -> Result<()> {
    let blob = vault.encrypt("hosts", "password_enc", id, password.as_bytes())?;
    found(conn.execute(
        "UPDATE hosts SET password_enc = ?2, updated_at = unixepoch() WHERE id = ?1",
        params![id, blob],
    )?)
}

/// Removes the stored password of a host.
pub fn clear_password(conn: &Connection, id: &str) -> Result<()> {
    found(conn.execute(
        "UPDATE hosts SET password_enc = NULL, updated_at = unixepoch() WHERE id = ?1",
        [id],
    )?)
}

/// Decrypted password of a host, if one is stored.
pub fn password(conn: &Connection, vault: &Vault, id: &str) -> Result<Option<Zeroizing<String>>> {
    let blob: Option<Vec<u8>> = conn
        .query_row("SELECT password_enc FROM hosts WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .optional()?
        .ok_or(Error::NotFound)?;
    blob.map(|b| vault.decrypt_string("hosts", "password_enc", id, &b))
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{groups, open};

    fn input(name: &str) -> HostInput {
        HostInput {
            group_id: None,
            name: name.into(),
            address: "10.0.0.5".into(),
            port: 22,
            username: "root".into(),
            auth_kind: AuthKind::Password,
            key_id: None,
            color: Some("#22c55e".into()),
            jump_host_id: None,
        }
    }

    #[test]
    fn crud() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open(&dir.path().join("t.db")).unwrap();
        let vault = Vault::new([1; 32]);

        let web = create(&conn, &input("web")).unwrap();
        let unnamed = create(&conn, &input(" ")).unwrap();
        assert_eq!(unnamed.name, "10.0.0.5");
        assert_eq!(get(&conn, &web.id).unwrap(), web);
        assert!(!web.has_password);
        assert_eq!(web.last_connected_at, None);
        touch_connected(&conn, &web.id).unwrap();
        let seen = get(&conn, &web.id).unwrap().last_connected_at.unwrap();
        assert!(seen.len() == 20 && seen.ends_with('Z'), "{seen}");

        let group = groups::create(&conn, "prod", None).unwrap();
        let mut changed = input("web-1");
        changed.group_id = Some(group.id.clone());
        changed.port = 2222;
        let updated = update(&conn, &web.id, &changed).unwrap();
        assert_eq!(updated.last_connected_at, Some(seen));
        assert_eq!((updated.name.as_str(), updated.port), ("web-1", 2222));
        assert_eq!(updated.group_id, Some(group.id.clone()));

        set_password(&conn, &vault, &web.id, "hunter2").unwrap();
        assert!(get(&conn, &web.id).unwrap().has_password);
        assert_eq!(
            password(&conn, &vault, &web.id).unwrap().unwrap().as_str(),
            "hunter2"
        );
        let stored: Vec<u8> = conn
            .query_row(
                "SELECT password_enc FROM hosts WHERE id = ?1",
                [&web.id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!stored.windows(7).any(|w| w == b"hunter2"));
        clear_password(&conn, &web.id).unwrap();
        assert!(password(&conn, &vault, &web.id).unwrap().is_none());

        groups::delete(&conn, &group.id).unwrap();
        assert_eq!(get(&conn, &web.id).unwrap().group_id, None);

        delete(&conn, &web.id).unwrap();
        assert!(matches!(get(&conn, &web.id), Err(Error::NotFound)));
        assert!(matches!(
            update(&conn, &web.id, &input("x")),
            Err(Error::NotFound)
        ));
        assert_eq!(list(&conn).unwrap(), vec![unnamed]);

        let mut no_key = input("k");
        no_key.auth_kind = AuthKind::Key;
        assert!(matches!(create(&conn, &no_key), Err(Error::Invalid(_))));
    }
}
