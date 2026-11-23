import { invoke } from "@tauri-apps/api/core";
import type { Group } from "../types";

export const list = () => invoke<Group[]>("groups_list");
export const create = (name: string, color: string | null) => invoke<Group>("groups_create", { name, color });
export const update = (id: string, name: string, color: string | null) =>
  invoke<Group>("groups_update", { id, name, color });
export const remove = (id: string) => invoke<void>("groups_delete", { id });
