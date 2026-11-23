import { invoke } from "@tauri-apps/api/core";

export const lockedOut = () => invoke<boolean>("vault_locked_out");
export const startFresh = (confirm: string) => invoke<void>("vault_start_fresh", { confirm });
export const quit = () => invoke<void>("app_quit");
