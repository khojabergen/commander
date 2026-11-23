use super::browse::{self, Cell};
use super::ddl::{self, ColumnDef, DdlOp};
use super::edit;
use super::sql::{self, Filter, FilterOp, RowsQuery, Sort, quote_ident};
use super::*;
use super::{dump, export, tools};
use crate::ssh::tests::{HOST_KEY_A, PASSWORD, WAIT, password_target, serve, temp_db, trust};
use mysql_async::prelude::Queryable;
use tokio::time::timeout;

#[test]
fn auto_tries_the_socket_only_when_tcp_is_unreachable_or_refuses_the_account() {
    let next = |unreachable, code| {
        let refused = Refused {
            reason: String::new(),
            unreachable,
            code,
        };
        refused.try_socket()
    };
    assert!(next(true, None), "nothing listens on 127.0.0.1:3306");
    assert!(next(false, Some(1045)), "access denied");
    assert!(!next(false, Some(1044)), "access to a database denied");
    assert!(!next(false, Some(2013)), "lost connection");
    assert!(!next(false, None), "timeout or another error");
}

#[test]
fn warm_up_quotes_and_keeps_the_password_off_the_command_line() {
    assert_eq!(shell_quote("it's"), r#"'it'"'"'s'"#);
    assert_eq!(
        warm_up_script("/run/mysqld/my sql.sock", "o'brien"),
        "IFS= read -r MYSQL_PWD; export MYSQL_PWD; client=mysql; \
         command -v mariadb >/dev/null && client=mariadb; \
         exec \"$client\" --no-defaults --protocol=SOCKET -S '/run/mysqld/my sql.sock' \
         -u 'o'\"'\"'brien' -e 'SELECT 1'"
    );
}

#[test]
fn auto_names_both_endpoints_when_both_fail() {
    let refused = |reason: &str, unreachable| Refused {
        reason: reason.into(),
        unreachable,
        code: None,
    };
    let socket = "/run/mysqld/mysqld.sock";
    let denied =
        "ERROR 1045 (28000): Access denied for user 'app'@'localhost' (using password: YES)";
    let both = auto_refused(refused(denied, false), socket, refused(denied, false));
    assert_eq!(
        both.reason,
        format!(
            "127.0.0.1:3306: {denied}; {socket}: {denied}. MySQL 8 may need one login through \
             the server's own client or phpMyAdmin after a restart"
        )
    );
    let unreachable = "Could not reach 127.0.0.1:3306: Connection refused";
    let both = auto_refused(refused(unreachable, true), socket, refused("Lost", false));
    assert_eq!(both.reason, format!("{unreachable}; {socket}: Lost"));
    assert!(!both.reason.contains("set the endpoint"));
}

#[test]
fn probe_reads_the_last_line() {
    let socket = Some(Endpoint::Socket("/run/mysqld/mysqld.sock".into()));
    assert_eq!(
        socket_in("Welcome to web-1\n/run/mysqld/mysqld.sock\n\n"),
        socket
    );
    assert_eq!(socket_in("Welcome to web-1\n"), None);
    assert_eq!(socket_in(""), None);
}

/// A port on this computer that nothing listens on.
fn closed_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .unwrap()
        .port()
}

#[tokio::test]
async fn forward_errors_reach_the_user() {
    let (port, _) = serve(&[HOST_KEY_A; 2]).await;
    let (_dir, db) = temp_db();
    trust(&db, port);
    let closed = closed_port();
    let unreachable = [
        Endpoint::Tcp("127.0.0.1".into(), closed),
        // The test server stands in a TCP port for a socket path `/tcp/<port>`.
        Endpoint::Socket(format!("/tcp/{closed}")),
    ];
    for endpoint in unreachable {
        let shown = format!("Could not reach {endpoint}: ");
        let target = DbTarget {
            ssh: Some(password_target(port, Some(PASSWORD))),
            endpoint,
            user: "app".into(),
            password: Some(Zeroizing::new("secret".into())),
        };
        let (_session, mut events) = DbSession::start(target, db.clone());
        match timeout(WAIT, events.recv()).await.unwrap() {
            Some(Event::Closed(reason)) => assert!(reason.starts_with(&shown), "{reason}"),
            _ => panic!("expected Closed"),
        }
    }
}

#[tokio::test]
async fn direct_login_times_out() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let target = DbTarget {
        ssh: None,
        endpoint: Endpoint::Tcp("127.0.0.1".into(), port),
        user: "app".into(),
        password: None,
    };
    let (_dir, db) = temp_db();
    let (_session, mut events) = DbSession::start(target, db);
    // Accepted, but the server greeting never comes.
    let _socket = timeout(WAIT, listener.accept()).await.unwrap().unwrap();
    tokio::time::pause();
    tokio::time::advance(CONNECT_TIMEOUT).await;
    let closed = timeout(WAIT, events.recv()).await.unwrap();
    let expected = format!("Timed out connecting to 127.0.0.1:{port}");
    assert!(matches!(closed, Some(Event::Closed(reason)) if reason == expected));
}

