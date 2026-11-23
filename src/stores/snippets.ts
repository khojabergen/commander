import { defineStore } from "pinia";
import { ref } from "vue";
import * as api from "../api/snippets";
import { write } from "../api/sessions";
import type { Snippet, SnippetInput } from "../types";
import { useSessionsStore } from "./sessions";

const encoder = new TextEncoder();

export const useSnippetsStore = defineStore("snippets", () => {
  const items = ref<Snippet[]>([]);

  async function load() {
    items.value = await api.list();
  }

  async function save(id: string | null, input: SnippetInput) {
    const snippet = id ? await api.update(id, input) : await api.create(input);
    await load();
    return snippet;
  }

  async function remove(id: string) {
    await api.remove(id);
    await load();
  }

  async function run(snippet: Snippet, tabKey: number) {
    const sessions = useSessionsStore();
    sessions.activeKey = tabKey;
    const id = await sessions.connected(tabKey);
    const text = `${snippet.command.replace(/\r?\n/g, "\r")}\r`;
    await write(id, Array.from(encoder.encode(text)));
  }

  return { items, load, save, remove, run };
});
