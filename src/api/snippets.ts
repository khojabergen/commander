import { invoke } from "@tauri-apps/api/core";
import type { Snippet, SnippetInput } from "../types";

export const list = () => invoke<Snippet[]>("snippets_list");
export const create = (input: SnippetInput) => invoke<Snippet>("snippets_create", { input });
export const update = (id: string, input: SnippetInput) => invoke<Snippet>("snippets_update", { id, input });
export const remove = (id: string) => invoke<void>("snippets_delete", { id });
