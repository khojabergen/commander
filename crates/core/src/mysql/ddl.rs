//! Structure changes: the SQL of each [`DdlOp`], built here from names and settings so the
//! frontend never sends SQL, and run as exactly one prepared statement.

use super::DbHandle;
use super::sql::{SYSTEM, is_binary, is_system, quote_ident, quote_literal};
use crate::{Error, Result};
use mysql_async::prelude::Queryable;
use serde::Deserialize;

/// A column as `CREATE TABLE` and `ALTER TABLE` state it; a change restates every attribute.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ColumnDef {
    pub name: String,
    /// As MySQL writes it, such as `varchar(255)` or `int unsigned`.
    pub column_type: String,
    pub nullable: bool,
    /// A literal, except `NULL` on a nullable column and `CURRENT_TIMESTAMP` or `NOW()` in any
    /// case, with or without a precision.
    pub default: Option<String>,
    pub auto_increment: bool,
    pub on_update_current_timestamp: bool,
    /// Empty or `None` for the table's own.
    pub collation: Option<String>,
    /// Empty for none.
    pub comment: String,
}

/// One structure change, as the frontend asks for it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum DdlOp {
    /// The character set is the collation's.
    CreateDatabase {
        name: String,
        collation: String,
    },
    DropDatabase {
        name: String,
    },
    CreateTable {
        db: String,
        /// PostgreSQL's schema, `public` when `None`; MySQL refuses one, as for every op below.
        #[serde(default)]
        schema: Option<String>,
        name: String,
        columns: Vec<ColumnDef>,
        /// Empty for none.
        primary_key: Vec<String>,
    },
    RenameTable {
        db: String,
        #[serde(default)]
        schema: Option<String>,
        from: String,
        to: String,
    },
    /// `TRUNCATE TABLE`.
    EmptyTable {
        db: String,
        #[serde(default)]
        schema: Option<String>,
        name: String,
    },
    DropTable {
        db: String,
        #[serde(default)]
        schema: Option<String>,
        name: String,
    },
    AddColumn {
        db: String,
        #[serde(default)]
        schema: Option<String>,
        table: String,
        column: ColumnDef,
        /// `None` adds it last.
        after: Option<String>,
    },
    ChangeColumn {
        db: String,
        #[serde(default)]
        schema: Option<String>,
        table: String,
        from: String,
        column: ColumnDef,
    },
    DropColumn {
        db: String,
        #[serde(default)]
        schema: Option<String>,
        table: String,
        name: String,
    },
}

impl DdlOp {
    /// The schema a table-level op names; `None` for the database-level ones.
    pub fn schema(&self) -> Option<&str> {
        use DdlOp::*;
        match self {
            CreateDatabase { .. } | DropDatabase { .. } => None,
            CreateTable { schema, .. }
            | RenameTable { schema, .. }
            | EmptyTable { schema, .. }
            | DropTable { schema, .. }
            | AddColumn { schema, .. }
            | ChangeColumn { schema, .. }
            | DropColumn { schema, .. } => schema.as_deref(),
        }
    }
}

