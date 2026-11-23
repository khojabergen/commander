use super::{Error, Result};
use crate::state::AppState;
use commander_core::import::ssh_config::{self, Outcome, Preview};
use commander_core::sftp::local;
use std::path::PathBuf;
use tauri::State;

/// The text of `~/.ssh/config` and the home directory its `~` stands for.
fn read_config() -> Result<(String, PathBuf)> {
    let home = PathBuf::from(local::home()?);
    let path = home.join(".ssh").join("config");
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok((text, home)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Err(Error::from(format!("There is no {}", path.display())))
        }
        Err(e) => Err(e.into()),
    }
}

/// The hosts of `~/.ssh/config`, flagged when a host of that name exists or the key file reads.
#[tauri::command]
pub async fn import_ssh_config_preview(state: State<'_, AppState>) -> Result<Vec<Preview>> {
    let (text, home) = read_config()?;
    Ok(ssh_config::preview(&state.db(), &text, &home)?)
}

/// Creates hosts in `group_id` for the chosen aliases of `~/.ssh/config`.
#[tauri::command]
pub async fn import_ssh_config_apply(
    state: State<'_, AppState>,
    aliases: Vec<String>,
    group_id: Option<String>,
) -> Result<Outcome> {
    let (text, home) = read_config()?;
    let group_id = group_id.as_deref();
    let db = state.db();
    Ok(ssh_config::apply(
        &db,
        &state.vault,
        &text,
        &home,
        &aliases,
        group_id,
    )?)
}
