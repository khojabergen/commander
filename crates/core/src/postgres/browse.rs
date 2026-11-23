//! Read-only browsing over a [`PgHandle`]: databases, tables by schema, structure and pages of
//! rows, with the same types as MySQL's. Names come from `pg_catalog`, matched with bound
//! parameters; every value is read as PostgreSQL's own text output, so the grid shows what `psql`
//! shows.

use super::sql::{self, CUT, Statement};
use super::{PgHandle, bind};
use crate::mysql::browse::{
    Cell, ColumnInfo, DatabaseInfo, ForeignKey, IndexInfo, RowsPage, Structure, TableInfo,
};
use crate::mysql::sql::{
    LABEL, NOT_THE_KEY, RowsQuery, is_key, label_column, row_key, use_estimate,
};
use crate::{Error, Result};
use std::collections::{BTreeMap, BTreeSet};
use tokio_postgres::{Client, Row};

/// Every database that takes connections and the account may connect to, by name; the
/// templates are marked system.
pub async fn databases(h: &PgHandle) -> Result<Vec<DatabaseInfo>> {
    let client = h.client(h.login_database()).await?;
    let rows = client
        .query(
            "SELECT datname::text FROM pg_database
             WHERE datallowconn AND has_database_privilege(oid, 'CONNECT') ORDER BY datname",
            &[],
        )
        .await?;
    rows.iter()
        .map(|row| {
            let name: String = row.try_get(0)?;
            Ok(DatabaseInfo {
                system: sql::is_system_database(&name),
                name,
            })
        })
        .collect()
}

/// The tables and views of `db` the account has any right on, by schema and name. PostgreSQL's
/// own schemas are left out.
pub async fn tables(h: &PgHandle, db: &str) -> Result<Vec<TableInfo>> {
    let client = h.client(db).await?;
    let rows = client
        .query(
            "SELECT n.nspname::text, c.relname::text, c.relkind::text, c.reltuples::float8,
                 pg_total_relation_size(c.oid)
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
             WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f')
                 AND n.nspname <> 'information_schema' AND n.nspname !~ '^pg_'
                 AND has_schema_privilege(n.oid, 'USAGE')
                 AND has_table_privilege(c.oid,
                     'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER')
             ORDER BY n.nspname, c.relname",
            &[],
        )
        .await?;
    rows.iter()
        .map(|row| {
            let kind: String = row.try_get(2)?;
            let view = kind == "v" || kind == "m";
            let size: i64 = row.try_get(4)?;
            Ok(TableInfo {
                schema: Some(row.try_get(0)?),
                name: row.try_get(1)?,
                view,
                rows_estimate: estimate(row.try_get(3)?).filter(|_| !view),
                engine: None,
                collation: None,
                size_bytes: u64::try_from(size).ok().filter(|_| !view),
            })
        })
        .collect()
}

/// Columns, indexes, foreign keys and the row key of a table.
pub async fn structure(h: &PgHandle, db: &str, schema: &str, table: &str) -> Result<Structure> {
    structure_of(&*h.client(db).await?, db, schema, table).await
}

