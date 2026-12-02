<script setup lang="ts">
import { X } from "lucide-vue-next";
import { type Component, onBeforeUnmount, onMounted, ref } from "vue";
import { lockedOut } from "./api/vault";
import DatabasesView from "./components/databases/DatabasesView.vue";
import DatabaseTab from "./components/databases/DatabaseTab.vue";
import TunnelsPanel from "./components/forwards/TunnelsPanel.vue";
import HostsView from "./components/hosts/HostsView.vue";
import KeychainView from "./components/keychain/KeychainView.vue";
import LocalSessionsPanel from "./components/layout/LocalSessionsPanel.vue";
import Sidebar from "./components/layout/Sidebar.vue";
import StatusBar from "./components/layout/StatusBar.vue";
import TabBar from "./components/layout/TabBar.vue";
import SettingsView from "./components/settings/SettingsView.vue";
import SnippetPicker from "./components/snippets/SnippetPicker.vue";
import SnippetsView from "./components/snippets/SnippetsView.vue";
import SftpView from "./components/sftp/SftpView.vue";
import AuthPrompt from "./components/terminal/AuthPrompt.vue";
import ClaudePane from "./components/terminal/ClaudePane.vue";
import HostKeyPrompt from "./components/terminal/HostKeyPrompt.vue";
import TerminalPane from "./components/terminal/TerminalPane.vue";
import VaultRecovery from "./components/vault/VaultRecovery.vue";
import { shortcut } from "./shortcuts";
import { useClaudeStore } from "./stores/claude";
import { useDatabasesStore } from "./stores/databases";
import { useForwardsStore } from "./stores/forwards";
import { useGroupsStore } from "./stores/groups";
import { useHostsStore } from "./stores/hosts";
import { useKeysStore } from "./stores/keys";
import { useLocalSessionsStore } from "./stores/localSessions";
import { useSessionsStore } from "./stores/sessions";
import { useSettingsStore } from "./stores/settings";
import { useSnippetsStore } from "./stores/snippets";
import { useUiStore } from "./stores/ui";
import type { TabKind } from "./types";

const ui = useUiStore();
const sessions = useSessionsStore();
const locked = ref<boolean | null>(null);
const views: Record<TabKind, Component> = {
  terminal: TerminalPane,
  sftp: SftpView,
  database: DatabaseTab,
  claude: ClaudePane,
  local: TerminalPane,
};
useClaudeStore();
const stores = [
  useHostsStore(),
  useGroupsStore(),
  useKeysStore(),
  useSettingsStore(),
  useForwardsStore(),
  useSnippetsStore(),
  useDatabasesStore(),
  useLocalSessionsStore(),
];

function onKey(e: KeyboardEvent) {
  const action = shortcut(e);
  if (action === "close-tab" && sessions.activeKey !== null) sessions.close(sessions.activeKey);
  else if (action === "next-tab" || action === "prev-tab") sessions.cycle(action === "next-tab" ? 1 : -1);
  else if (action === "quick-connect") document.getElementById("quick-connect")?.focus();
  else if (action === "snippets") ui.picker = { host: null };
  else return;
  e.preventDefault();
}

function start() {
  locked.value = false;
  window.addEventListener("keydown", onKey);
  Promise.all(stores.map((store) => store.load())).catch(ui.fail);
}

onMounted(() =>
  lockedOut()
    .then((out) => (out ? (locked.value = true) : start()))
    .catch(start),
);
onBeforeUnmount(() => window.removeEventListener("keydown", onKey));
</script>

<template>
  <VaultRecovery v-if="locked" @unlocked="start" />
  <div v-else-if="locked === false" class="flex h-full">
    <Sidebar />
    <LocalSessionsPanel v-if="ui.sessionsPanel" />
    <main class="flex min-w-0 flex-1 flex-col">
      <TabBar />
      <div v-show="sessions.active" class="relative min-h-0 flex-1">
        <component
          :is="views[tab.kind]"
          v-for="tab in sessions.tabs"
          :key="tab.key"
          :tab="tab"
          :active="tab.key === sessions.activeKey"
        />
      </div>
      <template v-if="!sessions.active">
        <HostsView v-if="ui.view === 'hosts'" />
        <DatabasesView v-else-if="ui.view === 'databases'" />
        <KeychainView v-else-if="ui.view === 'keychain'" />
        <SnippetsView v-else-if="ui.view === 'snippets'" />
        <SettingsView v-else />
      </template>
      <StatusBar />
    </main>
    <TunnelsPanel v-if="ui.tunnels" @close="ui.tunnels = false" />
    <SnippetPicker v-if="ui.picker" :host="ui.picker.host" @close="ui.picker = null" />
    <HostKeyPrompt v-if="sessions.hostKeys[0]" :key="sessions.hostKeys[0].id" :request="sessions.hostKeys[0]" />
    <AuthPrompt v-else-if="sessions.prompts[0]" :key="sessions.prompts[0].id" :request="sessions.prompts[0]" />
    <div v-if="ui.error" class="toast" role="alert">
      <span class="min-w-0 flex-1 break-words">{{ ui.error }}</span>
      <button class="icon-btn" aria-label="Dismiss" @click="ui.error = null">
        <X :size="15" />
      </button>
    </div>
  </div>
</template>
