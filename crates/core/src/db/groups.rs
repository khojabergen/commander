//! Groups repo.

use super::{found, new_id};
use crate::model::Group;
use crate::{Error, Result};
use rusqlite::{Connection, params};

/// All groups ordered by name.
pub fn list(conn: &Connection) -> Result<Vec<Group>> {
    let mut stmt =
        conn.prepare("SELECT id, name, color FROM groups ORDER BY name COLLATE NOCASE")?;
    let rows = stmt.query_map([], |r| {
        Ok(Group {
            id: r.get(0)?,
            name: r.get(1)?,
            color: r.get(2)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Creates a group.
pub fn create(conn: &Connection, name: &str, color: Option<&str>) -> Result<Group> {
    let group = Group {
        id: new_id(),
        name: valid_name(name)?,
        color: color.map(Into::into),
    };
    conn.execute(
        "INSERT INTO groups (id, name, color) VALUES (?1, ?2, ?3)",
        params![group.id, group.name, group.color],
    )?;
    Ok(group)
}

/// Renames or recolors a group.
pub fn update(conn: &Connection, id: &str, name: &str, color: Option<&str>) -> Result<Group> {
    let group = Group {
        id: id.into(),
        name: valid_name(name)?,
        color: color.map(Into::into),
    };
    found(conn.execute(
        "UPDATE groups SET name = ?2, color = ?3 WHERE id = ?1",
        params![group.id, group.name, group.color],
    )?)?;
    Ok(group)
}

/// Deletes a group; its hosts become ungrouped.
pub fn delete(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM groups WHERE id = ?1", [id])?;
    Ok(())
}

fn valid_name(name: &str) -> Result<String> {
    match name.trim() {
        "" => Err(Error::Invalid("group name is required")),
        name => Ok(name.into()),
    }
}
