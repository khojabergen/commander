//! Snippets repo.

use super::{found, new_id};
use crate::model::{Snippet, SnippetInput};
use crate::{Error, Result};
use rusqlite::{Connection, OptionalExtension, Row, params};

const COLUMNS: &str = "id, name, command, sort";

fn from_row(r: &Row) -> rusqlite::Result<Snippet> {
    Ok(Snippet {
        id: r.get(0)?,
        name: r.get(1)?,
        command: r.get(2)?,
        sort: r.get(3)?,
    })
}

/// All snippets in their order.
pub fn list(conn: &Connection) -> Result<Vec<Snippet>> {
    let mut stmt = conn.prepare(&format!("SELECT {COLUMNS} FROM snippets ORDER BY sort"))?;
    let rows = stmt.query_map([], from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// One snippet by id.
pub fn get(conn: &Connection, id: &str) -> Result<Snippet> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM snippets WHERE id = ?1"),
        [id],
        from_row,
    )
    .optional()?
    .ok_or(Error::NotFound)
}

/// Adds a snippet after the others.
pub fn create(conn: &Connection, input: &SnippetInput) -> Result<Snippet> {
    let id = new_id();
    let (name, command) = valid(input)?;
    conn.execute(
        "INSERT INTO snippets (id, name, command, sort)
         VALUES (?1, ?2, ?3, (SELECT coalesce(max(sort) + 1, 0) FROM snippets))",
        params![id, name, command],
    )?;
    get(conn, &id)
}

/// Replaces the name and command of a snippet.
pub fn update(conn: &Connection, id: &str, input: &SnippetInput) -> Result<Snippet> {
    let (name, command) = valid(input)?;
    found(conn.execute(
        "UPDATE snippets SET name = ?2, command = ?3 WHERE id = ?1",
        params![id, name, command],
    )?)?;
    get(conn, id)
}

fn valid(input: &SnippetInput) -> Result<(&str, &str)> {
    match (input.name.trim(), input.command.trim()) {
        ("", _) => Err(Error::Invalid("snippet name is required")),
        (_, "") => Err(Error::Invalid("snippet command is required")),
        valid => Ok(valid),
    }
}

/// Deletes a snippet.
pub fn delete(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM snippets WHERE id = ?1", [id])?;
    Ok(())
}
