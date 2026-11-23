import { invoke } from "@tauri-apps/api/core";
import type { KeyKind, SshKey } from "../types";

export const list = () => invoke<SshKey[]>("keys_list");
export const importText = (name: string, privateKey: string, passphrase: string | null) =>
  invoke<SshKey>("keys_import_text", { name, privateKey, passphrase });
export const importFile = (name: string, path: string, passphrase: string | null) =>
  invoke<SshKey>("keys_import_file", { name, path, passphrase });
export const generate = (name: string, kind: KeyKind, passphrase: string | null) =>
  invoke<SshKey>("keys_generate", { name, kind, passphrase });
export const remove = (id: string) => invoke<void>("keys_delete", { id });
