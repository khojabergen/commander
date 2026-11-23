use super::Result;
use super::sessions::forward as relay;
use crate::state::{AppState, Conn, Forwards, Running};
use commander_core::db::forwards;
use commander_core::model::{Forward, ForwardInput};
use commander_core::ssh::Target;
use commander_core::ssh::forward::{Local, Tunnel};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use uuid::Uuid;

/// What a rule is doing, as the frontend sees it.
#[derive(Clone, Serialize)]
pub struct Status {
    state: &'static str,
    reason: Option<String>,
    connections: usize,
}

impl Status {
    fn of(forwards: &Forwards, id: &str) -> Self {
        let (state, reason, connections) = match forwards.rules.get(id).map(|(_, run)| run) {
            None => ("stopped", None, 0),
            Some(Running::Starting) => ("starting", None, 0),
            Some(Running::Active(local)) => ("active", local.error(), local.connections()),
            Some(Running::Failed(reason)) => ("error", Some(reason.clone()), 0),
        };
        Self {
            state,
            reason,
            connections,
        }
    }
}

/// A rule with what it is doing.
#[derive(Serialize)]
pub struct Row {
    #[serde(flatten)]
    rule: Forward,
    #[serde(flatten)]
    status: Status,
}

#[derive(Clone, Serialize)]
struct StatusEvent<'a> {
    id: &'a str,
    host_id: &'a str,
    #[serde(flatten)]
    status: Status,
}

fn notify(app: &AppHandle, forwards: &Forwards, id: &str, host_id: &str) {
    let status = Status::of(forwards, id);
    let _ = app.emit(
        "forward:status",
        StatusEvent {
            id,
            host_id,
            status,
        },
    );
}

/// The forwarding rules of a host.
#[tauri::command]
pub fn forwards_list(state: State<'_, AppState>, host_id: String) -> Result<Vec<Forward>> {
    Ok(forwards::list(&state.db(), Some(&host_id))?)
}

/// Every forwarding rule with what it is doing.
#[tauri::command]
pub fn forwards_list_all(state: State<'_, AppState>) -> Result<Vec<Row>> {
    let rules = forwards::list(&state.db(), None)?;
    let running = state.forwards();
    let row = |rule: Forward| Row {
        status: Status::of(&running, &rule.id),
        rule,
    };
    Ok(rules.into_iter().map(row).collect())
}

/// Adds a forwarding rule to a host.
#[tauri::command]
pub fn forwards_create(
    state: State<'_, AppState>,
    host_id: String,
    input: ForwardInput,
) -> Result<Forward> {
    Ok(forwards::create(&state.db(), &host_id, &input)?)
}

/// Changes a forwarding rule; a running rule restarts with the new settings.
#[tauri::command]
pub async fn forwards_update(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    input: ForwardInput,
) -> Result<Forward> {
    let rule = forwards::update(&state.db(), &id, &input)?;
    let running = state.forwards().rules.remove(&id).map(|(_, run)| run);
    match running {
        Some(Running::Active(local)) => {
            local.stop().await;
            start(&app, &state, rule.clone());
        }
        Some(Running::Starting) => start(&app, &state, rule.clone()),
        Some(Running::Failed(_)) => notify(&app, &state.forwards(), &id, &rule.host_id),
        None => {}
    }
    Ok(rule)
}