#[test]
fn endpoint_parse() {
    assert_eq!(Endpoint::parse("").unwrap(), Endpoint::Auto);
    assert_eq!(
        Endpoint::parse("/run/mysqld/mysqld.sock").unwrap(),
        Endpoint::Socket("/run/mysqld/mysqld.sock".into())
    );
    assert_eq!(
        Endpoint::parse("127.0.0.1:3307").unwrap(),
        Endpoint::Tcp("127.0.0.1".into(), 3307)
    );
    assert_eq!(
        Endpoint::parse("db.local").unwrap(),
        Endpoint::Tcp("db.local".into(), 3306)
    );
    assert_eq!(
        Endpoint::parse("[::1]:3306").unwrap(),
        Endpoint::Tcp("::1".into(), 3306)
    );
    assert!(Endpoint::parse("host:0").is_err());
    assert!(Endpoint::parse("host:99999").is_err());
}

#[test]
fn flavor_from_version() {
    assert_eq!(parse_flavor("8.0.44"), Flavor::Mysql);
    assert_eq!(parse_flavor("10.11.6-MariaDB-0+deb12u1"), Flavor::Mariadb);
    assert_eq!(parse_flavor("11.4.3-MariaDB-log"), Flavor::Mariadb);
}

/// A direct target for the server in `COMMANDER_TEST_MYSQL` (`mysql://user:password@host:port`),
/// or `None` when it is unset and the integration tests skip.
pub(crate) fn test_target() -> Option<DbTarget> {
    let url = std::env::var("COMMANDER_TEST_MYSQL").ok()?;
    let opts = mysql_async::Opts::from_url(&url).expect("COMMANDER_TEST_MYSQL is not a mysql URL");
    Some(DbTarget {
        ssh: None,
        endpoint: Endpoint::Tcp(opts.ip_or_hostname().into(), opts.tcp_port()),
        user: opts.user().unwrap_or_default().into(),
        password: opts.pass().map(|p| Zeroizing::new(p.into())),
    })
}

#[tokio::test]
async fn direct_login_with_caching_sha2() {
    let Some(target) = test_target() else {
        return;
    };
    let (_dir, db) = temp_db();
    let (session, mut events) = DbSession::start(target, db);
    match timeout(WAIT, events.recv()).await.unwrap() {
        Some(Event::Connected) => {}
        Some(Event::Closed(reason)) => panic!("login failed: {reason}"),
        _ => panic!("expected Connected first"),
    }
    let handle = session.handle().unwrap();
    assert_eq!(handle.server().flavor, Flavor::Mysql);
    assert!(handle.server().version >= (8, 0, 0));
    let user = &handle.server().current_user;
    assert!(user.starts_with("commander_test@"), "{user}");
    assert!(handle.tunnel().is_none());
    assert!(matches!(handle.endpoint(), Endpoint::Tcp(..)));

    drop(session);
    let closed = timeout(WAIT, events.recv()).await.unwrap();
    assert!(matches!(closed, Some(Event::Closed(reason)) if reason == CLOSED));
}

/// Connects to the server in `COMMANDER_TEST_MYSQL`, or `None` to skip.
async fn connected() -> Option<(DbSession, tempfile::TempDir)> {
    let target = test_target()?;
    let (dir, db) = temp_db();
    let (session, mut events) = DbSession::start(target, db);
    match timeout(WAIT, events.recv()).await.unwrap() {
        Some(Event::Connected) => Some((session, dir)),
        Some(Event::Closed(reason)) => panic!("login failed: {reason}"),
        _ => panic!("expected Connected first"),
    }
}

#[tokio::test]
async fn browse_names_that_need_quoting() {
    let Some((session, _dir)) = connected().await else {
        return;
    };
    let h = session.handle().unwrap();
    let (schema, table, name) = ("commander_test_we`ird-db.x й", "таблица `x`.y-z", "им`я x");
    let full = format!("{}.{}", quote_ident(schema), quote_ident(table));
    let mut conn = h.pool().get_conn().await.unwrap();
    let drop = format!("DROP DATABASE IF EXISTS {}", quote_ident(schema));
    conn.query_drop(&drop).await.unwrap();
    conn.query_drop(format!("CREATE DATABASE {}", quote_ident(schema)))
        .await
        .unwrap();
    let create = format!(
        "CREATE TABLE {full} (`id` INT PRIMARY KEY, {} VARCHAR(2000), `data` BLOB)",
        quote_ident(name)
    );
    conn.query_drop(create).await.unwrap();
    let insert = format!("INSERT INTO {full} VALUES (?, ?, ?), (?, ?, ?)");
    let long = "ж".repeat(1500);
    let rows = (
        1,
        long.as_str(),
        vec![0u8; 3],
        2,
        "50%_off",
        None::<Vec<u8>>,
    );
    conn.exec_drop(insert, rows).await.unwrap();

    let databases = browse::databases(&h).await.unwrap();
    assert!(databases.iter().any(|d| d.name == schema && !d.system));
    let tables = browse::tables(&h, schema).await.unwrap();
    assert_eq!(tables.len(), 1);
    assert_eq!((tables[0].name.as_str(), tables[0].view), (table, false));
    let structure = browse::structure(&h, schema, table).await.unwrap();
    assert_eq!(structure.key, Some(vec!["id".to_string()]));
    assert_eq!(structure.columns[1].name, name);

    let sort = Some(Sort {
        column: name.into(),
        desc: true,
    });
    let mut q = RowsQuery {
        page: 0,
        per_page: 25,
        sort,
        filters: Vec::new(),
    };
    let page = browse::rows(&h, schema, table, &q).await.unwrap();
    assert_eq!(page.columns, ["id", name, "data"]);
    assert_eq!((page.total, page.estimated), (2, false));
    let cut = Cell::Text {
        text: "ж".repeat(1000),
        truncated: true,
    };
    assert_eq!(page.rows[0][1..], [cut, Cell::Binary { len: 3 }]);
    assert_eq!(page.rows[1][2], Cell::Null);

    q.filters.push(Filter {
        column: name.into(),
        op: FilterOp::Contains,
        value: "%_".into(),
    });
    let filtered = browse::rows(&h, schema, table, &q).await.unwrap();
    assert_eq!(filtered.total, 1, "% and _ match only themselves");

    let key = [("id".to_string(), "1".to_string())];
    let row = browse::row(&h, schema, table, &key).await.unwrap();
    let whole = Cell::Text {
        text: long,
        truncated: false,
    };
    assert_eq!(row[1], (name.to_string(), whole));

    conn.query_drop(&drop).await.unwrap();
}

