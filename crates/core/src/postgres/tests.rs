use super::*;
use crate::mysql::browse::Cell;
use crate::mysql::ddl::{ColumnDef, DdlOp};
use crate::mysql::export::{Progress, Stage};
use crate::mysql::sql::{Filter, FilterOp, RowsQuery, Sort};
use crate::mysql::tools::{Tool, Tools};
use crate::ssh::tests::{HOST_KEY_A, PASSWORD, WAIT, password_target, serve, temp_db, trust};
use tokio::time::timeout;

#[test]
fn version_and_tls_hint() {
    assert_eq!(parse_version(180007), (18, 7, 0));
    assert_eq!(parse_version(90624), (9, 6, 24));
    let tls = "FATAL: no pg_hba.conf entry for host \"10.0.0.2\", user \"app\", database \"shop\", no encryption";
    assert_eq!(refused(tls.into(), false), format!("{tls}\n{TLS_HINT}"));
    assert_eq!(refused(tls.into(), true), tls);
    assert_eq!(refused("FATAL: nope".into(), false), "FATAL: nope");
}

/// A direct target for the server in `COMMANDER_TEST_PG`
/// (`postgres://user:password@host:port/database`), or `None` when it is unset and the
/// integration tests skip.
pub(crate) fn test_target() -> Option<PgTarget> {
    let url = std::env::var("COMMANDER_TEST_PG").ok()?;
    let parse = || {
        let rest = url.strip_prefix("postgres://")?;
        let (login, rest) = rest.rsplit_once('@')?;
        let (user, password) = login.split_once(':')?;
        let (address, database) = rest.split_once('/')?;
        let (host, port) = address.rsplit_once(':')?;
        Some(PgTarget {
            ssh: None,
            endpoint: Endpoint::Tcp(host.into(), port.parse().ok()?),
            user: user.into(),
            password: Some(Zeroizing::new(password.into())),
            database: database.into(),
        })
    };
    Some(parse().expect("COMMANDER_TEST_PG is not postgres://user:password@host:port/db"))
}

/// The first event of a session for `target`, with the session kept open.
async fn start(target: PgTarget) -> (PgSession, Option<Event>, tempfile::TempDir) {
    let (dir, db) = temp_db();
    let (session, mut events) = PgSession::start(target, db);
    let first = timeout(WAIT, events.recv()).await.unwrap();
    (session, first, dir)
}

/// Connects to the server in `COMMANDER_TEST_PG`, or `None` to skip.
pub(crate) async fn connected() -> Option<(PgHandle, PgSession, tempfile::TempDir)> {
    let (session, first, dir) = start(test_target()?).await;
    match first {
        Some(Event::Connected) => Some((session.handle().unwrap(), session, dir)),
        Some(Event::Closed(reason)) => panic!("login failed: {reason}"),
        _ => panic!("expected Connected first"),
    }
}

#[tokio::test]
async fn direct_login_with_scram() {
    let Some((h, session, _dir)) = connected().await else {
        return;
    };
    let server = h.server();
    assert_eq!(server.flavor, Flavor::Postgres);
    assert!(server.version >= (13, 0, 0), "{:?}", server.version);
    assert_eq!(server.current_user, "commander_test");
    assert_eq!(h.login_database(), "postgres");
    let client = h.client("postgres").await.unwrap();
    let one: i32 = client.query_one("SELECT 1", &[]).await.unwrap().get(0);
    assert_eq!(one, 1);
    drop(client);
    drop(session);
}

