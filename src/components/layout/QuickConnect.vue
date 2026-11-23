<script setup lang="ts">
import { ref } from "vue";
import { keys } from "../../shortcuts";
import { useSessionsStore } from "../../stores/sessions";
import { useUiStore } from "../../stores/ui";

const sessions = useSessionsStore();
const ui = useUiStore();
const value = ref("");
const input = ref<HTMLInputElement>();

function submit() {
  const target = value.value.trim();
  if (!/^\S+@\S+$/.test(target)) return ui.fail("Enter user@host or user@host:port");
  sessions.open(target, target);
  value.value = "";
  input.value?.blur();
}
</script>

<template>
  <form class="command-bar" @submit.prevent="submit">
    <span class="prompt" aria-hidden="true">&gt;</span>
    <input
      id="quick-connect"
      ref="input"
      v-model="value"
      placeholder="user@host:port"
      aria-label="Quick connect"
      :title="`Quick connect (${keys.quickConnect})`"
      spellcheck="false"
      autocomplete="off"
      @keydown.esc="input?.blur()"
    />
    <kbd>{{ keys.quickConnect }}</kbd>
  </form>
</template>
