import { invoke } from "@tauri-apps/api/core";
import type { Forward, ForwardInput, ForwardRow } from "../types";

export const list = (hostId: string) => invoke<Forward[]>("forwards_list", { hostId });
export const listAll = () => invoke<ForwardRow[]>("forwards_list_all");
export const create = (hostId: string, input: ForwardInput) => invoke<Forward>("forwards_create", { hostId, input });
export const update = (id: string, input: ForwardInput) => invoke<Forward>("forwards_update", { id, input });
export const remove = (id: string) => invoke<void>("forwards_delete", { id });
export const start = (id: string) => invoke<void>("forwards_start", { id });
export const stop = (id: string) => invoke<void>("forwards_stop", { id });
