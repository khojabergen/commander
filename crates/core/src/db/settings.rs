//! Settings repo: key to JSON value.

use crate::Result;
use crate::model::Settings;
use rusqlite::{Connection, params};

/// All stored settings.
pub fn get_all(conn: &Connection) -> Result<Settings> {
    let mut stmt = conn.prepare("SELECT key, value_json FROM settings")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    rows.map(|row| {
        let (key, json) = row?;
        Ok((key, serde_json::from_str(&json)?))
    })
    .collect()
}

/// Inserts or replaces one setting.
pub fn set(conn: &Connection, key: &str, value: &serde_json::Value) -> Result<()> {
    conn.execute(
        "INSERT INTO settings (key, value_json) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value_json = excluded.value_json",
        params![key, value.to_string()],
    )?;
    Ok(())
}

/// Removes one setting.
pub fn delete(conn: &Connection, key: &str) -> Result<()> {
    conn.execute("DELETE FROM settings WHERE key = ?1", [key])?;
    Ok(())
}
