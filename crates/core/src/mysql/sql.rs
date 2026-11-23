//! SQL text built without a server: quoting, the row key rule and paged selects. Values always
//! leave as bound parameters; only identifiers, quoted here, and numbers we chose go into the text.

pub use super::browse::{ColumnInfo, IndexInfo};
use crate::{Error, Result};
use mysql_async::Value;
use serde::Deserialize;

pub(crate) const PAGE_SIZES: [u32; 4] = [25, 50, 100, 500];
/// Above this many estimated rows an unfiltered table shows the estimate instead of a count.
const COUNT_LIMIT: u64 = 1_000_000;

/// What page of rows to show, sorted and filtered how.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RowsQuery {
    /// Zero-based.
    pub page: u32,
    /// 25, 50, 100 or 500.
    pub per_page: u32,
    pub sort: Option<Sort>,
    pub filters: Vec<Filter>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Sort {
    pub column: String,
    pub desc: bool,
}

/// One column's condition; all of a query's filters must hold.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Filter {
    pub column: String,
    pub op: FilterOp,
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FilterOp {
    /// Equal to the value.
    Eq,
    /// Contains the value as typed, `%` and `_` included.
    Contains,
}

/// A database, table or column name in backticks, backticks inside doubled.
pub fn quote_ident(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

/// A string literal in single quotes, quotes doubled and backslashes escaped. Only for text that
/// cannot be a bound parameter, such as DDL.
pub fn quote_literal(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "''"))
}

pub(crate) const SYSTEM: &str = "MySQL's own databases can't be changed here";

/// The databases MySQL keeps for itself.
pub fn is_system(db: &str) -> bool {
    ["information_schema", "performance_schema", "mysql", "sys"]
        .iter()
        .any(|name| name.eq_ignore_ascii_case(db))
}

/// Whether a column of this `DATA_TYPE` (or PostgreSQL type) holds bytes rather than text.
pub fn is_binary(data_type: &str) -> bool {
    matches!(
        data_type.to_ascii_lowercase().as_str(),
        "bytea"
            | "binary"
            | "varbinary"
            | "tinyblob"
            | "blob"
            | "mediumblob"
            | "longblob"
            | "geometry"
            | "point"
            | "linestring"
            | "polygon"
            | "multipoint"
            | "multilinestring"
            | "multipolygon"
            | "geometrycollection"
            | "geomcollection"
    )
}

/// The columns that pick exactly one row: the primary key, else the first unique key whose
/// columns are all NOT NULL. A key with a binary or BIT column or an expression part does not
/// count, since its values cannot be matched as text. `None` makes the table read-only.
pub fn row_key(columns: &[ColumnInfo], indexes: &[IndexInfo]) -> Option<Vec<String>> {
    let text = |c: &ColumnInfo| !is_binary(&c.data_type) && c.data_type != "bit";
    let usable = |index: &&IndexInfo| {
        index.unique
            && index.columns.iter().all(|name| {
                columns
                    .iter()
                    .any(|c| &c.name == name && !c.nullable && text(c))
            })
    };
    let primary = indexes.iter().filter(|index| index.name == "PRIMARY");
    let others = indexes.iter().filter(|index| index.name != "PRIMARY");
    primary
        .chain(others)
        .find(usable)
        .map(|index| index.columns.clone())
}

/// The `SELECT` for one page of rows, all `columns` in order. Rows come in `key` order when the
/// table has a row key, after the sort column when sorted, so paging is stable.
pub fn select_page(
    db: &str,
    table: &str,
    columns: &[String],
    key: Option<&[String]>,
    q: &RowsQuery,
) -> Result<(String, Vec<Value>)> {
    if !PAGE_SIZES.contains(&q.per_page) {
        return Err(Error::Invalid("rows per page must be 25, 50, 100 or 500"));
    }
    let (filter, params) = where_filters(columns, &q.filters)?;
    let mut sql = format!(
        "SELECT {} FROM {}{filter}",
        select_list(columns)?,
        table_name(db, table)
    );
    let mut order = Vec::new();
    if let Some(sort) = &q.sort {
        let direction = if sort.desc { "DESC" } else { "ASC" };
        order.push(format!("{} {direction}", known(columns, &sort.column)?));
    }
    let sorted = q.sort.as_ref().map(|sort| sort.column.as_str());
    for column in key.unwrap_or_default() {
        if Some(column.as_str()) != sorted {
            order.push(known(columns, column)?);
        }
    }
    if !order.is_empty() {
        sql += &format!(" ORDER BY {}", order.join(", "));
    }
    let offset = u64::from(q.page) * u64::from(q.per_page);
    sql += &format!(" LIMIT {} OFFSET {offset}", q.per_page);
    Ok((sql, params))
}

