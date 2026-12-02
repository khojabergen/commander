use super::{Result, sessions};
use crate::state::{AppState, Conn};
use commander_core::db::local_sessions;
use commander_core::model::{LocalSession, LocalSessionInput};
use commander_core::pty::Shell;
use tauri::ipc::Channel;
use tauri::{AppHandle, State};
use uuid::Uuid;

/// All local sessions by folder, then in the order they were added.
#[tauri::command]
pub fn local_sessions_list(state: State<'_, AppState>) -> Result<Vec<LocalSession>> {
    Ok(local_sessions::list(&state.db())?)
}

/// Adds a local session.
#[tauri::command]
pub fn local_sessions_create(
    state: State<'_, AppState>,
    input: LocalSessionInput,
) -> Result<LocalSession> {
    Ok(local_sessions::create(&state.db(), &input)?)
}

/// Changes a local session.
#[tauri::command]
pub fn local_sessions_update(
    state: State<'_, AppState>,
    id: String,
    input: LocalSessionInput,
) -> Result<LocalSession> {
    Ok(local_sessions::update(&state.db(), &id, &input)?)
}

/// Deletes a local session.
#[tauri::command]
pub fn local_sessions_delete(state: State<'_, AppState>, id: String) -> Result<()> {
    Ok(local_sessions::delete(&state.db(), &id)?)
}

/// Starts the shell of a saved local session and returns the id it runs under. Output streams
/// through `on_data` as raw bytes; progress comes as `session:status` events, and it is written
/// to, resized and closed like any other session.
#[tauri::command]
pub async fn local_session_open(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    cols: u32,
    rows: u32,
    on_data: Channel,
) -> Result<Uuid> {
    let saved = local_sessions::get(&state.db(), &id)?;
    let (shell, events) = Shell::start(&saved.folder, &saved.command, cols, rows)?;
    let session = Uuid::new_v4();
    let conn = Conn::Shell(shell);
    sessions::forward(&app, &state, session, conn, events, Some(on_data), None);
    Ok(session)
}
