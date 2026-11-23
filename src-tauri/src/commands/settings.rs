use super::Result;
use crate::state::AppState;
use commander_core::db::settings;
use commander_core::model::Settings;
use serde::Serialize;
use std::path::Path;
use tauri::State;

/// All settings.
#[tauri::command]
pub fn settings_get_all(state: State<'_, AppState>) -> Result<Settings> {
    Ok(settings::get_all(&state.db())?)
}

/// Stores one setting.
#[tauri::command]
pub fn settings_set(
    state: State<'_, AppState>,
    key: String,
    value: serde_json::Value,
) -> Result<()> {
    Ok(settings::set(&state.db(), &key, &value)?)
}

/// Where the `commander-mcp` binary is, and whether it exists there.
#[derive(Serialize)]
pub struct McpBinary {
    path: String,
    exists: bool,
}

/// Finds `commander-mcp` next to this executable, then in dev builds in the workspace's
/// `target/release` and `target/debug`; reports the first place when it is in none of them.
#[tauri::command]
pub fn mcp_binary_path() -> Result<McpBinary> {
    let name = format!("commander-mcp{}", std::env::consts::EXE_SUFFIX);
    let exe = std::env::current_exe()?;
    let mut dirs = vec![exe.parent().unwrap_or(Path::new(".")).to_path_buf()];
    if cfg!(debug_assertions)
        && let Some(workspace) = Path::new(env!("CARGO_MANIFEST_DIR")).parent()
    {
        dirs.extend(["release", "debug"].map(|profile| workspace.join("target").join(profile)));
    }
    let paths: Vec<_> = dirs.into_iter().map(|dir| dir.join(&name)).collect();
    let path = paths
        .iter()
        .find(|path| path.is_file())
        .unwrap_or(&paths[0]);
    Ok(McpBinary {
        path: path.to_string_lossy().into_owned(),
        exists: path.is_file(),
    })
}
