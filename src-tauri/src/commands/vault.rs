use super::{Error, Result};
use crate::state::AppState;
use commander_core::{Vault, db};
use tauri::{AppHandle, Manager};

const CONFIRM: &str = "RESET";

/// Whether the app is locked out: the OS keychain lost the vault key while the database still
/// holds secrets encrypted with it. Every other command fails until [`vault_start_fresh`].
#[tauri::command]
pub fn vault_locked_out(app: AppHandle) -> bool {
    app.try_state::<AppState>().is_none()
}

/// Forgets every stored password, key and passphrase, stores a new vault key and unlocks the
/// app. `confirm` must be the word the recovery screen asks for.
#[tauri::command]
pub fn vault_start_fresh(app: AppHandle, confirm: String) -> Result<()> {
    if confirm.trim() != CONFIRM {
        return Err(Error::from(format!("type {CONFIRM} to confirm")));
    }
    if app.try_state::<AppState>().is_some() {
        return Ok(());
    }
    let conn = db::open(&db::default_path()?)?;
    db::clear_secrets(&conn)?;
    let vault = Vault::from_keychain(&conn)?;
    app.manage(AppState::new(conn, vault));
    Ok(())
}

/// Quits the app.
#[tauri::command]
pub fn app_quit(app: AppHandle) {
    app.exit(0);
}
