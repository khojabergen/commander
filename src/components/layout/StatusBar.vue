<script setup lang="ts">
import { computed } from "vue";
import { keys } from "../../shortcuts";
import { useForwardsStore } from "../../stores/forwards";
import { useHostsStore } from "../../stores/hosts";
import { useLocalSessionsStore } from "../../stores/localSessions";
import { useSessionsStore } from "../../stores/sessions";
import { useUiStore } from "../../stores/ui";

const hosts = useHostsStore();
const sessions = useSessionsStore();
const forwards = useForwardsStore();
const localSessions = useLocalSessionsStore();
const ui = useUiStore();

const connected = computed(
  () => sessions.tabs.filter((tab) => tab.kind !== "local" && sessions.status(tab).status === "connected").length,
);
const target = computed(() => {
  const tab = sessions.active;
  if (!tab) return null;
  if (tab.kind === "database") return tab.title;
  if (tab.kind === "local") return localSessions.items.find((item) => item.id === tab.target)?.folder ?? tab.title;
  const host = hosts.items.find((item) => item.id === tab.target);
  return host ? `${host.username ? `${host.username}@` : ""}${host.address}` : tab.target;
});
</script>

<template>
  <footer class="statusbar">
    <span>{{ hosts.items.length }} {{ hosts.items.length === 1 ? "host" : "hosts" }}, {{ connected }} connected</span>
    <span v-if="target" class="selectable font-mono">{{ target }}</span>
    <span v-else>
      {{ keys.quickConnect }} connect, {{ keys.closeTab }} close tab, {{ keys.nextTab }} next tab,
      {{ keys.snippets }} snippets
    </span>
    <button class="status-tunnels" @click="ui.tunnels = true">
      <span v-if="forwards.active.length" class="tunnel-dot" />
      {{ forwards.active.length }} {{ forwards.active.length === 1 ? "tunnel" : "tunnels" }} active
    </button>
  </footer>
</template>
