import { defineStore } from "pinia";
import { ref } from "vue";
import type { DbConnectionInput, Host } from "../types";

export type View = "hosts" | "databases" | "keychain" | "snippets" | "settings";

export const useUiStore = defineStore("ui", () => {
  const view = ref<View>("hosts");
  const error = ref<string | null>(null);
  const tunnels = ref(false);
  const picker = ref<{ host: Host | null } | null>(null);
  const dbDraft = ref<Partial<DbConnectionInput> | null>(null);
  let timer: number | undefined;

  function fail(e: unknown) {
    error.value = String(e);
    window.clearTimeout(timer);
    timer = window.setTimeout(() => (error.value = null), 6000);
  }

  return { view, error, tunnels, picker, dbDraft, fail };
});
