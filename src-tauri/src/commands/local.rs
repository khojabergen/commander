use super::Result;
use commander_core::sftp::{Entry, Fs, Local, local};

/// Lists a local directory.
#[tauri::command]
pub async fn local_list(path: String) -> Result<Vec<Entry>> {
    Ok(Local.list(&path).await?)
}

/// Creates a local directory.
#[tauri::command]
pub async fn local_mkdir(path: String) -> Result<()> {
    Ok(Local.mkdir(&path).await?)
}

/// Renames or moves a local file or directory; never replaces an existing one.
#[tauri::command]
pub async fn local_rename(from: String, to: String) -> Result<()> {
    Ok(local::rename(&from, &to).await?)
}

/// Removes a local file, or a directory with everything in it.
#[tauri::command]
pub async fn local_remove(path: String) -> Result<()> {
    Ok(Local.remove(&path).await?)
}

/// The user's home directory.
#[tauri::command]
pub fn local_home() -> Result<String> {
    Ok(local::home()?)
}

/// Drives on Windows, `/` on macOS.
#[tauri::command]
pub async fn local_roots() -> Result<Vec<String>> {
    Ok(local::roots().await?)
}