#[tokio::test]
async fn login_through_the_ssh_forward() {
    let Some(direct) = test_target() else {
        return;
    };
    let (port, _) = serve(&[HOST_KEY_A]).await;
    let (dir, db) = temp_db();
    trust(&db, port);
    // The test SSH server opens direct-tcpip channels to 127.0.0.1 on the asked port.
    let Endpoint::Tcp(_, pg_port) = direct.endpoint else {
        panic!("a TCP endpoint")
    };
    let target = PgTarget {
        ssh: Some(password_target(port, Some(PASSWORD))),
        endpoint: Endpoint::Tcp("127.0.0.1".into(), pg_port),
        ..direct
    };
    let (session, mut events) = PgSession::start(target, db);
    match timeout(WAIT, events.recv()).await.unwrap() {
        Some(Event::Connected) => {}
        _ => panic!("expected Connected"),
    }
    let h = session.handle().unwrap();
    assert_eq!(h.server().current_user, "commander_test");
    let scratch_db = "commander_test_ssh";
    scratch(&h, scratch_db).await;
    let other = h.client(scratch_db).await.unwrap();
    let name: String = other
        .query_one("SELECT current_database()::text", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(
        name, scratch_db,
        "a second database through the same forward"
    );
    drop(other);
    drop_scratch(&h, scratch_db).await;
    drop(session);
    drop(dir);
}

/// A fresh, empty database `name` on the test server; [`drop_scratch`] removes it.
pub(crate) async fn scratch(h: &PgHandle, name: &str) {
    let login = h.client(h.login_database()).await.unwrap();
    let quoted = sql::quote_ident(name);
    let drop = format!("DROP DATABASE IF EXISTS {quoted}");
    login.batch_execute(&drop).await.unwrap();
    // From template0: a create from template1 fails while anyone is connected to it.
    let create = format!("CREATE DATABASE {quoted} TEMPLATE template0");
    login.batch_execute(&create).await.unwrap();
}

pub(crate) async fn drop_scratch(h: &PgHandle, name: &str) {
    h.forget(name).await;
    let login = h.client(h.login_database()).await.unwrap();
    let drop = format!("DROP DATABASE {}", sql::quote_ident(name));
    login.batch_execute(&drop).await.unwrap();
}

/// Runs `statements` in `db` as the test account.
pub(crate) async fn setup(h: &PgHandle, db: &str, statements: &str) {
    let client = h.client(db).await.unwrap();
    client.batch_execute(statements).await.unwrap();
}

fn query(sort: Option<&str>, filters: Vec<Filter>) -> RowsQuery {
    RowsQuery {
        page: 0,
        per_page: 25,
        sort: sort.map(|column| Sort {
            column: column.into(),
            desc: true,
        }),
        filters,
    }
}

#[tokio::test]
async fn browse_quoted_cyrillic_names_in_a_schema() {
    let Some((h, _session, _dir)) = connected().await else {
        return;
    };
    let db = "commander_test_browse \"x\" й";
    let (schema, table, name) = ("схема \"s\".x", "таблица \"t\".y-z", "им\"я x");
    scratch(&h, db).await;
    let full = format!("{}.{}", sql::quote_ident(schema), sql::quote_ident(table));
    let long = "ж".repeat(1500);
    setup(
        &h,
        db,
        &format!(
            "CREATE SCHEMA {schema_q};
             CREATE TABLE {full} (id integer PRIMARY KEY, {name_q} text, data bytea);
             INSERT INTO {full} VALUES (1, '{long}', '\\x000102'), (2, '50%_off', NULL);
             CREATE TABLE public.plain (note text);",
            schema_q = sql::quote_ident(schema),
            name_q = sql::quote_ident(name),
        ),
    )
    .await;

    let databases = browse::databases(&h).await.unwrap();
    assert!(databases.iter().any(|d| d.name == db && !d.system));
    assert!(databases.iter().any(|d| d.name == "template1" && d.system));
    assert!(
        !databases.iter().any(|d| d.name == "template0"),
        "it takes no connections"
    );
    let tables = browse::tables(&h, db).await.unwrap();
    let names: Vec<_> = tables
        .iter()
        .map(|t| (t.schema.as_deref().unwrap(), t.name.as_str(), t.view))
        .collect();
    assert_eq!(names, [("public", "plain", false), (schema, table, false)]);

    let structure = browse::structure(&h, db, schema, table).await.unwrap();
    assert_eq!(structure.key, Some(vec!["id".to_string()]));
    assert_eq!(structure.columns[1].name, name);
    assert_eq!(structure.columns[2].data_type, "bytea");
    assert_eq!(structure.indexes[0].columns, ["id"]);

    let page = browse::rows(&h, db, schema, table, &query(Some(name), vec![]))
        .await
        .unwrap();
    assert_eq!(page.columns, ["id", name, "data"]);
    assert_eq!((page.total, page.estimated), (2, false));
    let cut = Cell::Text {
        text: "ж".repeat(1000),
        truncated: true,
    };
    assert_eq!(page.rows[0][1..], [cut, Cell::Binary { len: 3 }]);
    assert_eq!(page.rows[1][2], Cell::Null);

    let contains = Filter {
        column: name.into(),
        op: FilterOp::Contains,
        value: "%_".into(),
    };
    let filtered = browse::rows(&h, db, schema, table, &query(None, vec![contains]))
        .await
        .unwrap();
    assert_eq!(filtered.total, 1, "% and _ match only themselves");
    let equal = Filter {
        column: "id".into(),
        op: FilterOp::Eq,
        value: "2".into(),
    };
    let by_id = browse::rows(&h, db, schema, table, &query(None, vec![equal]))
        .await
        .unwrap();
    assert_eq!(by_id.rows.len(), 1);

    let key = [("id".to_string(), "1".to_string())];
    let row = browse::row(&h, db, schema, table, &key).await.unwrap();
    let whole = Cell::Text {
        text: long,
        truncated: false,
    };
    assert_eq!(row[1], (name.to_string(), whole));

    let keyless = browse::structure(&h, db, "public", "plain").await.unwrap();
    assert_eq!(keyless.key, None);
    let picked = browse::row(&h, db, "public", "plain", &[("note".into(), "x".into())]).await;
    assert!(matches!(picked, Err(Error::Invalid(_))));

    drop_scratch(&h, db).await;
}

#[tokio::test]
async fn foreign_keys_across_schemas_carry_labels() {
    let Some((h, _session, _dir)) = connected().await else {
        return;
    };
    let db = "commander_test_fk";
    scratch(&h, db).await;
    let long = "ж".repeat(70);
    setup(
        &h,
        db,
        &format!(
            "CREATE SCHEMA \"люди\";
             CREATE TABLE \"люди\".users (id bigint PRIMARY KEY, age integer, title varchar(100));
             CREATE TABLE public.orders (id integer PRIMARY KEY, user_id bigint
                 CONSTRAINT by_user REFERENCES \"люди\".users (id));
             INSERT INTO \"люди\".users VALUES (1, 30, 'Ann'), (2, 40, '{long}');
             INSERT INTO public.orders VALUES (10, 1), (11, 2), (12, NULL);"
        ),
    )
    .await;

    let structure = browse::structure(&h, db, "public", "orders").await.unwrap();
    let key = &structure.foreign_keys[0];
    assert_eq!(key.name, "by_user");
    assert_eq!(key.columns, ["user_id"]);
    assert_eq!(
        (
            key.ref_db.as_str(),
            key.ref_schema.as_deref(),
            key.ref_table.as_str()
        ),
        (db, Some("люди"), "users")
    );
    assert_eq!(key.ref_columns, ["id"]);

    let page = browse::rows(&h, db, "public", "orders", &query(None, vec![]))
        .await
        .unwrap();
    let labels = &page.labels["user_id"];
    assert_eq!(labels.len(), 2);
    assert_eq!(labels["1"], "Ann");
    assert_eq!(labels["2"], format!("{}…", "ж".repeat(60)));

    drop_scratch(&h, db).await;
}

#[tokio::test]
async fn wrong_password_shows_postgres_message() {
    let Some(target) = test_target() else {
        return;
    };
    let target = PgTarget {
        password: Some(Zeroizing::new("not-the-password".into())),
        ..target
    };
    let (_session, first, _dir) = start(target).await;
    match first {
        Some(Event::Closed(reason)) => assert!(
            reason.contains("password authentication failed for user \"commander_test\""),
            "{reason}"
        ),
        _ => panic!("expected Closed"),
    }
}

#[tokio::test]
async fn unreachable_endpoint_through_ssh_says_so() {
    let (port, _) = serve(&[HOST_KEY_A]).await;
    let (dir, db) = temp_db();
    trust(&db, port);
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .unwrap()
        .port();
    let target = PgTarget {
        ssh: Some(password_target(port, Some(PASSWORD))),
        endpoint: Endpoint::Tcp("127.0.0.1".into(), closed),
        user: "app".into(),
        password: None,
        database: "postgres".into(),
    };
    let (_session, mut events) = PgSession::start(target, db);
    match timeout(WAIT, events.recv()).await.unwrap() {
        Some(Event::Closed(reason)) => {
            let shown = format!("Could not reach 127.0.0.1:{closed}: ");
            assert!(reason.starts_with(&shown), "{reason}");
        }
        _ => panic!("expected Closed"),
    }
    drop(dir);
}

fn key(column: &str, value: &str) -> Vec<(String, String)> {
    vec![(column.into(), value.into())]
}

fn set(column: &str, value: Option<&str>) -> Vec<(String, Option<String>)> {
    vec![(column.into(), value.map(Into::into))]
}

/// The rows of `select` in `db`, every value as text.
async fn texts(h: &PgHandle, db: &str, select: &str) -> Vec<Vec<Option<String>>> {
    let client = h.client(db).await.unwrap();
    let rows = client.query(select, &[]).await.unwrap();
    let row = |row: &tokio_postgres::Row| (0..row.len()).map(|at| row.get(at)).collect();
    rows.iter().map(row).collect()
}

#[tokio::test]
async fn same_value_update_succeeds_and_keeps_other_columns() {
    let Some((h, _session, _dir)) = connected().await else {
        return;
    };
    let db = "commander_test_edit_same";
    scratch(&h, db).await;
    setup(
        &h,
        db,
        "CREATE TABLE t (id integer PRIMARY KEY, email varchar(10), r real, d numeric(10,4),
             at timestamp(6) with time zone, code char(3) UNIQUE NOT NULL);
         INSERT INTO t VALUES (1, 'a@b.com', 0.1, 1.2300, '2024-01-02 03:04:05.123456+05', 'abc'),
             (2, 'x@y.com', 1, 1, now(), 'a');",
    )
    .await;
    let others = "SELECT r::text, d::text, at::text FROM t WHERE id = 1";
    let before = texts(&h, db, others).await;

    let email = set("email", Some("a@b.com"));
    edit::update_row(&h, db, "public", "t", &key("id", "1"), &email)
        .await
        .unwrap();
    let new_email = set("email", Some("new@b.com"));
    edit::update_row(&h, db, "public", "t", &key("id", "1"), &new_email)
        .await
        .unwrap();
    assert_eq!(texts(&h, db, others).await, before);
    let by_other_column =
        edit::update_row(&h, db, "public", "t", &key("code", "abc"), &email).await;
    assert!(matches!(by_other_column, Err(Error::Invalid(_))));

    let too_long = set("email", Some("far-too-long@b.com"));
    let refused = edit::update_row(&h, db, "public", "t", &key("id", "2"), &too_long).await;
    match refused {
        Err(Error::Postgres(reason)) => assert!(reason.contains("too long"), "{reason}"),
        _ => panic!("a value too long for varchar(10) must be refused, not cut"),
    }
    let emails = texts(&h, db, "SELECT email FROM t ORDER BY id").await;
    assert_eq!(
        emails,
        [[Some("new@b.com".into())], [Some("x@y.com".into())]]
    );

    drop_scratch(&h, db).await;
}

#[tokio::test]
async fn missing_row_writes_nothing() {
    let Some((h, _session, _dir)) = connected().await else {
        return;
    };
    let db = "commander_test_edit_missing";
    scratch(&h, db).await;
    let create = "CREATE TABLE t (id integer PRIMARY KEY); INSERT INTO t VALUES (1), (2);";
    setup(&h, db, create).await;
    let keys = [key("id", "1"), key("id", "99"), key("id", "2")];
    let deleted = edit::delete_rows(&h, db, "public", "t", &keys).await;
    assert!(deleted.unwrap_err().to_string().contains("refresh"));
    let three = set("id", Some("3"));
    let changed = edit::update_row(&h, db, "public", "t", &key("id", "99"), &three).await;
    assert!(changed.unwrap_err().to_string().contains("refresh"));
    let left = texts(&h, db, "SELECT id::text FROM t ORDER BY t.id").await;
    assert_eq!(left, [[Some("1".into())], [Some("2".into())]]);

    drop_scratch(&h, db).await;
}

#[tokio::test]
async fn deleting_two_rows_by_key_deletes_exactly_two() {
    let Some((h, _session, _dir)) = connected().await else {
        return;
    };
    let db = "commander_test_edit_delete";
    scratch(&h, db).await;
    setup(
        &h,
        db,
        "CREATE TABLE t (a integer, b text, PRIMARY KEY (a, b));
         INSERT INTO t VALUES (1, 'x'), (1, 'y'), (2, 'x');",
    )
    .await;
    let pair = |a: &str, b: &str| vec![("b".to_string(), b.to_string()), ("a".into(), a.into())];
    edit::delete_rows(&h, db, "public", "t", &[pair("1", "x"), pair("2", "x")])
        .await
        .unwrap();
    let left = texts(&h, db, "SELECT a::text, b FROM t").await;
    assert_eq!(left, [[Some("1".into()), Some("y".into())]]);

    drop_scratch(&h, db).await;
}

#[tokio::test]
async fn keyless_table_is_read_only() {
    let Some((h, _session, _dir)) = connected().await else {
        return;
    };
    let db = "commander_test_edit_keyless";
    scratch(&h, db).await;
    let create = "CREATE TABLE t (a integer, b text); INSERT INTO t VALUES (1, 'x');";
    setup(&h, db, create).await;
    let keyless = "this table has no primary or unique key, so its rows can't be edited safely";
    let refused = |result: Result<()>| matches!(result, Err(Error::Invalid(m)) if m == keyless);
    let b = set("b", Some("y"));
    assert!(refused(
        edit::update_row(&h, db, "public", "t", &key("a", "1"), &b).await
    ));
    assert!(refused(edit::insert_row(&h, db, "public", "t", &b).await));
    assert!(refused(
        edit::delete_rows(&h, db, "public", "t", &[key("a", "1")]).await
    ));
    let left = texts(&h, db, "SELECT b FROM t").await;
    assert_eq!(left, [[Some("x".to_string())]]);

    drop_scratch(&h, db).await;
}

#[tokio::test]
async fn identity_insert() {
    let Some((h, _session, _dir)) = connected().await else {
        return;
    };
    let db = "commander_test_edit_identity";
    scratch(&h, db).await;
    setup(
        &h,
        db,
        "CREATE TABLE t (id integer GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, name text,
             at timestamptz NOT NULL DEFAULT now());
         CREATE TABLE a (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, n integer);",
    )
    .await;
    let structure = browse::structure(&h, db, "public", "t").await.unwrap();
    assert_eq!(structure.columns[0].extra, "identity");
    assert_eq!(structure.columns[2].default.as_deref(), Some("now()"));
    edit::insert_row(&h, db, "public", "t", &set("name", Some("Ann")))
        .await
        .unwrap();
    edit::insert_row(&h, db, "public", "t", &[]).await.unwrap();
    let given = [
        ("id".to_string(), Some("10".to_string())),
        ("name".into(), None),
    ];
    edit::insert_row(&h, db, "public", "t", &given)
        .await
        .unwrap();
    let rows = texts(&h, db, "SELECT id::text, name FROM t ORDER BY t.id").await;
    assert_eq!(
        rows,
        [
            [Some("1".into()), Some("Ann".into())],
            [Some("2".into()), None],
            [Some("10".into()), None]
        ]
    );
    edit::insert_row(&h, db, "public", "a", &set("n", Some("5")))
        .await
        .unwrap();
    let always = edit::insert_row(&h, db, "public", "a", &set("id", Some("7"))).await;
    assert!(matches!(always, Err(Error::Postgres(_))), "{always:?}");
    let rows = texts(&h, db, "SELECT id::text, n::text FROM a").await;
    assert_eq!(rows, [[Some("1".into()), Some("5".into())]]);

    drop_scratch(&h, db).await;
}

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

