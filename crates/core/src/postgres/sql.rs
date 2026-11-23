//! PostgreSQL SQL text built without a server. Every value leaves as a text parameter cast to its
//! column's type, `CAST($n::text AS type)`, so PostgreSQL's own input rules decide; only
//! identifiers quoted here, type names PostgreSQL printed itself, and numbers we chose go into
//! the text.

use crate::mysql::browse::ColumnInfo;
use crate::mysql::sql::{Filter, FilterOp, LABEL, PAGE_SIZES, RowsQuery};
use crate::{Error, Result};

/// One statement and its parameters, each text or NULL.
pub type Statement = (String, Vec<Option<String>>);

/// Characters of a text cell the grid gets; a whole row gives all of them.
pub(crate) const CUT: usize = 1000;

pub(crate) const SYSTEM: &str = "PostgreSQL's own databases and schemas can't be changed here";

/// A database, schema, table or column name in double quotes, double quotes inside doubled.
pub fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// A string literal, as an `E''` string when it holds a backslash so it reads the same whatever
/// `standard_conforming_strings` says. Only for text that cannot be a bound parameter, such as DDL.
pub fn quote_literal(s: &str) -> String {
    let quoted = s.replace('\'', "''");
    match s.contains('\\') {
        true => format!("E'{}'", quoted.replace('\\', r"\\")),
        false => format!("'{quoted}'"),
    }
}

/// The databases every server has as templates.
pub fn is_system_database(db: &str) -> bool {
    matches!(db, "template0" | "template1")
}

/// The catalog schemas, and the `pg_` ones PostgreSQL keeps for itself.
pub fn is_system_schema(schema: &str) -> bool {
    schema == "information_schema" || schema.starts_with("pg_")
}

pub(crate) fn table_name(schema: &str, table: &str) -> String {
    format!("{}.{}", quote_ident(schema), quote_ident(table))
}

/// Numbers the parameters of one statement as they are added.
#[derive(Default)]
struct Params(Vec<Option<String>>);

impl Params {
    /// `$n`, a text parameter.
    fn text(&mut self, value: Option<String>) -> String {
        self.0.push(value);
        format!("${}", self.0.len())
    }

    /// `CAST($n::text AS type)`, a text parameter read by the column's type.
    fn cast(&mut self, column: &ColumnInfo, value: Option<String>) -> String {
        let n = self.text(value);
        format!("CAST({n}::text AS {})", column.data_type)
    }

    /// `"a" = CAST($1::text AS …) AND …` for a row's key columns.
    fn key(&mut self, columns: &[ColumnInfo], key: &[(String, String)]) -> Result<String> {
        if key.is_empty() {
            return Err(Error::Invalid("a row is picked by its key"));
        }
        let mut conditions = Vec::new();
        for (name, value) in key {
            let column = known(columns, name)?;
            let value = self.cast(column, Some(value.clone()));
            conditions.push(format!("{} = {value}", quote_ident(name)));
        }
        Ok(conditions.join(" AND "))
    }
}

/// The column called `name`.
fn known<'a>(columns: &'a [ColumnInfo], name: &str) -> Result<&'a ColumnInfo> {
    let found = columns.iter().find(|c| c.name == name);
    found.ok_or(Error::Invalid("unknown column"))
}

/// A column in a select list as text: a `bytea` by its size, the rest cut after `cut` characters
/// when given, one more kept so the grid can tell it was cut.
fn shown(column: &ColumnInfo, cut: Option<usize>) -> String {
    let name = quote_ident(&column.name);
    match (column.data_type.as_str(), cut) {
        ("bytea", _) => format!("octet_length({name})::text"),
        (_, Some(cut)) => format!("left({name}::text, {})", cut + 1),
        (_, None) => format!("{name}::text"),
    }
}

fn select_list(columns: &[ColumnInfo], cut: Option<usize>) -> Result<String> {
    if columns.is_empty() {
        return Err(Error::Invalid("this table has no columns to show"));
    }
    let shown: Vec<_> = columns.iter().map(|c| shown(c, cut)).collect();
    Ok(shown.join(", "))
}

/// ` WHERE …` for the filters, or nothing: `=` compares in the column's type, "contains" looks
/// for the value as typed, `%` and `_` included, in the column's text, ignoring case.
fn where_filters(
    columns: &[ColumnInfo],
    filters: &[Filter],
    params: &mut Params,
) -> Result<String> {
    let mut conditions = Vec::new();
    for filter in filters {
        let column = known(columns, &filter.column)?;
        let name = quote_ident(&column.name);
        conditions.push(match filter.op {
            FilterOp::Eq => {
                let value = params.cast(column, Some(filter.value.clone()));
                format!("{name} = {value}")
            }
            FilterOp::Contains => {
                let escaped = filter
                    .value
                    .replace('\\', r"\\")
                    .replace('%', r"\%")
                    .replace('_', r"\_");
                let pattern = params.text(Some(format!("%{escaped}%")));
                format!(r"{name}::text ILIKE {pattern} ESCAPE E'\\'")
            }
        });
    }
    Ok(match conditions.is_empty() {
        true => String::new(),
        false => format!(" WHERE {}", conditions.join(" AND ")),
    })
}

