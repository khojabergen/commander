//! Export of a PostgreSQL database to a `.sql` file on this computer with `pg_dump`: on the
//! server through SSH, or here for a direct connection, with the temporary files, download,
//! cancel and cleanup of MySQL's export. The file takes its name only once every check in
//! [`check_export`] holds; otherwise it is deleted.

use super::PgHandle;
use super::dump::{self, DumpSummary, qualified};
use super::tools;
use crate::mysql::export::{
    ExportReport, LocalTemp, Progress, Stage, compare, dump_here, dump_on_server, verify,
};
use crate::mysql::tools::Tools;
use crate::{Error, Result};
use serde::Serialize;
use std::path::Path;

/// How pg_dump starts the lines it prints itself.
const TOOL_PREFIX: &str = "pg_dump:";
/// The tables, views and sequences pg_dump dumps: everything outside the system schemas but the
/// members of an extension, which `CREATE EXTENSION` makes, and identity sequences, which belong
/// to their column.
const OBJECTS: &str = "SELECT n.nspname::text, c.relname::text, c.relkind::text \
     FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
     WHERE c.relkind IN ('r', 'p', 'f', 'v', 'm', 'S') \
     AND n.nspname <> 'information_schema' AND n.nspname NOT LIKE 'pg\\_%' \
     AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = 'pg_class'::regclass \
     AND d.objid = c.oid AND d.deptype IN ('e', 'i')) \
     ORDER BY 1, 2";

/// What a database holds as pg_dump will dump it, each named as [`qualified`] names it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Objects {
    /// Tables, partitioned and foreign ones too.
    pub tables: Vec<String>,
    /// Views and materialized views.
    pub views: Vec<String>,
    pub sequences: Vec<String>,
}

/// Lists the tables, views and sequences of `db` that a dump must hold.
pub async fn preflight(h: &PgHandle, db: &str) -> Result<Objects> {
    let client = h.client(db).await?;
    let mut objects = Objects::default();
    for row in client.query(OBJECTS, &[]).await? {
        let (schema, name, kind): (String, String, String) =
            (row.try_get(0)?, row.try_get(1)?, row.try_get(2)?);
        let list = match kind.as_str() {
            "v" | "m" => &mut objects.views,
            "S" => &mut objects.sequences,
            _ => &mut objects.tables,
        };
        list.push(qualified(&schema, &name));
    }
    Ok(objects)
}

/// Dumps `db` into `dest` with the tools [`tools::find_tools`] finds. Through SSH pg_dump writes a
/// 0600 temporary file in the server user's home, which is hashed, downloaded to
/// `.commander-export-<uuid>.tmp` next to `dest` and removed; for a direct connection the local
/// pg_dump writes that file itself. It replaces `dest` only when [`check_export`] passes.
/// Dropping the future stops the tool and removes the temporary files on both sides.
pub async fn export(
    h: &PgHandle,
    db: &str,
    dest: &Path,
    progress: &(dyn Fn(Progress) + Send + Sync),
) -> Result<ExportReport<DumpSummary>> {
    let tools = tools::find_tools(h).await?;
    export_with(h, &tools, db, dest, progress).await
}

/// [`export`] with `tools`; what [`tools::check`] refuses, such as a pg_dump older than the
/// server, is refused before anything runs.
pub(super) async fn export_with(
    h: &PgHandle,
    tools: &Tools,
    db: &str,
    dest: &Path,
    progress: &(dyn Fn(Progress) + Send + Sync),
) -> Result<ExportReport<DumpSummary>> {
    tools::check(tools, h)?;
    let objects = preflight(h, db).await?;
    let temp = LocalTemp::next_to(dest);
    progress(Progress {
        stage: Stage::Dump,
        done: 0,
        total: None,
    });
    let program = tools.dump.path.as_str();
    let args = |file: &str| tools::dump_args(h.endpoint(), h.user(), db, file);
    let dumped = match h.tunnel() {
        Some(_) => {
            let script = |path: &str| Ok(tools::remote_script(program, &args(path)?));
            dump_on_server(h, script, &temp.path, progress, dump_failed).await?
        }
        None => {
            let password = h.password().map(|p| p.as_str());
            let command = |name: &str| Ok(tools::local_command(program, &args(name)?, password));
            dump_here(command, &temp.path, progress, dump_failed).await?
        }
    };
    progress(Progress {
        stage: Stage::Check,
        done: 0,
        total: None,
    });
    let (temp, read) = verify(temp, |input| dump::scan(input)).await?;
    let checks = check_export(
        &objects,
        &read.summary,
        dumped.exit,
        &dumped.stderr,
        &read.sha256,
        dumped.remote_sha.as_deref(),
    );
    checks.map_err(Error::Check)?;
    temp.rename(dest)?;
    Ok(ExportReport {
        path: dest.into(),
        bytes: read.bytes,
        sha256: read.sha256,
        summary: read.summary,
    })
}

