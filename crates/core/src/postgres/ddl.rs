//! PostgreSQL structure changes from the same [`DdlOp`] as MySQL's, built here from names and
//! settings so the frontend never sends SQL. Each statement runs on its own through the extended
//! protocol, which takes exactly one; an op of several statements runs them in one transaction,
//! so it applies whole or not at all.

use super::sql::{SYSTEM, is_system_database, is_system_schema, quote_ident, quote_literal};
use super::{PgHandle, browse};
use crate::mysql::browse::ColumnInfo;
use crate::mysql::ddl::{ColumnDef, DdlOp, is_now, now, one_type};
use crate::{Error, Result};
use tokio_postgres::Client;

const PUBLIC: &str = "public";
const CHANGED: &str = "the column changed since the preview; review again";

/// The SQL `op` runs, as the user confirms it: one statement, or several between `BEGIN;` and
/// `COMMIT;`. For a `ChangeColumn`, `now` is the column as it is now, so only what differs is
/// restated, and the new type without its length or precision, as the server names it.
pub fn sql(op: &DdlOp, now: Option<(&ColumnInfo, &str)>) -> Result<String> {
    Ok(script(&statements(op, now)?))
}

fn script(statements: &[String]) -> String {
    match statements {
        [one] => one.clone(),
        many => format!("BEGIN;\n{};\nCOMMIT;", many.join(";\n")),
    }
}

/// [`sql`] for `op`, with what a column change needs read from the server.
pub async fn preview(h: &PgHandle, op: &DdlOp) -> Result<String> {
    let now = match op {
        DdlOp::ChangeColumn { db, .. } => current(&*h.client(db).await?, op).await?,
        _ => None,
    };
    sql(
        op,
        now.as_ref().map(|(column, base)| (column, base.as_str())),
    )
}

/// Builds `op`'s statements and runs them, in one transaction when there are several. They must
/// be exactly the `previewed` SQL the user confirmed, which is compared, never run, so a column
/// changed by someone else in between is refused instead of overwritten. A column change locks
/// its table and reads the column inside its own transaction, so nothing changes it between the
/// comparison and the change.
pub async fn run(h: &PgHandle, op: &DdlOp, previewed: &str) -> Result<()> {
    if let DdlOp::ChangeColumn { db, table, .. } = op {
        let schema = op.schema().unwrap_or(PUBLIC);
        let mut client = h.client(db).await?;
        // Rolled back when dropped before the commit.
        let tx = client.transaction().await?;
        let lock = format!(
            "LOCK TABLE {}.{} IN ACCESS EXCLUSIVE MODE",
            ident(schema)?,
            ident(table)?
        );
        tx.batch_execute(&lock).await?;
        let now = current(tx.client(), op).await?;
        let statements = statements(op, now.as_ref().map(|(c, base)| (c, base.as_str())))?;
        if script(&statements) != previewed {
            return Err(Error::Invalid(CHANGED));
        }
        for statement in &statements {
            tx.execute(statement.as_str(), &[]).await?;
        }
        tx.commit().await?;
        return Ok(());
    }
    let statements = statements(op, None)?;
    if script(&statements) != previewed {
        return Err(Error::Invalid(CHANGED));
    }
    let db = match op {
        DdlOp::CreateDatabase { .. } => h.login_database(),
        DdlOp::DropDatabase { name } => {
            // Our own open client would keep the database busy.
            h.forget(name).await;
            h.login_database()
        }
        DdlOp::CreateTable { db, .. }
        | DdlOp::RenameTable { db, .. }
        | DdlOp::EmptyTable { db, .. }
        | DdlOp::DropTable { db, .. }
        | DdlOp::AddColumn { db, .. }
        | DdlOp::ChangeColumn { db, .. }
        | DdlOp::DropColumn { db, .. } => db,
    };
    let mut client = h.client(db).await?;
    if let [one] = statements.as_slice() {
        client.execute(one.as_str(), &[]).await?;
        return Ok(());
    }
    let tx = client.transaction().await?;
    for statement in &statements {
        if let Err(e) = tx.execute(statement.as_str(), &[]).await {
            let _ = tx.rollback().await;
            return Err(e.into());
        }
    }
    tx.commit().await?;
    Ok(())
}