/// The `SELECT` for one page of rows, all `columns` in order, text cut at [`CUT`] characters.
/// Rows come in `key` order when the table has a row key, after the sort column when sorted.
pub fn select_page(
    schema: &str,
    table: &str,
    columns: &[ColumnInfo],
    key: Option<&[String]>,
    q: &RowsQuery,
) -> Result<Statement> {
    if !PAGE_SIZES.contains(&q.per_page) {
        return Err(Error::Invalid("rows per page must be 25, 50, 100 or 500"));
    }
    let mut params = Params::default();
    let filter = where_filters(columns, &q.filters, &mut params)?;
    let mut sql = format!(
        "SELECT {} FROM {}{filter}",
        select_list(columns, Some(CUT))?,
        table_name(schema, table)
    );
    let mut order = Vec::new();
    if let Some(sort) = &q.sort {
        let direction = if sort.desc { "DESC" } else { "ASC" };
        let column = known(columns, &sort.column)?;
        order.push(format!("{} {direction}", quote_ident(&column.name)));
    }
    let sorted = q.sort.as_ref().map(|sort| sort.column.as_str());
    for name in key.unwrap_or_default() {
        if Some(name.as_str()) != sorted {
            order.push(quote_ident(&known(columns, name)?.name));
        }
    }
    if !order.is_empty() {
        sql += &format!(" ORDER BY {}", order.join(", "));
    }
    let offset = u64::from(q.page) * u64::from(q.per_page);
    sql += &format!(" LIMIT {} OFFSET {offset}", q.per_page);
    Ok((sql, params.0))
}

/// The `SELECT count(*)` of the rows matching the query's filters.
pub fn count(
    schema: &str,
    table: &str,
    columns: &[ColumnInfo],
    q: &RowsQuery,
) -> Result<Statement> {
    let mut params = Params::default();
    let filter = where_filters(columns, &q.filters, &mut params)?;
    let sql = format!("SELECT count(*) FROM {}{filter}", table_name(schema, table));
    Ok((sql, params.0))
}

/// The `SELECT` of every column, nothing cut, of the row whose `key` columns hold these values.
pub(crate) fn select_row(
    schema: &str,
    table: &str,
    columns: &[ColumnInfo],
    key: &[(String, String)],
) -> Result<Statement> {
    let mut params = Params::default();
    let filter = params.key(columns, key)?;
    let sql = format!(
        "SELECT {} FROM {} WHERE {filter} LIMIT 1",
        select_list(columns, None)?,
        table_name(schema, table)
    );
    Ok((sql, params.0))
}

/// The `INSERT` of one row; `None` is NULL and columns left out get their defaults.
pub fn insert(
    schema: &str,
    table: &str,
    columns: &[ColumnInfo],
    values: &[(String, Option<String>)],
) -> Result<Statement> {
    let table = table_name(schema, table);
    if values.is_empty() {
        return Ok((format!("INSERT INTO {table} DEFAULT VALUES"), Vec::new()));
    }
    let mut params = Params::default();
    let (mut names, mut casts) = (Vec::new(), Vec::new());
    for (name, value) in values {
        let column = known(columns, name)?;
        names.push(quote_ident(name));
        casts.push(params.cast(column, value.clone()));
    }
    let sql = format!(
        "INSERT INTO {table} ({}) VALUES ({})",
        names.join(", "),
        casts.join(", ")
    );
    Ok((sql, params.0))
}

/// The `UPDATE` of only the `changes` columns of the rows whose `key` columns hold these values;
/// the caller checks that it was exactly one.
pub fn update(
    schema: &str,
    table: &str,
    columns: &[ColumnInfo],
    key: &[(String, String)],
    changes: &[(String, Option<String>)],
) -> Result<Statement> {
    if changes.is_empty() {
        return Err(Error::Invalid("nothing was changed"));
    }
    let mut params = Params::default();
    let mut set = Vec::new();
    for (name, value) in changes {
        let column = known(columns, name)?;
        let value = params.cast(column, value.clone());
        set.push(format!("{} = {value}", quote_ident(name)));
    }
    let filter = params.key(columns, key)?;
    let sql = format!(
        "UPDATE {} SET {} WHERE {filter}",
        table_name(schema, table),
        set.join(", ")
    );
    Ok((sql, params.0))
}

