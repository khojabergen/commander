use super::Result;
use super::sessions::{forward, resolve};
use crate::state::{AppState, Conn};
use commander_core::sftp::{Direction, Entry, Fs, Remote, Sftp, Transfer};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use uuid::Uuid;

#[derive(Clone, Serialize)]
struct ProgressEvent<'a> {
    sftp_id: Uuid,
    #[serde(flatten)]
    transfer: &'a Transfer,
}

/// Opens an SFTP connection to a saved host id or a `user@host[:port]` string and returns its id.
/// It reports through the same `session:*` events as a terminal and its answer commands;
/// transfers report through `transfer:progress`.
#[tauri::command]
pub async fn sftp_open(app: AppHandle, state: State<'_, AppState>, target: String) -> Result<Uuid> {
    let (target, host) = resolve(&state, &target)?;
    let id = Uuid::new_v4();
    let emitter = app.clone();
    let (sftp, events) = Sftp::start(target, state.shared_db(), move |transfer| {
        let progress = ProgressEvent {
            sftp_id: id,
            transfer,
        };
        let _ = emitter.emit("transfer:progress", progress);
    });
    forward(&app, &state, id, Conn::Sftp(sftp), events, None, host);
    Ok(id)
}

/// Lists a remote directory.
#[tauri::command]
pub async fn sftp_list(state: State<'_, AppState>, id: Uuid, path: String) -> Result<Vec<Entry>> {
    Ok(remote(&state, id)?.list(&path).await?)
}

/// Describes a remote path.
#[tauri::command]
pub async fn sftp_stat(state: State<'_, AppState>, id: Uuid, path: String) -> Result<Entry> {
    Ok(remote(&state, id)?.stat(&path).await?)
}

/// Creates a remote directory.
#[tauri::command]
pub async fn sftp_mkdir(state: State<'_, AppState>, id: Uuid, path: String) -> Result<()> {
    Ok(remote(&state, id)?.mkdir(&path).await?)
}

/// Renames or moves a remote file or directory.
#[tauri::command]
pub async fn sftp_rename(
    state: State<'_, AppState>,
    id: Uuid,
    from: String,
    to: String,
) -> Result<()> {
    Ok(remote(&state, id)?.rename(&from, &to).await?)
}

/// Removes a remote file, or a directory with everything in it.
#[tauri::command]
pub async fn sftp_remove(state: State<'_, AppState>, id: Uuid, path: String) -> Result<()> {
    Ok(remote(&state, id)?.remove(&path).await?)
}

/// The absolute form of a remote path.
#[tauri::command]
pub async fn sftp_realpath(state: State<'_, AppState>, id: Uuid, path: String) -> Result<String> {
    Ok(remote(&state, id)?.realpath(&path).await?)
}

/// The directory the server starts in.
#[tauri::command]
pub async fn sftp_home(state: State<'_, AppState>, id: Uuid) -> Result<String> {
    Ok(remote(&state, id)?.home().await?)
}

/// Closes an SFTP connection and cancels its transfers.
#[tauri::command]
pub fn sftp_close(state: State<'_, AppState>, id: Uuid) {
    state.sessions().remove(&id);
}

/// Queues an upload or download; both paths name the item itself. Returns the transfer id.
#[tauri::command]
pub async fn transfer_start(
    state: State<'_, AppState>,
    sftp_id: Uuid,
    direction: Direction,
    local_path: String,
    remote_path: String,
) -> Result<Uuid> {
    match state.sessions().get(&sftp_id).map(|h| &h.conn) {
        Some(Conn::Sftp(sftp)) => Ok(sftp.transfer(direction, local_path, remote_path)?),
        _ => Err(CLOSED.into()),
    }
}

/// Cancels a queued or running transfer.
#[tauri::command]
pub fn transfer_cancel(state: State<'_, AppState>, transfer_id: Uuid) {
    for handle in state.sessions().values() {
        if let Conn::Sftp(sftp) = &handle.conn {
            sftp.cancel(transfer_id);
        }
    }
}

/// Every transfer of an SFTP connection, oldest first.
#[tauri::command]
pub fn transfer_list(state: State<'_, AppState>, sftp_id: Uuid) -> Vec<Transfer> {
    match state.sessions().get(&sftp_id).map(|h| &h.conn) {
        Some(Conn::Sftp(sftp)) => sftp.transfers(),
        _ => Vec::new(),
    }
}

const CLOSED: &str = "This SFTP session is closed";

fn remote(state: &AppState, id: Uuid) -> Result<Remote> {
    match state.sessions().get(&id).map(|h| &h.conn) {
        Some(Conn::Sftp(sftp)) => Ok(sftp.remote()?),
        _ => Err(CLOSED.into()),
    }
}
