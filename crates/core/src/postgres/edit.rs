//! Row writes over a [`PgHandle`]. Each call is one transaction that commits only when every
//! statement touched exactly one row, picked by the table's row key (see
//! [`crate::mysql::sql::row_key`]). PostgreSQL has no `UPDATE … LIMIT 1`, so a statement that
//! matched none or more than one row rolls the whole write back.

use super::browse::structure_of;
use super::sql::{self, SYSTEM, Statement};
use super::{PgHandle, bind};
use crate::mysql::browse::{ColumnInfo, Structure};
use crate::mysql::edit::KEYLESS;
use crate::mysql::sql::{NOT_THE_KEY, expect_one, is_key};
use crate::{Error, Result};
use tokio_postgres::Client;

/// Adds one row; `None` is NULL and columns left out get their defaults.
pub async fn insert_row(
    h: &PgHandle,
    db: &str,
    schema: &str,
    table: &str,
    values: &[(String, Option<String>)],
) -> Result<()> {
    let mut client = h.client(db).await?;
    let (_, columns) = writable(&client, db, schema, table).await?;
    let insert = sql::insert(schema, table, &columns, values)?;
    write(&mut client, vec![insert]).await
}

/// Sets only the `changes` columns of the row whose key columns hold these values.
pub async fn update_row(
    h: &PgHandle,
    db: &str,
    schema: &str,
    table: &str,
    key: &[(String, String)],
    changes: &[(String, Option<String>)],
) -> Result<()> {
    let mut client = h.client(db).await?;
    let (wanted, columns) = writable(&client, db, schema, table).await?;
    check(&wanted, key)?;
    let update = sql::update(schema, table, &columns, key, changes)?;
    write(&mut client, vec![update]).await
}

/// Deletes the rows with these keys: all of them, or none when any one is gone.
pub async fn delete_rows(
    h: &PgHandle,
    db: &str,
    schema: &str,
    table: &str,
    keys: &[Vec<(String, String)>],
) -> Result<()> {
    let mut client = h.client(db).await?;
    let (wanted, columns) = writable(&client, db, schema, table).await?;
    let mut deletes = Vec::new();
    for key in keys {
        check(&wanted, key)?;
        deletes.push(sql::delete(schema, table, &columns, key)?);
    }
    write(&mut client, deletes).await
}

/// The table's row key and columns; PostgreSQL's own databases and schemas, and tables without a
/// key, are refused.
async fn writable(
    client: &Client,
    db: &str,
    schema: &str,
    table: &str,
) -> Result<(Vec<String>, Vec<ColumnInfo>)> {
    if sql::is_system_database(db) || sql::is_system_schema(schema) {
        return Err(Error::Invalid(SYSTEM));
    }
    let Structure { columns, key, .. } = structure_of(client, db, schema, table).await?;
    Ok((key.ok_or(Error::Invalid(KEYLESS))?, columns))
}

fn check(wanted: &[String], key: &[(String, String)]) -> Result<()> {
    match is_key(wanted, key) {
        true => Ok(()),
        false => Err(Error::Invalid(NOT_THE_KEY)),
    }
}

/// Runs the statements in one transaction and rolls back unless each touched exactly one row.
async fn write(client: &mut Client, statements: Vec<Statement>) -> Result<()> {
    let tx = client.transaction().await?;
    let done = async {
        for (sql, params) in &statements {
            expect_one(tx.execute(sql.as_str(), &bind(params)).await?)?;
        }
        Ok::<_, Error>(())
    }
    .await;
    if let Err(e) = done {
        let _ = tx.rollback().await;
        return Err(e);
    }
    tx.commit().await?;
    Ok(())
}
