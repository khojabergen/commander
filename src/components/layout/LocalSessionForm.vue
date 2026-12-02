<script setup lang="ts">
import { ref } from "vue";
import { baseName } from "../../files";
import { useLocalSessionsStore } from "../../stores/localSessions";
import { useSessionsStore } from "../../stores/sessions";
import type { LocalSession } from "../../types";
import Modal from "../common/Modal.vue";

const props = defineProps<{ session: LocalSession | null; folder: string }>();
const emit = defineEmits<{ close: [] }>();

const localSessions = useLocalSessionsStore();
const sessions = useSessionsStore();
const name = ref(props.session?.name ?? baseName(props.folder));
const command = ref(props.session?.command ?? "claude");
const error = ref("");

async function save() {
  error.value = "";
  try {
    const input = { folder: props.folder, name: name.value.trim(), command: command.value.trim() };
    const saved = await localSessions.save(props.session?.id ?? null, input);
    if (!props.session) sessions.open(saved.id, saved.name, null, "local");
    emit("close");
  } catch (e) {
    error.value = String(e);
  }
}
</script>

<template>
  <Modal :title="session ? 'Edit session' : 'New session'" @close="emit('close')">
    <form class="flex flex-col gap-4" @submit.prevent="save">
      <div class="field">
        <span>Folder</span>
        <p class="selectable font-mono text-xs break-all">{{ folder }}</p>
      </div>
      <label class="field">
        <span>Name</span>
        <input v-model="name" class="input" required autofocus />
      </label>
      <label class="field">
        <span>Start command</span>
        <input v-model="command" class="input font-mono text-xs" placeholder="claude" spellcheck="false" />
        <small class="text-xs text-muted">Typed into the shell when it starts. Leave empty for a plain shell.</small>
      </label>
      <p v-if="error" class="form-error" role="alert">{{ error }}</p>
      <footer class="mt-2 flex items-center justify-end gap-2">
        <button type="button" class="btn" @click="emit('close')">Cancel</button>
        <button type="submit" class="btn btn-primary">Save</button>
      </footer>
    </form>
  </Modal>
</template>
