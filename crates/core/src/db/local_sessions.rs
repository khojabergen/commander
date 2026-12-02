//! Local sessions repo.

use super::{found, new_id};
use crate::model::{LocalSession, LocalSessionInput};
use crate::{Error, Result};
use rusqlite::{Connection, OptionalExtension, Row, params};

const COLUMNS: &str = "id, folder, name, command";

fn from_row(r: &Row) -> rusqlite::Result<LocalSession> {
    Ok(LocalSession {
        id: r.get(0)?,
        folder: r.get(1)?,
        name: r.get(2)?,
        command: r.get(3)?,
    })
}

/// All local sessions by folder, then in the order they were added.
pub fn list(conn: &Connection) -> Result<Vec<LocalSession>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM local_sessions ORDER BY folder, sort"
    ))?;
    let rows = stmt.query_map([], from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// One local session by id.
pub fn get(conn: &Connection, id: &str) -> Result<LocalSession> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM local_sessions WHERE id = ?1"),
        [id],
        from_row,
    )
    .optional()?
    .ok_or(Error::NotFound)
}

/// Adds a local session after the others.
pub fn create(conn: &Connection, input: &LocalSessionInput) -> Result<LocalSession> {
    let id = new_id();
    let (folder, name, command) = valid(input)?;
    conn.execute(
        "INSERT INTO local_sessions (id, folder, name, command, sort)
         VALUES (?1, ?2, ?3, ?4, (SELECT coalesce(max(sort) + 1, 0) FROM local_sessions))",
        params![id, folder, name, command],
    )?;
    get(conn, &id)
}

/// Replaces the folder, name and command of a local session.
pub fn update(conn: &Connection, id: &str, input: &LocalSessionInput) -> Result<LocalSession> {
    let (folder, name, command) = valid(input)?;
    found(conn.execute(
        "UPDATE local_sessions SET folder = ?2, name = ?3, command = ?4 WHERE id = ?1",
        params![id, folder, name, command],
    )?)?;
    get(conn, id)
}

/// The trimmed folder, name and command of a valid input; the command may be empty.
fn valid(input: &LocalSessionInput) -> Result<(&str, &str, &str)> {
    match (input.folder.trim(), input.name.trim()) {
        ("", _) => Err(Error::Invalid("folder is required")),
        (_, "") => Err(Error::Invalid("session name is required")),
        (folder, name) => Ok((folder, name, input.command.trim())),
    }
}

/// Deletes a local session.
pub fn delete(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM local_sessions WHERE id = ?1", [id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open;

    fn input(folder: &str, name: &str, command: &str) -> LocalSessionInput {
        LocalSessionInput {
            folder: folder.into(),
            name: name.into(),
            command: command.into(),
        }
    }

    #[test]
    fn crud_orders_by_folder_then_creation() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open(&dir.path().join("t.db")).unwrap();

        let dev = create(&conn, &input("/projects/web", " dev ", " npm run dev\n")).unwrap();
        let shell = create(&conn, &input(" /projects/api ", "shell", "")).unwrap();
        let tests = create(&conn, &input("/projects/web", "tests", "npm test")).unwrap();
        assert_eq!(
            (dev.name.as_str(), dev.command.as_str()),
            ("dev", "npm run dev")
        );
        assert_eq!(
            (shell.folder.as_str(), shell.command.as_str()),
            ("/projects/api", "")
        );
        assert_eq!(
            list(&conn).unwrap(),
            vec![shell.clone(), dev.clone(), tests.clone()]
        );

        assert!(matches!(
            update(&conn, &dev.id, &input(" ", "dev", "")),
            Err(Error::Invalid(_))
        ));
        let moved = update(&conn, &dev.id, &input("/projects/api", "dev", "")).unwrap();
        assert_eq!(list(&conn).unwrap(), vec![moved, shell, tests.clone()]);

        delete(&conn, &tests.id).unwrap();
        assert!(matches!(get(&conn, &tests.id), Err(Error::NotFound)));
    }
}