/// One page of rows, text cut at 1000 characters, in row key order unless sorted, with the
/// total: counted, or estimated for a large unfiltered table.
pub async fn rows(
    h: &PgHandle,
    db: &str,
    schema: &str,
    table: &str,
    q: &RowsQuery,
) -> Result<RowsPage> {
    let client = h.client(db).await?;
    let Structure {
        columns,
        key,
        foreign_keys,
        ..
    } = structure_of(&client, db, schema, table).await?;
    let select = sql::select_page(schema, table, &columns, key.as_deref(), q)?;
    let rows = query(&client, &select)
        .await?
        .iter()
        .map(|row| cells(row, &columns, Some(CUT)))
        .collect::<Result<Vec<_>>>()?;
    let names: Vec<String> = columns.iter().map(|c| c.name.clone()).collect();
    let labels = labels(&client, &names, &rows, &foreign_keys).await;

    let filtered = !q.filters.is_empty();
    let estimate = match filtered {
        true => None,
        false => {
            let found = client
                .query(
                    "SELECT c.reltuples::float8 FROM pg_class c
                     JOIN pg_namespace n ON n.oid = c.relnamespace
                     WHERE n.nspname = $1 AND c.relname = $2",
                    &[&schema, &table],
                )
                .await?;
            match found.first() {
                Some(row) => estimate(row.try_get(0)?),
                None => None,
            }
        }
    };
    let estimated = use_estimate(filtered, estimate);
    let total = match (estimated, estimate) {
        (true, Some(estimate)) => estimate,
        _ => {
            let count = sql::count(schema, table, &columns, q)?;
            let counted: i64 = query(&client, &count).await?[0].try_get(0)?;
            u64::try_from(counted).unwrap_or(0)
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
    h: &PgHandle,
    db: &str,
    schema: &str,
    table: &str,
    key: &[(String, String)],
) -> Result<Vec<(String, Cell)>> {
    let client = h.client(db).await?;
    let structure = structure_of(&client, db, schema, table).await?;
    let wanted = structure.key.as_deref().ok_or(Error::Invalid(
        "this table has no primary or unique key, so a single row can't be picked",
    ))?;
    if !is_key(wanted, key) {
        return Err(Error::Invalid(NOT_THE_KEY));
    }
    let select = sql::select_row(schema, table, &structure.columns, key)?;
    let found = query(&client, &select).await?;
    let row = found
        .first()
        .ok_or(Error::Invalid("this row no longer exists"))?;
    let cells = cells(row, &structure.columns, None)?;
    let names = structure.columns.into_iter().map(|c| c.name);
    Ok(names.zip(cells).collect())
}

pub(crate) async fn structure_of(
    client: &Client,
    db: &str,
    schema: &str,
    table: &str,
) -> Result<Structure> {
    let columns = columns(client, schema, table).await?;
    let found = client
        .query(
            "SELECT i.relname::text, x.indisunique AND x.indpred IS NULL AND x.indisvalid,
                 COALESCE(a.attname::text, '')
             FROM pg_index x
             JOIN pg_class i ON i.oid = x.indexrelid
             JOIN pg_class c ON c.oid = x.indrelid
             JOIN pg_namespace n ON n.oid = c.relnamespace
             CROSS JOIN LATERAL unnest((x.indkey::int2[])[0:x.indnkeyatts - 1])
                 WITH ORDINALITY AS k(attnum, ord)
             LEFT JOIN pg_attribute a ON a.attrelid = x.indrelid AND a.attnum = k.attnum
             WHERE n.nspname = $1 AND c.relname = $2
             ORDER BY x.indisprimary DESC, i.relname, k.ord",
            &[&schema, &table],
        )
        .await?;
    let mut indexes: Vec<IndexInfo> = Vec::new();
    for row in &found {
        let (name, unique, column): (String, bool, String) =
            (row.try_get(0)?, row.try_get(1)?, row.try_get(2)?);
        match indexes.last_mut() {
            Some(index) if index.name == name => index.columns.push(column),
            _ => indexes.push(IndexInfo {
                name,
                unique,
                columns: vec![column],
            }),
        }
    }
    let key = row_key(&columns, &indexes);
    let foreign_keys = foreign_keys(client, db, schema, table).await?;
    Ok(Structure {
        columns,
        indexes,
        key,
        foreign_keys,
    })
}

async fn foreign_keys(
    client: &Client,
    db: &str,
    schema: &str,
    table: &str,
) -> Result<Vec<ForeignKey>> {
    let found = client
        .query(
            "SELECT k.conname::text, a.attname::text, rn.nspname::text, rc.relname::text,
                 ra.attname::text
             FROM pg_constraint k
             JOIN pg_class c ON c.oid = k.conrelid
             JOIN pg_namespace n ON n.oid = c.relnamespace
             JOIN pg_class rc ON rc.oid = k.confrelid
             JOIN pg_namespace rn ON rn.oid = rc.relnamespace
             CROSS JOIN LATERAL unnest(k.conkey, k.confkey) WITH ORDINALITY AS u(col, ref, ord)
             JOIN pg_attribute a ON a.attrelid = k.conrelid AND a.attnum = u.col
             JOIN pg_attribute ra ON ra.attrelid = k.confrelid AND ra.attnum = u.ref
             WHERE k.contype = 'f' AND n.nspname = $1 AND c.relname = $2
             ORDER BY k.conname, u.ord",
            &[&schema, &table],
        )
        .await?;
    let mut keys: Vec<ForeignKey> = Vec::new();
    for row in &found {
        let name: String = row.try_get(0)?;
        let (column, ref_column): (String, String) = (row.try_get(1)?, row.try_get(4)?);
        match keys.last_mut() {
            Some(key) if key.name == name => {
                key.columns.push(column);
                key.ref_columns.push(ref_column);
            }
            _ => keys.push(ForeignKey {
                name,
                columns: vec![column],
                ref_db: db.into(),
                ref_schema: Some(row.try_get(2)?),
                ref_table: row.try_get(3)?,
                ref_columns: vec![ref_column],
            }),
        }
    }
    Ok(keys)
}

/// [`RowsPage::labels`] for these rows. A key whose table can't be read is left out, so the page
/// still shows.
async fn labels(
    client: &Client,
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
        if let Ok(found) = labels_of(client, key, target, &values).await
            && !found.is_empty()
        {
            labels.insert(column.clone(), found);
        }
    }
    labels
}

/// The label of each row of `key`'s table whose `target` column holds one of `values`.
async fn labels_of(
    client: &Client,
    key: &ForeignKey,
    target: &str,
    values: &BTreeSet<&str>,
) -> Result<BTreeMap<String, String>> {
    let schema = key.ref_schema.as_deref().unwrap_or("public");
    let columns = columns(client, schema, &key.ref_table).await?;
    let (Some(target), Some(label)) = (
        columns.iter().find(|c| c.name == target),
        label_column(&columns, target),
    ) else {
        return Ok(BTreeMap::new());
    };
    let values: Vec<&str> = values.iter().copied().collect();
    let select = sql::select_labels(schema, &key.ref_table, target, &label.name, &values);
    let mut labels = BTreeMap::new();
    for row in query(client, &select).await? {
        let (Some(value), Some(text)) = (row.try_get(0)?, row.try_get::<_, Option<String>>(1)?)
        else {
            continue;
        };
        let text = match cut(text, Some(LABEL)) {
            Cell::Text {
                text,
                truncated: true,
            } => format!("{text}…"),
            Cell::Text { text, .. } => text,
            _ => continue,
        };
        labels.insert(value, text);
    }
    Ok(labels)
}

async fn columns(client: &Client, schema: &str, table: &str) -> Result<Vec<ColumnInfo>> {
    let found = client
        .query(
            "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod),
                 format_type(a.atttypid, -1), NOT a.attnotnull, pg_get_expr(d.adbin, d.adrelid),
                 a.attidentity::text, a.attgenerated::text, col_description(a.attrelid, a.attnum)
             FROM pg_attribute a
             JOIN pg_class c ON c.oid = a.attrelid
             JOIN pg_namespace n ON n.oid = c.relnamespace
             LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
             WHERE n.nspname = $1 AND c.relname = $2 AND a.attnum > 0 AND NOT a.attisdropped
             ORDER BY a.attnum",
            &[&schema, &table],
        )
        .await?;
    found
        .iter()
        .map(|row| {
            let identity: String = row.try_get(5)?;
            let generated: String = row.try_get(6)?;
            let extra = match (identity.as_str(), generated.as_str()) {
                ("d", _) => "identity",
                ("a", _) => "identity always",
                (_, "s") => "STORED GENERATED",
                (_, "v") => "VIRTUAL GENERATED",
                _ => "",
            };
            let default: Option<String> = row.try_get(4)?;
            Ok(ColumnInfo {
                name: row.try_get(0)?,
                column_type: row.try_get(1)?,
                data_type: row.try_get(2)?,
                nullable: row.try_get(3)?,
                default: default
                    .filter(|_| generated.is_empty())
                    .and_then(column_default),
                extra: extra.into(),
                comment: row.try_get::<_, Option<String>>(7)?.unwrap_or_default(),
                collation: None,
                generated: !generated.is_empty(),
            })
        })
        .collect()
}

/// A default as PostgreSQL prints it, the way the column form edits it: the text of a quoted
/// constant such as `'it''s'::text`, `None` for `NULL`, and anything else, such as `42`, `now()`
/// or `nextval('t_id_seq'::regclass)`, as printed.
fn column_default(printed: String) -> Option<String> {
    if printed == "NULL" || printed.starts_with("NULL::") {
        return None;
    }
    Some(quoted_constant(&printed).unwrap_or(printed))
}

/// The text of `'…'` or `'…'::type`, quotes inside doubled.
fn quoted_constant(printed: &str) -> Option<String> {
    let rest = printed.strip_prefix('\'')?;
    let mut text = String::new();
    let mut chars = rest.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if c != '\'' {
            text.push(c);
            continue;
        }
        if chars.next_if(|(_, next)| *next == '\'').is_some() {
            text.push('\'');
            continue;
        }
        let tail = &rest[at + 1..];
        let type_name = |t: &str| {
            t.chars()
                .all(|c| c.is_alphanumeric() || " _.\"()[],".contains(c))
        };
        let cast = tail.strip_prefix("::").is_some_and(type_name);
        return (tail.is_empty() || cast).then_some(text);
    }
    None
}