/// The one statement `op` runs. MySQL's own databases, and a schema, are refused.
pub fn sql(op: &DdlOp) -> Result<String> {
    use DdlOp::*;
    let (CreateDatabase { name: db, .. }
    | DropDatabase { name: db }
    | CreateTable { db, .. }
    | RenameTable { db, .. }
    | EmptyTable { db, .. }
    | DropTable { db, .. }
    | AddColumn { db, .. }
    | ChangeColumn { db, .. }
    | DropColumn { db, .. }) = op;
    if is_system(db) {
        return Err(Error::Invalid(SYSTEM));
    }
    if op.schema().is_some() {
        return Err(Error::Invalid("MySQL has no schemas inside a database"));
    }
    Ok(match op {
        CreateDatabase { name, collation } => {
            let collation = word(collation)?;
            let charset = collation.split('_').next().unwrap_or(collation);
            let name = ident(name)?;
            format!("CREATE DATABASE {name} CHARACTER SET {charset} COLLATE {collation}")
        }
        DropDatabase { name } => format!("DROP DATABASE {}", ident(name)?),
        CreateTable {
            db,
            name,
            columns,
            primary_key,
            ..
        } => {
            if columns.is_empty() {
                return Err(Error::Invalid("a table needs at least one column"));
            }
            let mut parts: Vec<String> = columns.iter().map(definition).collect::<Result<_>>()?;
            if !primary_key.is_empty() {
                let key: Vec<String> = primary_key
                    .iter()
                    .map(|c| ident(c))
                    .collect::<Result<_>>()?;
                parts.push(format!("PRIMARY KEY ({})", key.join(", ")));
            }
            format!(
                "CREATE TABLE {} ({})",
                qualified(db, name)?,
                parts.join(", ")
            )
        }
        RenameTable { db, from, to, .. } => {
            format!(
                "RENAME TABLE {} TO {}",
                qualified(db, from)?,
                qualified(db, to)?
            )
        }
        EmptyTable { db, name, .. } => format!("TRUNCATE TABLE {}", qualified(db, name)?),
        DropTable { db, name, .. } => format!("DROP TABLE {}", qualified(db, name)?),
        AddColumn {
            db,
            table,
            column,
            after,
            ..
        } => {
            let after = match after {
                Some(after) => format!(" AFTER {}", ident(after)?),
                None => String::new(),
            };
            let table = qualified(db, table)?;
            format!(
                "ALTER TABLE {table} ADD COLUMN {}{after}",
                definition(column)?
            )
        }
        ChangeColumn {
            db,
            table,
            from,
            column,
            ..
        } => format!(
            "ALTER TABLE {} CHANGE COLUMN {} {}",
            qualified(db, table)?,
            ident(from)?,
            definition(column)?
        ),
        DropColumn {
            db, table, name, ..
        } => {
            format!(
                "ALTER TABLE {} DROP COLUMN {}",
                qualified(db, table)?,
                ident(name)?
            )
        }
    })
}

/// Builds `op`'s statement and runs it.
pub async fn run(h: &DbHandle, op: &DdlOp) -> Result<()> {
    let sql = sql(op)?;
    let mut conn = h.pool().get_conn().await?;
    conn.exec_drop(sql, ()).await?;
    Ok(())
}

fn ident(name: &str) -> Result<String> {
    match name.is_empty() {
        true => Err(Error::Invalid("enter a name")),
        false => Ok(quote_ident(name)),
    }
}

fn qualified(db: &str, name: &str) -> Result<String> {
    Ok(format!("{}.{}", ident(db)?, ident(name)?))
}

/// A collation or character set name, which goes into the SQL as is.
fn word(name: &str) -> Result<&str> {
    let valid = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    match valid {
        true => Ok(name),
        false => Err(Error::Invalid("a collation is letters, digits and _")),
    }
}

/// `` `name` type [COLLATE c] NULL|NOT NULL [DEFAULT d] [ON UPDATE …] [AUTO_INCREMENT] [COMMENT 'c'] ``
fn definition(column: &ColumnDef) -> Result<String> {
    let column_type = one_type(&column.column_type)?;
    let mut sql = format!("{} {column_type}", ident(&column.name)?);
    if let Some(collation) = column.collation.as_deref().filter(|c| !c.is_empty()) {
        sql += &format!(" COLLATE {}", word(collation)?);
    }
    sql += if column.nullable {
        " NULL"
    } else {
        " NOT NULL"
    };
    if let Some(default) = &column.default {
        let bare_type = column_type
            .split(|c: char| c == '(' || c.is_whitespace())
            .next()
            .unwrap_or_default();
        let default = match default.trim().to_ascii_lowercase().as_str() {
            "null" if column.nullable => "NULL".to_string(),
            lower if is_now(lower) => now(column_type),
            // MySQL reports a binary default as a hex literal; quoted it would become that text.
            _ if is_binary(bare_type) && is_hex(default) => default.clone(),
            _ => quote_literal(default),
        };
        sql += &format!(" DEFAULT {default}");
    }
    if column.on_update_current_timestamp {
        sql += &format!(" ON UPDATE {}", now(column_type));
    }
    if column.auto_increment {
        sql += " AUTO_INCREMENT";
    }
    if !column.comment.is_empty() {
        sql += &format!(" COMMENT {}", quote_literal(&column.comment));
    }
    Ok(sql)
}