/// For a `ChangeColumn`, read through `client`: the column as it is now, and the new type without
/// its length or precision as the server names it (`varchar(3)` is `character varying`). `None`
/// for other ops or a column that is not there.
async fn current(client: &Client, op: &DdlOp) -> Result<Option<(ColumnInfo, String)>> {
    let DdlOp::ChangeColumn {
        db,
        table,
        from,
        column,
        ..
    } = op
    else {
        return Ok(None);
    };
    let column_type = pg_type(&column.column_type)?;
    let schema = op.schema().unwrap_or(PUBLIC);
    let columns = browse::structure_of(client, db, schema, table)
        .await?
        .columns;
    let Some(old) = columns.into_iter().find(|c| &c.name == from) else {
        return Ok(None);
    };
    if column_type == old.column_type {
        let base = old.data_type.clone();
        return Ok(Some((old, base)));
    }
    let named = "SELECT format_type(to_regtype($1), -1)";
    let base: Option<String> = client.query_one(named, &[&column_type]).await?.try_get(0)?;
    let base = base.ok_or(Error::Invalid("PostgreSQL knows no such type"))?;
    Ok(Some((old, base)))
}

fn statements(op: &DdlOp, now: Option<(&ColumnInfo, &str)>) -> Result<Vec<String>> {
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
    let schema = op.schema().unwrap_or(PUBLIC);
    if is_system_database(db) || is_system_schema(schema) {
        return Err(Error::Invalid(SYSTEM));
    }
    let table = |name: &str| Ok::<_, Error>(format!("{}.{}", ident(schema)?, ident(name)?));
    Ok(match op {
        CreateDatabase { name, .. } => vec![format!(
            "CREATE DATABASE {} ENCODING 'UTF8' TEMPLATE template0",
            ident(name)?
        )],
        DropDatabase { name } => vec![format!("DROP DATABASE {}", ident(name)?)],
        CreateTable {
            name,
            columns,
            primary_key,
            ..
        } => {
            if columns.is_empty() {
                return Err(Error::Invalid("a table needs at least one column"));
            }
            let table = table(name)?;
            let mut parts: Vec<String> = columns.iter().map(definition).collect::<Result<_>>()?;
            if !primary_key.is_empty() {
                let key: Vec<String> = primary_key
                    .iter()
                    .map(|c| ident(c))
                    .collect::<Result<_>>()?;
                parts.push(format!("PRIMARY KEY ({})", key.join(", ")));
            }
            let create = format!("CREATE TABLE {table} ({})", parts.join(", "));
            let comments = columns
                .iter()
                .filter(|c| !c.comment.is_empty())
                .map(|c| comment(&table, &c.name, &c.comment));
            std::iter::once(create).chain(comments).collect()
        }
        RenameTable { from, to, .. } => {
            vec![format!(
                "ALTER TABLE {} RENAME TO {}",
                table(from)?,
                ident(to)?
            )]
        }
        EmptyTable { name, .. } => vec![format!("TRUNCATE TABLE {}", table(name)?)],
        DropTable { name, .. } => vec![format!("DROP TABLE {}", table(name)?)],
        AddColumn {
            table: name,
            column,
            after,
            ..
        } => {
            if after.is_some() {
                return Err(Error::Invalid("PostgreSQL adds a column at the end"));
            }
            let table = table(name)?;
            let add = format!("ALTER TABLE {table} ADD COLUMN {}", definition(column)?);
            match column.comment.is_empty() {
                true => vec![add],
                false => vec![add, comment(&table, &column.name, &column.comment)],
            }
        }
        ChangeColumn {
            table: name,
            from,
            column,
            ..
        } => {
            let (old, base) = now.ok_or(Error::Invalid("unknown column"))?;
            change(&table(name)?, from, old, column, base)?
        }
        DropColumn {
            table: name,
            name: column,
            ..
        } => vec![format!(
            "ALTER TABLE {} DROP COLUMN {}",
            table(name)?,
            ident(column)?
        )],
    })
}