/// `reltuples`, which is -1 for a table never analyzed.
fn estimate(reltuples: f64) -> Option<u64> {
    (reltuples >= 0.0).then_some(reltuples.round() as u64)
}

async fn query(client: &Client, (sql, params): &Statement) -> Result<Vec<Row>> {
    Ok(client.query(sql.as_str(), &bind(params)).await?)
}

/// A row selected by [`sql`] as cells: each value is text, a `bytea` its size.
fn cells(row: &Row, columns: &[ColumnInfo], limit: Option<usize>) -> Result<Vec<Cell>> {
    let cell = |(at, column): (usize, &ColumnInfo)| {
        let value: Option<String> = row.try_get(at)?;
        Ok(match value {
            None => Cell::Null,
            Some(len) if column.data_type == "bytea" => Cell::Binary {
                len: len.parse().unwrap_or(0),
            },
            Some(text) => cut(text, limit),
        })
    };
    columns.iter().enumerate().map(cell).collect()
}

fn cut(text: String, limit: Option<usize>) -> Cell {
    match limit {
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
    fn defaults_read_as_the_form_edits_them() {
        let read = |printed: &str| column_default(printed.into());
        assert_eq!(read("'abc'::character varying").as_deref(), Some("abc"));
        assert_eq!(read("'it''s'::text").as_deref(), Some("it's"));
        assert_eq!(read("'{}'::text[]").as_deref(), Some("{}"));
        assert_eq!(read("'-1'::integer").as_deref(), Some("-1"));
        assert_eq!(read("''::text").as_deref(), Some(""));
        assert_eq!(read("42").as_deref(), Some("42"));
        assert_eq!(read("NULL::character varying"), None);
        let kept = [
            "now()",
            "nextval('t_id_seq'::regclass)",
            "('a'::text || 'b'::text)",
            "'a'::text || 'b'::text",
            "'x'::text COLLATE \"C\" || 'y'",
        ];
        for printed in kept {
            assert_eq!(read(printed).as_deref(), Some(printed), "{printed}");
        }
    }
}