/// Runs `op` the way the confirm dialog does: preview, then run what was shown.
async fn confirm(h: &PgHandle, op: &DdlOp) -> Result<()> {
    let shown = ddl::preview(h, op).await?;
    ddl::run(h, op, &shown).await
}

fn change_name(db: &str, column: ColumnDef) -> DdlOp {
    DdlOp::ChangeColumn {
        db: db.into(),
        schema: None,
        table: "t".into(),
        from: "name".into(),
        column,
    }
}

#[tokio::test]
async fn narrowing_a_type_fails_and_keeps_the_data() {
    let Some((h, _session, _dir)) = connected().await else {
        return;
    };
    let db = "commander_test_ddl_narrow";
    scratch(&h, db).await;
    let create = "CREATE TABLE t (id integer PRIMARY KEY, name varchar(50));
                  INSERT INTO t VALUES (1, 'abcdefghij');";
    setup(&h, db, create).await;
    let narrow = change_name(
        db,
        ColumnDef {
            nullable: true,
            ..column("name", "varchar(3)")
        },
    );
    let shown = ddl::preview(&h, &narrow).await.unwrap();
    assert_eq!(
        shown,
        "ALTER TABLE \"public\".\"t\" ALTER COLUMN \"name\" TYPE varchar(3) \
         USING \"name\"::character varying"
    );
    match ddl::run(&h, &narrow, &shown).await {
        Err(Error::Postgres(reason)) => assert!(reason.contains("too long"), "{reason}"),
        _ => panic!("ten characters don't fit varchar(3)"),
    }
    let rows = texts(&h, db, "SELECT name FROM t").await;
    assert_eq!(rows, [[Some("abcdefghij".to_string())]]);
    let columns = browse::structure(&h, db, "public", "t")
        .await
        .unwrap()
        .columns;
    assert_eq!(columns[1].column_type, "character varying(50)");

    drop_scratch(&h, db).await;
}

