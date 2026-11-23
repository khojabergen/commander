import { invoke } from "@tauri-apps/api/core";
import type {
  Cell,
  DatabaseInfo,
  DbConnection,
  DbConnectionInput,
  DbEngine,
  DdlOp,
  DumpKind,
  ExportReport,
  PgDumpObjects,
  PgDumpSummary,
  Preflight,
  RowsPage,
  RowsQuery,
  ServerInfo,
  Structure,
  TableInfo,
} from "../types";

export const list = () => invoke<DbConnection[]>("db_connections_list");
export const create = (input: DbConnectionInput) => invoke<DbConnection>("db_connections_create", { input });
export const update = (id: string, input: DbConnectionInput) =>
  invoke<DbConnection>("db_connections_update", { id, input });
export const remove = (id: string) => invoke<void>("db_connections_delete", { id });
export const setPassword = (id: string, password: string) =>
  invoke<void>("db_connections_set_password", { id, password });
export const clearPassword = (id: string) => invoke<void>("db_connections_clear_password", { id });

export const open = (connectionId: string) => invoke<string>("db_open", { connectionId });
export const close = (id: string) => invoke<void>("db_close", { id });
export const server = (id: string) => invoke<ServerInfo>("db_server", { id });

export const databases = (id: string) => invoke<DatabaseInfo[]>("db_databases", { id });
export const tables = (id: string, db: string) => invoke<TableInfo[]>("db_tables", { id, db });
export const structure = (id: string, db: string, schema: string | null, table: string) =>
  invoke<Structure>("db_structure", { id, db, schema, table });
export const rows = (id: string, db: string, schema: string | null, table: string, query: RowsQuery) =>
  invoke<RowsPage>("db_rows", { id, db, schema, table, query });
export const row = (id: string, db: string, schema: string | null, table: string, key: [string, string][]) =>
  invoke<[string, Cell][]>("db_row", { id, db, schema, table, key });
export const insertRow = (
  id: string,
  db: string,
  schema: string | null,
  table: string,
  values: [string, string | null][],
) => invoke<void>("db_insert_row", { id, db, schema, table, values });
export const updateRow = (
  id: string,
  db: string,
  schema: string | null,
  table: string,
  key: [string, string][],
  changes: [string, string | null][],
) => invoke<void>("db_update_row", { id, db, schema, table, key, changes });
export const deleteRows = (id: string, db: string, schema: string | null, table: string, keys: [string, string][][]) =>
  invoke<void>("db_delete_rows", { id, db, schema, table, keys });
export const collations = (id: string) => invoke<string[]>("db_collations", { id });
export const ddlPreview = (id: string, op: DdlOp) => invoke<string>("db_ddl_preview", { id, op });
export const ddlRun = (id: string, op: DdlOp, previewed: string) =>
  invoke<void>("db_ddl_run", { id, op, previewed });

export const toolsDetect = (engine: DbEngine) => invoke<string>("db_tools_detect", { engine });
export const exportPreflight = (id: string, db: string) =>
  invoke<Preflight | PgDumpObjects>("db_export_preflight", { id, db });
export const exportDb = (id: string, db: string, path: string, skip: DumpKind[]) =>
  invoke<ExportReport | ExportReport<PgDumpSummary>>("db_export", { id, db, path, skip });
export const cancel = (id: string) => invoke<void>("db_cancel", { id });
