//! MySQL's and MariaDB's own command-line tools: finding them on this computer or on the server,
//! and the exact command lines that start them. Every invocation starts with `--no-defaults`, so
//! an option file can't override the account or the endpoint, and the password never goes on a
//! command line: it reaches the tool as `MYSQL_PWD`, read from stdin on the server.

use super::{DbHandle, Endpoint, Flavor, ServerInfo};
use crate::ssh::forward::Tunnel;
use crate::{Error, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

const NOT_FOUND: &str = "MySQL tools not found: install the MySQL or MariaDB client, or set the \
                         MySQL tools folder in Settings";
const NOT_IN_DIR: &str = "mysqldump and mysql are not in the MySQL tools folder set in Settings";
const NOT_ON_SERVER: &str = "the server has neither mysqldump and mysql nor mariadb-dump and \
                             mariadb; install the MySQL or MariaDB client there";
const NO_DATABASE: &str = "enter a database name";
const LEADING_DASH: &str = "a database whose name starts with '-' can't be passed to MySQL's tools";
/// For the search on the server.
const FIND_TIMEOUT: Duration = Duration::from_secs(20);
/// Prints `name<TAB>path<TAB>first line of --version` for each tool the server has.
const FIND_SCRIPT: &str = "for n in mariadb-dump mariadb mysqldump mysql; do \
     p=$(command -v \"$n\") || continue; \
     v=$(\"$p\" --no-defaults --version 2>&1 | head -n 1); \
     printf '%s\\t%s\\t%s\\n' \"$n\" \"$p\" \"$v\"; done";
/// Keeps a console window from flashing up for each tool started from the app on Windows.
#[cfg(windows)]
pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The MySQL tools folder from Settings; `None` searches PATH and the usual install folders.
static LOCAL_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Reads a tool's family and version from what its `--version` printed.
pub(crate) type ParseVersion = fn(&str) -> Option<(Flavor, (u32, u32, u32))>;

/// One tool and what its `--version` said.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Tool {
    pub path: String,
    pub flavor: Flavor,
    pub version: (u32, u32, u32),
}

/// A dump tool and the client from the same place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Tools {
    pub dump: Tool,
    pub client: Tool,
}

/// Which objects besides tables and views a dump takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Include {
    pub routines: bool,
    pub triggers: bool,
    pub events: bool,
}

/// The family and version a tool's `--version` line names; the first line that has one counts.
pub fn parse_version(output: &str) -> Option<(Flavor, (u32, u32, u32))> {
    output.lines().find_map(|line| {
        let mariadb = |rest: &&str| rest.to_ascii_lowercase().contains("mariadb");
        let rest = match line.split_once(" Distrib ") {
            Some((_, rest)) => rest,
            None => match line.split_once(" from ").map(|(_, rest)| rest) {
                Some(rest) if mariadb(&rest) => rest,
                _ => line.split_once(" Ver ")?.1,
            },
        };
        let word = rest.split([' ', ',']).next()?;
        let version = super::parse_version(word);
        let valid = word.starts_with(|c: char| c.is_ascii_digit()) && version.0 > 0;
        valid.then(|| (super::parse_flavor(line), version))
    })
}

/// Sets the MySQL tools folder from Settings that [`find_tools`] searches for a direct connection.
pub fn set_local_dir(dir: Option<PathBuf>) {
    *LOCAL_DIR.lock().unwrap_or_else(PoisonError::into_inner) = dir;
}

