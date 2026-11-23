use super::Result;
use super::sessions::forward;
use crate::state::{AppState, Conn, Database};
use commander_core::Zeroizing;
use commander_core::db::db_connections;
use commander_core::model::{DbConnection, DbConnectionInput, DbEngine};
use commander_core::mysql::browse::{self, Cell, DatabaseInfo, RowsPage, Structure, TableInfo};
use commander_core::mysql::ddl::{self, DdlOp};
use commander_core::mysql::edit;
use commander_core::mysql::sql::RowsQuery;
use commander_core::mysql::{DbHandle, DbSession, DbTarget, ServerInfo};
use commander_core::postgres::{self as pg, PgHandle, PgSession, PgTarget};
use tauri::{AppHandle, State};
use uuid::Uuid;

const CLOSED: &str = "This database session is closed";
const NO_SCHEMAS: &str = "MySQL has no schemas inside a database";
const MYSQL_ONLY: &str = "This works only with MySQL and MariaDB for now";
/// The schema of a PostgreSQL table when none is given.
const PUBLIC: &str = "public";

/// Opens a saved database connection and returns its session id. It reports through the same
/// `session:*` events and answer commands as a terminal; through SSH it marks the host as
/// connected like any session to it.
#[tauri::command]
pub async fn db_open(
    app: AppHandle,
    state: State<'_, AppState>,
    connection_id: String,
) -> Result<Uuid> {
    let (session, events, host) = {
        let conn = state.db();
        let saved = db_connections::get(&conn, &connection_id)?;
        let (session, events) = match saved.engine {
            DbEngine::Mysql => {
                let target = DbTarget::from_saved(&conn, &state.vault, &connection_id)?;
                let (session, events) = DbSession::start(target, state.shared_db());
                (Database::Mysql(session), events)
            }
            DbEngine::Postgres => {
                let target = PgTarget::from_saved(&conn, &state.vault, &connection_id)?;
                let (session, events) = PgSession::start(target, state.shared_db());
                (Database::Postgres(session), events)
            }
        };
        (session, events, saved.host_id)
    };
    let id = Uuid::new_v4();
    forward(
        &app,
        &state,
        id,
        Conn::Database(session),
        events,
        None,
        host,
    );
    Ok(id)
}

/// Closes a database session: its connections, forward and tunnel, and stops its export or
/// import.
#[tauri::command]
pub fn db_close(state: State<'_, AppState>, id: Uuid) {
    super::dumps::db_cancel(state.clone(), id);
    state.sessions().remove(&id);
}

/// What the server of a connected session said about itself.
#[tauri::command]
pub fn db_server(state: State<'_, AppState>, id: Uuid) -> Result<ServerInfo> {
    Ok(match handle(&state, id)? {
        Handle::Mysql(h) => h.server().clone(),
        Handle::Postgres(h) => h.server().clone(),
    })
}

/// Every database the account can see.
#[tauri::command]
pub async fn db_databases(state: State<'_, AppState>, id: Uuid) -> Result<Vec<DatabaseInfo>> {
    Ok(match handle(&state, id)? {
        Handle::Mysql(h) => browse::databases(&h).await?,
        Handle::Postgres(h) => pg::browse::databases(&h).await?,
    })
}

/// The tables and views of a database; PostgreSQL's carry their schema.
#[tauri::command]
pub async fn db_tables(state: State<'_, AppState>, id: Uuid, db: String) -> Result<Vec<TableInfo>> {
    Ok(match handle(&state, id)? {
        Handle::Mysql(h) => browse::tables(&h, &db).await?,
        Handle::Postgres(h) => pg::browse::tables(&h, &db).await?,
    })
}

/// Columns, indexes and the row key of a table.
#[tauri::command]
pub async fn db_structure(
    state: State<'_, AppState>,
    id: Uuid,
    db: String,
    schema: Option<String>,
    table: String,
) -> Result<Structure> {
    Ok(match handle(&state, id)? {
        Handle::Mysql(h) => {
            no_schema(&schema)?;
            browse::structure(&h, &db, &table).await?
        }
        Handle::Postgres(h) => pg::browse::structure(&h, &db, pg_schema(&schema), &table).await?,
    })
}

/// One page of a table's rows.
#[tauri::command]
pub async fn db_rows(
    state: State<'_, AppState>,
    id: Uuid,
    db: String,
    schema: Option<String>,
    table: String,
    query: RowsQuery,
) -> Result<RowsPage> {
    Ok(match handle(&state, id)? {
        Handle::Mysql(h) => {
            no_schema(&schema)?;
            browse::rows(&h, &db, &table, &query).await?
        }
        Handle::Postgres(h) => {
            pg::browse::rows(&h, &db, pg_schema(&schema), &table, &query).await?
        }
    })
}

/// Every value of the row with this key, nothing cut.
#[tauri::command]
pub async fn db_row(
    state: State<'_, AppState>,
    id: Uuid,
    db: String,
    schema: Option<String>,
    table: String,
    key: Vec<(String, String)>,
) -> Result<Vec<(String, Cell)>> {
    Ok(match handle(&state, id)? {
        Handle::Mysql(h) => {
            no_schema(&schema)?;
            browse::row(&h, &db, &table, &key).await?
        }
        Handle::Postgres(h) => pg::browse::row(&h, &db, pg_schema(&schema), &table, &key).await?,
    })
}

/// Adds a row; `None` is NULL and columns left out get their defaults.
#[tauri::command]
pub async fn db_insert_row(
    state: State<'_, AppState>,
    id: Uuid,
    db: String,
    schema: Option<String>,
    table: String,
    values: Vec<(String, Option<String>)>,
) -> Result<()> {
    match handle(&state, id)? {
        Handle::Mysql(h) => {
            no_schema(&schema)?;
            edit::insert_row(&h, &db, &table, &values).await?
        }
        Handle::Postgres(h) => {
            pg::edit::insert_row(&h, &db, pg_schema(&schema), &table, &values).await?
        }
    }
    Ok(())
}

