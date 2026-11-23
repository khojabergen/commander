import { listen } from "@tauri-apps/api/event";
import { defineStore } from "pinia";
import { computed, ref } from "vue";
import * as api from "../api/forwards";
import type { ForwardRow, ForwardStatus } from "../types";

export const useForwardsStore = defineStore("forwards", () => {
  const items = ref<ForwardRow[]>([]);

  listen<ForwardStatus>("forward:status", ({ payload }) => {
    const item = items.value.find((row) => row.id === payload.id);
    if (item) Object.assign(item, payload);
  });

  async function load() {
    items.value = await api.listAll();
  }

  const active = computed(() => items.value.filter((row) => row.state === "active"));
  const activeHosts = computed(() => new Set(active.value.map((row) => row.host_id)));
  const running = (row: ForwardRow) => row.state === "starting" || row.state === "active";
  const toggle = (row: ForwardRow) => (running(row) ? api.stop : api.start)(row.id);

  return { items, load, active, activeHosts, running, toggle };
});
