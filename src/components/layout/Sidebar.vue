<script setup lang="ts">
import { Database, KeyRound, ScrollText, Server, Settings } from "lucide-vue-next";
import type { Component } from "vue";
import mark from "../../assets/mark.svg";
import { useSessionsStore } from "../../stores/sessions";
import { useUiStore, type View } from "../../stores/ui";

const ui = useUiStore();
const sessions = useSessionsStore();

function show(view: View) {
  ui.view = view;
  sessions.activeKey = null;
}
const items: { view: View; label: string; icon: Component }[] = [
  { view: "hosts", label: "Hosts", icon: Server },
  { view: "databases", label: "Databases", icon: Database },
  { view: "keychain", label: "Keychain", icon: KeyRound },
  { view: "snippets", label: "Snippets", icon: ScrollText },
  { view: "settings", label: "Settings", icon: Settings },
];
</script>

<template>
  <nav class="rail" aria-label="Main">
    <img :src="mark" class="rail-mark" alt="Commander" />
    <button
      v-for="item in items"
      :key="item.view"
      class="nav-item"
      :class="{ active: !sessions.active && ui.view === item.view }"
      :aria-current="!sessions.active && ui.view === item.view ? 'page' : undefined"
      :aria-label="item.label"
      :title="item.label"
      @click="show(item.view)"
    >
      <component :is="item.icon" :size="18" />
    </button>
  </nav>
</template>
