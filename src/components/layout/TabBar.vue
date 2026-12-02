<script setup lang="ts">
import { Bot, Database, FolderOpen, X } from "lucide-vue-next";
import { computed } from "vue";
import { keys } from "../../shortcuts";
import { useClaudeStore } from "../../stores/claude";
import { useSessionsStore } from "../../stores/sessions";
import QuickConnect from "./QuickConnect.vue";

const sessions = useSessionsStore();
const claude = useClaudeStore();
const tabs = computed(() => sessions.tabs.filter((tab) => tab.kind !== "local"));
</script>

<template>
  <header class="topbar">
    <QuickConnect />
    <div v-if="tabs.length" class="tabs" role="tablist" aria-label="Sessions">
      <div
        v-for="tab in tabs"
        :key="tab.key"
        class="tab"
        :class="[tab.kind, { active: tab.key === sessions.activeKey, closed: sessions.status(tab).status === 'closed' }]"
        :style="{ '--host': tab.color ?? undefined }"
      >
        <button
          role="tab"
          class="tab-label"
          :aria-selected="tab.key === sessions.activeKey"
          :title="tab.title"
          @click="sessions.activeKey = tab.key"
        >
          <FolderOpen v-if="tab.kind === 'sftp'" :size="14" class="tab-icon" aria-label="SFTP" />
          <Database v-else-if="tab.kind === 'database'" :size="14" class="tab-icon" aria-label="Database" />
          <Bot v-else-if="tab.kind === 'claude'" :size="14" class="tab-icon" aria-label="Claude" />
          <span class="truncate">{{ tab.title }}</span>
          <span
            v-if="tab.kind === 'claude' && claude.forHost(tab.target).length"
            class="tab-busy"
            :class="{ waiting: claude.forHost(tab.target).some((call) => call.waiting) }"
            :aria-label="claude.forHost(tab.target).some((call) => call.waiting) ? 'Waiting for you' : 'Running'"
          />
        </button>
        <button class="tab-close" aria-label="Close tab" :title="`Close tab (${keys.closeTab})`" @click="sessions.close(tab.key)">
          <X :size="13" />
        </button>
      </div>
    </div>
  </header>
</template>
