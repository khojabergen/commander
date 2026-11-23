<script setup lang="ts">
import { computed, ref } from "vue";
import { useSessionsStore } from "../../stores/sessions";
import { useUiStore } from "../../stores/ui";
import type { PromptKind, PromptRequest } from "../../types";
import Modal from "../common/Modal.vue";

const props = defineProps<{ request: PromptRequest }>();
const sessions = useSessionsStore();
const ui = useUiStore();
const value = ref("");

const titles: Record<PromptKind, string> = {
  password: "Password",
  passphrase: "Key passphrase",
  "keyboard-interactive": "Server question",
};
const context = computed(() => sessions.contextOf(props.request));

function answer(reply: string | null) {
  sessions.answerPrompt(props.request, reply).catch(ui.fail);
}
</script>

<template>
  <Modal :title="titles[request.kind]" @close="answer(null)">
    <form class="flex flex-col gap-4" @submit.prevent="answer(value)">
      <p v-if="context" class="text-muted">{{ context }}</p>
      <label class="field">
        <span>{{ request.prompt }}</span>
        <input v-model="value" class="input" type="password" autocomplete="off" autofocus />
      </label>
      <footer class="mt-2 flex justify-end gap-2">
        <button type="button" class="btn" @click="answer(null)">Cancel</button>
        <button type="submit" class="btn btn-primary">Continue</button>
      </footer>
    </form>
  </Modal>
</template>
