import { defineStore } from "pinia";
import { ref } from "vue";
import * as api from "../api/groups";
import type { Group } from "../types";
import { useHostsStore } from "./hosts";

export const useGroupsStore = defineStore("groups", () => {
  const items = ref<Group[]>([]);

  async function load() {
    items.value = await api.list();
  }

  async function save(id: string | null, name: string, color: string | null) {
    const group = id ? await api.update(id, name, color) : await api.create(name, color);
    await load();
    return group;
  }

  async function remove(id: string) {
    await api.remove(id);
    await Promise.all([load(), useHostsStore().load()]);
  }

  return { items, load, save, remove };
});
