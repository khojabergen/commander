use super::Result;
use crate::state::AppState;
use commander_core::db::keys;
use commander_core::model::{KeyKind, SshKey};
use std::path::PathBuf;
use tauri::{AppHandle, Manager, State};

/// All keys, public data only.
#[tauri::command]
pub fn keys_list(state: State<'_, AppState>) -> Result<Vec<SshKey>> {
    Ok(keys::list(&state.db())?)
}

/// Imports a pasted private key.
#[tauri::command]
pub async fn keys_import_text(
    app: AppHandle,
    name: String,
    private_key: String,
    passphrase: Option<String>,
) -> Result<SshKey> {
    blocking(app, move |state| {
        let parsed = keys::parse(&state.vault, &name, &private_key, passphrase.as_deref())?;
        Ok(keys::insert(&state.db(), parsed)?)
    })
    .await
}

/// Imports a private key from a file picked in the dialog.
#[tauri::command]
pub async fn keys_import_file(
    app: AppHandle,
    name: String,
    path: PathBuf,
    passphrase: Option<String>,
) -> Result<SshKey> {
    blocking(app, move |state| {
        let private_key = std::fs::read_to_string(&path)?;
        let parsed = keys::parse(&state.vault, &name, &private_key, passphrase.as_deref())?;
        Ok(keys::insert(&state.db(), parsed)?)
    })
    .await
}

/// Generates an ed25519 or 4096-bit RSA key, encrypted with the passphrase when one is given.
#[tauri::command]
pub async fn keys_generate(
    app: AppHandle,
    name: String,
    kind: KeyKind,
    passphrase: Option<String>,
) -> Result<SshKey> {
    blocking(app, move |state| {
        let generated = keys::generate(&state.vault, &name, kind, passphrase.as_deref())?;
        Ok(keys::insert(&state.db(), generated)?)
    })
    .await
}

/// Deletes a key.
#[tauri::command]
pub fn keys_delete(state: State<'_, AppState>, id: String) -> Result<()> {
    Ok(keys::delete(&state.db(), &id)?)
}

async fn blocking<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(&AppState) -> Result<T> + Send + 'static,
) -> Result<T> {
    tauri::async_runtime::spawn_blocking(move || match app.try_state::<AppState>() {
        Some(state) => work(&state),
        None => Err("the vault is locked".into()),
    })
    .await?
}