/// The `SELECT COUNT(*)` of the rows matching the query's filters.
pub fn count(
    db: &str,
    table: &str,
    columns: &[String],
    q: &RowsQuery,
) -> Result<(String, Vec<Value>)> {
    let (filter, params) = where_filters(columns, &q.filters)?;
    let sql = format!("SELECT COUNT(*) FROM {}{filter}", table_name(db, table));
    Ok((sql, params))
}

/// Whether to show `information_schema`'s row estimate instead of counting: only for a large
/// table with no filter, as counting it would take long.
pub fn use_estimate(filtered: bool, estimate: Option<u64>) -> bool {
    !filtered && estimate.is_some_and(|rows| rows > COUNT_LIMIT)
}

/// The `SELECT` of the one row whose `key` columns hold these values.
pub(crate) fn select_row(
    db: &str,
    table: &str,
    columns: &[String],
    key: &[(String, String)],
) -> Result<(String, Vec<Value>)> {
    for (column, _) in key {
        known(columns, column)?;
    }
    let (filter, params) = where_key(key)?;
    let sql = format!(
        "SELECT {} FROM {} WHERE {filter} LIMIT 1",
        select_list(columns)?,
        table_name(db, table),
    );
    Ok((sql, params))
}

/// The `INSERT` of one row; `None` is NULL. Columns left out get their defaults.
pub fn insert(
    db: &str,
    table: &str,
    values: &[(String, Option<String>)],
) -> Result<(String, Vec<Value>)> {
    let names: Vec<_> = values
        .iter()
        .map(|(column, _)| quote_ident(column))
        .collect();
    let sql = format!(
        "INSERT INTO {} ({}) VALUES ({})",
        table_name(db, table),
        names.join(", "),
        vec!["?"; values.len()].join(", ")
    );
    Ok((sql, bind(values)))
}

/// The `UPDATE` of only the `changes` columns of the one row whose `key` columns hold these
/// values; `None` is NULL.
pub fn update(
    db: &str,
    table: &str,
    key: &[(String, String)],
    changes: &[(String, Option<String>)],
) -> Result<(String, Vec<Value>)> {
    if changes.is_empty() {
        return Err(Error::Invalid("nothing was changed"));
    }
    let (filter, key_params) = where_key(key)?;
    let set: Vec<_> = changes
        .iter()
        .map(|(column, _)| format!("{} = ?", quote_ident(column)))
        .collect();
    let sql = format!(
        "UPDATE {} SET {} WHERE {filter} LIMIT 1",
        table_name(db, table),
        set.join(", ")
    );
    let mut params = bind(changes);
    params.extend(key_params);
    Ok((sql, params))
}

/// The `DELETE` of the one row whose `key` columns hold these values.
pub fn delete(db: &str, table: &str, key: &[(String, String)]) -> Result<(String, Vec<Value>)> {
    let (filter, params) = where_key(key)?;
    let sql = format!(
        "DELETE FROM {} WHERE {filter} LIMIT 1",
        table_name(db, table)
    );
    Ok((sql, params))
}

/// Passes when a write touched exactly one row: none means the row changed or went away since it
/// was read, more would be a row the user did not pick.
pub fn expect_one(affected: u64) -> Result<()> {
    match affected {
        1 => Ok(()),
        0 => Err(Error::Invalid(
            "a row was changed or deleted since this page loaded, so nothing was written; \
             refresh and try again",
        )),
        _ => Err(Error::Invalid(
            "more than one row matched, so nothing was written",
        )),
    }
}

