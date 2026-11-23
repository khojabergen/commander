//! Port forwarding rules repo.

use super::{found, new_id};
use crate::model::{Forward, ForwardInput};
use crate::{Error, Result};
use rusqlite::{Connection, OptionalExtension, Row, params};

const COLUMNS: &str =
    "id, host_id, name, bind_addr, bind_port, target_host, target_port, auto_start, sort";

fn from_row(r: &Row) -> rusqlite::Result<Forward> {
    Ok(Forward {
        id: r.get(0)?,
        host_id: r.get(1)?,
        name: r.get(2)?,
        bind_addr: r.get(3)?,
        bind_port: r.get(4)?,
        target_host: r.get(5)?,
        target_port: r.get(6)?,
        auto_start: r.get(7)?,
        sort: r.get(8)?,
    })
}

/// The rules of one host, or of every host when `host_id` is `None`, by host name then order.
pub fn list(conn: &Connection, host_id: Option<&str>) -> Result<Vec<Forward>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM forwards WHERE ?1 IS NULL OR host_id = ?1
         ORDER BY (SELECT name FROM hosts WHERE hosts.id = host_id) COLLATE NOCASE, host_id, sort"
    ))?;
    let rows = stmt.query_map([host_id], from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// One rule by id.
pub fn get(conn: &Connection, id: &str) -> Result<Forward> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM forwards WHERE id = ?1"),
        [id],
        from_row,
    )
    .optional()?
    .ok_or(Error::NotFound)
}

/// Adds a rule after the host's other rules.
pub fn create(conn: &Connection, host_id: &str, input: &ForwardInput) -> Result<Forward> {
    let id = new_id();
    let (bind_addr, target_host) = valid(input)?;
    conn.execute(
        "INSERT INTO forwards (id, host_id, name, bind_addr, bind_port, target_host, target_port,
         auto_start, sort) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
         (SELECT coalesce(max(sort) + 1, 0) FROM forwards WHERE host_id = ?2))",
        params![
            id,
            host_id,
            input.name.trim(),
            bind_addr,
            input.bind_port,
            target_host,
            input.target_port,
            input.auto_start
        ],
    )?;
    get(conn, &id)
}

/// Replaces the editable fields of a rule.
pub fn update(conn: &Connection, id: &str, input: &ForwardInput) -> Result<Forward> {
    let (bind_addr, target_host) = valid(input)?;
    found(conn.execute(
        "UPDATE forwards SET name = ?2, bind_addr = ?3, bind_port = ?4, target_host = ?5,
         target_port = ?6, auto_start = ?7 WHERE id = ?1",
        params![
            id,
            input.name.trim(),
            bind_addr,
            input.bind_port,
            target_host,
            input.target_port,
            input.auto_start
        ],
    )?)?;
    get(conn, id)
}

/// The trimmed bind address, `127.0.0.1` when empty, and remote host of a valid input.
fn valid(input: &ForwardInput) -> Result<(&str, &str)> {
    let target_host = input.target_host.trim();
    if target_host.is_empty() {
        return Err(Error::Invalid("remote host is required"));
    }
    if input.bind_port == 0 || input.target_port == 0 {
        return Err(Error::Invalid("port must be between 1 and 65535"));
    }
    let bind_addr = match input.bind_addr.trim() {
        "" => "127.0.0.1",
        addr => addr,
    };
    Ok((bind_addr, target_host))
}

/// Deletes a rule.
pub fn delete(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM forwards WHERE id = ?1", [id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{hosts, open};
    use crate::model::{AuthKind, HostInput};

    fn rule(port: u16) -> ForwardInput {
        ForwardInput {
            name: " db ".into(),
            bind_addr: " ".into(),
            bind_port: port,
            target_host: "localhost".into(),
            target_port: 5432,
            auto_start: true,
        }
    }

    #[test]
    fn crud_orders_by_host_and_cascades() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open(&dir.path().join("t.db")).unwrap();
        let host = |name: &str| {
            let input = HostInput {
                group_id: None,
                name: name.into(),
                address: "10.0.0.5".into(),
                port: 22,
                username: "root".into(),
                auth_kind: AuthKind::Password,
                key_id: None,
                color: None,
                jump_host_id: None,
            };
            hosts::create(&conn, &input).unwrap()
        };
        let (web, api) = (host("web"), host("api"));

        let first = create(&conn, &web.id, &rule(15432)).unwrap();
        let second = create(&conn, &web.id, &rule(16379)).unwrap();
        let other = create(&conn, &api.id, &rule(15433)).unwrap();
        assert_eq!((first.sort, second.sort, other.sort), (0, 1, 0));
        assert_eq!(
            (first.name.as_str(), first.bind_addr.as_str()),
            ("db", "127.0.0.1")
        );
        assert_eq!(
            list(&conn, Some(&web.id)).unwrap(),
            vec![first.clone(), second.clone()]
        );
        assert_eq!(
            list(&conn, None).unwrap(),
            vec![other, first.clone(), second]
        );

        let mut changed = rule(15434);
        changed.target_port = 0;
        assert!(matches!(
            update(&conn, &first.id, &changed),
            Err(Error::Invalid(_))
        ));
        changed.target_port = 3306;
        assert_eq!(
            update(&conn, &first.id, &changed).unwrap().target_port,
            3306
        );

        hosts::delete(&conn, &web.id).unwrap();
        assert!(list(&conn, Some(&web.id)).unwrap().is_empty());
        assert!(matches!(get(&conn, &first.id), Err(Error::NotFound)));
    }
}
