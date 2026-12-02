import { type Channel, invoke } from "@tauri-apps/api/core";
import type { LocalSession, LocalSessionInput } from "../types";

export const list = () => invoke<LocalSession[]>("local_sessions_list");
export const create = (input: LocalSessionInput) => invoke<LocalSession>("local_sessions_create", { input });
export const update = (id: string, input: LocalSessionInput) =>
  invoke<LocalSession>("local_sessions_update", { id, input });
export const remove = (id: string) => invoke<void>("local_sessions_delete", { id });
export const open = (id: string, cols: number, rows: number, onData: Channel<ArrayBuffer>) =>
  invoke<string>("local_session_open", { id, cols, rows, onData });