/// Sets only the changed columns of the row with this key.
#[tauri::command]
pub async fn db_update_row(
    state: State<'_, AppState>,
    id: Uuid,
    db: String,
    schema: Option<String>,
    table: String,
    key: Vec<(String, String)>,
    changes: Vec<(String, Option<String>)>,
) -> Result<()> {
    match handle(&state, id)? {
        Handle::Mysql(h) => {
            no_schema(&schema)?;
            edit::update_row(&h, &db, &table, &key, &changes).await?
        }
        Handle::Postgres(h) => {
            let schema = pg_schema(&schema);
            pg::edit::update_row(&h, &db, schema, &table, &key, &changes).await?
        }
    }
    Ok(())
}

/// Deletes the rows with these keys, all or none.
#[tauri::command]
pub async fn db_delete_rows(
    state: State<'_, AppState>,
    id: Uuid,
    db: String,
    schema: Option<String>,
    table: String,
    keys: Vec<Vec<(String, String)>>,
) -> Result<()> {
    match handle(&state, id)? {
        Handle::Mysql(h) => {
            no_schema(&schema)?;
            edit::delete_rows(&h, &db, &table, &keys).await?
        }
        Handle::Postgres(h) => {
            pg::edit::delete_rows(&h, &db, pg_schema(&schema), &table, &keys).await?
        }
    }
    Ok(())
}

/// Every collation a MySQL server knows.
#[tauri::command]
pub async fn db_collations(state: State<'_, AppState>, id: Uuid) -> Result<Vec<String>> {
    Ok(browse::collations(&mysql(&state, id)?).await?)
}

/// The SQL a structure change would run, for the user to confirm.
#[tauri::command]
pub async fn db_ddl_preview(state: State<'_, AppState>, id: Uuid, op: DdlOp) -> Result<String> {
    Ok(match handle(&state, id)? {
        Handle::Mysql(_) => ddl::sql(&op)?,
        Handle::Postgres(h) => pg::ddl::preview(&h, &op).await?,
    })
}

/// Runs a structure change; its SQL is built here from `op`, never sent by the frontend.
/// PostgreSQL refuses it unless that SQL is still the `previewed` text the user confirmed, which
/// is only compared.
#[tauri::command]
pub async fn db_ddl_run(
    state: State<'_, AppState>,
    id: Uuid,
    op: DdlOp,
    previewed: String,
) -> Result<()> {
    match handle(&state, id)? {
        Handle::Mysql(h) => ddl::run(&h, &op).await?,
        Handle::Postgres(h) => pg::ddl::run(&h, &op, &previewed).await?,
    }
    Ok(())
}

/// A connected database session's handle, by engine.
pub(super) enum Handle {
    Mysql(DbHandle),
    Postgres(PgHandle),
}

pub(super) fn handle(state: &AppState, id: Uuid) -> Result<Handle> {
    match state.sessions().get(&id).map(|h| &h.conn) {
        Some(Conn::Database(Database::Mysql(session))) => Ok(Handle::Mysql(session.handle()?)),
        Some(Conn::Database(Database::Postgres(session))) => {
            Ok(Handle::Postgres(session.handle()?))
        }
        _ => Err(CLOSED.into()),
    }
}

/// The handle of a MySQL session, for what PostgreSQL does not have yet.
pub(super) fn mysql(state: &AppState, id: Uuid) -> Result<DbHandle> {
    match handle(state, id)? {
        Handle::Mysql(h) => Ok(h),
        Handle::Postgres(_) => Err(MYSQL_ONLY.into()),
    }
}

fn no_schema(schema: &Option<String>) -> Result<()> {
    match schema {
        None => Ok(()),
        Some(_) => Err(NO_SCHEMAS.into()),
    }
}

fn pg_schema(schema: &Option<String>) -> &str {
    schema.as_deref().unwrap_or(PUBLIC)
}

/// All saved database connections.
#[tauri::command]
pub fn db_connections_list(state: State<'_, AppState>) -> Result<Vec<DbConnection>> {
    Ok(db_connections::list(&state.db())?)
}

/// Creates a saved database connection.
#[tauri::command]
pub fn db_connections_create(
    state: State<'_, AppState>,
    input: DbConnectionInput,
) -> Result<DbConnection> {
    Ok(db_connections::create(&state.db(), &input)?)
}

/// Updates a saved database connection.
#[tauri::command]
pub fn db_connections_update(
    state: State<'_, AppState>,
    id: String,
    input: DbConnectionInput,
) -> Result<DbConnection> {
    Ok(db_connections::update(&state.db(), &id, &input)?)
}

/// Deletes a saved database connection.
#[tauri::command]
pub fn db_connections_delete(state: State<'_, AppState>, id: String) -> Result<()> {
    Ok(db_connections::delete(&state.db(), &id)?)
}

/// Stores a database password encrypted.
#[tauri::command]
pub fn db_connections_set_password(
    state: State<'_, AppState>,
    id: String,
    password: String,
) -> Result<()> {
    let password = Zeroizing::new(password);
    Ok(db_connections::set_password(
        &state.db(),
        &state.vault,
        &id,
        &password,
    )?)
}

/// Removes a stored database password.
#[tauri::command]
pub fn db_connections_clear_password(state: State<'_, AppState>, id: String) -> Result<()> {
    Ok(db_connections::clear_password(&state.db(), &id)?)
}