#[tokio::test]
async fn setup_fixes_the_session_sql_mode() {
    let Some((session, _dir)) = connected().await else {
        return;
    };
    let h = session.handle().unwrap();
    let schema = "commander_test_sql_mode";
    let mut conn = h.pool().get_conn().await.unwrap();
    let drop = format!("DROP DATABASE IF EXISTS {}", quote_ident(schema));
    conn.query_drop(&drop).await.unwrap();
    conn.query_drop(format!("CREATE DATABASE {}", quote_ident(schema)))
        .await
        .unwrap();
    let table = format!("{}.`t`", quote_ident(schema));
    conn.query_drop(format!("CREATE TABLE {table} (`name` VARCHAR(20))"))
        .await
        .unwrap();
    conn.query_drop(format!("INSERT INTO {table} VALUES ('50%_off'), ('abc')"))
        .await
        .unwrap();

    let modes = [
        (
            "NO_BACKSLASH_ESCAPES,STRICT_TRANS_TABLES",
            "STRICT_TRANS_TABLES,STRICT_ALL_TABLES",
        ),
        (
            "ONLY_FULL_GROUP_BY,NO_BACKSLASH_ESCAPES,STRICT_TRANS_TABLES",
            "ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,STRICT_ALL_TABLES",
        ),
        ("NO_BACKSLASH_ESCAPES", "STRICT_ALL_TABLES"),
        (
            "STRICT_ALL_TABLES,NO_BACKSLASH_ESCAPES",
            "STRICT_ALL_TABLES",
        ),
        ("", "STRICT_ALL_TABLES"),
    ];
    for (set, kept) in modes {
        conn.exec_drop("SET SESSION sql_mode = ?", (set,))
            .await
            .unwrap();
        conn.query_drop(SESSION_SQL_MODE).await.unwrap();
        let mode: Option<String> = conn.query_first("SELECT @@SESSION.sql_mode").await.unwrap();
        assert_eq!(mode.as_deref(), Some(kept));
    }

    let q = RowsQuery {
        page: 0,
        per_page: 25,
        sort: None,
        filters: vec![Filter {
            column: "name".into(),
            op: FilterOp::Contains,
            value: "%_".into(),
        }],
    };
    let (select, params) = sql::select_page(schema, "t", &["name".into()], None, &q).unwrap();
    let found: Vec<String> = conn.exec(select, params).await.unwrap();
    assert_eq!(found, ["50%_off"]);

    conn.query_drop(&drop).await.unwrap();
}

