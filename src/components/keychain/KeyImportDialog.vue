<script setup lang="ts">
import { homeDir, join } from "@tauri-apps/api/path";
import { open } from "@tauri-apps/plugin-dialog";
import { ClipboardPaste, FileKey, FolderOpen } from "lucide-vue-next";
import { computed, ref } from "vue";
import { useKeysStore } from "../../stores/keys";
import Modal from "../common/Modal.vue";

const emit = defineEmits<{ close: [] }>();
const keys = useKeysStore();

const mode = ref<"file" | "paste">("file");
const name = ref("");
const path = ref("");
const text = ref("");
const passphrase = ref("");
const error = ref("");
const busy = ref(false);

const fileName = computed(() => path.value.split(/[\\/]/).pop() ?? "");
const ready = computed(() => name.value.trim() && (mode.value === "file" ? path.value : text.value.trim()));

async function pick() {
  try {
    const picked = await open({
      title: "Choose a private key",
      defaultPath: await join(await homeDir(), ".ssh"),
      multiple: false,
      directory: false,
    });
    if (!picked) return;
    path.value = picked;
    if (!name.value.trim()) name.value = fileName.value;
  } catch (e) {
    error.value = String(e);
  }
}

async function submit() {
  busy.value = true;
  error.value = "";
  const secret = passphrase.value || null;
  try {
    if (mode.value === "file") {
      await keys.importFile(name.value, path.value, secret);
    } else {
      await keys.importText(name.value, text.value, secret);
    }
    emit("close");
  } catch (e) {
    error.value = String(e);
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <Modal title="Import key" @close="emit('close')">
    <form class="flex flex-col gap-4" @submit.prevent="submit">
      <div class="segmented self-start" role="radiogroup" aria-label="Source">
        <button type="button" role="radio" :aria-checked="mode === 'file'" @click="mode = 'file'">
          <FileKey :size="14" />
          From file
        </button>
        <button type="button" role="radio" :aria-checked="mode === 'paste'" @click="mode = 'paste'">
          <ClipboardPaste :size="14" />
          Paste
        </button>
      </div>

      <div v-if="mode === 'file'" class="field">
        <span>Private key file</span>
        <button type="button" class="btn justify-start" @click="pick">
          <FolderOpen :size="15" />
          <span class="truncate">{{ fileName || "Choose file" }}</span>
        </button>
      </div>
      <label v-else class="field">
        <span>Private key</span>
        <textarea
          v-model="text"
          class="input font-mono text-xs"
          placeholder="-----BEGIN OPENSSH PRIVATE KEY-----"
          spellcheck="false"
        />
      </label>

      <label class="field">
        <span>Name</span>
        <input v-model="name" class="input font-mono" placeholder="Work laptop" required />
      </label>
      <label class="field">
        <span>Passphrase</span>
        <input
          v-model="passphrase"
          class="input"
          type="password"
          autocomplete="off"
          placeholder="Only if the key is encrypted"
        />
      </label>

      <p v-if="error" class="form-error" role="alert">{{ error }}</p>

      <footer class="mt-2 flex justify-end gap-2">
        <button type="button" class="btn" @click="emit('close')">Cancel</button>
        <button type="submit" class="btn btn-primary" :disabled="!ready || busy">
          {{ busy ? "Importing" : "Import" }}
        </button>
      </footer>
    </form>
  </Modal>
</template>