/// Whether an export passed: pg_dump exited with 0 and printed no error, the file ends with its
/// `-- PostgreSQL database dump complete` footer, the server's SHA-256 (through SSH) equals the
/// local one, the file creates exactly the tables, views and sequences listed before the dump,
/// and it holds no psql command an import would refuse and no switch to another database. The
/// error names every failed check, one per line.
pub fn check_export(
    objects: &Objects,
    summary: &DumpSummary,
    exit: Option<u32>,
    stderr: &str,
    local_sha: &str,
    remote_sha: Option<&str>,
) -> std::result::Result<(), String> {
    let mut failed: Vec<String> = dump_failed(exit, stderr).into_iter().collect();
    if !summary.completed {
        failed.push(
            "the file does not end with pg_dump's \"-- PostgreSQL database dump complete\" line"
                .into(),
        );
    }
    if remote_sha.is_some_and(|sha| !sha.eq_ignore_ascii_case(local_sha)) {
        failed.push("the downloaded file differs from the dump on the server (SHA-256)".into());
    }
    compare(&mut failed, "tables", &objects.tables, &summary.tables);
    compare(&mut failed, "views", &objects.views, &summary.views);
    compare(
        &mut failed,
        "sequences",
        &objects.sequences,
        &summary.sequences,
    );
    if !summary.refused_meta.is_empty() {
        let commands = summary.refused_meta.join("; ");
        failed.push(format!(
            "the file has psql commands an import refuses: {commands}"
        ));
    }
    if !summary.databases.is_empty() {
        let databases = summary.databases.join(", ");
        failed.push(format!(
            "the file switches to or creates a database: {databases}"
        ));
    }
    match failed.is_empty() {
        true => Ok(()),
        false => Err(failed.join("\n")),
    }
}

/// Why pg_dump failed: its exit code with every line it printed itself, or at exit 0 its `error:`
/// lines. Other stderr lines, such as a login shell's on the server, don't count; they are shown
/// only when pg_dump failed without a word.
fn dump_failed(exit: Option<u32>, stderr: &str) -> Option<String> {
    let own: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with(TOOL_PREFIX))
        .collect();
    let exit = match exit {
        Some(0) => {
            let error = |line: &&str| line[TOOL_PREFIX.len()..].trim_start().starts_with("error:");
            let errors: Vec<&str> = own.into_iter().filter(error).collect();
            return (!errors.is_empty()).then(|| errors.join("\n"));
        }
        Some(code) => format!("pg_dump exited with code {code}"),
        None => "pg_dump was stopped before it finished".into(),
    };
    let said = match own.is_empty() {
        true => stderr.trim().to_string(),
        false => own.join("\n"),
    };
    Some([exit, said].join("\n").trim_end().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn objects() -> Objects {
        Objects {
            tables: names(&["public.users", "app.Заказы"]),
            views: names(&["public.active"]),
            sequences: names(&["public.users_id_seq"]),
        }
    }

    fn summary() -> DumpSummary {
        DumpSummary {
            tables: names(&["app.Заказы", "public.users"]),
            views: names(&["public.active"]),
            sequences: names(&["public.users_id_seq"]),
            meta_commands: names(&["\\restrict", "\\unrestrict"]),
            completed: true,
            ..DumpSummary::default()
        }
    }

    fn check(
        summary: &DumpSummary,
        exit: Option<u32>,
        stderr: &str,
        remote: Option<&str>,
    ) -> std::result::Result<(), String> {
        check_export(&objects(), summary, exit, stderr, SHA, remote)
    }

    #[test]
    fn export_checks() {
        let good = summary();
        assert_eq!(check(&good, Some(0), "", Some(SHA)), Ok(()));
        assert_eq!(check(&good, Some(0), "", None), Ok(()), "direct");
        let noise = "bash: warning: setlocale: LC_ALL: cannot change locale (en_US.UTF-8)\n\
                     pg_dump: warning: there are circular foreign-key constraints on this table:\n\
                     pg_dump: detail: users\n";
        assert_eq!(check(&good, Some(0), noise, Some(SHA)), Ok(()));

        let failed = |result: std::result::Result<(), String>, what: &str| {
            let reason = result.expect_err(what);
            assert!(!reason.is_empty(), "{what}");
            reason
        };
        let refused = "pg_dump: error: query failed: ERROR:  permission denied for table users\n\
                       pg_dump: detail: Query was: LOCK TABLE public.users IN ACCESS SHARE MODE";
        let reason = failed(check(&good, Some(1), refused, Some(SHA)), "exit 1");
        assert!(
            reason.starts_with("pg_dump exited with code 1\n"),
            "{reason}"
        );
        assert!(
            reason.contains("permission denied for table users"),
            "{reason}"
        );
        assert!(reason.contains("Query was"), "{reason}");
        let silent = failed(check(&good, Some(1), "Segmentation fault", None), "silent");
        assert!(silent.contains("Segmentation fault"), "{silent}");
        failed(check(&good, None, "", Some(SHA)), "killed");
        let error = "pg_dump: error: could not write to output file: No space left on device";
        failed(check(&good, Some(0), error, Some(SHA)), "error at exit 0");

        let unfinished = DumpSummary {
            completed: false,
            ..summary()
        };
        failed(check(&unfinished, Some(0), "", Some(SHA)), "no footer");
        let other = SHA.replace('9', "8");
        failed(check(&good, Some(0), "", Some(&other)), "sha");

        let dropped_only = DumpSummary {
            tables: names(&["public.users"]),
            ..summary()
        };
        let reason = failed(check(&dropped_only, Some(0), "", None), "table");
        assert!(reason.contains("app.Заказы"), "{reason}");
        let extra = DumpSummary {
            tables: names(&["app.Заказы", "public.users", "public.tmp"]),
            ..summary()
        };
        failed(check(&extra, Some(0), "", None), "extra table");
        let no_view = DumpSummary {
            views: vec![],
            ..summary()
        };
        failed(check(&no_view, Some(0), "", None), "view");
        let no_sequence = DumpSummary {
            sequences: vec![],
            ..summary()
        };
        let reason = failed(check(&no_sequence, Some(0), "", None), "sequence");
        assert!(reason.contains("sequences missing"), "{reason}");

        let shell = DumpSummary {
            refused_meta: names(&["\\! rm -rf ~"]),
            ..summary()
        };
        failed(check(&shell, Some(0), "", None), "meta-command");
        let connect = DumpSummary {
            databases: names(&["other"]),
            ..summary()
        };
        failed(check(&connect, Some(0), "", None), "\\connect");
    }
}