/// The MySQL tools folder from Settings, if one is set.
pub fn local_dir() -> Option<PathBuf> {
    LOCAL_DIR
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// The tools on this computer: in `dir` only when given, else on PATH and then in the usual
/// install folders, `mysqldump` and `mysql` (or `mariadb-dump` and `mariadb`) from one folder.
/// When none work but one was there and failed to run, that failure is the error.
pub fn find_local(dir: Option<&Path>) -> Result<Tools> {
    let dirs = match dir {
        Some(dir) => vec![dir.to_path_buf()],
        None => search_dirs(),
    };
    let mut broken = None;
    let mut tool = |dir: &Path, name: &str| {
        local_tool(dir, name)
            .map_err(|e| broken.get_or_insert(e))
            .ok()
            .flatten()
    };
    for dir in &dirs {
        for (dump, client) in [("mysqldump", "mysql"), ("mariadb-dump", "mariadb")] {
            if let (Some(dump), Some(client)) = (tool(dir, dump), tool(dir, client)) {
                return Ok(Tools { dump, client });
            }
        }
    }
    Err(broken.unwrap_or(Error::Invalid(match dir {
        Some(_) => NOT_IN_DIR,
        None => NOT_FOUND,
    })))
}

/// PATH, then where the MySQL and MariaDB installers and Homebrew put the tools.
fn search_dirs() -> Vec<PathBuf> {
    let path = std::env::var_os("PATH");
    let mut dirs: Vec<PathBuf> =
        path.map_or_else(Vec::new, |p| std::env::split_paths(&p).collect());
    #[cfg(windows)]
    for root in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(std::env::var_os)
    {
        let root = PathBuf::from(root);
        dirs.extend(install_dirs(&root.join("MySQL"), "MySQL Server"));
        dirs.extend(install_dirs(&root, "MariaDB"));
    }
    #[cfg(target_os = "macos")]
    {
        dirs.extend(
            [
                "/opt/homebrew/bin",
                "/usr/local/bin",
                "/usr/local/mysql/bin",
            ]
            .map(PathBuf::from),
        );
        for root in ["/opt/homebrew/opt", "/usr/local/opt"].map(Path::new) {
            dirs.extend(install_dirs(root, "mysql"));
            dirs.extend(install_dirs(root, "mariadb"));
        }
    }
    dirs
}

/// `<root>/<entry>/bin` for each entry of `root` whose name starts with `prefix`, the highest
/// version first.
#[cfg(any(windows, target_os = "macos"))]
pub(crate) fn install_dirs(root: &Path, prefix: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let names = entries.filter_map(|entry| entry.ok()?.file_name().into_string().ok());
    let mut names: Vec<String> = names.filter(|name| name.starts_with(prefix)).collect();
    names.sort_by(|a, b| b.cmp(a));
    names
        .into_iter()
        .map(|name| root.join(name).join("bin"))
        .collect()
}

/// `name` in `dir`, if it is there; an error when it is there but doesn't run or say which
/// version it is.
fn local_tool(dir: &Path, name: &str) -> Result<Option<Tool>> {
    version_of(dir, name, &["--no-defaults", "--version"], parse_version)
}

/// `name` in `dir`, if it is there, with the version `parse` reads from what `args` make it
/// print; an error when it is there but doesn't run or say which version it is.
pub(crate) fn version_of(
    dir: &Path,
    name: &str,
    args: &[&str],
    parse: ParseVersion,
) -> Result<Option<Tool>> {
    let path = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    if !path.is_file() {
        return Ok(None);
    }
    let broken = |reason: String| {
        let reason = format!("{} was found but {reason}", path.display());
        Error::Io(std::io::Error::other(reason))
    };
    let mut command = std::process::Command::new(&path);
    command.args(args).stdin(Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, CREATE_NO_WINDOW);
    let output = command
        .output()
        .map_err(|e| broken(format!("does not run: {e}")))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let Some((flavor, version)) = parse(&stdout) else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let said = [stderr.trim(), stdout.trim()]
            .into_iter()
            .find(|s| !s.is_empty());
        let said = said.map_or_else(|| output.status.to_string(), String::from);
        return Err(broken(format!("--version failed: {said}")));
    };
    Ok(Some(Tool {
        path: path.to_string_lossy().into_owned(),
        flavor,
        version,
    }))
}