#[tokio::test]
async fn foreign_keys_carry_labels_of_the_rows_they_point_to() {
    let Some((session, _dir)) = connected().await else {
        return;
    };
    let h = session.handle().unwrap();
    let (schema, users, orders) = ("commander_test_fk `x.й", "us`ers й", "orders");
    let mut conn = h.pool().get_conn().await.unwrap();
    let drop = scratch(&mut conn, schema).await;
    let users_full = format!("{}.{}", quote_ident(schema), quote_ident(users));
    let orders_full = format!("{}.{}", quote_ident(schema), quote_ident(orders));
    let create_users = format!(
        "CREATE TABLE {users_full} (`id` INT PRIMARY KEY, `age` INT, `title` VARCHAR(100))"
    );
    conn.query_drop(create_users).await.unwrap();
    let create_orders = format!(
        "CREATE TABLE {orders_full} (`id` INT PRIMARY KEY, `user_id` INT NULL,
         CONSTRAINT `by_user` FOREIGN KEY (`user_id`) REFERENCES {users_full} (`id`))"
    );
    conn.query_drop(create_orders).await.unwrap();
    let long = "ж".repeat(70);
    let add_users = format!("INSERT INTO {users_full} VALUES (1, 30, 'Ann'), (2, 40, ?)");
    conn.exec_drop(add_users, (long.as_str(),)).await.unwrap();
    let add_orders = format!("INSERT INTO {orders_full} VALUES (10, 1), (11, 2), (12, NULL)");
    conn.query_drop(add_orders).await.unwrap();

    let structure = browse::structure(&h, schema, orders).await.unwrap();
    let key = &structure.foreign_keys[0];
    assert_eq!(
        (key.name.as_str(), key.columns.as_slice()),
        ("by_user", &["user_id".to_string()][..])
    );
    assert_eq!(
        (key.ref_db.as_str(), key.ref_table.as_str()),
        (schema, users)
    );
    assert_eq!(key.ref_columns, ["id"]);

    let q = RowsQuery {
        page: 0,
        per_page: 25,
        sort: None,
        filters: Vec::new(),
    };
    let page = browse::rows(&h, schema, orders, &q).await.unwrap();
    let labels = &page.labels["user_id"];
    assert_eq!(labels.len(), 2);
    assert_eq!(labels["1"], "Ann");
    assert_eq!(labels["2"], format!("{}…", "ж".repeat(60)));

    conn.query_drop(&drop).await.unwrap();
}

/// A fresh, empty database `schema` on the test server; returns the statement that drops it.
async fn scratch(conn: &mut mysql_async::Conn, schema: &str) -> String {
    let drop = format!("DROP DATABASE IF EXISTS {}", quote_ident(schema));
    conn.query_drop(&drop).await.unwrap();
    conn.query_drop(format!("CREATE DATABASE {}", quote_ident(schema)))
        .await
        .unwrap();
    drop
}

fn key(column: &str, value: &str) -> Vec<(String, String)> {
    vec![(column.into(), value.into())]
}

fn set(column: &str, value: Option<&str>) -> Vec<(String, Option<String>)> {
    vec![(column.into(), value.map(Into::into))]
}

#[tokio::test]
async fn same_value_update_succeeds() {
    let Some((session, _dir)) = connected().await else {
        return;
    };
    let h = session.handle().unwrap();
    let schema = "commander_test_edit_same";
    let mut conn = h.pool().get_conn().await.unwrap();
    let drop = scratch(&mut conn, schema).await;
    let table = format!("{}.`t`", quote_ident(schema));
    let create = format!("CREATE TABLE {table} (`id` INT PRIMARY KEY, `email` VARCHAR(100))");
    conn.query_drop(create).await.unwrap();
    conn.query_drop(format!("INSERT INTO {table} VALUES (1, 'a@b.com')"))
        .await
        .unwrap();

    let email = set("email", Some("a@b.com"));
    edit::update_row(&h, schema, "t", &key("id", "1"), &email)
        .await
        .unwrap();
    let by_other_column = edit::update_row(&h, schema, "t", &key("email", "a@b.com"), &email).await;
    assert!(matches!(by_other_column, Err(Error::Invalid(_))));

    conn.query_drop(&drop).await.unwrap();
}

#[tokio::test]
async fn editing_one_cell_keeps_other_columns() {
    let Some((session, _dir)) = connected().await else {
        return;
    };
    let h = session.handle().unwrap();
    let (schema, table, name) = ("commander_test_edit `cells-x.й", "т `t`.x", "им`я x");
    let mut conn = h.pool().get_conn().await.unwrap();
    let drop = scratch(&mut conn, schema).await;
    let full = format!("{}.{}", quote_ident(schema), quote_ident(table));
    let create = format!(
        "CREATE TABLE {full} (`id` INT PRIMARY KEY, {} VARCHAR(20), `f` FLOAT,
         `d` DECIMAL(10,4), `dt` DATETIME(6))",
        quote_ident(name)
    );
    conn.query_drop(create).await.unwrap();
    let insert =
        format!("INSERT INTO {full} VALUES (1, 'old', 0.1, 1.2300, '2024-01-02 03:04:05.123456')");
    conn.query_drop(insert).await.unwrap();
    let others = format!("SELECT `f`, `d`, `dt` FROM {full}");
    let before: Vec<(String, String, String)> = conn.query(&others).await.unwrap();

    edit::update_row(&h, schema, table, &key("id", "1"), &set(name, Some("new")))
        .await
        .unwrap();
    let after: Vec<(String, String, String)> = conn.query(&others).await.unwrap();
    assert_eq!(after, before);
    let d_and_dt = (after[0].1.as_str(), after[0].2.as_str());
    assert_eq!(d_and_dt, ("1.2300", "2024-01-02 03:04:05.123456"));
    let select = format!("SELECT {} FROM {full}", quote_ident(name));
    let now: Option<String> = conn.query_first(select).await.unwrap();
    assert_eq!(now.as_deref(), Some("new"));

    conn.query_drop(&drop).await.unwrap();
}

