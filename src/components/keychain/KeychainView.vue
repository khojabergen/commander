<script setup lang="ts">
import { ask } from "@tauri-apps/plugin-dialog";
import { Check, Copy, Lock, Trash2 } from "lucide-vue-next";
import { ref } from "vue";
import { useKeysStore } from "../../stores/keys";
import { useUiStore } from "../../stores/ui";
import type { SshKey } from "../../types";
import KeyGenerateDialog from "./KeyGenerateDialog.vue";
import KeyImportDialog from "./KeyImportDialog.vue";

const keys = useKeysStore();
const ui = useUiStore();
const importing = ref(false);
const generating = ref(false);
const copiedId = ref<string | null>(null);

async function copy(key: SshKey) {
  try {
    await navigator.clipboard.writeText(key.public_key);
    copiedId.value = key.id;
    window.setTimeout(() => {
      if (copiedId.value === key.id) copiedId.value = null;
    }, 1500);
  } catch (e) {
    ui.fail(e);
  }
}

async function remove(key: SshKey) {
  const message = `Delete ${key.name}? Hosts that use it will need another key.`;
  if (!(await ask(message, { title: "Delete key", kind: "warning" }))) return;
  try {
    await keys.remove(key.id);
  } catch (e) {
    ui.fail(e);
  }
}
</script>

<template>
  <section class="flex min-h-0 flex-1 flex-col">
    <header class="view-header">
      <h1>Keychain</h1>
      <button class="btn ml-auto" @click="generating = true">
        Generate key
      </button>
      <button class="btn btn-primary" @click="importing = true">
        Import key
      </button>
    </header>

    <div v-if="keys.items.length" class="table-head keys-table">
      <span>Name</span>
      <span>Kind</span>
      <span>Fingerprint</span>
    </div>
    <div class="keys-table flex min-h-0 flex-1 flex-col overflow-y-auto">
      <ul v-if="keys.items.length">
        <li v-for="key in keys.items" :key="key.id" class="data-row">
          <span class="flex min-w-0 items-center gap-2">
            <span class="truncate font-mono font-medium">{{ key.name }}</span>
            <Lock v-if="key.has_passphrase" :size="12" class="shrink-0 text-muted" aria-label="Passphrase saved" />
          </span>
          <span class="text-muted">{{ key.kind }}</span>
          <span class="selectable mono-meta">{{ key.fingerprint }}</span>
          <span class="row-actions">
            <button class="icon-btn" aria-label="Copy public key" title="Copy public key" @click="copy(key)">
              <Check v-if="copiedId === key.id" :size="14" class="text-accent" />
              <Copy v-else :size="14" />
            </button>
            <button class="icon-btn danger" aria-label="Delete key" title="Delete key" @click="remove(key)">
              <Trash2 :size="14" />
            </button>
          </span>
        </li>
      </ul>
      <div v-else class="empty">
        <p>
          No keys yet. Generate a new key, or import an SSH private key from a file or paste it. Keys are stored
          encrypted on this device.
        </p>
        <div class="flex gap-2">
          <button class="btn btn-primary" @click="generating = true">
            Generate key
          </button>
          <button class="btn" @click="importing = true">
            Import key
          </button>
        </div>
      </div>
    </div>

    <KeyImportDialog v-if="importing" @close="importing = false" />
    <KeyGenerateDialog v-if="generating" @close="generating = false" />
  </section>
</template>