/// The `DELETE` of the rows whose `key` columns hold these values; the caller checks that it was
/// exactly one.
pub fn delete(
    schema: &str,
    table: &str,
    columns: &[ColumnInfo],
    key: &[(String, String)],
) -> Result<Statement> {
    let mut params = Params::default();
    let filter = params.key(columns, key)?;
    let sql = format!("DELETE FROM {} WHERE {filter}", table_name(schema, table));
    Ok((sql, params.0))
}

/// The `SELECT` of `key` and the first characters of `label` from the rows whose `key` is one of
/// `values`, which must not be empty.
pub(crate) fn select_labels(
    schema: &str,
    table: &str,
    key: &ColumnInfo,
    label: &str,
    values: &[&str],
) -> Statement {
    let mut params = Params::default();
    let marks: Vec<_> = values
        .iter()
        .map(|value| params.cast(key, Some(value.to_string())))
        .collect();
    let name = quote_ident(&key.name);
    let sql = format!(
        "SELECT {name}::text, left({}::text, {}) FROM {} WHERE {name} IN ({})",
        quote_ident(label),
        LABEL + 1,
        table_name(schema, table),
        marks.join(", ")
    );
    (sql, params.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mysql::browse::IndexInfo;
    use crate::mysql::sql::{Sort, row_key};

    pub(crate) fn column(name: &str, data_type: &str, nullable: bool) -> ColumnInfo {
        ColumnInfo {
            name: name.into(),
            column_type: data_type.into(),
            data_type: data_type.into(),
            nullable,
            default: None,
            extra: String::new(),
            comment: String::new(),
            collation: None,
            generated: false,
        }
    }

    fn text(value: &str) -> Option<String> {
        Some(value.into())
    }

    #[test]
    fn quoting() {
        assert_eq!(quote_ident("a\"b"), "\"a\"\"b\"");
        assert_eq!(quote_ident("пользователи x.y"), "\"пользователи x.y\"");
        assert_eq!(quote_literal("it's"), "'it''s'");
        assert_eq!(quote_literal(r"a\b'c"), r"E'a\\b''c'");
    }

    #[test]
    fn select_page_casts_and_binds() {
        let columns = [
            column("id", "integer", false),
            column("name", "character varying", true),
            column("photo", "bytea", true),
        ];
        let q = RowsQuery {
            page: 2,
            per_page: 50,
            sort: Some(Sort {
                column: "name".into(),
                desc: true,
            }),
            filters: vec![
                Filter {
                    column: "id".into(),
                    op: FilterOp::Eq,
                    value: "7".into(),
                },
                Filter {
                    column: "name".into(),
                    op: FilterOp::Contains,
                    value: r"50%_off\".into(),
                },
            ],
        };
        let key = ["id".to_string()];
        let (sql, params) = select_page("my \"app\"", "users", &columns, Some(&key), &q).unwrap();
        assert_eq!(
            sql,
            "SELECT left(\"id\"::text, 1001), left(\"name\"::text, 1001), octet_length(\"photo\")::text \
             FROM \"my \"\"app\"\"\".\"users\" \
             WHERE \"id\" = CAST($1::text AS integer) AND \"name\"::text ILIKE $2 ESCAPE E'\\\\' \
             ORDER BY \"name\" DESC, \"id\" LIMIT 50 OFFSET 100"
        );
        assert_eq!(params, [text("7"), text(r"%50\%\_off\\%")]);

        let (sql, params) = count("s", "t", &columns, &q).unwrap();
        assert_eq!(
            sql,
            "SELECT count(*) FROM \"s\".\"t\" \
             WHERE \"id\" = CAST($1::text AS integer) AND \"name\"::text ILIKE $2 ESCAPE E'\\\\'"
        );
        assert_eq!(params.len(), 2);

        let unknown = RowsQuery {
            sort: Some(Sort {
                column: "nope".into(),
                desc: false,
            }),
            ..q.clone()
        };
        let invalid = |q: &RowsQuery| {
            matches!(
                select_page("s", "t", &columns, None, q),
                Err(Error::Invalid(_))
            )
        };
        assert!(invalid(&unknown));
        assert!(invalid(&RowsQuery { per_page: 30, ..q }));
    }

    #[test]
    fn row_key_skips_a_bytea_key() {
        let index = |name: &str, columns: &[&str]| IndexInfo {
            name: name.into(),
            unique: true,
            columns: columns.iter().map(|c| c.to_string()).collect(),
        };
        let columns = [
            column("hash", "bytea", false),
            column("code", "text", false),
        ];
        let indexes = [index("t_pkey", &["hash"]), index("t_code_key", &["code"])];
        assert_eq!(row_key(&columns, &indexes), Some(vec!["code".to_string()]));
        assert_eq!(row_key(&columns, &indexes[..1]), None);
    }
}
