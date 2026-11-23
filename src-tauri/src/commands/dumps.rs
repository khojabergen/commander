use super::Result;
use super::databases::{Handle, handle};
use crate::state::AppState;
use commander_core::db::settings;
use commander_core::model::DbEngine;
use commander_core::mysql::Flavor;
use commander_core::mysql::export::{self, ExportReport, Kind, Preflight, Progress};
use commander_core::mysql::tools::{self, Tool};
use commander_core::postgres::{self as pg, dump::DumpSummary as PgSummary};
use serde::Serialize;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Emitter, State};
use uuid::Uuid;

/// The Settings keys of the folders with each engine's tools on this computer.
const TOOLS_DIR: &str = "mysql.tools_dir";
const PG_TOOLS_DIR: &str = "postgres.tools_dir";
const CANCELLED: &str = "Export cancelled";
const BUSY: &str = "An export or import is already running on this connection";

#[derive(Clone, Serialize)]
struct ProgressEvent {
    id: Uuid,
    #[serde(flatten)]
    progress: Progress,
}

/// What an engine's export command returns; the frontend knows the engine.
#[derive(Serialize)]
#[serde(untagged)]
pub enum ByEngine<M, P> {
    Mysql(M),
    Postgres(P),
}

/// Gives the core both tools folders from Settings, read fresh so a change applies at once.
fn load_tools_dir(state: &AppState) -> Result<()> {
    let settings = settings::get_all(&state.db())?;
    let dir = |key: &str| {
        let dir = settings.get(key).and_then(|value| value.as_str());
        dir.map(str::trim)
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
    };
    tools::set_local_dir(dir(TOOLS_DIR));
    pg::tools::set_local_dir(dir(PG_TOOLS_DIR));
    Ok(())
}

/// What the tools search for `engine` finds on this computer, as one line for Settings: the tools
/// and their folder, or why none were found.
#[tauri::command]
pub async fn db_tools_detect(state: State<'_, AppState>, engine: DbEngine) -> Result<String> {
    load_tools_dir(&state)?;
    let found = tauri::async_runtime::spawn_blocking(move || match engine {
        DbEngine::Mysql => tools::find_local(tools::local_dir().as_deref()),
        DbEngine::Postgres => pg::tools::find_local(pg::tools::local_dir().as_deref()),
    });
    let describe = |tool: &Tool| {
        let path = Path::new(&tool.path);
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        let (major, minor, patch) = tool.version;
        match tool.flavor == Flavor::Postgres && major >= 10 {
            true => format!("{name} {major}.{minor}"),
            false => format!("{name} {major}.{minor}.{patch}"),
        }
    };
    Ok(match found.await? {
        Ok(found) => {
            let folder = Path::new(&found.dump.path)
                .parent()
                .unwrap_or(Path::new(""));
            format!(
                "Found {} and {} in {}",
                describe(&found.dump),
                describe(&found.client),
                folder.display()
            )
        }
        Err(e) => e.to_string(),
    })
}

/// Checks that the tools exist where the export would run them, and for PostgreSQL that pg_dump
/// is new enough for the server, then lists what `db` holds and, for MySQL, what this account
/// can't read.
#[tauri::command]
pub async fn db_export_preflight(
    state: State<'_, AppState>,
    id: Uuid,
    db: String,
) -> Result<ByEngine<Preflight, pg::export::Objects>> {
    load_tools_dir(&state)?;
    Ok(match handle(&state, id)? {
        Handle::Mysql(h) => {
            tools::find_tools(&h).await?;
            ByEngine::Mysql(export::preflight(&h, &db).await?)
        }
        Handle::Postgres(h) => {
            let found = pg::tools::find_tools(&h).await?;
            pg::tools::check(&found, &h)?;
            ByEngine::Postgres(pg::export::preflight(&h, &db).await?)
        }
    })
}

/// Exports `db` to `path`, leaving out the kinds in `skip` (MySQL only), with progress on
/// `db:progress`. [`db_cancel`] stops it and removes its temporary files.
#[tauri::command]
pub async fn db_export(
    app: AppHandle,
    state: State<'_, AppState>,
    id: Uuid,
    db: String,
    path: PathBuf,
    skip: Vec<Kind>,
) -> Result<ByEngine<ExportReport, ExportReport<PgSummary>>> {
    load_tools_dir(&state)?;
    let h = handle(&state, id)?;
    let task = tauri::async_runtime::spawn(async move {
        let progress = |progress: Progress| {
            let _ = app.emit("db:progress", ProgressEvent { id, progress });
        };
        Ok::<_, commander_core::Error>(match h {
            Handle::Mysql(h) => {
                ByEngine::Mysql(export::export(&h, &db, &path, &skip, &progress).await?)
            }
            Handle::Postgres(h) => {
                ByEngine::Postgres(pg::export::export(&h, &db, &path, &progress).await?)
            }
        })
    });
    {
        let mut jobs = state.jobs();
        if jobs.contains_key(&id) {
            task.abort();
            return Err(BUSY.into());
        }
        let abort = task.inner().abort_handle();
        jobs.insert(id, Box::new(move || abort.abort()));
    }
    let finished = task.await;
    state.jobs().remove(&id);
    match finished {
        Ok(report) => Ok(report?),
        Err(tauri::Error::JoinError(e)) if e.is_cancelled() => Err(CANCELLED.into()),
        Err(e) => Err(e.into()),
    }
}

/// Stops the export or import running on a database session, if any.
#[tauri::command]
pub fn db_cancel(state: State<'_, AppState>, id: Uuid) {
    if let Some(abort) = state.jobs().get(&id) {
        abort();
    }
}
