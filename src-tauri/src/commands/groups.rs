use super::Result;
use crate::state::AppState;
use commander_core::db::groups;
use commander_core::model::Group;
use tauri::State;

/// All groups.
#[tauri::command]
pub fn groups_list(state: State<'_, AppState>) -> Result<Vec<Group>> {
    Ok(groups::list(&state.db())?)
}

/// Creates a group.
#[tauri::command]
pub fn groups_create(
    state: State<'_, AppState>,
    name: String,
    color: Option<String>,
) -> Result<Group> {
    Ok(groups::create(&state.db(), &name, color.as_deref())?)
}

/// Renames or recolors a group.
#[tauri::command]
pub fn groups_update(
    state: State<'_, AppState>,
    id: String,
    name: String,
    color: Option<String>,
) -> Result<Group> {
    Ok(groups::update(&state.db(), &id, &name, color.as_deref())?)
}

/// Deletes a group; its hosts become ungrouped.
#[tauri::command]
pub fn groups_delete(state: State<'_, AppState>, id: String) -> Result<()> {
    Ok(groups::delete(&state.db(), &id)?)
}
