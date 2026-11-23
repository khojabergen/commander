use super::Result;
use crate::state::AppState;
use commander_core::db::snippets;
use commander_core::model::{Snippet, SnippetInput};
use tauri::State;

/// All snippets in their order.
#[tauri::command]
pub fn snippets_list(state: State<'_, AppState>) -> Result<Vec<Snippet>> {
    Ok(snippets::list(&state.db())?)
}

/// Adds a snippet.
#[tauri::command]
pub fn snippets_create(state: State<'_, AppState>, input: SnippetInput) -> Result<Snippet> {
    Ok(snippets::create(&state.db(), &input)?)
}

/// Changes a snippet.
#[tauri::command]
pub fn snippets_update(
    state: State<'_, AppState>,
    id: String,
    input: SnippetInput,
) -> Result<Snippet> {
    Ok(snippets::update(&state.db(), &id, &input)?)
}

/// Deletes a snippet.
#[tauri::command]
pub fn snippets_delete(state: State<'_, AppState>, id: String) -> Result<()> {
    Ok(snippets::delete(&state.db(), &id)?)
}