/// The tools on the server: `mariadb-dump` and `mariadb` on a MariaDB server when it has both
/// (MariaDB 11 may have no `mysql*` names), otherwise `mysqldump` and `mysql`.
pub async fn find_remote(t: &Tunnel, server: &ServerInfo) -> Result<Tools> {
    let command = format!("sh -c {}", shell_quote(FIND_SCRIPT));
    let ran = t.exec(&command, None, Some(FIND_TIMEOUT)).await?;
    pick_remote(&ran.stdout, server)
}

/// The pair [`find_remote`] takes from what [`FIND_SCRIPT`] printed.
fn pick_remote(listing: &str, server: &ServerInfo) -> Result<Tools> {
    let found = |name: &str| {
        listing.lines().find_map(|line| {
            let mut parts = line.splitn(3, '\t');
            (parts.next()? == name).then_some(())?;
            let path = parts.next()?;
            let (flavor, version) = parse_version(parts.next()?)?;
            Some(Tool {
                path: path.into(),
                flavor,
                version,
            })
        })
    };
    let mut pairs = [("mysqldump", "mysql"), ("mariadb-dump", "mariadb")];
    if server.flavor == Flavor::Mariadb {
        pairs.reverse();
    }
    let tools = pairs.into_iter().find_map(|(dump, client)| {
        Some(Tools {
            dump: found(dump)?,
            client: found(client)?,
        })
    });
    tools.ok_or(Error::Invalid(NOT_ON_SERVER))
}

/// The tools an export or import of `h` runs: on the server through SSH, else on this computer
/// from the folder set with [`set_local_dir`] or the usual places.
pub async fn find_tools(h: &DbHandle) -> Result<Tools> {
    match h.tunnel() {
        Some(tunnel) => find_remote(tunnel, h.server()).await,
        None => {
            let dir = local_dir();
            let found = tokio::task::spawn_blocking(move || find_local(dir.as_deref()));
            found.await.map_err(std::io::Error::other)?
        }
    }
}

/// The arguments of a dump of `db` into `result_file`: one consistent snapshot without locks,
/// binary data as hex, no `CREATE DATABASE` or `USE`, and the flags this tool and server pair
/// needs. The database name comes last.
pub fn dump_args(
    tools: &Tools,
    server: &ServerInfo,
    endpoint: &Endpoint,
    user: &str,
    db: &str,
    include: Include,
    result_file: &str,
) -> Result<Vec<String>> {
    let db = database(db)?;
    let flag = |on: bool, name: &str| format!("--{}{name}", if on { "" } else { "skip-" });
    let mut args: Vec<String> = [
        "--no-defaults",
        "--single-transaction",
        "--no-tablespaces",
        "--hex-blob",
        "--default-character-set=utf8mb4",
    ]
    .map(String::from)
    .into();
    args.push(flag(include.routines, "routines"));
    args.push(flag(include.triggers, "triggers"));
    args.push(flag(include.events, "events"));
    let tool = &tools.dump;
    if tool.flavor == Flavor::Mysql {
        args.push("--set-gtid-purged=OFF".into());
        // MySQL 8's mysqldump reads column statistics that MariaDB and MySQL 5 servers lack.
        let older = server.flavor == Flavor::Mariadb || server.version < (8, 0, 0);
        if tool.version >= (8, 0, 0) && older {
            args.push("--column-statistics=0".into());
        }
    }
    args.extend(connection(endpoint));
    args.push(format!("--user={user}"));
    args.push(format!("--result-file={result_file}"));
    args.push(db.into());
    Ok(args)
}

/// The arguments of the client running statements into `db`; no `--force`, so it stops at the
/// first error.
pub fn client_args(
    _tools: &Tools,
    endpoint: &Endpoint,
    user: &str,
    db: &str,
) -> Result<Vec<String>> {
    let db = database(db)?;
    let mut args: Vec<String> = ["--no-defaults", "--default-character-set=utf8mb4"]
        .map(String::from)
        .into();
    args.extend(connection(endpoint));
    args.push(format!("--user={user}"));
    args.push(db.into());
    Ok(args)
}