/// The statements that turn `old` into `new`, only for what differs: rename, type, NOT NULL,
/// default, identity and comment. A new type is converted with `USING col::base`, `base` being
/// the type without its length or precision: an explicit cast to `varchar(3)` would cut a longer
/// value, while assigning to the column refuses it.
fn change(
    table: &str,
    from: &str,
    old: &ColumnInfo,
    new: &ColumnDef,
    base: &str,
) -> Result<Vec<String>> {
    mysql_only(new)?;
    let column_type = pg_type(&new.column_type)?;
    let name = ident(&new.name)?;
    let mut statements = Vec::new();
    if new.name != from {
        let rename = format!(
            "ALTER TABLE {table} RENAME COLUMN {} TO {name}",
            ident(from)?
        );
        statements.push(rename);
    }
    let mut alter = |clause: String| {
        statements.push(format!("ALTER TABLE {table} ALTER COLUMN {name} {clause}"));
    };
    if column_type != old.column_type {
        alter(format!("TYPE {column_type} USING {name}::{base}"));
    }
    if new.nullable != old.nullable {
        alter(match new.nullable {
            true => "DROP NOT NULL".into(),
            false => "SET NOT NULL".into(),
        });
    }
    if new.default != old.default {
        alter(match &new.default {
            None => "DROP DEFAULT".into(),
            Some(value) => format!("SET DEFAULT {}", default(value, new.nullable, column_type)),
        });
    }
    if new.auto_increment != old.extra.contains("identity") {
        alter(match new.auto_increment {
            true => "ADD GENERATED BY DEFAULT AS IDENTITY".into(),
            false => "DROP IDENTITY".into(),
        });
    }
    if new.comment != old.comment {
        statements.push(comment(table, &new.name, &new.comment));
    }
    match statements.is_empty() {
        true => Err(Error::Invalid("nothing was changed")),
        false => Ok(statements),
    }
}

fn ident(name: &str) -> Result<String> {
    match name.is_empty() {
        true => Err(Error::Invalid("enter a name")),
        false => Ok(quote_ident(name)),
    }
}

/// The trimmed column type, if it is one type in the characters a PostgreSQL type name needs:
/// letters of any script, digits, `_`, spaces, dots, double quotes, brackets and commas. Quotes,
/// backslashes and `$` would let it carry other clauses.
fn pg_type(text: &str) -> Result<&str> {
    let text = one_type(text)?;
    let allowed = |c: char| c.is_alphanumeric() || " _.\"()[],".contains(c);
    match text.chars().all(allowed) {
        true => Ok(text),
        false => Err(Error::Invalid(
            "enter one column type, such as varchar(255)",
        )),
    }
}

/// Refuses what only MySQL has; the form hides both for PostgreSQL.
fn mysql_only(column: &ColumnDef) -> Result<()> {
    if column.on_update_current_timestamp {
        return Err(Error::Invalid(
            "PostgreSQL has no ON UPDATE CURRENT_TIMESTAMP",
        ));
    }
    match column.collation.as_deref().is_some_and(|c| !c.is_empty()) {
        true => Err(Error::Invalid(
            "a column collation can't be set here for PostgreSQL",
        )),
        false => Ok(()),
    }
}

/// `"name" type NULL|NOT NULL [DEFAULT d] [GENERATED BY DEFAULT AS IDENTITY]`
fn definition(column: &ColumnDef) -> Result<String> {
    mysql_only(column)?;
    let column_type = pg_type(&column.column_type)?;
    let mut sql = format!("{} {column_type}", ident(&column.name)?);
    sql += if column.nullable {
        " NULL"
    } else {
        " NOT NULL"
    };
    if let Some(value) = &column.default {
        sql += &format!(" DEFAULT {}", default(value, column.nullable, column_type));
    }
    if column.auto_increment {
        sql += " GENERATED BY DEFAULT AS IDENTITY";
    }
    Ok(sql)
}

/// A default as a literal, except `NULL` on a nullable column and `CURRENT_TIMESTAMP` or `NOW()`
/// in any case, with or without a precision.
fn default(value: &str, nullable: bool, column_type: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "null" if nullable => "NULL".into(),
        lower if is_now(lower) => now(column_type),
        _ => quote_literal(value),
    }
}

