use super::{Result, forwards};
use crate::state::AppState;
use commander_core::db::hosts;
use commander_core::model::{Host, HostInput};
use tauri::{AppHandle, State};

/// All hosts.
#[tauri::command]
pub fn hosts_list(state: State<'_, AppState>) -> Result<Vec<Host>> {
    Ok(hosts::list(&state.db())?)
}

/// One host by id.
#[tauri::command]
pub fn hosts_get(state: State<'_, AppState>, id: String) -> Result<Host> {
    Ok(hosts::get(&state.db(), &id)?)
}

/// Creates a host.
#[tauri::command]
pub fn hosts_create(state: State<'_, AppState>, input: HostInput) -> Result<Host> {
    Ok(hosts::create(&state.db(), &input)?)
}

/// Updates a host.
#[tauri::command]
pub fn hosts_update(state: State<'_, AppState>, id: String, input: HostInput) -> Result<Host> {
    Ok(hosts::update(&state.db(), &id, &input)?)
}

/// Stops the forwarding rules of a host and deletes it with them.
#[tauri::command]
pub fn hosts_delete(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<()> {
    forwards::stop_host(&app, &state, &id);
    Ok(hosts::delete(&state.db(), &id)?)
}

/// Stores a host password encrypted.
#[tauri::command]
pub fn hosts_set_password(state: State<'_, AppState>, id: String, password: String) -> Result<()> {
    Ok(hosts::set_password(
        &state.db(),
        &state.vault,
        &id,
        &password,
    )?)
}

/// Removes a stored host password.
#[tauri::command]
pub fn hosts_clear_password(state: State<'_, AppState>, id: String) -> Result<()> {
    Ok(hosts::clear_password(&state.db(), &id)?)
}
