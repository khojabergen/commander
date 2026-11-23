import { defineStore } from "pinia";
import { ref } from "vue";
import * as api from "../api/hosts";
import type { Host, HostInput } from "../types";
import { useDatabasesStore } from "./databases";

export const useHostsStore = defineStore("hosts", () => {
  const items = ref<Host[]>([]);

  async function load() {
    items.value = await api.list();
  }

  async function save(id: string | null, input: HostInput) {
    const host = id ? await api.update(id, input) : await api.create(input);
    await load();
    return host;
  }

  async function remove(id: string) {
    await api.remove(id);
    await Promise.all([load(), useDatabasesStore().load()]);
  }

  async function setPassword(id: string, password: string) {
    await api.setPassword(id, password);
    await load();
  }

  async function clearPassword(id: string) {
    await api.clearPassword(id);
    await load();
  }

  return { items, load, save, remove, setPassword, clearPassword };
});