#[tokio::test]
async fn a_column_changed_since_the_preview_is_refused() {
    let Some((h, _session, _dir)) = connected().await else {
        return;
    };
    let db = "commander_test_ddl_stale";
    scratch(&h, db).await;
    setup(
        &h,
        db,
        "CREATE TABLE t (id integer PRIMARY KEY, name text);",
    )
    .await;
    let comment = change_name(
        db,
        ColumnDef {
            nullable: true,
            comment: "who".into(),
            ..column("name", "text")
        },
    );
    let shown = ddl::preview(&h, &comment).await.unwrap();
    setup(&h, db, "ALTER TABLE t ALTER COLUMN name TYPE varchar(20)").await;
    let stale = "the column changed since the preview; review again";
    match ddl::run(&h, &comment, &shown).await {
        Err(Error::Invalid(reason)) => assert_eq!(reason, stale),
        _ => panic!("the change must be refused"),
    }
    let columns = browse::structure(&h, db, "public", "t")
        .await
        .unwrap()
        .columns;
    let kept = (columns[1].column_type.as_str(), columns[1].comment.as_str());
    assert_eq!(kept, ("character varying(20)", ""));

    drop_scratch(&h, db).await;
}

#[tokio::test]
async fn a_cyrillic_enum_column_takes_a_comment() {
    let Some((h, _session, _dir)) = connected().await else {
        return;
    };
    let db = "commander_test_ddl_enum";
    scratch(&h, db).await;
    setup(
        &h,
        db,
        "CREATE TYPE \"статус\" AS ENUM ('new', 'done');
         CREATE TABLE t (id integer PRIMARY KEY, \"статус\" \"статус\" NOT NULL);",
    )
    .await;
    let now = browse::structure(&h, db, "public", "t").await.unwrap();
    let state = &now.columns[1];
    assert_eq!(state.column_type, "\"статус\"");
    let commented = DdlOp::ChangeColumn {
        db: db.into(),
        schema: None,
        table: "t".into(),
        from: "статус".into(),
        column: ColumnDef {
            comment: "қалып".into(),
            ..column("статус", &state.column_type)
        },
    };
    confirm(&h, &commented).await.unwrap();
    let after = browse::structure(&h, db, "public", "t").await.unwrap();
    let state = &after.columns[1];
    let kept = (state.column_type.as_str(), state.comment.as_str());
    assert_eq!(kept, ("\"статус\"", "қалып"));

    drop_scratch(&h, db).await;
}

#[tokio::test]
async fn float_keys_stay_exact_whatever_the_settings() {
    let Some((h, _session, _dir)) = connected().await else {
        return;
    };
    let db = "commander_test_float";
    scratch(&h, db).await;
    // Dropped with the scratch database.
    let pin = format!(
        "ALTER DATABASE {} SET extra_float_digits = 0",
        sql::quote_ident(db)
    );
    setup(&h, h.login_database(), &pin).await;
    setup(
        &h,
        db,
        "CREATE TABLE f (k float8 PRIMARY KEY, v text);
         INSERT INTO f VALUES (0.1::float8 + 0.2::float8, 'first'), (0.3, 'second');",
    )
    .await;
    let settings = texts(
        &h,
        db,
        "SELECT setting, source FROM pg_settings
         WHERE name IN ('extra_float_digits', 'DateStyle', 'IntervalStyle') ORDER BY name",
    )
    .await;
    let setting = |at: usize| settings[at][0].clone().unwrap();
    assert!(setting(0).starts_with("ISO"), "{settings:?}");
    assert_eq!((setting(1), setting(2)), ("postgres".into(), "3".into()));
    assert_eq!(
        settings[2][1].as_deref(),
        Some("session"),
        "set after connecting, over the database's 0"
    );

    let page = browse::rows(&h, db, "public", "f", &query(None, vec![]))
        .await
        .unwrap();
    let key_of = |wanted: &str| {
        let row = page.rows.iter().find(|row| match &row[1] {
            Cell::Text { text, .. } => text == wanted,
            _ => false,
        });
        match &row.unwrap()[0] {
            Cell::Text { text, .. } => text.clone(),
            other => panic!("{other:?}"),
        }
    };
    let (first, second) = (key_of("first"), key_of("second"));
    assert_ne!(first, second);
    edit::update_row(
        &h,
        db,
        "public",
        "f",
        &key("k", &first),
        &set("v", Some("changed")),
    )
    .await
    .unwrap();
    let rows = texts(&h, db, "SELECT v FROM f ORDER BY v").await;
    assert_eq!(
        rows,
        [[Some("changed".to_string())], [Some("second".to_string())]]
    );

    drop_scratch(&h, db).await;
}

#[tokio::test]
async fn a_failed_type_change_leaves_the_column_untouched() {
    let Some((h, _session, _dir)) = connected().await else {
        return;
    };
    let db = "commander_test_ddl_failed";
    scratch(&h, db).await;
    let create = "CREATE TABLE t (id integer PRIMARY KEY, name text);
                  INSERT INTO t VALUES (1, 'abc');";
    setup(&h, db, create).await;
    let change = DdlOp::ChangeColumn {
        db: db.into(),
        schema: None,
        table: "t".into(),
        from: "name".into(),
        column: ColumnDef {
            nullable: true,
            comment: "renamed".into(),
            ..column("title", "integer")
        },
    };
    let preview = ddl::preview(&h, &change).await.unwrap();
    assert!(
        preview.starts_with("BEGIN;\n") && preview.ends_with("\nCOMMIT;"),
        "{preview}"
    );
    match ddl::run(&h, &change, &preview).await {
        Err(Error::Postgres(reason)) => assert!(reason.contains("integer"), "{reason}"),
        _ => panic!("'abc' can't become an integer"),
    }
    let columns = browse::structure(&h, db, "public", "t")
        .await
        .unwrap()
        .columns;
    let name = &columns[1];
    let kept = (
        name.name.as_str(),
        name.column_type.as_str(),
        name.comment.as_str(),
    );
    assert_eq!(kept, ("name", "text", ""));
    // The failed transaction was rolled back, so the client works on.
    let rows = texts(&h, db, "SELECT name FROM t").await;
    assert_eq!(rows, [[Some("abc".to_string())]]);

    drop_scratch(&h, db).await;
}

#[tokio::test]
async fn ddl_runs_on_the_server() {
    let Some((h, _session, _dir)) = connected().await else {
        return;
    };
    let (db, table) = ("commander_test_ddl \"x\" й", "т \"t\".x");
    let (d, t) = (db.to_string(), table.to_string());
    let left_over = format!("DROP DATABASE IF EXISTS {}", sql::quote_ident(db));
    setup(&h, h.login_database(), &left_over).await;
    let ops = [
        DdlOp::CreateDatabase {
            name: d.clone(),
            collation: String::new(),
        },
        DdlOp::CreateTable {
            db: d.clone(),
            schema: None,
            name: t.clone(),
            columns: vec![
                ColumnDef {
                    auto_increment: true,
                    ..column("id", "integer")
                },
                ColumnDef {
                    nullable: true,
                    default: Some("it's".into()),
                    comment: "имя".into(),
                    ..column("им\"я", "varchar(20)")
                },
            ],
            primary_key: vec!["id".into()],
        },
        DdlOp::AddColumn {
            db: d.clone(),
            schema: None,
            table: t.clone(),
            column: ColumnDef {
                default: Some("current_timestamp".into()),
                ..column("updated at", "timestamp(3)")
            },
            after: None,
        },
        DdlOp::ChangeColumn {
            db: d.clone(),
            schema: None,
            table: t.clone(),
            from: "им\"я".into(),
            column: ColumnDef {
                nullable: true,
                default: Some("it's".into()),
                comment: "имя".into(),
                ..column("имя 2", "varchar(30)")
            },
        },
    ];
    for op in &ops {
        confirm(&h, op).await.unwrap();
    }
    let structure = browse::structure(&h, db, "public", table).await.unwrap();
    let names: Vec<_> = structure.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["id", "имя 2", "updated at"]);
    assert_eq!(structure.key, Some(vec!["id".to_string()]));
    let renamed = &structure.columns[1];
    assert_eq!(renamed.column_type, "character varying(30)");
    assert_eq!(renamed.default.as_deref(), Some("it's"));
    assert_eq!(renamed.comment, "имя");
    assert_eq!(structure.columns[0].extra, "identity");
    let updated_default = structure.columns[2].default.as_deref();
    assert_eq!(updated_default, Some("CURRENT_TIMESTAMP(3)"));

    edit::insert_row(&h, db, "public", table, &set("имя 2", None))
        .await
        .unwrap();
    let renamed_table = "renamed-x y";
    let ops = [
        DdlOp::EmptyTable {
            db: d.clone(),
            schema: None,
            name: t.clone(),
        },
        DdlOp::RenameTable {
            db: d.clone(),
            schema: Some("public".into()),
            from: t.clone(),
            to: renamed_table.into(),
        },
        DdlOp::DropColumn {
            db: d.clone(),
            schema: None,
            table: renamed_table.into(),
            name: "имя 2".into(),
        },
    ];
    for op in &ops {
        confirm(&h, op).await.unwrap();
    }
    let tables = browse::tables(&h, db).await.unwrap();
    assert_eq!(tables.len(), 1);
    assert_eq!(tables[0].name, renamed_table);
    let page = browse::rows(&h, db, "public", renamed_table, &query(None, vec![]))
        .await
        .unwrap();
    assert_eq!((page.columns.len(), page.total), (2, 0));

    let drop_table = DdlOp::DropTable {
        db: d.clone(),
        schema: None,
        name: renamed_table.into(),
    };
    confirm(&h, &drop_table).await.unwrap();
    assert!(browse::tables(&h, db).await.unwrap().is_empty());
    confirm(&h, &DdlOp::DropDatabase { name: d }).await.unwrap();
    let databases = browse::databases(&h).await.unwrap();
    assert!(!databases.iter().any(|item| item.name == db));
}

