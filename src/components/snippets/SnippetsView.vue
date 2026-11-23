<script setup lang="ts">
import { Pencil, Play } from "lucide-vue-next";
import { ref } from "vue";
import { keys } from "../../shortcuts";
import { useSessionsStore } from "../../stores/sessions";
import { useSnippetsStore } from "../../stores/snippets";
import { useUiStore } from "../../stores/ui";
import type { Snippet } from "../../types";
import SnippetForm from "./SnippetForm.vue";

const snippets = useSnippetsStore();
const sessions = useSessionsStore();
const ui = useUiStore();
const editing = ref<Snippet | "new" | null>(null);

function run(snippet: Snippet) {
  const tab = sessions.lastTerminal;
  if (!tab) return ui.fail("Open a terminal first, or use Run snippet on a host.");
  snippets.run(snippet, tab.key).catch(ui.fail);
}
</script>

<template>
  <section class="flex min-h-0 flex-1 flex-col">
    <header class="view-header">
      <h1>Snippets</h1>
      <button class="btn btn-primary ml-auto" @click="editing = 'new'">
        New snippet
      </button>
    </header>

    <div v-if="snippets.items.length" class="table-head snippets-table">
      <span>Name</span>
      <span>Command</span>
    </div>
    <div class="snippets-table flex min-h-0 flex-1 flex-col overflow-y-auto">
      <ul v-if="snippets.items.length">
        <li v-for="snippet in snippets.items" :key="snippet.id" class="data-row">
          <span class="truncate font-medium">{{ snippet.name }}</span>
          <span class="selectable mono-meta">{{ snippet.command }}</span>
          <span class="row-actions">
            <button
              class="icon-btn"
              aria-label="Run in the last terminal"
              :title="sessions.lastTerminal ? `Run in ${sessions.lastTerminal.title}` : 'Run in the last terminal'"
              @click="run(snippet)"
            >
              <Play :size="14" />
            </button>
            <button class="icon-btn" aria-label="Edit snippet" title="Edit" @click="editing = snippet">
              <Pencil :size="14" />
            </button>
          </span>
        </li>
      </ul>
      <div v-else class="empty">
        <p>No snippets yet. Save commands you type often, then run them in a terminal with {{ keys.snippets }}.</p>
        <button class="btn btn-primary" @click="editing = 'new'">
          New snippet
        </button>
      </div>
    </div>

    <SnippetForm v-if="editing" :snippet="editing === 'new' ? null : editing" @close="editing = null" />
  </section>
</template>
