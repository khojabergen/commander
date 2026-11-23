import { defineStore } from "pinia";
import { ref } from "vue";
import * as api from "../api/databases";
import type { DbConnection, DbConnectionInput } from "../types";

export const useDatabasesStore = defineStore("databases", () => {
  const items = ref<DbConnection[]>([]);

  async function load() {
    items.value = await api.list();
  }

  async function save(id: string | null, input: DbConnectionInput) {
    const connection = id ? await api.update(id, input) : await api.create(input);
    await load();
    return connection;
  }

  async function remove(id: string) {
    await api.remove(id);
    await load();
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
