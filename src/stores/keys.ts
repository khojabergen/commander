import { defineStore } from "pinia";
import { ref } from "vue";
import * as api from "../api/keys";
import type { KeyKind, SshKey } from "../types";
import { useHostsStore } from "./hosts";

export const useKeysStore = defineStore("keys", () => {
  const items = ref<SshKey[]>([]);

  async function load() {
    items.value = await api.list();
  }

  async function importText(name: string, privateKey: string, passphrase: string | null) {
    const key = await api.importText(name, privateKey, passphrase);
    await load();
    return key;
  }

  async function importFile(name: string, path: string, passphrase: string | null) {
    const key = await api.importFile(name, path, passphrase);
    await load();
    return key;
  }

  async function generate(name: string, kind: KeyKind, passphrase: string | null) {
    const key = await api.generate(name, kind, passphrase);
    await load();
    return key;
  }

  async function remove(id: string) {
    await api.remove(id);
    await Promise.all([load(), useHostsStore().load()]);
  }

  return { items, load, importText, importFile, generate, remove };
});
