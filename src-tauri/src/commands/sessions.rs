use super::{Result, forwards};
use crate::state::{AppState, Conn, SessionHandle};
use commander_core::db::hosts;
use commander_core::db::known_hosts::HostKeyCheck;
use commander_core::ssh::{Event, HostKeyAnswer, PromptKind, Session, Target};
use serde::Serialize;
use tauri::async_runtime::Receiver;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter, Manager, State};
use uuid::Uuid;

#[derive(Clone, Serialize)]
struct StatusEvent {
    id: Uuid,
    status: &'static str,
    reason: Option<String>,
}

#[derive(Clone, Serialize)]
struct HostKeyEvent {
    id: Uuid,
    host: String,
    port: u16,
    key_type: String,
    fingerprint: String,
    kind: &'static str,
    stored_fingerprint: Option<String>,
    jump: Option<String>,
    tunnel: Option<String>,
}

#[derive(Clone, Serialize)]
struct PromptEvent {
    id: Uuid,
    kind: PromptKind,
    prompt: String,
    jump: Option<String>,
    tunnel: Option<String>,
}

fn tunnel_rules(state: &AppState, tunnel: bool, host: Option<&str>) -> Option<String> {
    let names = forwards::waiting(state, host.filter(|_| tunnel)?);
    Some(names).filter(|names| !names.is_empty())
}

/// Opens a session to a saved host id or a `user@host[:port]` string and returns its id.
/// Terminal output streams through `on_data` as raw bytes; progress comes as `session:*` events.
#[tauri::command]
pub async fn session_open(
    app: AppHandle,
    state: State<'_, AppState>,
    target: String,
    cols: u32,
    rows: u32,
    on_data: Channel,
) -> Result<Uuid> {
    let (target, host) = resolve(&state, &target)?;
    let id = Uuid::new_v4();
    let (session, events) = Session::start(target, state.shared_db(), cols, rows);
    forward(
        &app,
        &state,
        id,
        Conn::Terminal(session),
        events,
        Some(on_data),
        host,
    );
    Ok(id)
}

/// Connection settings for a saved host id or a `user@host[:port]` string, and the host id.
pub(crate) fn resolve(state: &AppState, target: &str) -> Result<(Target, Option<String>)> {
    Ok(if target.contains('@') {
        (Target::parse(target)?, None)
    } else {
        let settings = Target::from_host(&state.db(), &state.vault, target)?;
        (settings, Some(target.into()))
    })
}

/// Registers a session under `id` and relays its events as `session:*` events until it ends.
/// A saved `host` is marked as connected once the session gets through, which also starts its
/// auto-start forwarding rules; a forwarding connection reports to its rules instead.
pub(crate) fn forward(
    app: &AppHandle,
    state: &AppState,
    id: Uuid,
    conn: Conn,
    mut events: Receiver<Event>,
    on_data: Option<Channel>,
    host: Option<String>,
) {
    let tunnel = matches!(conn, Conn::Tunnel(_));
    state.sessions().insert(
        id,
        SessionHandle {
            conn,
            host_key: None,
            prompt: None,
        },
    );
    let status = move |status, reason| StatusEvent { id, status, reason };
    let _ = app.emit("session:status", status("connecting", None));
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        while let Some(event) = events.recv().await {
            let state = app.state::<AppState>();
            let _ = match event {
                Event::Data(bytes) => match &on_data {
                    Some(on_data) => on_data.send(InvokeResponseBody::Raw(bytes)),
                    None => Ok(()),
                },
                Event::Connected => {
                    if let Some(host) = &host {
                        let _ = hosts::touch_connected(&state.db(), host);
                        match tunnel {
                            true => forwards::tunnel_up(&app, id, host),
                            false => forwards::auto_start(&app, host),
                        }
                    }
                    app.emit("session:status", status("connected", None))
                }
                Event::Closed(reason) => {
                    if let Some(host) = host.as_deref().filter(|_| tunnel) {
                        forwards::tunnel_down(&app, id, host, &reason);
                    }
                    app.emit("session:status", status("closed", Some(reason)))
                }
                Event::HostKey {
                    host: server,
                    port,
                    key_type,
                    check,
                    jump,
                    reply,
                } => {
                    let (kind, fingerprint, stored_fingerprint) = match check {
                        HostKeyCheck::Mismatch {
                            stored_fingerprint,
                            new_fingerprint,
                        } => ("mismatch", new_fingerprint, Some(stored_fingerprint)),
                        HostKeyCheck::Unknown { fingerprint, .. } => ("unknown", fingerprint, None),
                        HostKeyCheck::Known => continue,
                    };
                    match state.sessions().get_mut(&id) {
                        Some(handle) => handle.host_key = Some(reply),
                        None => continue,
                    }
                    app.emit(
                        "session:host-key",
                        HostKeyEvent {
                            id,
                            host: server,
                            port,
                            key_type,
                            fingerprint,
                            kind,
                            stored_fingerprint,
                            jump,
                            tunnel: tunnel_rules(&state, tunnel, host.as_deref()),
                        },
                    )
                }
                Event::Prompt {
                    kind,
                    prompt,
                    jump,
                    reply,
                } => {
                    match state.sessions().get_mut(&id) {
                        Some(handle) => handle.prompt = Some(reply),
                        None => continue,
                    }
                    let tunnel = tunnel_rules(&state, tunnel, host.as_deref());
                    let event = PromptEvent {
                        id,
                        kind,
                        prompt,
                        jump,
                        tunnel,
                    };
                    app.emit("session:prompt", event)
                }
            };
        }
    });
}

/// Sends keyboard input to a session.
#[tauri::command]
pub fn session_write(state: State<'_, AppState>, id: Uuid, data: Vec<u8>) {
    match state.sessions().get(&id).map(|h| &h.conn) {
        Some(Conn::Terminal(session)) => session.write(data),
        Some(Conn::Shell(shell)) => shell.write(data),
        _ => {}
    }
}

/// Resizes a session's terminal.
#[tauri::command]
pub fn session_resize(state: State<'_, AppState>, id: Uuid, cols: u32, rows: u32) {
    match state.sessions().get(&id).map(|h| &h.conn) {
        Some(Conn::Terminal(session)) => session.resize(cols, rows),
        Some(Conn::Shell(shell)) => shell.resize(cols, rows),
        _ => {}
    }
}

/// Closes a session and forgets it; pending questions are rejected.
#[tauri::command]
pub fn session_close(state: State<'_, AppState>, id: Uuid) {
    state.sessions().remove(&id);
}

/// Answers a `session:host-key` event. A changed key is accepted only with `remember`,
/// which replaces the stored key.
#[tauri::command]
pub fn session_answer_host_key(state: State<'_, AppState>, id: Uuid, accept: bool, remember: bool) {
    if let Some(reply) = state
        .sessions()
        .get_mut(&id)
        .and_then(|h| h.host_key.take())
    {
        let _ = reply.send(HostKeyAnswer { accept, remember });
    }
}

/// Answers a `session:prompt` event; `null` cancels the connection.
#[tauri::command]
pub fn session_answer_prompt(state: State<'_, AppState>, id: Uuid, value: Option<String>) {
    if let Some(reply) = state.sessions().get_mut(&id).and_then(|h| h.prompt.take()) {
        let _ = reply.send(value);
    }
}