/// `COMMENT ON COLUMN`, `IS NULL` to remove it.
fn comment(table: &str, column: &str, text: &str) -> String {
    let text = match text.is_empty() {
        true => "NULL".into(),
        false => quote_literal(text),
    };
    format!(
        "COMMENT ON COLUMN {table}.{} IS {text}",
        quote_ident(column)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Error;
    use crate::mysql::ddl::ColumnDef;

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

    fn info(name: &str, column_type: &str) -> ColumnInfo {
        ColumnInfo {
            name: name.into(),
            column_type: column_type.into(),
            data_type: column_type.into(),
            nullable: true,
            default: Some("abc".into()),
            extra: String::new(),
            comment: "old".into(),
            collation: None,
            generated: false,
        }
    }

    fn invalid(result: Result<String>) -> bool {
        matches!(result, Err(Error::Invalid(_)))
    }

    fn some(s: &str) -> Option<String> {
        Some(s.into())
    }

    #[test]
    fn each_op_renders_postgres_sql() {
        let (db, schema) = ("shop \"kz\"", some("app\"x"));
        let cases = [
            (
                DdlOp::CreateDatabase {
                    name: db.into(),
                    collation: String::new(),
                },
                "CREATE DATABASE \"shop \"\"kz\"\"\" ENCODING 'UTF8' TEMPLATE template0",
            ),
            (
                DdlOp::DropDatabase { name: db.into() },
                "DROP DATABASE \"shop \"\"kz\"\"\"",
            ),
            (
                DdlOp::RenameTable {
                    db: db.into(),
                    schema: schema.clone(),
                    from: "x y".into(),
                    to: "z".into(),
                },
                "ALTER TABLE \"app\"\"x\".\"x y\" RENAME TO \"z\"",
            ),
            (
                DdlOp::EmptyTable {
                    db: db.into(),
                    schema: None,
                    name: "t".into(),
                },
                "TRUNCATE TABLE \"public\".\"t\"",
            ),
            (
                DdlOp::DropTable {
                    db: db.into(),
                    schema: schema.clone(),
                    name: "t".into(),
                },
                "DROP TABLE \"app\"\"x\".\"t\"",
            ),
            (
                DdlOp::AddColumn {
                    db: db.into(),
                    schema: schema.clone(),
                    table: "t".into(),
                    column: ColumnDef {
                        nullable: true,
                        default: some(r"it's \ ok"),
                        ..column("им\"я", "varchar(20)")
                    },
                    after: None,
                },
                "ALTER TABLE \"app\"\"x\".\"t\" ADD COLUMN \"им\"\"я\" varchar(20) NULL DEFAULT E'it''s \\\\ ok'",
            ),
            (
                DdlOp::DropColumn {
                    db: db.into(),
                    schema: schema.clone(),
                    table: "t".into(),
                    name: "c.d".into(),
                },
                "ALTER TABLE \"app\"\"x\".\"t\" DROP COLUMN \"c.d\"",
            ),
            (
                DdlOp::CreateTable {
                    db: db.into(),
                    schema: schema.clone(),
                    name: "t".into(),
                    columns: vec![
                        ColumnDef {
                            auto_increment: true,
                            ..column("id", "integer")
                        },
                        ColumnDef {
                            default: some("now()"),
                            ..column("at", "timestamp(3) with time zone")
                        },
                    ],
                    primary_key: vec!["id".into()],
                },
                "CREATE TABLE \"app\"\"x\".\"t\" (\"id\" integer NOT NULL GENERATED BY DEFAULT AS IDENTITY, \
                 \"at\" timestamp(3) with time zone NOT NULL DEFAULT CURRENT_TIMESTAMP(3), PRIMARY KEY (\"id\"))",
            ),
        ];
        for (op, expected) in cases {
            assert_eq!(sql(&op, None).unwrap(), expected);
        }

        let commented = DdlOp::AddColumn {
            db: db.into(),
            schema: None,
            table: "t".into(),
            column: ColumnDef {
                comment: "who's".into(),
                ..column("c", "text")
            },
            after: None,
        };
        assert_eq!(
            sql(&commented, None).unwrap(),
            "BEGIN;\n\
             ALTER TABLE \"public\".\"t\" ADD COLUMN \"c\" text NOT NULL;\n\
             COMMENT ON COLUMN \"public\".\"t\".\"c\" IS 'who''s';\n\
             COMMIT;"
        );
    }

    #[test]
    fn a_column_edit_is_one_transaction_of_what_changed() {
        let change = |column: ColumnDef| DdlOp::ChangeColumn {
            db: "shop".into(),
            schema: some("app"),
            table: "t".into(),
            from: "name".into(),
            column,
        };
        let old = info("name", "text");
        let all = ColumnDef {
            nullable: false,
            default: None,
            auto_increment: false,
            comment: String::new(),
            ..column("title", "character varying(50)")
        };
        // The server names the new type without its length, so narrowing fails instead of cutting.
        assert_eq!(
            sql(&change(all), Some((&old, "character varying"))).unwrap(),
            "BEGIN;\n\
             ALTER TABLE \"app\".\"t\" RENAME COLUMN \"name\" TO \"title\";\n\
             ALTER TABLE \"app\".\"t\" ALTER COLUMN \"title\" TYPE character varying(50) USING \"title\"::character varying;\n\
             ALTER TABLE \"app\".\"t\" ALTER COLUMN \"title\" SET NOT NULL;\n\
             ALTER TABLE \"app\".\"t\" ALTER COLUMN \"title\" DROP DEFAULT;\n\
             COMMENT ON COLUMN \"app\".\"t\".\"title\" IS NULL;\n\
             COMMIT;"
        );

        let kept = ColumnDef {
            nullable: true,
            default: some("abc"),
            comment: "old".into(),
            ..column("name", "text")
        };
        let now = Some((&old, "text"));
        assert!(invalid(sql(&change(kept.clone()), now)), "nothing changed");
        let identity = ColumnDef {
            auto_increment: true,
            ..kept.clone()
        };
        assert_eq!(
            sql(&change(identity), now).unwrap(),
            "ALTER TABLE \"app\".\"t\" ALTER COLUMN \"name\" ADD GENERATED BY DEFAULT AS IDENTITY"
        );
        let default = ColumnDef {
            default: some("NULL"),
            ..kept.clone()
        };
        assert_eq!(
            sql(&change(default), now).unwrap(),
            "ALTER TABLE \"app\".\"t\" ALTER COLUMN \"name\" SET DEFAULT NULL"
        );
        assert!(invalid(sql(&change(kept), None)), "an unknown column");
    }

    #[test]
    fn refuses_system_names_and_mysql_only_settings() {
        let drop = |name: &str| sql(&DdlOp::DropDatabase { name: name.into() }, None);
        assert!(invalid(drop("template0")));
        assert!(invalid(drop("template1")));
        assert!(invalid(drop("")));
        let in_schema = |db: &str, schema: &str| {
            sql(
                &DdlOp::DropTable {
                    db: db.into(),
                    schema: some(schema),
                    name: "t".into(),
                },
                None,
            )
        };
        assert!(invalid(in_schema("template1", "public")));
        assert!(invalid(in_schema("shop", "pg_catalog")));
        assert!(invalid(in_schema("shop", "information_schema")));
        assert!(invalid(in_schema("shop", "pg_toast")));
        let add = |column: ColumnDef, after: Option<&str>| {
            sql(
                &DdlOp::AddColumn {
                    db: "shop".into(),
                    schema: None,
                    table: "t".into(),
                    column,
                    after: after.map(Into::into),
                },
                None,
            )
        };
        assert!(add(column("c", "integer"), None).is_ok());
        assert!(invalid(add(column("c", "integer"), Some("id"))));
        assert!(invalid(add(column("c", "int; DROP TABLE x"), None)));
        let injected = r"text DEFAULT '\', DROP COLUMN code --'";
        assert!(
            one_type(injected).is_ok(),
            "only the character check refuses it"
        );
        assert!(invalid(add(column("c", injected), None)));
        assert!(invalid(add(column("c", "text COLLATE \"C\" $$"), None)));
        for allowed in [
            "numeric(10,2)",
            "timestamp(3) with time zone",
            "\"My Type\"[]",
            "app.mood",
            "\"статус\"",
            "\"схема\".\"қалып\"[]",
        ] {
            assert!(add(column("c", allowed), None).is_ok(), "{allowed}");
        }
        let on_update = ColumnDef {
            on_update_current_timestamp: true,
            ..column("c", "timestamp")
        };
        assert!(invalid(add(on_update, None)));
        let collated = ColumnDef {
            collation: some("utf8mb4_bin"),
            ..column("c", "text")
        };
        assert!(invalid(add(collated, None)));
    }
}
