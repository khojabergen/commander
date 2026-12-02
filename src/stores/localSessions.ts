import { defineStore } from "pinia";
import { ref } from "vue";
import * as api from "../api/localSessions";
import type { LocalSession, LocalSessionInput } from "../types";
import { useSessionsStore } from "./sessions";

export const useLocalSessionsStore = defineStore("localSessions", () => {
  const items = ref<LocalSession[]>([]);

  async function load() {
    items.value = await api.list();
  }

  async function save(id: string | null, input: LocalSessionInput) {
    const session = id ? await api.update(id, input) : await api.create(input);
    await load();
    for (const tab of useSessionsStore().tabs) {
      if (tab.kind === "local" && tab.target === session.id) tab.title = session.name;
    }
    return session;
  }

  async function remove(id: string) {
    await api.remove(id);
    await load();
  }

  return { items, load, save, remove };
});