/// The trimmed column type, if it is one type: outside quoted strings (`'…'` or `"…"`) a `,`
/// outside brackets, a backtick or a comment would add clauses or hide the rest of the statement.
/// `;` is refused anywhere.
pub(crate) fn one_type(text: &str) -> Result<&str> {
    let refused = || {
        Err(Error::Invalid(
            "enter one column type, such as varchar(255)",
        ))
    };
    let text = text.trim();
    if text.is_empty() || text.contains(';') {
        return refused();
    }
    let (mut depth, mut quoted) = (0i32, None);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let next = chars.peek().copied();
        if let Some(quote) = quoted {
            match (c, next) {
                ('\\', _) => {
                    chars.next();
                }
                (c, Some(n)) if c == quote && n == quote => {
                    chars.next();
                }
                (c, _) if c == quote => quoted = None,
                _ => {}
            }
            continue;
        }
        match (c, next) {
            ('\'' | '"', _) => quoted = Some(c),
            ('(', _) => depth += 1,
            (')', _) if depth > 0 => depth -= 1,
            (')', _) | ('#' | '`', _) | ('-', Some('-')) | ('/', Some('*')) => return refused(),
            (',', _) if depth == 0 => return refused(),
            _ => {}
        }
    }
    match quoted.is_some() || depth != 0 {
        true => refused(),
        false => Ok(text),
    }
}

