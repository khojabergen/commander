//! Row writes over a [`DbHandle`]. Each call is one transaction that commits only when every
//! statement touched exactly one row, picked by the table's row key (see [`sql::row_key`]).
//! Deletes first check that every row is still there, so a stale page deletes nothing, also on a
//! table without transactions (MyISAM), where only a row removed in between those two steps
//! could leave the rows deleted before it gone.

use super::browse::{self, ColumnInfo};
use super::{DbHandle, sql};
use crate::{Error, Result};
use mysql_async::prelude::Queryable;
use mysql_async::{Row, TxOpts, Value};

pub(crate) const KEYLESS: &str =
    "this table has no primary or unique key, so its rows can't be edited safely";
const BIT_RANGE: &str = "a BIT column takes a whole number that fits in its bits, such as 0 or 1";

type Statement = (String, Vec<Value>);

/// Adds one row; `None` is NULL and columns left out get their defaults.
pub async fn insert_row(
    h: &DbHandle,
    db: &str,
    table: &str,
    values: &[(String, Option<String>)],
) -> Result<()> {
    let (_, columns) = writable(h, db, table).await?;
    let (sql, mut params) = sql::insert(db, table, values)?;
    bits(&columns, values, &mut params)?;
    write(h, vec![], vec![(sql, params)]).await
}

/// Sets only the `changes` columns of the row whose key columns hold these values.
pub async fn update_row(
    h: &DbHandle,
    db: &str,
    table: &str,
    key: &[(String, String)],
    changes: &[(String, Option<String>)],
) -> Result<()> {
    let (wanted, columns) = writable(h, db, table).await?;
    check(&wanted, key)?;
    let (sql, mut params) = sql::update(db, table, key, changes)?;
    bits(&columns, changes, &mut params)?;
    write(h, vec![], vec![(sql, params)]).await
}

/// Deletes the rows with these keys: all of them, or none when any one is gone.
pub async fn delete_rows(
    h: &DbHandle,
    db: &str,
    table: &str,
    keys: &[Vec<(String, String)>],
) -> Result<()> {
    let (wanted, _) = writable(h, db, table).await?;
    let (mut found, mut deletes) = (Vec::new(), Vec::new());
    for key in keys {
        check(&wanted, key)?;
        found.push(sql::select_row(db, table, &wanted, key)?);
        deletes.push(sql::delete(db, table, key)?);
    }
    write(h, found, deletes).await
}

/// The table's row key and columns; MySQL's own databases and tables without a key are refused.
async fn writable(h: &DbHandle, db: &str, table: &str) -> Result<(Vec<String>, Vec<ColumnInfo>)> {
    if sql::is_system(db) {
        return Err(Error::Invalid(sql::SYSTEM));
    }
    let browse::Structure { columns, key, .. } = browse::structure(h, db, table).await?;
    Ok((key.ok_or(Error::Invalid(KEYLESS))?, columns))
}

fn check(wanted: &[String], key: &[(String, String)]) -> Result<()> {
    match sql::is_key(wanted, key) {
        true => Ok(()),
        false => Err(Error::Invalid(sql::NOT_THE_KEY)),
    }
}

/// Binds the values of BIT columns as numbers, since MySQL stores the bytes of a text bound to
/// BIT. `params` starts with one parameter per value, as [`sql::insert`] and [`sql::update`] make.
fn bits(
    columns: &[ColumnInfo],
    values: &[(String, Option<String>)],
    params: &mut [Value],
) -> Result<()> {
    for ((name, value), param) in values.iter().zip(params.iter_mut()) {
        let bit = columns
            .iter()
            .find(|c| &c.name == name && c.data_type == "bit");
        if let (Some(column), Some(text)) = (bit, value) {
            *param = bit_value(&column.column_type, text)?;
        }
    }
    Ok(())
}

/// The decimal number in `text`, as the grid shows a BIT value, if it fits a `bit(n)` column.
fn bit_value(column_type: &str, text: &str) -> Result<Value> {
    let width: u32 = column_type
        .split_once('(')
        .and_then(|(_, rest)| rest.split_once(')'))
        .and_then(|(width, _)| width.trim().parse().ok())
        .unwrap_or(1);
    let n: u64 = text.trim().parse().map_err(|_| Error::Invalid(BIT_RANGE))?;
    match width >= 64 || n >> width == 0 {
        true => Ok(Value::UInt(n)),
        false => Err(Error::Invalid(BIT_RANGE)),
    }
}

/// Runs the statements in one transaction once each of `checks` found its row, and rolls back
/// unless every statement touched exactly one row.
async fn write(h: &DbHandle, checks: Vec<Statement>, statements: Vec<Statement>) -> Result<()> {
    let mut conn = h.pool().get_conn().await?;
    let mut tx = conn.start_transaction(TxOpts::default()).await?;
    let done = async {
        for (sql, params) in checks {
            let found: Option<Row> = tx.exec_first(sql, params).await?;
            if found.is_none() {
                sql::expect_one(0)?;
            }
        }
        for (sql, params) in statements {
            tx.exec_drop(sql, params).await?;
            sql::expect_one(tx.affected_rows())?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bit_values_are_numbers_that_fit() {
        assert_eq!(bit_value("bit(8)", "5").unwrap(), Value::UInt(5));
        assert_eq!(bit_value("bit(8)", " 255 ").unwrap(), Value::UInt(255));
        assert_eq!(bit_value("bit(1)", "1").unwrap(), Value::UInt(1));
        assert_eq!(
            bit_value("bit(64)", "18446744073709551615").unwrap(),
            Value::UInt(u64::MAX)
        );
        let invalid = |column_type: &str, text: &str| {
            matches!(bit_value(column_type, text), Err(Error::Invalid(_)))
        };
        assert!(invalid("bit(8)", "256"));
        assert!(invalid("bit(1)", "2"));
        assert!(invalid("bit(8)", "x"));
        assert!(invalid("bit(8)", "-1"));
        assert!(invalid("bit(8)", ""));
        assert!(invalid("bit(8)", "b'101'"));
    }
}