pub(crate) const NOT_THE_KEY: &str = "a row is picked by the table's key columns";

/// Characters of a foreign key's label the grid shows.
pub(crate) const LABEL: usize = 60;

/// The column that names a row of a referenced table, shown next to a foreign key's value: the
/// first text column called name, title, label, username, email or slug, else the first text
/// column. Never `key`, the referenced column itself. Knows MySQL's and PostgreSQL's text types.
pub fn label_column<'a>(columns: &'a [ColumnInfo], key: &str) -> Option<&'a ColumnInfo> {
    const NAMES: [&str; 6] = ["name", "title", "label", "username", "email", "slug"];
    let text = |c: &&ColumnInfo| {
        c.name != key
            && matches!(
                c.data_type.as_str(),
                "char"
                    | "varchar"
                    | "character varying"
                    | "bpchar"
                    | "citext"
                    | "tinytext"
                    | "text"
                    | "mediumtext"
                    | "longtext"
                    | "enum"
                    | "set"
            )
    };
    let named = |name: &&str| {
        columns
            .iter()
            .filter(text)
            .find(|c| c.name.eq_ignore_ascii_case(name))
    };
    NAMES
        .iter()
        .find_map(named)
        .or_else(|| columns.iter().find(text))
}

/// The `SELECT` of `key` and the first characters of `label` from the rows whose `key` is one of
/// `values`, which must not be empty.
pub(crate) fn select_labels(
    db: &str,
    table: &str,
    key: &str,
    label: &str,
    values: &[&str],
) -> (String, Vec<Value>) {
    let key = quote_ident(key);
    let marks = vec!["?"; values.len()].join(", ");
    let sql = format!(
        "SELECT {key}, LEFT({}, {}) FROM {} WHERE {key} IN ({marks})",
        quote_ident(label),
        LABEL + 1,
        table_name(db, table)
    );
    (
        sql,
        values.iter().map(|value| Value::from(*value)).collect(),
    )
}

/// Whether `key` names exactly the columns of the row key `wanted`, in any order.
pub(crate) fn is_key(wanted: &[String], key: &[(String, String)]) -> bool {
    let mut given: Vec<&str> = key.iter().map(|(column, _)| column.as_str()).collect();
    let mut wanted: Vec<&str> = wanted.iter().map(String::as_str).collect();
    given.sort_unstable();
    wanted.sort_unstable();
    given == wanted
}

/// The values of column-value pairs as parameters, `None` as NULL.
fn bind(values: &[(String, Option<String>)]) -> Vec<Value> {
    values
        .iter()
        .map(|(_, value)| Value::from(value.clone()))
        .collect()
}

/// `` `a` = ? AND `b` = ?`` for a row's key columns, with their values.
fn where_key(key: &[(String, String)]) -> Result<(String, Vec<Value>)> {
    if key.is_empty() {
        return Err(Error::Invalid("a row is picked by its key"));
    }
    let conditions: Vec<_> = key
        .iter()
        .map(|(column, _)| format!("{} = ?", quote_ident(column)))
        .collect();
    let params = key.iter().map(|(_, value)| Value::from(value)).collect();
    Ok((conditions.join(" AND "), params))
}

fn table_name(db: &str, table: &str) -> String {
    format!("{}.{}", quote_ident(db), quote_ident(table))
}

fn select_list(columns: &[String]) -> Result<String> {
    if columns.is_empty() {
        return Err(Error::Invalid(
            "this account can read no column of the table",
        ));
    }
    let quoted: Vec<_> = columns.iter().map(|c| quote_ident(c)).collect();
    Ok(quoted.join(", "))
}

/// `column` quoted, if it is one of `columns`.
fn known(columns: &[String], column: &str) -> Result<String> {
    match columns.iter().any(|c| c == column) {
        true => Ok(quote_ident(column)),
        false => Err(Error::Invalid("unknown column")),
    }
}