#[tokio::test]
async fn missing_row_writes_nothing() {
    let Some((session, _dir)) = connected().await else {
        return;
    };
    let h = session.handle().unwrap();
    let schema = "commander_test_edit_missing";
    let mut conn = h.pool().get_conn().await.unwrap();
    let drop = scratch(&mut conn, schema).await;
    // MyISAM has no rollback: the keys are checked before anything is deleted.
    for engine in ["InnoDB", "MyISAM"] {
        let table = format!("{}.{}", quote_ident(schema), quote_ident(engine));
        let create = format!("CREATE TABLE {table} (`id` INT PRIMARY KEY) ENGINE={engine}");
        conn.query_drop(create).await.unwrap();
        conn.query_drop(format!("INSERT INTO {table} VALUES (1), (2)"))
            .await
            .unwrap();

        let keys = [key("id", "1"), key("id", "99"), key("id", "2")];
        let deleted = edit::delete_rows(&h, schema, engine, &keys).await;
        assert!(
            deleted.unwrap_err().to_string().contains("refresh"),
            "{engine}"
        );
        let left: Vec<u32> = conn
            .query(format!("SELECT `id` FROM {table} ORDER BY `id`"))
            .await
            .unwrap();
        assert_eq!(left, [1, 2], "{engine}");
    }
    let table = format!("{}.`t`", quote_ident(schema));
    let create = format!("CREATE TABLE {table} (`id` INT PRIMARY KEY) ENGINE=InnoDB");
    conn.query_drop(create).await.unwrap();
    conn.query_drop(format!("INSERT INTO {table} VALUES (1)"))
        .await
        .unwrap();
    let changed = edit::update_row(&h, schema, "t", &key("id", "99"), &set("id", Some("2"))).await;
    assert!(changed.unwrap_err().to_string().contains("refresh"));

    conn.query_drop(&drop).await.unwrap();
}

#[tokio::test]
async fn keyless_table_is_read_only() {
    let Some((session, _dir)) = connected().await else {
        return;
    };
    let h = session.handle().unwrap();
    let schema = "commander_test_edit_keyless";
    let mut conn = h.pool().get_conn().await.unwrap();
    let drop = scratch(&mut conn, schema).await;
    let table = format!("{}.`t`", quote_ident(schema));
    conn.query_drop(format!("CREATE TABLE {table} (`a` INT, `b` VARCHAR(10))"))
        .await
        .unwrap();
    conn.query_drop(format!("INSERT INTO {table} VALUES (1, 'x')"))
        .await
        .unwrap();

    let keyless = "this table has no primary or unique key, so its rows can't be edited safely";
    let refused = |result: Result<()>| matches!(result, Err(Error::Invalid(m)) if m == keyless);
    let b = set("b", Some("y"));
    assert!(refused(
        edit::update_row(&h, schema, "t", &key("a", "1"), &b).await
    ));
    assert!(refused(edit::insert_row(&h, schema, "t", &b).await));
    assert!(refused(
        edit::delete_rows(&h, schema, "t", &[key("a", "1")]).await
    ));
    let b: Option<String> = conn
        .query_first(format!("SELECT `b` FROM {table}"))
        .await
        .unwrap();
    assert_eq!(b.as_deref(), Some("x"));

    conn.query_drop(&drop).await.unwrap();
}

