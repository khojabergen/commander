import { invoke } from "@tauri-apps/api/core";
import type { Host, HostInput } from "../types";

export const list = () => invoke<Host[]>("hosts_list");
export const get = (id: string) => invoke<Host>("hosts_get", { id });
export const create = (input: HostInput) => invoke<Host>("hosts_create", { input });
export const update = (id: string, input: HostInput) => invoke<Host>("hosts_update", { id, input });
export const remove = (id: string) => invoke<void>("hosts_delete", { id });
export const setPassword = (id: string, password: string) => invoke<void>("hosts_set_password", { id, password });
export const clearPassword = (id: string) => invoke<void>("hosts_clear_password", { id });
