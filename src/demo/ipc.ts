import type { Channel } from "@tauri-apps/api/core";
import { emit } from "@tauri-apps/api/event";
import type { RowsQuery, Settings } from "../types";
import * as data from "./data";

type Args = Record<string, unknown>;

const encoder = new TextEncoder();
const emptyPage = { columns: [], rows: [], total: 0, estimated: false, labels: {} };
let opened = 0;

function connected(prefix: string, then?: () => void) {
  const id = `${prefix}-${++opened}`;
  setTimeout(() => {
    emit("session:status", { id, status: "connected", reason: null });
    then?.();
  }, 40);
  return id;
}

export function handler(settings: Settings) {
  return (cmd: string, payload?: unknown): unknown => {
    const args = (payload ?? {}) as Args;
    switch (cmd) {
      case "vault_locked_out":
        return false;
      case "hosts_list":
        return data.hosts;
      case "groups_list":
        return data.groups;
      case "keys_list":
        return data.keys;
      case "forwards_list_all":
        return data.forwards;
      case "snippets_list":
        return data.snippets;
      case "local_sessions_list":
        return [];
      case "db_connections_list":
        return data.dbConnections;
      case "settings_get_all":
        return { ...settings };
      case "settings_set":
        settings[args.key as string] = args.value;
        return null;
      case "mcp_binary_path":
        return { path: "/Applications/Commander.app/Contents/MacOS/commander-mcp", exists: true };
      case "db_tools_detect":
        return args.engine === "postgres" ? "pg_dump (PostgreSQL) 17.2 on PATH" : "mysqldump Ver 8.4.3 on PATH";
      case "session_open": {
        const channel = args.onData as Channel<ArrayBuffer>;
        const target = args.target as string;
        return connected("ssh", () => channel.onmessage(encoder.encode(data.sessionText(target)).buffer));
      }
      case "sftp_open":
        return connected("sftp");
      case "sftp_home":
        return data.remoteHome;
      case "sftp_realpath":
        return args.path;
      case "sftp_list":
        return data.remoteFiles[args.path as string] ?? [];
      case "local_home":
        return data.localHome;
      case "local_roots":
        return ["/"];
      case "local_list":
        return data.localFiles[args.path as string] ?? [];
      case "db_open":
        return connected("db");
      case "db_server":
        return { flavor: "mysql", version: [8, 4, 3], current_user: "shop@localhost" };
      case "db_databases":
        return data.databases;
      case "db_tables":
        return data.tables[args.db as string] ?? [];
      case "db_structure":
        return args.table === "orders" ? data.ordersStructure : { columns: [], indexes: [], key: null, foreign_keys: [] };
      case "db_rows":
        return args.table === "orders" ? data.ordersPage((args.query as RowsQuery).per_page) : emptyPage;
      default:
        return null;
    }
  };
}