#[tokio::test]
async fn ddl_runs_on_the_server() {
    let Some((session, _dir)) = connected().await else {
        return;
    };
    let h = session.handle().unwrap();
    let (schema, table) = ("commander_test_ddl `x-й.y", "т `t`.x");
    let mut conn = h.pool().get_conn().await.unwrap();
    let drop = format!("DROP DATABASE IF EXISTS {}", quote_ident(schema));
    conn.query_drop(&drop).await.unwrap();
    assert!(
        browse::collations(&h)
            .await
            .unwrap()
            .iter()
            .any(|c| c == "utf8mb4_unicode_ci")
    );
    let column = |name: &str, column_type: &str| ColumnDef {
        name: name.into(),
        column_type: column_type.into(),
        nullable: false,
        default: None,
        auto_increment: false,
        on_update_current_timestamp: false,
        collation: None,
        comment: String::new(),
    };
    let (db, name) = (schema.to_string(), table.to_string());
    let ops = [
        DdlOp::CreateDatabase {
            name: db.clone(),
            collation: "utf8mb4_unicode_ci".into(),
        },
        DdlOp::CreateTable {
            db: db.clone(),
            schema: None,
            name: name.clone(),
            columns: vec![
                ColumnDef {
                    auto_increment: true,
                    ..column("id", "int unsigned")
                },
                ColumnDef {
                    nullable: true,
                    default: Some("it's".into()),
                    ..column("им`я", "varchar(20)")
                },
            ],
            primary_key: vec!["id".into()],
        },
        DdlOp::AddColumn {
            db: db.clone(),
            schema: None,
            table: name.clone(),
            column: ColumnDef {
                default: Some("current_timestamp(6)".into()),
                on_update_current_timestamp: true,
                comment: "touch".into(),
                ..column("updated at", "timestamp(6)")
            },
            after: Some("id".into()),
        },
        DdlOp::ChangeColumn {
            db: db.clone(),
            schema: None,
            table: name.clone(),
            from: "им`я".into(),
            column: ColumnDef {
                nullable: true,
                default: Some("it's".into()),
                collation: Some("utf8mb4_bin".into()),
                ..column("имя 2", "varchar(30)")
            },
        },
    ];
    for op in &ops {
        ddl::run(&h, op).await.unwrap();
    }
    let structure = browse::structure(&h, schema, table).await.unwrap();
    let names: Vec<_> = structure.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["id", "updated at", "имя 2"]);
    let renamed = &structure.columns[2];
    assert_eq!(renamed.column_type, "varchar(30)");
    assert_eq!(renamed.default.as_deref(), Some("it's"));
    assert_eq!(renamed.collation.as_deref(), Some("utf8mb4_bin"));
    let updated = &structure.columns[1];
    assert!(
        updated
            .extra
            .to_ascii_lowercase()
            .contains("on update current_timestamp(6)")
    );
    assert_eq!(updated.comment, "touch");

    edit::insert_row(&h, schema, table, &set("имя 2", None))
        .await
        .unwrap();
    let ops = [
        DdlOp::EmptyTable {
            db: db.clone(),
            schema: None,
            name: name.clone(),
        },
        DdlOp::RenameTable {
            db: db.clone(),
            schema: None,
            from: name.clone(),
            to: "renamed-x y".into(),
        },
        DdlOp::DropColumn {
            db: db.clone(),
            schema: None,
            table: "renamed-x y".into(),
            name: "имя 2".into(),
        },
    ];
    for op in &ops {
        ddl::run(&h, op).await.unwrap();
    }
    let tables = browse::tables(&h, schema).await.unwrap();
    assert_eq!(tables.len(), 1);
    assert_eq!(tables[0].name, "renamed-x y");
    let full = format!("{}.`renamed-x y`", quote_ident(schema));
    let rows: Option<u64> = conn
        .query_first(format!("SELECT COUNT(*) FROM {full}"))
        .await
        .unwrap();
    assert_eq!(rows, Some(0));
    let columns = browse::structure(&h, schema, "renamed-x y")
        .await
        .unwrap()
        .columns;
    assert_eq!(columns.len(), 2);

    let drop_table = DdlOp::DropTable {
        db: db.clone(),
        schema: None,
        name: "renamed-x y".into(),
    };
    ddl::run(&h, &drop_table).await.unwrap();
    assert!(browse::tables(&h, schema).await.unwrap().is_empty());
    ddl::run(&h, &DdlOp::DropDatabase { name: db })
        .await
        .unwrap();
    let databases = browse::databases(&h).await.unwrap();
    assert!(!databases.iter().any(|d| d.name == schema));
}

#[tokio::test]
async fn bit_cells_take_numbers() {
    let Some((session, _dir)) = connected().await else {
        return;
    };
    let h = session.handle().unwrap();
    let schema = "commander_test_edit_bit";
    let mut conn = h.pool().get_conn().await.unwrap();
    let drop = scratch(&mut conn, schema).await;
    let table = format!("{}.`t`", quote_ident(schema));
    let create = format!("CREATE TABLE {table} (`id` INT PRIMARY KEY, `b8` BIT(8), `b1` BIT(1))");
    conn.query_drop(create).await.unwrap();
    conn.query_drop(format!("INSERT INTO {table} VALUES (1, 0, 0)"))
        .await
        .unwrap();

    let changes = vec![
        ("b8".to_string(), Some("5".to_string())),
        ("b1".to_string(), Some("1".to_string())),
    ];
    edit::update_row(&h, schema, "t", &key("id", "1"), &changes)
        .await
        .unwrap();
    let select = format!("SELECT `b8` + 0, `b1` + 0 FROM {table}");
    let bits: Option<(u64, u64)> = conn.query_first(&select).await.unwrap();
    assert_eq!(bits, Some((5, 1)));
    for wrong in ["256", "x"] {
        let refused =
            edit::update_row(&h, schema, "t", &key("id", "1"), &set("b8", Some(wrong))).await;
        assert!(matches!(refused, Err(Error::Invalid(_))), "{wrong}");
    }
    edit::insert_row(
        &h,
        schema,
        "t",
        &[
            ("id".into(), Some("2".into())),
            ("b8".into(), Some("7".into())),
        ],
    )
    .await
    .unwrap();
    let b8: Option<u64> = conn
        .query_first(format!("SELECT `b8` + 0 FROM {table} WHERE `id` = 2"))
        .await
        .unwrap();
    assert_eq!(b8, Some(7));
    edit::update_row(&h, schema, "t", &key("id", "2"), &set("b8", None))
        .await
        .unwrap();

    let keyed = format!("{}.`k`", quote_ident(schema));
    conn.query_drop(format!("CREATE TABLE {keyed} (`flag` BIT(8) PRIMARY KEY)"))
        .await
        .unwrap();
    let structure = browse::structure(&h, schema, "k").await.unwrap();
    assert_eq!(structure.key, None);

    conn.query_drop(&drop).await.unwrap();
}

