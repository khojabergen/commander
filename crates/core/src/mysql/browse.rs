//! Read-only browsing over a [`DbHandle`]: databases, tables, structure and pages of rows. Names
//! come from `information_schema`, matched with bound parameters, so an account sees only what it
//! may.

use super::sql::{self, RowsQuery};
use super::{DbHandle, Flavor};
use crate::{Error, Result};
use mysql_async::prelude::{FromRow, Queryable};
use mysql_async::{Params, Row, Value};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// Characters of a text cell the grid gets; [`row`] gives all of them.
const CUT: usize = 1000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DatabaseInfo {
    pub name: String,
    /// One of MySQL's own databases; see [`sql::is_system`].
    pub system: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TableInfo {
    /// PostgreSQL's schema; `None` for MySQL.
    pub schema: Option<String>,
    pub name: String,
    pub view: bool,
    /// `information_schema`'s estimate, `None` for views.
    pub rows_estimate: Option<u64>,
    pub engine: Option<String>,
    pub collation: Option<String>,
    /// Data and indexes.
    pub size_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ColumnInfo {
    pub name: String,
    /// Full type as declared, such as `varchar(255)` or `int unsigned`.
    pub column_type: String,
    /// Bare type such as `varchar`.
    pub data_type: String,
    pub nullable: bool,
    /// As `information_schema` reports it.
    pub default: Option<String>,
    pub extra: String,
    pub comment: String,
    pub collation: Option<String>,
    /// A virtual or stored generated column, which cannot be written.
    pub generated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IndexInfo {
    pub name: String,
    pub unique: bool,
    /// In key order; an expression part (MySQL 8 functional index) is an empty name.
    pub columns: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ForeignKey {
    pub name: String,
    /// In key order, each matched by the one at the same place in `ref_columns`.
    pub columns: Vec<String>,
    pub ref_db: String,
    /// PostgreSQL's schema of the referenced table; `None` for MySQL.
    pub ref_schema: Option<String>,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Structure {
    pub columns: Vec<ColumnInfo>,
    /// The primary key first.
    pub indexes: Vec<IndexInfo>,
    /// See [`sql::row_key`].
    pub key: Option<Vec<String>>,
    pub foreign_keys: Vec<ForeignKey>,
}

/// A value as the grid shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Cell {
    Null,
    Text {
        text: String,
        truncated: bool,
    },
    /// Bytes of a binary or BLOB column, shown by size only.
    Binary {
        len: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RowsPage {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
    /// Rows matching the filters, or the estimate when `estimated`.
    pub total: u64,
    pub estimated: bool,
    /// By column of a one-column foreign key, then by value on this page: a few words of the
    /// row it points to. See [`sql::label_column`].
    pub labels: BTreeMap<String, BTreeMap<String, String>>,
}

/// Every database the account can see, by name.
pub async fn databases(h: &DbHandle) -> Result<Vec<DatabaseInfo>> {
    let names: Vec<String> = fetch(
        h,
        "SELECT SCHEMA_NAME FROM information_schema.SCHEMATA ORDER BY SCHEMA_NAME",
        (),
    )
    .await?;
    let info = |name: String| DatabaseInfo {
        system: sql::is_system(&name),
        name,
    };
    Ok(names.into_iter().map(info).collect())
}

/// Every collation the server knows, by name.
pub async fn collations(h: &DbHandle) -> Result<Vec<String>> {
    let sql = "SELECT COLLATION_NAME FROM information_schema.COLLATIONS ORDER BY COLLATION_NAME";
    fetch(h, sql, ()).await
}

/// The tables and views of `db`, by name.
pub async fn tables(h: &DbHandle, db: &str) -> Result<Vec<TableInfo>> {
    type Fields = (
        String,
        String,
        Option<u64>,
        Option<String>,
        Option<String>,
        Option<u64>,
    );
    let rows: Vec<Fields> = fetch(
        h,
        "SELECT TABLE_NAME, TABLE_TYPE, TABLE_ROWS, ENGINE, TABLE_COLLATION,
             DATA_LENGTH + INDEX_LENGTH
         FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME",
        (db,),
    )
    .await?;
    let info = |(name, kind, rows_estimate, engine, collation, size_bytes): Fields| TableInfo {
        schema: None,
        name,
        view: kind.contains("VIEW"),
        rows_estimate,
        engine,
        collation,
        size_bytes,
    };
    Ok(rows.into_iter().map(info).collect())
}

/// Columns, indexes and the row key of a table.
pub async fn structure(h: &DbHandle, db: &str, table: &str) -> Result<Structure> {
    let columns = columns(h, db, table).await?;
    let rows: Vec<(String, u64, String)> = fetch(
        h,
        "SELECT INDEX_NAME, NON_UNIQUE, COALESCE(COLUMN_NAME, '')
         FROM information_schema.STATISTICS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?
         ORDER BY INDEX_NAME = 'PRIMARY' DESC, INDEX_NAME, SEQ_IN_INDEX",
        (db, table),
    )
    .await?;
    let mut indexes: Vec<IndexInfo> = Vec::new();
    for (name, non_unique, column) in rows {
        match indexes.last_mut() {
            Some(index) if index.name == name => index.columns.push(column),
            _ => indexes.push(IndexInfo {
                name,
                unique: non_unique == 0,
                columns: vec![column],
            }),
        }
    }
    let key = sql::row_key(&columns, &indexes);
    let foreign_keys = foreign_keys(h, db, table).await?;
    Ok(Structure {
        columns,
        indexes,
        key,
        foreign_keys,
    })
}

async fn foreign_keys(h: &DbHandle, db: &str, table: &str) -> Result<Vec<ForeignKey>> {
    let rows: Vec<(String, String, String, String, String)> = fetch(
        h,
        "SELECT CONSTRAINT_NAME, COLUMN_NAME, REFERENCED_TABLE_SCHEMA, REFERENCED_TABLE_NAME,
             REFERENCED_COLUMN_NAME
         FROM information_schema.KEY_COLUMN_USAGE
         WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? AND REFERENCED_TABLE_NAME IS NOT NULL
         ORDER BY CONSTRAINT_NAME, ORDINAL_POSITION",
        (db, table),
    )
    .await?;
    let mut keys: Vec<ForeignKey> = Vec::new();
    for (name, column, ref_db, ref_table, ref_column) in rows {
        match keys.last_mut() {
            Some(key) if key.name == name => {
                key.columns.push(column);
                key.ref_columns.push(ref_column);
            }
            _ => keys.push(ForeignKey {
                name,
                columns: vec![column],
                ref_db,
                ref_schema: None,
                ref_table,
                ref_columns: vec![ref_column],
            }),
        }
    }
    Ok(keys)
}

/// [`RowsPage::labels`] for these rows. A key whose table can't be read is left out, so the page
/// still shows.
async fn labels(
    h: &DbHandle,
    names: &[String],
    rows: &[Vec<Cell>],
    keys: &[ForeignKey],
) -> BTreeMap<String, BTreeMap<String, String>> {
    let mut labels = BTreeMap::new();
    for key in keys {
        let ([column], [target]) = (key.columns.as_slice(), key.ref_columns.as_slice()) else {
            continue;
        };
        let Some(at) = names.iter().position(|name| name == column) else {
            continue;
        };
        let values: BTreeSet<&str> = rows
            .iter()
            .filter_map(|row| match &row[at] {
                Cell::Text {
                    text,
                    truncated: false,
                } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        if values.is_empty() || labels.contains_key(column) {
            continue;
        }
        if let Ok(found) = labels_of(h, key, target, &values).await
            && !found.is_empty()
        {
            labels.insert(column.clone(), found);
        }
    }
    labels
}

/// The label of each row of `key`'s table whose `target` column holds one of `values`.
async fn labels_of(
    h: &DbHandle,
    key: &ForeignKey,
    target: &str,
    values: &BTreeSet<&str>,
) -> Result<BTreeMap<String, String>> {
    let columns = columns(h, &key.ref_db, &key.ref_table).await?;
    let (Some(target), Some(label)) = (
        columns.iter().find(|c| c.name == target),
        sql::label_column(&columns, target),
    ) else {
        return Ok(BTreeMap::new());
    };
    let values: Vec<&str> = values.iter().copied().collect();
    let (select, params) = sql::select_labels(
        &key.ref_db,
        &key.ref_table,
        &target.name,
        &label.name,
        &values,
    );
    let found: Vec<Row> = fetch(h, &select, params).await?;
    let mut labels = BTreeMap::new();
    for row in found {
        let mut values = row.unwrap().into_iter();
        let (Some(value), Some(label_value)) = (values.next(), values.next()) else {
            continue;
        };
        let value = to_cell(value, &target.data_type, None);
        let shown = to_cell(label_value, &label.data_type, Some(sql::LABEL));
        if let (Cell::Text { text: value, .. }, Cell::Text { text, truncated }) = (value, shown) {
            let text = if truncated {
                format!("{text}…")
            } else {
                text
            };
            labels.insert(value, text);
        }
    }
    Ok(labels)
}

/// One page of rows, text cut at 1000 characters, in row key order unless sorted, with the
/// total: counted, or estimated for a large unfiltered table.
pub async fn rows(h: &DbHandle, db: &str, table: &str, q: &RowsQuery) -> Result<RowsPage> {
    let Structure {
        columns,
        key,
        foreign_keys,
        ..
    } = structure(h, db, table).await?;
    let names: Vec<String> = columns.iter().map(|c| c.name.clone()).collect();
    let (select, params) = sql::select_page(db, table, &names, key.as_deref(), q)?;
    let found: Vec<Row> = fetch(h, &select, params).await?;
    let rows: Vec<Vec<Cell>> = found
        .into_iter()
        .map(|row| cells(row, &columns, Some(CUT)))
        .collect();
    let labels = labels(h, &names, &rows, &foreign_keys).await;

    let filtered = !q.filters.is_empty();
    let estimate = match filtered {
        true => None,
        false => {
            let estimate: Vec<Option<u64>> = fetch(
                h,
                "SELECT TABLE_ROWS FROM information_schema.TABLES
                 WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?",
                (db, table),
            )
            .await?;
            estimate.into_iter().next().flatten()
        }
    };
    let estimated = sql::use_estimate(filtered, estimate);
    let total = match (estimated, estimate) {
        (true, Some(estimate)) => estimate,
        _ => {
            let (count, params) = sql::count(db, table, &names, q)?;
            let counted: Vec<u64> = fetch(h, &count, params).await?;
            counted.into_iter().next().unwrap_or(0)
        }
    };
    Ok(RowsPage {
        columns: names,
        rows,
        total,
        estimated,
        labels,
    })
}

/// Every column of the row whose key columns hold these values, nothing cut. The key must be
/// exactly the table's row key.
pub async fn row(
    h: &DbHandle,
    db: &str,
    table: &str,
    key: &[(String, String)],
) -> Result<Vec<(String, Cell)>> {
    let structure = structure(h, db, table).await?;
    let wanted = structure.key.as_deref().ok_or(Error::Invalid(
        "this table has no primary or unique key, so a single row can't be picked",
    ))?;
    if !sql::is_key(wanted, key) {
        return Err(Error::Invalid(sql::NOT_THE_KEY));
    }
    let names: Vec<String> = structure.columns.iter().map(|c| c.name.clone()).collect();
    let (select, params) = sql::select_row(db, table, &names, key)?;
    let found: Vec<Row> = fetch(h, &select, params).await?;
    let row = found
        .into_iter()
        .next()
        .ok_or(Error::Invalid("this row no longer exists"))?;
    Ok(names
        .into_iter()
        .zip(cells(row, &structure.columns, None))
        .collect())
}

async fn columns(h: &DbHandle, db: &str, table: &str) -> Result<Vec<ColumnInfo>> {
    type Fields = (
        String,
        String,
        String,
        String,
        Option<String>,
        String,
        String,
        Option<String>,
    );
    let rows: Vec<Fields> = fetch(
        h,
        "SELECT COLUMN_NAME, COLUMN_TYPE, DATA_TYPE, IS_NULLABLE, COLUMN_DEFAULT, EXTRA,
             COLUMN_COMMENT, COLLATION_NAME
         FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?
         ORDER BY ORDINAL_POSITION",
        (db, table),
    )
    .await?;
    let flavor = h.server().flavor;
    let info = |fields: Fields| {
        let (name, column_type, data_type, nullable, default, extra, comment, collation) = fields;
        let (default, expression) = column_default(default, flavor);
        // Marked the way MySQL marks one, so the column form opens it read-only.
        let extra = match (expression, extra.is_empty()) {
            (false, _) => extra,
            (true, true) => "DEFAULT_GENERATED".into(),
            (true, false) => format!("{extra} DEFAULT_GENERATED"),
        };
        // MySQL marks expression defaults DEFAULT_GENERATED; only these two are generated columns.
        let generated = ["VIRTUAL GENERATED", "STORED GENERATED"]
            .iter()
            .any(|kind| extra.to_ascii_uppercase().contains(kind));
        ColumnInfo {
            name,
            column_type,
            data_type: data_type.to_ascii_lowercase(),
            nullable: nullable == "YES",
            default,
            extra,
            comment,
            collation,
            generated,
        }
    };
    Ok(rows.into_iter().map(info).collect())
}

/// `COLUMN_DEFAULT` the way MySQL reports it (the literal itself, `None` for no default), and
/// whether it is an expression. MariaDB 10.2.7+ puts literals in quotes, reports no default as
/// `NULL` and leaves expressions such as `uuid()` unquoted, next to numbers and
/// `current_timestamp()`.
fn column_default(default: Option<String>, flavor: Flavor) -> (Option<String>, bool) {
    let Some(default) = default else {
        return (None, false);
    };
    if flavor == Flavor::Mysql {
        return (Some(default), false);
    }
    if default == "NULL" {
        return (None, false);
    }
    let literal = default
        .strip_prefix('\'')
        .and_then(|d| d.strip_suffix('\''));
    if let Some(literal) = literal {
        return (
            Some(literal.replace("''", "'").replace("\\\\", "\\")),
            false,
        );
    }
    let number = default.parse::<f64>().is_ok()
        && default
            .bytes()
            .all(|b| b.is_ascii_digit() || b"+-.eE".contains(&b));
    let now = default
        .to_ascii_lowercase()
        .starts_with("current_timestamp");
    let expression = !number && !now;
    (Some(default), expression)
}

/// Runs a prepared statement and converts each row, failing instead of panicking on a value of
/// an unexpected type.
async fn fetch<T: FromRow>(
    h: &DbHandle,
    sql: &str,
    params: impl Into<Params> + Send,
) -> Result<Vec<T>> {
    let mut conn = h.pool().get_conn().await?;
    let rows: Vec<Row> = conn.exec(sql, params).await?;
    rows.into_iter()
        .map(|row| {
            mysql_async::from_row_opt(row)
                .map_err(|_| Error::Mysql("MySQL sent a value of an unexpected type".into()))
        })
        .collect()
}

// shortcut: whole values come over the wire and are cut here, so a page of big BLOBs is slow;
// select LEFT()/LENGTH() per column if that shows up.
fn cells(row: Row, columns: &[ColumnInfo], cut: Option<usize>) -> Vec<Cell> {
    let values = row.unwrap();
    let cell = |(value, column): (Value, &ColumnInfo)| to_cell(value, &column.data_type, cut);
    values.into_iter().zip(columns).map(cell).collect()
}

/// A value in the text MySQL's own client would print for it.
fn to_cell(value: Value, data_type: &str, cut: Option<usize>) -> Cell {
    let fraction = |micros: u32| match micros {
        0 => String::new(),
        micros => format!(".{micros:06}"),
    };
    let text = match value {
        Value::NULL => return Cell::Null,
        Value::Bytes(bytes) if sql::is_binary(data_type) => {
            return Cell::Binary {
                len: bytes.len() as u64,
            };
        }
        Value::Bytes(bytes) if data_type == "bit" => bytes
            .iter()
            .fold(0u64, |n, byte| (n << 8) | u64::from(*byte))
            .to_string(),
        Value::Bytes(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Value::Int(n) => n.to_string(),
        Value::UInt(n) => n.to_string(),
        Value::Float(n) => n.to_string(),
        Value::Double(n) => n.to_string(),
        Value::Date(y, m, d, ..) if data_type == "date" => format!("{y:04}-{m:02}-{d:02}"),
        Value::Date(y, m, d, h, i, s, micros) => {
            format!(
                "{y:04}-{m:02}-{d:02} {h:02}:{i:02}:{s:02}{}",
                fraction(micros)
            )
        }
        Value::Time(negative, days, h, i, s, micros) => {
            let sign = if negative { "-" } else { "" };
            let hours = days * 24 + u32::from(h);
            format!("{sign}{hours:02}:{i:02}:{s:02}{}", fraction(micros))
        }
    };
    match cut {
        Some(limit) if text.chars().count() > limit => Cell::Text {
            text: text.chars().take(limit).collect(),
            truncated: true,
        },
        _ => Cell::Text {
            text,
            truncated: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_show_values_like_mysql() {
        let text = |value, data_type| to_cell(value, data_type, Some(5));
        assert_eq!(text(Value::NULL, "varchar"), Cell::Null);
        assert_eq!(
            text(Value::from(vec![0u8, 1, 2]), "blob"),
            Cell::Binary { len: 3 }
        );
        assert_eq!(
            text(Value::from("абвгдеж"), "text"),
            Cell::Text {
                text: "абвгд".into(),
                truncated: true
            }
        );
        let shown = |value, data_type| match to_cell(value, data_type, None) {
            Cell::Text { text, .. } => text,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            shown(Value::Date(2024, 1, 2, 0, 0, 0, 0), "date"),
            "2024-01-02"
        );
        assert_eq!(
            shown(Value::Date(2024, 1, 2, 3, 4, 5, 60), "datetime"),
            "2024-01-02 03:04:05.000060"
        );
        assert_eq!(shown(Value::Time(true, 1, 2, 3, 4, 0), "time"), "-26:03:04");
        assert_eq!(shown(Value::from(vec![1u8, 0]), "bit"), "256");
    }

    #[test]
    fn mariadb_defaults_read_like_mysql() {
        let maria = |default: &str| {
            let (default, expression) = column_default(Some(default.into()), Flavor::Mariadb);
            (default.unwrap_or_else(|| "(none)".into()), expression)
        };
        let literal = |default: &str| (default.to_string(), false);
        assert_eq!(maria("'abc'"), literal("abc"));
        assert_eq!(maria("'it''s'"), literal("it's"));
        assert_eq!(maria(r"'a\\b'"), literal(r"a\b"));
        assert_eq!(maria("''"), literal(""));
        assert_eq!(maria("NULL"), literal("(none)"));
        assert_eq!(maria("0"), literal("0"));
        assert_eq!(maria("-1.5"), literal("-1.5"));
        assert_eq!(maria("current_timestamp()"), literal("current_timestamp()"));
        assert_eq!(maria("uuid()"), ("uuid()".to_string(), true));
        assert_eq!(maria("nextval(`s`)"), ("nextval(`s`)".to_string(), true));
        assert_eq!(column_default(None, Flavor::Mariadb), (None, false));
        let mysql = column_default(Some("'q'".into()), Flavor::Mysql);
        assert_eq!(mysql, (Some("'q'".into()), false));
    }
}
