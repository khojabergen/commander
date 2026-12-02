mod commands;
mod state;

use commander_core::{Error, Vault, db, live};
use commands::{
    databases, dumps, forwards, groups, hosts, import, keys, local, local_sessions, mcp, sessions,
    settings, sftp, snippets, vault,
};
use state::{AppState, Conn};
use std::sync::OnceLock;
use tauri::menu::{Menu, PredefinedMenuItem, Submenu};
use tauri::webview::PageLoadEvent;
use tauri::{AppHandle, Emitter, Manager, RunEvent, Runtime};

/// The token this window wrote to the live file, so it removes the file only while it is still its own.
static LIVE_TOKEN: OnceLock<String> = OnceLock::new();

/// Starts the app: opens the database, unlocks the vault from the OS keychain, registers commands
/// and listens for `commander-mcp` calls to show live. A vault key missing from the keychain
/// leaves the app locked out until the user starts fresh.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    let builder = match cfg!(target_os = "macos") {
        true => builder.menu(mac_menu),
        false => builder,
    };
    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .setup(|app| {
            let path = db::default_path()?;
            let conn = db::open(&path)?;
            let links = live::Links::default();
            app.manage(links.clone());
            let (file, handle) = (path.with_file_name(live::FILE), app.handle().clone());
            tauri::async_runtime::spawn(async move {
                match live::listen(&file).await {
                    Ok((listener, token)) => {
                        let _ = LIVE_TOKEN.set(token.clone());
                        let show = move |activity| {
                            let _ = handle.emit("mcp-activity", activity);
                        };
                        live::serve(listener, token, links, show).await;
                    }
                    Err(e) => eprintln!("commander: no live view of Claude Code calls: {e}"),
                }
            });
            match Vault::from_keychain(&conn) {
                Ok(vault) => {
                    app.manage(AppState::new(conn, vault));
                }
                Err(Error::KeyMissing) => {}
                Err(e) => return Err(e.into()),
            }
            Ok(())
        })
        // A reloaded page has lost its tabs, so the terminals and local shells they owned end.
        .on_page_load(|webview, payload| {
            if let (PageLoadEvent::Started, Some(state)) =
                (payload.event(), webview.try_state::<AppState>())
            {
                state
                    .sessions()
                    .retain(|_, handle| !matches!(handle.conn, Conn::Terminal(_) | Conn::Shell(_)));
            }
        })
        .invoke_handler(tauri::generate_handler![
            vault::vault_locked_out,
            vault::vault_start_fresh,
            vault::app_quit,
            hosts::hosts_list,
            hosts::hosts_get,
            hosts::hosts_create,
            hosts::hosts_update,
            hosts::hosts_delete,
            hosts::hosts_set_password,
            hosts::hosts_clear_password,
            groups::groups_list,
            groups::groups_create,
            groups::groups_update,
            groups::groups_delete,
            keys::keys_list,
            keys::keys_import_text,
            keys::keys_import_file,
            keys::keys_generate,
            keys::keys_delete,
            databases::db_connections_list,
            databases::db_connections_create,
            databases::db_connections_update,
            databases::db_connections_delete,
            databases::db_connections_set_password,
            databases::db_connections_clear_password,
            databases::db_open,
            databases::db_close,
            databases::db_server,
            databases::db_databases,
            databases::db_tables,
            databases::db_structure,
            databases::db_rows,
            databases::db_row,
            databases::db_insert_row,
            databases::db_update_row,
            databases::db_delete_rows,
            databases::db_collations,
            databases::db_ddl_preview,
            databases::db_ddl_run,
            dumps::db_tools_detect,
            dumps::db_export_preflight,
            dumps::db_export,
            dumps::db_cancel,
            snippets::snippets_list,
            snippets::snippets_create,
            snippets::snippets_update,
            snippets::snippets_delete,
            import::import_ssh_config_preview,
            import::import_ssh_config_apply,
            settings::settings_get_all,
            settings::settings_set,
            settings::mcp_binary_path,
            mcp::mcp_answer,
            sessions::session_open,
            sessions::session_write,
            sessions::session_resize,
            sessions::session_close,
            sessions::session_answer_host_key,
            sessions::session_answer_prompt,
            local_sessions::local_sessions_list,
            local_sessions::local_sessions_create,
            local_sessions::local_sessions_update,
            local_sessions::local_sessions_delete,
            local_sessions::local_session_open,
            forwards::forwards_list,
            forwards::forwards_list_all,
            forwards::forwards_create,
            forwards::forwards_update,
            forwards::forwards_delete,
            forwards::forwards_start,
            forwards::forwards_stop,
            sftp::sftp_open,
            sftp::sftp_list,
            sftp::sftp_stat,
            sftp::sftp_mkdir,
            sftp::sftp_rename,
            sftp::sftp_remove,
            sftp::sftp_realpath,
            sftp::sftp_home,
            sftp::sftp_close,
            sftp::transfer_start,
            sftp::transfer_cancel,
            sftp::transfer_list,
            local::local_list,
            local::local_mkdir,
            local::local_rename,
            local::local_remove,
            local::local_home,
            local::local_roots,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_, event| {
            if let RunEvent::Exit = event
                && let (Ok(path), Some(token)) = (db::default_path(), LIVE_TOKEN.get())
            {
                live::release(&path.with_file_name(live::FILE), token);
            }
        });
}

/// Tauri's default macOS menu without "Close Window", whose Cmd+W would close the whole window
/// before the page could close the active tab.
fn mac_menu<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<Menu<R>> {
    use PredefinedMenuItem as Item;
    Menu::with_items(
        app,
        &[
            &Submenu::with_items(
                app,
                "Commander",
                true,
                &[
                    &Item::about(app, None, None)?,
                    &Item::separator(app)?,
                    &Item::services(app, None)?,
                    &Item::separator(app)?,
                    &Item::hide(app, None)?,
                    &Item::hide_others(app, None)?,
                    &Item::separator(app)?,
                    &Item::quit(app, None)?,
                ],
            )?,
            &Submenu::with_items(
                app,
                "Edit",
                true,
                &[
                    &Item::undo(app, None)?,
                    &Item::redo(app, None)?,
                    &Item::separator(app)?,
                    &Item::cut(app, None)?,
                    &Item::copy(app, None)?,
                    &Item::paste(app, None)?,
                    &Item::select_all(app, None)?,
                ],
            )?,
            &Submenu::with_items(app, "View", true, &[&Item::fullscreen(app, None)?])?,
            &Submenu::with_items(
                app,
                "Window",
                true,
                &[&Item::minimize(app, None)?, &Item::maximize(app, None)?],
            )?,
        ],
    )
}