#[tokio::test]
async fn changing_a_comment_keeps_a_binary_default() {
    let Some((session, _dir)) = connected().await else {
        return;
    };
    let h = session.handle().unwrap();
    let schema = "commander_test_ddl_binary";
    let mut conn = h.pool().get_conn().await.unwrap();
    let drop = scratch(&mut conn, schema).await;
    let table = format!("{}.`t`", quote_ident(schema));
    let create =
        format!("CREATE TABLE {table} (`id` INT PRIMARY KEY, `v` VARBINARY(10) DEFAULT 'ab')");
    conn.query_drop(create).await.unwrap();

    let column = |structure: &browse::Structure| structure.columns[1].clone();
    let before = column(&browse::structure(&h, schema, "t").await.unwrap());
    assert_eq!(before.default.as_deref(), Some("0x6162"));
    let change = DdlOp::ChangeColumn {
        db: schema.into(),
        schema: None,
        table: "t".into(),
        from: "v".into(),
        column: ColumnDef {
            name: before.name.clone(),
            column_type: before.column_type.clone(),
            nullable: before.nullable,
            default: before.default.clone(),
            auto_increment: false,
            on_update_current_timestamp: false,
            collation: before.collation.clone(),
            comment: "only this changed".into(),
        },
    };
    ddl::run(&h, &change).await.unwrap();
    let after = column(&browse::structure(&h, schema, "t").await.unwrap());
    assert_eq!(after.default.as_deref(), Some("0x6162"));
    assert_eq!(after.comment, "only this changed");

    conn.query_drop(&drop).await.unwrap();
}

#[tokio::test]
async fn writes_are_strict_whatever_the_server_mode() {
    let Some((session, _dir)) = connected().await else {
        return;
    };
    let h = session.handle().unwrap();
    let schema = "commander_test_strict";
    let mut conn = h.pool().get_conn().await.unwrap();
    let drop = scratch(&mut conn, schema).await;
    let table = format!("{}.`t`", quote_ident(schema));
    conn.query_drop(format!(
        "CREATE TABLE {table} (`id` INT PRIMARY KEY, `n` INT) ENGINE=MyISAM"
    ))
    .await
    .unwrap();
    conn.query_drop(format!("INSERT INTO {table} VALUES (1, 0)"))
        .await
        .unwrap();

    conn.query_drop("SET SESSION sql_mode = ''").await.unwrap();
    conn.query_drop(SESSION_SQL_MODE).await.unwrap();
    let update = format!("UPDATE {table} SET `n` = ? WHERE `id` = 1");
    let typo = conn.exec_drop(&update, ("12abc",)).await;
    assert!(typo.is_err(), "'12abc' was stored");
    let n: Option<i64> = conn
        .query_first(format!("SELECT `n` FROM {table}"))
        .await
        .unwrap();
    assert_eq!(n, Some(0));

    conn.query_drop(&drop).await.unwrap();
}

#[tokio::test]
async fn export_scratch_db_to_cyrillic_path() {
    let Some(tools_dir) = std::env::var_os("COMMANDER_TEST_MYSQL_TOOLS") else {
        return;
    };
    let Some((session, _dir)) = connected().await else {
        return;
    };
    tools::set_local_dir(Some(tools_dir.into()));
    let h = session.handle().unwrap();
    let schema = "commander_test_export";
    let mut conn = h.pool().get_conn().await.unwrap();
    let drop = scratch(&mut conn, schema).await;
    let db = quote_ident(schema);
    for statement in [
        format!(
            "CREATE TABLE {db}.`users` (`id` INT PRIMARY KEY, `name` VARCHAR(50), `avatar` BLOB)"
        ),
        format!("CREATE TABLE {db}.`keyless` (`label` VARCHAR(20))"),
        format!(
            "INSERT INTO {db}.`users` VALUES (1, 'a;b', 0x00FF), (2, 'x),(y', NULL), (3, 'it''s', NULL)"
        ),
        format!("INSERT INTO {db}.`keyless` VALUES ('one'), ('one')"),
        format!("CREATE VIEW {db}.`named` AS SELECT `id`, `name` FROM {db}.`users`"),
        format!("CREATE PROCEDURE {db}.`count_users`() SELECT COUNT(*) FROM {db}.`users`"),
        format!(
            "CREATE EVENT {db}.`nightly` ON SCHEDULE EVERY 1 DAY STARTS '2030-01-01 00:00:00' DO DELETE FROM {db}.`keyless`"
        ),
    ] {
        conn.query_drop(statement).await.unwrap();
    }

    let out = tempfile::tempdir().unwrap();
    let folder = out.path().join("папка с пробелом");
    std::fs::create_dir(&folder).unwrap();
    let dest = folder.join("дамп.sql");
    let stages = std::sync::Mutex::new(Vec::new());
    let progress = |p: export::Progress| stages.lock().unwrap().push(p.stage);
    let readable = [export::Kind::Routines];
    let report = export::export(&h, schema, &dest, &readable, &progress).await;
    let kazakh = folder.join("қазақ әріп.sql");
    let second = export::export(&h, schema, &kazakh, &[], &|_| {}).await;
    conn.query_drop(&drop).await.unwrap();
    let report = report.unwrap();
    let second = second.unwrap();

    assert!(dest.is_file());
    assert_eq!(report.path, dest);
    assert_eq!(report.bytes, std::fs::metadata(&dest).unwrap().len());
    assert_eq!(report.sha256.len(), 64);
    let s = &report.summary;
    assert!(s.completed);
    assert_eq!(s.tables, ["keyless", "users"]);
    assert_eq!(s.views, ["named"]);
    assert_eq!(
        (s.routines, s.triggers, s.events),
        (1, 0, 1),
        "a kind the account can read is never left out"
    );
    assert_eq!(s.rows["users"], dump::RowCount::Exact(3));
    assert_eq!(s.rows["keyless"], dump::RowCount::Exact(2));
    assert!(s.databases.is_empty(), "no USE or CREATE DATABASE");
    assert!(kazakh.is_file());
    assert_eq!(second.summary.tables, s.tables);
    assert_eq!(second.summary.rows, s.rows);
    let mut left: Vec<_> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(
        left,
        ["дамп.sql", "қазақ әріп.sql"],
        "no temporary file left"
    );
    let stages = stages.into_inner().unwrap();
    assert!(stages.contains(&export::Stage::Dump) && stages.contains(&export::Stage::Check));
}