/// A database name the tools take as a name, not an option.
fn database(db: &str) -> Result<&str> {
    match db {
        "" => Err(Error::Invalid(NO_DATABASE)),
        _ if db.starts_with('-') => Err(Error::Invalid(LEADING_DASH)),
        _ => Ok(db),
    }
}

/// How a tool reaches `endpoint`, as the machine it runs on sees it.
fn connection(endpoint: &Endpoint) -> Vec<String> {
    match endpoint {
        Endpoint::Socket(path) => vec![format!("--socket={path}")],
        Endpoint::Tcp(host, port) => vec![
            format!("--host={host}"),
            format!("--port={port}"),
            "--protocol=TCP".into(),
        ],
        Endpoint::Auto => connection(&Endpoint::default_tcp()),
    }
}

/// `s` as one word for `sh`, in single quotes.
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r#"'"'"'"#))
}

/// The `sh -c '…'` command that runs `program` with `args` on the server after reading the
/// password from the first line of stdin into `MYSQL_PWD`, with `stdin_file` as its stdin.
pub fn remote_script(program: &str, args: &[String], stdin_file: Option<&str>) -> String {
    let mut script = format!(
        "IFS= read -r MYSQL_PWD; export MYSQL_PWD; exec {}",
        shell_quote(program)
    );
    for arg in args {
        script.push(' ');
        script += &shell_quote(arg);
    }
    if let Some(file) = stdin_file {
        script += " < ";
        script += &shell_quote(file);
    }
    format!("sh -c {}", shell_quote(&script))
}