/// `0x` and one or more hex digits.
fn is_hex(default: &str) -> bool {
    let digits = default.strip_prefix("0x");
    digits.is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Whether a lowercased default is `current_timestamp`, or `current_timestamp(…)` or `now(…)`
/// with nothing or a precision in the brackets.
pub(crate) fn is_now(lower: &str) -> bool {
    let call = |name: &str| {
        let args = lower
            .strip_prefix(name)
            .and_then(|rest| rest.strip_suffix(')'));
        args.is_some_and(|args| args.bytes().all(|b| b.is_ascii_digit()))
    };
    lower == "current_timestamp" || call("current_timestamp(") || call("now(")
}

/// `CURRENT_TIMESTAMP` with the fractional precision of a `datetime(n)` or `timestamp(n)` column,
/// which MySQL requires to match.
pub(crate) fn now(column_type: &str) -> String {
    let lower = column_type.to_ascii_lowercase();
    let precision = ["datetime(", "timestamp("]
        .iter()
        .find_map(|prefix| lower.strip_prefix(prefix)?.split_once(')'))
        .map(|(digits, _)| digits.trim())
        .filter(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));
    match precision {
        Some(digits) if digits != "0" => format!("CURRENT_TIMESTAMP({digits})"),
        _ => "CURRENT_TIMESTAMP".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, column_type: &str) -> ColumnDef {
        ColumnDef {
            name: name.into(),
            column_type: column_type.into(),
            nullable: false,
            default: None,
            auto_increment: false,
            on_update_current_timestamp: false,
            collation: None,
            comment: String::new(),
        }
    }

    /// The SQL that adds `column` to `app`.`t`.
    fn add(column: ColumnDef) -> Result<String> {
        sql(&DdlOp::AddColumn {
            db: "app".into(),
            schema: None,
            table: "t".into(),
            column,
            after: None,
        })
    }

    fn invalid(result: Result<String>) -> bool {
        matches!(result, Err(Error::Invalid(_)))
    }

    #[test]
    fn create_database_sets_charset_from_collation() {
        let create = |collation: &str| {
            sql(&DdlOp::CreateDatabase {
                name: "shop-kz".into(),
                collation: collation.into(),
            })
        };
        assert_eq!(
            create("utf8mb4_unicode_ci").unwrap(),
            "CREATE DATABASE `shop-kz` CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci"
        );
        assert!(invalid(create("utf8mb4_bin; DROP DATABASE x")));
        assert!(invalid(create("")));
    }

    #[test]
    fn change_column_restates_kept_attributes() {
        let updated = ColumnDef {
            nullable: false,
            default: Some("CURRENT_TIMESTAMP".into()),
            on_update_current_timestamp: true,
            comment: "touch".into(),
            ..column("updated_at", "timestamp")
        };
        let op = DdlOp::ChangeColumn {
            db: "app".into(),
            schema: None,
            table: "t".into(),
            from: "updated".into(),
            column: updated,
        };
        assert_eq!(
            sql(&op).unwrap(),
            "ALTER TABLE `app`.`t` CHANGE COLUMN `updated` `updated_at` timestamp NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP COMMENT 'touch'"
        );

        let precise = ColumnDef {
            default: Some("current_timestamp(6)".into()),
            on_update_current_timestamp: true,
            ..column("at", "datetime(6)")
        };
        assert_eq!(
            add(precise).unwrap(),
            "ALTER TABLE `app`.`t` ADD COLUMN `at` datetime(6) NOT NULL DEFAULT CURRENT_TIMESTAMP(6) ON UPDATE CURRENT_TIMESTAMP(6)"
        );
        let text = ColumnDef {
            nullable: true,
            collation: Some("utf8mb4_bin".into()),
            ..column("name", "varchar(50)")
        };
        assert_eq!(
            add(text).unwrap(),
            "ALTER TABLE `app`.`t` ADD COLUMN `name` varchar(50) COLLATE utf8mb4_bin NULL"
        );
        let id = ColumnDef {
            auto_increment: true,
            collation: Some(String::new()),
            ..column("id", "int unsigned")
        };
        assert_eq!(
            add(id).unwrap(),
            "ALTER TABLE `app`.`t` ADD COLUMN `id` int unsigned NOT NULL AUTO_INCREMENT"
        );
    }

    #[test]
    fn defaults_are_literals_except_keywords() {
        let with = |default: &str, nullable: bool, column_type: &str| {
            let sql = add(ColumnDef {
                default: Some(default.into()),
                nullable,
                ..column("c", column_type)
            });
            let sql = sql.unwrap();
            sql.split_once(" DEFAULT ").unwrap().1.to_string()
        };
        assert_eq!(with("it's", false, "varchar(9)"), "'it''s'");
        assert_eq!(with(r"a\b", false, "varchar(9)"), r"'a\\b'");
        assert_eq!(with("", false, "varchar(9)"), "''");
        assert_eq!(with("NULL", true, "varchar(9)"), "NULL");
        assert_eq!(with("null", true, "varchar(9)"), "NULL");
        assert_eq!(with("NULL", false, "varchar(9)"), "'NULL'");
        assert_eq!(
            with("current_timestamp()", false, "timestamp"),
            "CURRENT_TIMESTAMP"
        );
        assert_eq!(with("now()", false, "datetime"), "CURRENT_TIMESTAMP");
        assert_eq!(with("now", false, "varchar(9)"), "'now'");
        assert_eq!(with("(uuid())", false, "varchar(36)"), "'(uuid())'");
        assert_eq!(with("0", false, "int"), "'0'");
    }

    #[test]
    fn binary_defaults_stay_hex() {
        let with = |default: &str, column_type: &str| {
            let sql = add(ColumnDef {
                default: Some(default.into()),
                ..column("c", column_type)
            });
            sql.unwrap().split_once(" DEFAULT ").unwrap().1.to_string()
        };
        assert_eq!(with("0x6162", "varbinary(10)"), "0x6162");
        assert_eq!(with("0xA1b2", "BINARY(2)"), "0xA1b2");
        assert_eq!(with("0x6162", "varchar(10)"), "'0x6162'");
        assert_eq!(with("0x", "varbinary(10)"), "'0x'");
        assert_eq!(with("0x61 OR 1", "varbinary(10)"), "'0x61 OR 1'");
        assert_eq!(with("ab", "varbinary(10)"), "'ab'");
    }

    #[test]
    fn column_type_is_one_type() {
        let allowed = |column_type: &str| add(column("c", column_type)).is_ok();
        assert!(allowed("enum('a,b','c')"));
        assert!(allowed("enum('it''s, ok','x -- y','#','/*','`')"));
        assert!(allowed("decimal(10,2) unsigned"));
        assert!(allowed("set('a','b')"));
        assert!(!allowed("int, DROP COLUMN x"));
        assert!(!allowed("int -- x"));
        assert!(!allowed("int # x"));
        assert!(!allowed("int /* x */"));
        assert!(!allowed("int`"));
        assert!(!allowed("varchar(10)), DROP COLUMN x, ADD y int("));
        assert!(!allowed("enum('a"));
        assert!(!allowed("varchar(10"));
        assert!(allowed(r#"enum("a,b","it""s","'")"#));
        assert!(!allowed(r#"enum("'"), DROP COLUMN x, ADD y enum("'")"#));
        assert!(!allowed(r#"enum("a)"#));
    }

    #[test]
    fn refuses_system_schemas_and_bad_input() {
        assert!(invalid(sql(&DdlOp::DropDatabase {
            name: "mysql".into()
        })));
        assert!(invalid(sql(&DdlOp::DropDatabase {
            name: "Performance_Schema".into()
        })));
        assert!(invalid(sql(&DdlOp::DropTable {
            db: "sys".into(),
            schema: None,
            name: "t".into()
        })));
        assert!(invalid(sql(&DdlOp::AddColumn {
            db: "information_schema".into(),
            schema: None,
            table: "t".into(),
            column: column("c", "int"),
            after: None,
        })));
        assert!(invalid(add(column("c", ""))));
        assert!(invalid(add(column("c", "  "))));
        assert!(invalid(add(column("c", "int; DROP TABLE x"))));
        assert!(invalid(add(column("", "int"))));
        assert!(invalid(sql(&DdlOp::CreateTable {
            db: "app".into(),
            schema: None,
            name: "t".into(),
            columns: vec![],
            primary_key: vec![],
        })));
        assert!(invalid(sql(&DdlOp::DropDatabase {
            name: String::new()
        })));
        assert!(invalid(sql(&DdlOp::DropTable {
            db: "app".into(),
            schema: Some("public".into()),
            name: "t".into()
        })));
    }

    #[test]
    fn names_are_quoted_everywhere() {
        let (db, table) = ("a`b", "x y");
        let op = DdlOp::RenameTable {
            db: db.into(),
            schema: None,
            from: table.into(),
            to: "z".into(),
        };
        assert_eq!(sql(&op).unwrap(), "RENAME TABLE `a``b`.`x y` TO `a``b`.`z`");

        let create = DdlOp::CreateTable {
            db: "д-b.c".into(),
            schema: None,
            name: "t`x".into(),
            columns: vec![
                ColumnDef {
                    auto_increment: true,
                    ..column("id", "int unsigned")
                },
                column("им`я", "varchar(20)"),
            ],
            primary_key: vec!["id".into(), "им`я".into()],
        };
        assert_eq!(
            sql(&create).unwrap(),
            "CREATE TABLE `д-b.c`.`t``x` (`id` int unsigned NOT NULL AUTO_INCREMENT, `им``я` varchar(20) NOT NULL, PRIMARY KEY (`id`, `им``я`))"
        );

        let cases = [
            (
                DdlOp::DropDatabase { name: db.into() },
                "DROP DATABASE `a``b`",
            ),
            (
                DdlOp::EmptyTable {
                    db: db.into(),
                    schema: None,
                    name: table.into(),
                },
                "TRUNCATE TABLE `a``b`.`x y`",
            ),
            (
                DdlOp::DropTable {
                    db: db.into(),
                    schema: None,
                    name: table.into(),
                },
                "DROP TABLE `a``b`.`x y`",
            ),
            (
                DdlOp::AddColumn {
                    db: db.into(),
                    schema: None,
                    table: table.into(),
                    column: column("c d", "int"),
                    after: Some("e`f".into()),
                },
                "ALTER TABLE `a``b`.`x y` ADD COLUMN `c d` int NOT NULL AFTER `e``f`",
            ),
            (
                DdlOp::DropColumn {
                    db: db.into(),
                    schema: None,
                    table: table.into(),
                    name: "c.d".into(),
                },
                "ALTER TABLE `a``b`.`x y` DROP COLUMN `c.d`",
            ),
        ];
        for (op, expected) in cases {
            assert_eq!(sql(&op).unwrap(), expected);
        }
    }

    #[test]
    fn ops_come_tagged_from_the_frontend() {
        let op: DdlOp =
            serde_json::from_str(r#"{"op":"drop_table","db":"app","name":"t"}"#).unwrap();
        assert_eq!(
            op,
            DdlOp::DropTable {
                db: "app".into(),
                schema: None,
                name: "t".into()
            }
        );
    }
}