/// ` WHERE …` for the filters with their values, or nothing when there are none.
fn where_filters(columns: &[String], filters: &[Filter]) -> Result<(String, Vec<Value>)> {
    let (mut conditions, mut params) = (Vec::new(), Vec::new());
    for filter in filters {
        let column = known(columns, &filter.column)?;
        match filter.op {
            FilterOp::Eq => {
                conditions.push(format!("{column} = ?"));
                params.push(Value::from(&filter.value));
            }
            FilterOp::Contains => {
                conditions.push(format!("{column} LIKE ? ESCAPE '\\\\'"));
                let escaped = filter
                    .value
                    .replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_");
                params.push(Value::from(format!("%{escaped}%")));
            }
        }
    }
    let sql = match conditions.is_empty() {
        true => String::new(),
        false => format!(" WHERE {}", conditions.join(" AND ")),
    };
    Ok((sql, params))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cols(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    fn column(name: &str, data_type: &str, nullable: bool) -> ColumnInfo {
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

    fn index(name: &str, unique: bool, columns: &[&str]) -> IndexInfo {
        IndexInfo {
            name: name.into(),
            unique,
            columns: cols(columns),
        }
    }

    fn query(per_page: u32, sort: Option<&str>, filters: Vec<Filter>) -> RowsQuery {
        RowsQuery {
            page: 0,
            per_page,
            sort: sort.map(|column| Sort {
                column: column.into(),
                desc: false,
            }),
            filters,
        }
    }

    #[test]
    fn quoting() {
        assert_eq!(quote_ident("users"), "`users`");
        assert_eq!(quote_ident("we`ird"), "`we``ird`");
        assert_eq!(quote_ident("my-db.tbl x"), "`my-db.tbl x`");
        assert_eq!(quote_ident("пользователи"), "`пользователи`");
        assert_eq!(quote_literal(r"it's \ ok"), r"'it''s \\ ok'");
        assert!(is_system("information_schema") && is_system("mysql") && is_system("sys"));
        assert!(!is_system("shop"));
        assert!(is_binary("varbinary") && is_binary("longblob") && !is_binary("varchar"));
    }

    #[test]
    fn row_key_rules() {
        let id = column("id", "int", false);
        let email = |nullable| column("email", "varchar", nullable);
        let primary = index("PRIMARY", true, &["id"]);
        let unique_email = index("email", true, &["email"]);
        let key = |columns: &[ColumnInfo], indexes: &[IndexInfo]| row_key(columns, indexes);

        let both = [unique_email.clone(), primary];
        assert_eq!(key(&[id.clone(), email(false)], &both), Some(cols(&["id"])));
        let unique = [unique_email.clone()];
        assert_eq!(
            key(&[id.clone(), email(false)], &unique),
            Some(cols(&["email"]))
        );
        assert_eq!(key(&[id.clone(), email(true)], &unique), None);
        let flags = column("flags", "bit", false);
        assert_eq!(key(&[flags], &[index("PRIMARY", true, &["flags"])]), None);
        let uuid = column("uuid", "binary", false);
        assert_eq!(key(&[uuid], &[index("PRIMARY", true, &["uuid"])]), None);
        assert_eq!(
            key(std::slice::from_ref(&id), &[index("by_id", false, &["id"])]),
            None
        );
        assert_eq!(key(&[id], &[]), None);

        let pair = [column("a", "int", false), column("b", "varchar", false)];
        assert_eq!(
            key(&pair, &[index("PRIMARY", true, &["a", "b"])]),
            Some(cols(&["a", "b"]))
        );
        // A MySQL 8 functional key part has no column name and cannot pick a row.
        assert_eq!(key(&pair, &[index("expr", true, &["a", ""])]), None);
    }

    #[test]
    fn label_column_prefers_a_name_then_any_text() {
        let pick =
            |columns: &[ColumnInfo], key: &str| label_column(columns, key).map(|c| c.name.clone());
        let users = [
            column("code", "varchar", false),
            column("age", "int", false),
            column("Email", "varchar", false),
            column("photo", "blob", true),
        ];
        assert_eq!(pick(&users, "code").as_deref(), Some("Email"));
        assert_eq!(pick(&users[..2], "code"), None, "the key itself never");
        assert_eq!(pick(&users[..2], "age").as_deref(), Some("code"));
        let named_number = [column("name", "int", false), column("note", "text", true)];
        assert_eq!(pick(&named_number, "id").as_deref(), Some("note"));
        let (sql, params) = select_labels("d", "t`x", "id", "name", &["1", "2"]);
        assert_eq!(
            sql,
            "SELECT `id`, LEFT(`name`, 61) FROM `d`.`t``x` WHERE `id` IN (?, ?)"
        );
        assert_eq!(params, [Value::from("1"), Value::from("2")]);
    }

    #[test]
    fn select_page_binds_values_and_checks_columns() {
        let q = RowsQuery {
            page: 2,
            per_page: 50,
            sort: Some(Sort {
                column: "email".into(),
                desc: true,
            }),
            filters: vec![Filter {
                column: "name".into(),
                op: FilterOp::Contains,
                value: "50%_off".into(),
            }],
        };
        let id = cols(&["id"]);
        let (sql, params) = select_page(
            "app",
            "users",
            &cols(&["id", "name", "email"]),
            Some(&id),
            &q,
        )
        .unwrap();
        assert_eq!(
            sql,
            "SELECT `id`, `name`, `email` FROM `app`.`users` WHERE `name` LIKE ? ESCAPE '\\\\' ORDER BY `email` DESC, `id` LIMIT 50 OFFSET 100"
        );
        assert_eq!(params, vec![Value::from("%50\\%\\_off%")]);

        let (sql, params) = count("app", "users", &cols(&["id", "name", "email"]), &q).unwrap();
        assert_eq!(
            sql,
            "SELECT COUNT(*) FROM `app`.`users` WHERE `name` LIKE ? ESCAPE '\\\\'"
        );
        assert_eq!(params, vec![Value::from("%50\\%\\_off%")]);

        let eq = |column: &str, value: &str| Filter {
            column: column.into(),
            op: FilterOp::Eq,
            value: value.into(),
        };
        let both = query(25, Some("id"), vec![eq("id", "7"), eq("name", "o'k")]);
        let (sql, params) = select_page("a`b", "t", &cols(&["id", "name"]), None, &both).unwrap();
        assert_eq!(
            sql,
            "SELECT `id`, `name` FROM `a``b`.`t` WHERE `id` = ? AND `name` = ? ORDER BY `id` ASC LIMIT 25 OFFSET 0"
        );
        assert_eq!(params, vec![Value::from("7"), Value::from("o'k")]);

        let columns = cols(&["id"]);
        let invalid = |q: RowsQuery| {
            matches!(
                select_page("a", "t", &columns, None, &q),
                Err(Error::Invalid(_))
            )
        };
        assert!(invalid(query(50, Some("nope"), vec![])));
        assert!(invalid(query(50, None, vec![eq("nope", "1")])));
        assert!(invalid(query(30, None, vec![])));
        assert!(matches!(
            count("a", "t", &columns, &query(50, None, vec![eq("id`", "1")])),
            Err(Error::Invalid(_))
        ));

        let unsorted = query(25, None, vec![]);
        let page = |key: Option<&[String]>| select_page("a", "t", &columns, key, &unsorted);
        assert_eq!(
            page(Some(&cols(&["id"]))).unwrap().0,
            "SELECT `id` FROM `a`.`t` ORDER BY `id` LIMIT 25 OFFSET 0"
        );
        assert_eq!(
            page(None).unwrap().0,
            "SELECT `id` FROM `a`.`t` LIMIT 25 OFFSET 0"
        );
        let sorted = query(25, Some("id"), vec![]);
        let by_sort = select_page("a", "t", &columns, Some(&cols(&["id"])), &sorted).unwrap();
        assert_eq!(
            by_sort.0,
            "SELECT `id` FROM `a`.`t` ORDER BY `id` ASC LIMIT 25 OFFSET 0"
        );
        let pair = cols(&["a", "b"]);
        let by_b = query(25, Some("b"), vec![]);
        assert_eq!(
            select_page("x", "t", &pair, Some(&pair), &by_b).unwrap().0,
            "SELECT `a`, `b` FROM `x`.`t` ORDER BY `b` ASC, `a` LIMIT 25 OFFSET 0"
        );
        assert!(matches!(
            page(Some(&cols(&["gone"]))),
            Err(Error::Invalid(_))
        ));

        let key = [("id".to_string(), "7".to_string())];
        let (sql, params) = select_row("app", "users", &cols(&["id", "name"]), &key).unwrap();
        assert_eq!(
            sql,
            "SELECT `id`, `name` FROM `app`.`users` WHERE `id` = ? LIMIT 1"
        );
        assert_eq!(params, vec![Value::from("7")]);
        assert!(select_row("app", "users", &columns, &[]).is_err());
    }

    fn pairs(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        let pair = |(a, b): &(&str, &str)| (a.to_string(), b.to_string());
        pairs.iter().map(pair).collect()
    }

    #[test]
    fn update_uses_only_key_and_changed_columns() {
        let id = pairs(&[("id", "7")]);
        let email = [("email".to_string(), Some("a@b.com".to_string()))];
        let (sql, params) = update("app", "users", &id, &email).unwrap();
        assert_eq!(
            sql,
            "UPDATE `app`.`users` SET `email` = ? WHERE `id` = ? LIMIT 1"
        );
        assert_eq!(params, vec![Value::from("a@b.com"), Value::from("7")]);
        assert!(matches!(
            update("app", "users", &id, &[]),
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            update("app", "users", &[], &email),
            Err(Error::Invalid(_))
        ));

        let changes = [
            ("note".to_string(), None),
            ("им`я".to_string(), Some("x".to_string())),
        ];
        let (sql, params) =
            update("a`b", "t x", &pairs(&[("a", "1"), ("b", "y")]), &changes).unwrap();
        assert_eq!(
            sql,
            "UPDATE `a``b`.`t x` SET `note` = ?, `им``я` = ? WHERE `a` = ? AND `b` = ? LIMIT 1"
        );
        assert_eq!(
            params,
            vec![
                Value::NULL,
                Value::from("x"),
                Value::from("1"),
                Value::from("y")
            ]
        );
    }

    #[test]
    fn delete_is_limited_to_one_row() {
        let (sql, params) = delete("app", "t", &pairs(&[("a", "1"), ("b", "x")])).unwrap();
        assert_eq!(
            sql,
            "DELETE FROM `app`.`t` WHERE `a` = ? AND `b` = ? LIMIT 1"
        );
        assert_eq!(params, vec![Value::from("1"), Value::from("x")]);
        assert!(matches!(delete("app", "t", &[]), Err(Error::Invalid(_))));
    }

    #[test]
    fn insert_binds_every_value() {
        let values = [
            ("a".to_string(), Some("1".to_string())),
            ("b`c".to_string(), None),
        ];
        let (sql, params) = insert("app", "t", &values).unwrap();
        assert_eq!(sql, "INSERT INTO `app`.`t` (`a`, `b``c`) VALUES (?, ?)");
        assert_eq!(params, vec![Value::from("1"), Value::NULL]);
        let (sql, params) = insert("app", "t", &[]).unwrap();
        assert_eq!(sql, "INSERT INTO `app`.`t` () VALUES ()");
        assert!(params.is_empty());
    }

    #[test]
    fn exactly_one_row() {
        assert!(expect_one(1).is_ok());
        assert!(expect_one(0).unwrap_err().to_string().contains("refresh"));
        assert!(expect_one(2).is_err());
    }

    #[test]
    fn estimate_only_for_big_unfiltered() {
        assert!(use_estimate(false, Some(1_000_001)));
        assert!(!use_estimate(false, Some(1_000_000)));
        assert!(!use_estimate(true, Some(5_000_000)));
        assert!(!use_estimate(false, None));
    }
}