/// Starts `program` on this computer with `args` as its argv, never through a shell, the
/// password as `MYSQL_PWD` (removed from the inherited environment without one), stdout and stderr
/// captured, and killed when dropped.
pub fn local_command(
    program: &str,
    args: &[String],
    password: Option<&str>,
) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    match password {
        Some(password) => command.env("MYSQL_PWD", password),
        None => command.env_remove("MYSQL_PWD"),
    };
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(path: &str, flavor: Flavor, version: (u32, u32, u32)) -> Tool {
        Tool {
            path: path.into(),
            flavor,
            version,
        }
    }

    fn mysql8() -> Tools {
        Tools {
            dump: tool("mysqldump", Flavor::Mysql, (8, 0, 44)),
            client: tool("mysql", Flavor::Mysql, (8, 0, 44)),
        }
    }

    fn server(flavor: Flavor, version: (u32, u32, u32)) -> ServerInfo {
        ServerInfo {
            flavor,
            version,
            current_user: "app@localhost".into(),
        }
    }

    const ALL: Include = Include {
        routines: true,
        triggers: true,
        events: true,
    };

    #[test]
    fn versions() {
        assert_eq!(
            parse_version(
                "mysqldump  Ver 8.0.44 for Win64 on x86_64 (MySQL Community Server - GPL)"
            ),
            Some((Flavor::Mysql, (8, 0, 44)))
        );
        assert_eq!(
            parse_version(
                "mysqldump  Ver 10.19 Distrib 10.11.6-MariaDB, for debian-linux-gnu (x86_64)"
            ),
            Some((Flavor::Mariadb, (10, 11, 6)))
        );
        assert_eq!(
            parse_version(
                "mariadb-dump from 11.4.3-MariaDB, client 10.19 for debian-linux-gnu (x86_64)"
            ),
            Some((Flavor::Mariadb, (11, 4, 3)))
        );
        assert_eq!(
            parse_version("mysql  Ver 8.4.3 for Linux on x86_64 (MySQL Community Server - GPL)"),
            Some((Flavor::Mysql, (8, 4, 3)))
        );
        assert_eq!(parse_version("Last login: Mon from 10.0.0.1"), None);
        assert_eq!(parse_version("sh: mysqldump: not found"), None);
    }

    #[test]
    fn dump_flags() {
        let socket = Endpoint::Socket("/run/mysqld/mysqld.sock".into());
        let mysql = server(Flavor::Mysql, (8, 0, 44));
        let file = "/home/u/.commander-dump-ab12";
        let args = |tools: &Tools, server: &ServerInfo, endpoint: &Endpoint, include, db: &str| {
            dump_args(tools, server, endpoint, "app", db, include, file)
        };
        let expected = [
            "--no-defaults",
            "--single-transaction",
            "--no-tablespaces",
            "--hex-blob",
            "--default-character-set=utf8mb4",
            "--routines",
            "--triggers",
            "--events",
            "--set-gtid-purged=OFF",
            "--socket=/run/mysqld/mysqld.sock",
            "--user=app",
            "--result-file=/home/u/.commander-dump-ab12",
            "shop",
        ];
        assert_eq!(
            args(&mysql8(), &mysql, &socket, ALL, "shop").unwrap(),
            expected
        );

        let tcp = Endpoint::Tcp("127.0.0.1".into(), 3306);
        let over_tcp = args(&mysql8(), &mysql, &tcp, ALL, "shop").unwrap();
        let mut expected_tcp: Vec<&str> = expected.to_vec();
        expected_tcp.splice(9..10, ["--host=127.0.0.1", "--port=3306", "--protocol=TCP"]);
        assert_eq!(over_tcp, expected_tcp);

        let mariadb = server(Flavor::Mariadb, (11, 4, 3));
        let cross = args(&mysql8(), &mariadb, &socket, ALL, "shop").unwrap();
        assert!(cross.contains(&"--column-statistics=0".to_string()));
        assert!(cross.contains(&"--set-gtid-purged=OFF".to_string()));

        let maria_tools = Tools {
            dump: tool("mariadb-dump", Flavor::Mariadb, (11, 4, 3)),
            client: tool("mariadb", Flavor::Mariadb, (11, 4, 3)),
        };
        let native = args(&maria_tools, &mariadb, &socket, ALL, "shop").unwrap();
        assert!(!native.iter().any(|a| a.starts_with("--set-gtid-purged")));
        assert!(!native.iter().any(|a| a.starts_with("--column-statistics")));

        let no_events = Include {
            events: false,
            ..ALL
        };
        let skipped = args(&mysql8(), &mysql, &socket, no_events, "shop").unwrap();
        assert!(skipped.contains(&"--skip-events".to_string()));
        assert!(!skipped.contains(&"--events".to_string()));

        for set in [&over_tcp, &cross, &native, &skipped] {
            assert_eq!(set.first().map(|a| a.as_ref()), Some("--no-defaults"));
            assert_eq!(set.last().map(|a| a.as_ref()), Some("shop"));
        }
        for set in [over_tcp, cross, native, skipped] {
            for banned in ["--databases", "--force", "--compact"] {
                assert!(!set.iter().any(|a| a.starts_with(banned)), "{banned}");
            }
        }

        let invalid = |db: &str| {
            matches!(
                args(&mysql8(), &mysql, &socket, ALL, db),
                Err(Error::Invalid(_))
            )
        };
        assert!(invalid("-x"));
        assert!(invalid("--all-databases"));
        assert!(invalid(""));
    }

    #[test]
    fn client_flags() {
        let tcp = Endpoint::Tcp("db.local".into(), 3307);
        assert_eq!(
            client_args(&mysql8(), &tcp, "app", "shop").unwrap(),
            [
                "--no-defaults",
                "--default-character-set=utf8mb4",
                "--host=db.local",
                "--port=3307",
                "--protocol=TCP",
                "--user=app",
                "shop",
            ]
        );
        assert!(client_args(&mysql8(), &tcp, "app", "-e").is_err());
    }

    #[test]
    fn shell_quoting() {
        assert_eq!(shell_quote("it's"), r#"'it'"'"'s'"#);
        let script = remote_script("mysqldump", &["--user=a b".into()], None);
        assert!(script.starts_with("sh -c "));
        assert!(script.contains("IFS= read -r MYSQL_PWD"));
        assert_eq!(
            script,
            r#"sh -c 'IFS= read -r MYSQL_PWD; export MYSQL_PWD; exec '"'"'mysqldump'"'"' '"'"'--user=a b'"'"''"#
        );
        let import = remote_script("/usr/bin/mysql", &[], Some("/home/u/.commander-x"));
        assert!(
            import.ends_with(r#" < '"'"'/home/u/.commander-x'"'"''"#),
            "{import}"
        );
    }

    #[test]
    fn local_command_uses_argv() {
        let program = r"C:\Program Files\MySQL\MySQL Server 8.0\bin\mysqldump.exe";
        let arg = "--result-file=C:\\Users\\u\\Загрузки\\дамп 1.sql";
        let c = local_command(program, &[arg.into()], Some("pw"));
        let c = c.as_std();
        assert_eq!(c.get_program(), program);
        let args: Vec<_> = c.get_args().collect();
        assert_eq!(args, [arg]);
        let pwd = c.get_envs().find(|(key, _)| *key == "MYSQL_PWD");
        assert_eq!(pwd, Some(("MYSQL_PWD".as_ref(), Some("pw".as_ref()))));

        let none = local_command(program, &[], None);
        let pwd = none
            .as_std()
            .get_envs()
            .find(|(key, _)| *key == "MYSQL_PWD");
        assert_eq!(
            pwd,
            Some(("MYSQL_PWD".as_ref(), None)),
            "removed, not inherited"
        );
    }

    #[test]
    fn a_tool_that_does_not_run_is_named() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["mysqldump", "mysql"] {
            let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
            std::fs::write(dir.path().join(file), "not a program").unwrap();
        }
        let reason = find_local(Some(dir.path())).unwrap_err().to_string();
        assert!(
            reason.contains("mysqldump") && reason.contains("was found but"),
            "{reason}"
        );
        let empty = tempfile::tempdir().unwrap();
        let missing = find_local(Some(empty.path()));
        assert!(matches!(missing, Err(Error::Invalid(NOT_IN_DIR))));
    }

    #[test]
    fn remote_tools_follow_the_server() {
        let listing = "Welcome to web-1\n\
            mariadb-dump\t/usr/bin/mariadb-dump\tmariadb-dump from 11.4.3-MariaDB, client 10.19 for debian-linux-gnu (x86_64)\n\
            mariadb\t/usr/bin/mariadb\tmariadb from 11.4.3-MariaDB, client 15.2 for debian-linux-gnu (x86_64) using  EditLine wrapper\n\
            mysqldump\t/usr/bin/mysqldump\tmysqldump from 11.4.3-MariaDB, client 10.19 for debian-linux-gnu (x86_64)\n\
            mysql\t/usr/bin/mysql\tmysql from 11.4.3-MariaDB, client 15.2 for debian-linux-gnu (x86_64)\n";
        let maria = pick_remote(listing, &server(Flavor::Mariadb, (11, 4, 3))).unwrap();
        assert_eq!(
            (maria.dump.path.as_str(), maria.client.path.as_str()),
            ("/usr/bin/mariadb-dump", "/usr/bin/mariadb")
        );
        assert_eq!(maria.dump.flavor, Flavor::Mariadb);

        let mysql_only = "mysqldump\t/usr/bin/mysqldump\tmysqldump  Ver 8.0.44 for Linux on x86_64 (MySQL Community Server - GPL)\n\
            mysql\t/usr/bin/mysql\tmysql  Ver 8.0.44 for Linux on x86_64 (MySQL Community Server - GPL)\n";
        let mysql = pick_remote(mysql_only, &server(Flavor::Mysql, (8, 0, 44))).unwrap();
        assert_eq!(mysql.dump.path, "/usr/bin/mysqldump");
        assert_eq!(mysql.dump.version, (8, 0, 44));

        let no_client =
            "mysqldump\t/usr/bin/mysqldump\tmysqldump  Ver 8.0.44 for Linux on x86_64\n";
        assert!(pick_remote(no_client, &server(Flavor::Mysql, (8, 0, 44))).is_err());
        assert!(pick_remote("", &server(Flavor::Mysql, (8, 0, 44))).is_err());
    }
}
