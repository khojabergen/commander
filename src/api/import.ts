import { invoke } from "@tauri-apps/api/core";
import type { ImportOutcome, ImportPreview } from "../types";

export const preview = () => invoke<ImportPreview[]>("import_ssh_config_preview");
export const apply = (aliases: string[], groupId: string | null) =>
  invoke<ImportOutcome>("import_ssh_config_apply", { aliases, groupId });