/// The test tools folder in `COMMANDER_TEST_PG_TOOLS`, set as the PostgreSQL tools folder, or
/// `None` when it is unset and the export tests skip.
fn test_tools() -> Option<()> {
    let dir = std::env::var_os("COMMANDER_TEST_PG_TOOLS")?;
    tools::set_local_dir(Some(dir.into()));
    Some(())
}

/// The file names in `dir`, sorted.
fn listed(dir: &std::path::Path) -> Vec<String> {
    let entries = std::fs::read_dir(dir).unwrap();
    let mut names: Vec<_> = entries
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn export_scratch_db_to_cyrillic_path() {
    let Some(()) = test_tools() else {
        return;
    };
    let Some((h, _session, _dir)) = connected().await else {
        return;
    };
    // Kazakh letters are missing from Windows-1251, the ANSI code page pg_dump reads argv in.
    let db = "commander_test_экспорт қ";
    scratch(&h, db).await;
    setup(
        &h,
        db,
        r#"CREATE SCHEMA app;
           CREATE TYPE app.mood AS ENUM ('ok', 'sad');
           CREATE TABLE app.users (id integer PRIMARY KEY, name text, mood app.mood, avatar bytea);
           INSERT INTO app.users VALUES
             (1, 'tab' || chr(9) || 'here', 'ok', '\x00ff0a5c2e'),
             (2, 'line1' || chr(10) || '\.' || chr(10) || 'end;', 'sad', NULL),
             (3, NULL, NULL, ''),
             (4, 'a;b \N $$x$$ ''q''', 'ok', '\x3b');
           CREATE TABLE "Заказы" ("Ид" serial PRIMARY KEY, user_id integer REFERENCES app.users (id));
           INSERT INTO "Заказы" (user_id) VALUES (1), (2), (1);
           CREATE TABLE empty_table (id bigint GENERATED BY DEFAULT AS IDENTITY);
           CREATE SEQUENCE app.counter START 100;
           CREATE VIEW app.active AS SELECT id, name FROM app.users WHERE mood = 'ok';
           CREATE MATERIALIZED VIEW app.counted AS SELECT count(*) FROM app.users;
           CREATE FUNCTION app.greet(who text) RETURNS text LANGUAGE plpgsql AS $fn$
           BEGIN RETURN 'hi; $$ ' || who || E'\n\\.;'; END; $fn$;
           CREATE EXTENSION pgcrypto;"#,
    )
    .await;

    let out = tempfile::tempdir().unwrap();
    let folder = out.path().join("папка с пробелом");
    std::fs::create_dir(&folder).unwrap();
    let dest = folder.join("дамп.sql");
    let stages = std::sync::Mutex::new(Vec::new());
    let progress = |p: Progress| stages.lock().unwrap().push(p.stage);
    let report = export::export(&h, db, &dest, &progress).await;
    let kazakh = folder.join("қазақ әріп.sql");
    let second = export::export(&h, db, &kazakh, &|_| {}).await;
    drop_scratch(&h, db).await;
    let report = report.unwrap();
    let second = second.unwrap();

    assert_eq!(report.path, dest);
    assert_eq!(report.bytes, std::fs::metadata(&dest).unwrap().len());
    assert_eq!(report.sha256.len(), 64);
    let s = &report.summary;
    assert!(s.completed);
    assert_eq!(
        s.tables,
        ["app.users", "public.empty_table", "public.Заказы"]
    );
    assert_eq!(s.views, ["app.active", "app.counted"]);
    assert_eq!(
        s.sequences,
        ["app.counter", "public.Заказы_Ид_seq"],
        "an identity column's sequence belongs to its table"
    );
    let rows: Vec<_> = s.rows.iter().map(|(t, n)| (t.as_str(), *n)).collect();
    assert_eq!(
        rows,
        [
            ("app.users", 4),
            ("public.empty_table", 0),
            ("public.Заказы", 3)
        ]
    );
    assert!(s.databases.is_empty() && s.refused_meta.is_empty());
    let text = std::fs::read_to_string(&dest).unwrap();
    assert!(
        text.contains("DROP TABLE IF EXISTS app.users;"),
        "--clean --if-exists"
    );
    assert!(!text.contains("CASCADE"));
    assert_eq!(second.summary, report.summary);
    assert_eq!(
        listed(&folder),
        ["дамп.sql", "қазақ әріп.sql"],
        "no temporary file left"
    );
    let stages = stages.into_inner().unwrap();
    assert!(stages.contains(&Stage::Dump) && stages.contains(&Stage::Check));
}

#[tokio::test]
async fn a_failure_mid_dump_leaves_no_file() {
    let Some(()) = test_tools() else {
        return;
    };
    let Some((h, _session, _dir)) = connected().await else {
        return;
    };
    let db = "commander_test_export_fail";
    scratch(&h, db).await;
    // pg_dump turns row security off, so a policy forced on the owner stops it at that table's
    // data, after the file was written up to there.
    setup(
        &h,
        db,
        "CREATE TABLE a (id int); INSERT INTO a SELECT generate_series(1, 1000);
         CREATE TABLE z (id int); INSERT INTO z VALUES (1);
         ALTER TABLE z ENABLE ROW LEVEL SECURITY; ALTER TABLE z FORCE ROW LEVEL SECURITY;
         CREATE POLICY visible ON z USING (id > 0);",
    )
    .await;
    let out = tempfile::tempdir().unwrap();
    let dest = out.path().join("broken.sql");
    let failed = export::export(&h, db, &dest, &|_| {}).await;
    drop_scratch(&h, db).await;
    match failed {
        Err(Error::Check(reason)) => {
            assert!(reason.starts_with("pg_dump exited with code 1"), "{reason}");
            assert!(
                reason.contains("row-level security"),
                "pg_dump's own words: {reason}"
            );
        }
        other => panic!("expected a failed check, got {other:?}"),
    }
    assert!(listed(out.path()).is_empty(), "no file, no temporary file");

    let missing = export::export(&h, "commander_test_no_such_db", &dest, &|_| {}).await;
    assert!(matches!(missing, Err(Error::Postgres(_))), "{missing:?}");
    assert!(listed(out.path()).is_empty());
}

#[tokio::test]
async fn an_old_pg_dump_is_refused_before_it_runs() {
    let Some((h, _session, _dir)) = connected().await else {
        return;
    };
    let tool = |name: &str| Tool {
        path: format!("no-such-folder/{name}"),
        flavor: Flavor::Postgres,
        version: (9, 6, 24),
    };
    let old = Tools {
        dump: tool("pg_dump"),
        client: tool("psql"),
    };
    let out = tempfile::tempdir().unwrap();
    let dest = out.path().join("old.sql");
    // The database doesn't exist either: the version is refused before anything asks for it.
    let refused = export::export_with(&h, &old, "commander_test_none", &dest, &|_| {}).await;
    match refused {
        Err(Error::Check(reason)) => assert!(
            reason.starts_with("pg_dump 9.6.24 is older than the server's PostgreSQL 18:"),
            "{reason}"
        ),
        other => panic!("expected the version refusal, got {other:?}"),
    }
    assert!(listed(out.path()).is_empty());
}