/// Stops and deletes a forwarding rule.
#[tauri::command]
pub fn forwards_delete(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<()> {
    stop(&app, &state, &id);
    Ok(forwards::delete(&state.db(), &id)?)
}

/// Starts a forwarding rule; how it goes arrives as `forward:status` events.
#[tauri::command]
pub async fn forwards_start(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<()> {
    let rule = forwards::get(&state.db(), &id)?;
    start(&app, &state, rule);
    Ok(())
}

/// Stops a forwarding rule.
#[tauri::command]
pub fn forwards_stop(app: AppHandle, state: State<'_, AppState>, id: String) {
    stop(&app, &state, &id);
}

/// Starts a rule over its host's forwarding connection, opening that connection first when the
/// host has none. Failures end up in the rule's state.
fn start(app: &AppHandle, state: &AppState, rule: Forward) {
    let mut forwards = state.forwards();
    if let Some((_, Running::Starting | Running::Active(_))) = forwards.rules.get(&rule.id) {
        return;
    }
    let (id, host_id) = (rule.id.clone(), rule.host_id.clone());
    let running = match forwards.tunnels.get(&host_id).copied() {
        Some((tunnel, true)) => activate(app, state, tunnel, &rule),
        Some((_, false)) => Running::Starting,
        None => match Target::from_host(&state.db(), &state.vault, &host_id) {
            Ok(target) => {
                let tunnel = Uuid::new_v4();
                let (conn, events) = Tunnel::start(target, state.shared_db());
                forwards.tunnels.insert(host_id.clone(), (tunnel, false));
                let host = Some(host_id.clone());
                relay(app, state, tunnel, Conn::Tunnel(conn), events, None, host);
                Running::Starting
            }
            Err(e) => Running::Failed(e.to_string()),
        },
    };
    forwards.rules.insert(id.clone(), (rule, running));
    notify(app, &forwards, &id, &host_id);
    prune(state, &mut forwards, &host_id);
}

/// Listens for a rule on a forwarding connection that is up.
fn activate(app: &AppHandle, state: &AppState, tunnel: Uuid, rule: &Forward) -> Running {
    let sessions = state.sessions();
    let Some(Conn::Tunnel(conn)) = sessions.get(&tunnel).map(|handle| &handle.conn) else {
        return Running::Failed("The forwarding connection is gone".into());
    };
    let (app, id, host_id) = (app.clone(), rule.id.clone(), rule.host_id.clone());
    let changed = move || notify(&app, &app.state::<AppState>().forwards(), &id, &host_id);
    match Local::start(rule, conn, changed) {
        Ok(local) => Running::Active(local),
        Err(e) => Running::Failed(e.to_string()),
    }
}

fn stop(app: &AppHandle, state: &AppState, id: &str) {
    let mut forwards = state.forwards();
    if let Some((rule, _)) = forwards.rules.remove(id) {
        notify(app, &forwards, id, &rule.host_id);
        prune(state, &mut forwards, &rule.host_id);
    }
}

/// Closes the forwarding connection of a host once none of its rules needs it.
fn prune(state: &AppState, forwards: &mut Forwards, host_id: &str) {
    let needed = forwards.rules.values().any(|(rule, running)| {
        rule.host_id == host_id && matches!(running, Running::Starting | Running::Active(_))
    });
    if !needed && let Some((tunnel, _)) = forwards.tunnels.remove(host_id) {
        state.sessions().remove(&tunnel);
    }
}

/// The names of a host's rules that wait for its forwarding connection, comma separated; a rule
/// without a name is described by its ports.
pub(crate) fn waiting(state: &AppState, host_id: &str) -> String {
    let forwards = state.forwards();
    let names: Vec<String> = forwards
        .rules
        .values()
        .filter(|(rule, run)| rule.host_id == host_id && matches!(run, Running::Starting))
        .map(|(rule, _)| match rule.name.as_str() {
            "" => format!(
                "{} → {}:{}",
                rule.bind_port, rule.target_host, rule.target_port
            ),
            name => name.into(),
        })
        .collect();
    names.join(", ")
}

/// Starts the auto-start rules of a host whose terminal or SFTP session just connected.
pub(crate) fn auto_start(app: &AppHandle, host_id: &str) {
    let state = app.state::<AppState>();
    let Ok(rules) = forwards::list(&state.db(), Some(host_id)) else {
        return;
    };
    for rule in rules.into_iter().filter(|rule| rule.auto_start) {
        start(app, &state, rule);
    }
}

/// Stops every rule of a host that is being deleted.
pub(crate) fn stop_host(app: &AppHandle, state: &AppState, host_id: &str) {
    let ids: Vec<String> = state
        .forwards()
        .rules
        .iter()
        .filter(|(_, (rule, _))| rule.host_id == host_id)
        .map(|(id, _)| id.clone())
        .collect();
    for id in ids {
        stop(app, state, &id);
    }
}

/// Starts the rules that wait for a host's forwarding connection, which just came up.
pub(crate) fn tunnel_up(app: &AppHandle, tunnel: Uuid, host_id: &str) {
    let state = app.state::<AppState>();
    let mut forwards = state.forwards();
    match forwards.tunnels.get_mut(host_id) {
        Some((id, up)) if *id == tunnel => *up = true,
        _ => return,
    }
    let waiting: Vec<String> = forwards
        .rules
        .iter()
        .filter(|(_, (rule, run))| rule.host_id == host_id && matches!(run, Running::Starting))
        .map(|(id, _)| id.clone())
        .collect();
    for id in waiting {
        if let Some((rule, running)) = forwards.rules.get_mut(&id) {
            *running = activate(app, &state, tunnel, rule);
        }
        notify(app, &forwards, &id, host_id);
    }
    prune(&state, &mut forwards, host_id);
}

/// Fails the running rules of a host whose forwarding connection ended, and forgets it.
pub(crate) fn tunnel_down(app: &AppHandle, tunnel: Uuid, host_id: &str, reason: &str) {
    let state = app.state::<AppState>();
    let mut forwards = state.forwards();
    if forwards
        .tunnels
        .get(host_id)
        .is_some_and(|(id, _)| *id == tunnel)
    {
        forwards.tunnels.remove(host_id);
        let mut failed = Vec::new();
        for (id, (rule, running)) in forwards.rules.iter_mut() {
            if rule.host_id == host_id && matches!(running, Running::Starting | Running::Active(_))
            {
                *running = Running::Failed(reason.into());
                failed.push(id.clone());
            }
        }
        for id in failed {
            notify(app, &forwards, &id, host_id);
        }
    }
    drop(forwards);
    state.sessions().remove(&tunnel);
}
