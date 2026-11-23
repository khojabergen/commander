<script setup lang="ts">
import { ask } from "@tauri-apps/plugin-dialog";
import { ref } from "vue";
import { useSnippetsStore } from "../../stores/snippets";
import type { Snippet } from "../../types";
import Modal from "../common/Modal.vue";

const props = defineProps<{ snippet: Snippet | null }>();
const emit = defineEmits<{ close: [] }>();

const snippets = useSnippetsStore();
const name = ref(props.snippet?.name ?? "");
const command = ref(props.snippet?.command ?? "");
const error = ref("");

async function save() {
  error.value = "";
  try {
    await snippets.save(props.snippet?.id ?? null, { name: name.value, command: command.value });
    emit("close");
  } catch (e) {
    error.value = String(e);
  }
}

async function remove() {
  const snippet = props.snippet;
  if (!snippet || !(await ask(`Delete ${snippet.name}?`, { title: "Delete snippet", kind: "warning" }))) return;
  try {
    await snippets.remove(snippet.id);
    emit("close");
  } catch (e) {
    error.value = String(e);
  }
}
</script>

<template>
  <Modal :title="snippet ? 'Edit snippet' : 'New snippet'" class="modal-wide" @close="emit('close')">
    <form class="flex flex-col gap-4" @submit.prevent="save">
      <label class="field">
        <span>Name</span>
        <input v-model="name" class="input" placeholder="Follow the app log" required autofocus />
      </label>
      <label class="field">
        <span>Command</span>
        <textarea
          v-model="command"
          class="input font-mono text-xs"
          placeholder="tail -f /var/log/app.log"
          spellcheck="false"
          required
        />
        <small class="text-xs text-muted">Each line is typed into the terminal and followed by Enter.</small>
      </label>
      <p v-if="error" class="form-error" role="alert">{{ error }}</p>
      <footer class="mt-2 flex items-center gap-2">
        <button v-if="snippet" type="button" class="btn btn-danger" @click="remove">Delete</button>
        <button type="button" class="btn ml-auto" @click="emit('close')">Cancel</button>
        <button type="submit" class="btn btn-primary">Save</button>
      </footer>
    </form>
  </Modal>
</template>