/// Keeps anyone from creating files in a folder until dropped.
struct NoNewFiles(std::path::PathBuf);

impl NoNewFiles {
    fn new(dir: &std::path::Path) -> Self {
        #[cfg(windows)]
        {
            let deny = std::process::Command::new("icacls")
                .arg(dir)
                .args(["/deny", "*S-1-1-0:(W)"])
                .output()
                .unwrap();
            assert!(deny.status.success(), "icacls /deny failed");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        }
        Self(dir.into())
    }
}

impl Drop for NoNewFiles {
    fn drop(&mut self) {
        #[cfg(windows)]
        let _ = std::process::Command::new("icacls")
            .arg(&self.0)
            .args(["/remove:d", "*S-1-1-0"])
            .output();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
        }
    }
}

#[tokio::test]
async fn a_dump_that_cannot_create_its_file_reports_mysqldump() {
    let Some(tools_dir) = std::env::var_os("COMMANDER_TEST_MYSQL_TOOLS") else {
        return;
    };
    let Some((session, _dir)) = connected().await else {
        return;
    };
    tools::set_local_dir(Some(tools_dir.into()));
    let h = session.handle().unwrap();
    let schema = "commander_test_export_denied";
    let mut conn = h.pool().get_conn().await.unwrap();
    let drop = scratch(&mut conn, schema).await;
    let create = format!("CREATE TABLE {}.`t` (`id` INT)", quote_ident(schema));
    conn.query_drop(create).await.unwrap();
    let out = tempfile::tempdir().unwrap();
    let locked = NoNewFiles::new(out.path());
    let dest = out.path().join("dump.sql");
    let failed = export::export(&h, schema, &dest, &[], &|_| {}).await;
    std::mem::drop(locked);
    conn.query_drop(&drop).await.unwrap();
    match failed {
        Err(Error::Check(reason)) => assert!(
            reason.contains("mysqldump: Can't create/write to file"),
            "mysqldump's own message: {reason}"
        ),
        other => panic!("expected mysqldump's error, got {other:?}"),
    }
    assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn failed_export_leaves_no_file() {
    let Some(tools_dir) = std::env::var_os("COMMANDER_TEST_MYSQL_TOOLS") else {
        return;
    };
    let Some((session, _dir)) = connected().await else {
        return;
    };
    tools::set_local_dir(Some(tools_dir.into()));
    let h = session.handle().unwrap();
    let schema = "commander_test_export_fail";
    let mut conn = h.pool().get_conn().await.unwrap();
    let drop = scratch(&mut conn, schema).await;
    let db = quote_ident(schema);
    // mysqldump stops on a view whose table is gone, after it has started the file.
    for statement in [
        format!("CREATE TABLE {db}.`a` (`id` INT)"),
        format!("INSERT INTO {db}.`a` VALUES (1)"),
        format!("CREATE TABLE {db}.`t` (`id` INT)"),
        format!("CREATE VIEW {db}.`v` AS SELECT `id` FROM {db}.`t`"),
        format!("DROP TABLE {db}.`t`"),
    ] {
        conn.query_drop(statement).await.unwrap();
    }
    let out = tempfile::tempdir().unwrap();
    let dest = out.path().join("broken.sql");
    let failed = export::export(&h, schema, &dest, &[], &|_| {}).await;
    conn.query_drop(&drop).await.unwrap();
    match failed {
        Err(Error::Check(reason)) => assert!(reason.contains("1356"), "{reason}"),
        other => panic!("expected a failed check, got {other:?}"),
    }
    assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 0);

    let missing = "commander_test_no_such_db";
    let failed = export::export(&h, missing, &dest, &[], &|_| {}).await;
    assert!(matches!(failed, Err(Error::Mysql(_))), "{failed:?}");
    assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 0);
}
