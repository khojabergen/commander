<script setup lang="ts">
import { Search } from "lucide-vue-next";
import { computed, nextTick, onBeforeUnmount, ref, watch } from "vue";
import { useSessionsStore } from "../../stores/sessions";
import { useSnippetsStore } from "../../stores/snippets";
import { useUiStore } from "../../stores/ui";
import type { Host, Snippet } from "../../types";
import Modal from "../common/Modal.vue";

const props = defineProps<{ host: Host | null }>();
const emit = defineEmits<{ close: [] }>();

const snippets = useSnippetsStore();
const sessions = useSessionsStore();
const ui = useUiStore();
const query = ref("");
const index = ref(0);
const list = ref<HTMLUListElement>();
const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;

const matches = computed(() => {
  const needle = query.value.trim().toLowerCase();
  return snippets.items.filter((snippet) =>
    [snippet.name, snippet.command].some((field) => field.toLowerCase().includes(needle)),
  );
});

const problem = computed(() =>
  props.host || sessions.active?.kind === "terminal" || sessions.active?.kind === "local"
    ? null
    : "The active tab is not a terminal. Switch to a terminal tab, or use Run snippet on a host.",
);

watch(query, () => (index.value = 0));

function move(step: number) {
  const count = matches.value.length;
  if (!count) return;
  index.value = (index.value + step + count) % count;
  nextTick(() => list.value?.querySelector(".active")?.scrollIntoView({ block: "nearest" }));
}

function run(snippet: Snippet | undefined) {
  if (!snippet || problem.value) return;
  const key = props.host ? sessions.terminalFor(props.host) : sessions.activeKey;
  emit("close");
  if (key !== null) snippets.run(snippet, key).catch(ui.fail);
}

onBeforeUnmount(() => previous?.focus());
</script>

<template>
  <Modal :title="host ? `Run snippet on ${host.name}` : 'Run snippet'" class="modal-wide" @close="emit('close')">
    <div class="flex flex-col gap-3">
      <p v-if="problem" class="setting-note" role="status">{{ problem }}</p>
      <label class="search picker-search">
        <Search :size="15" />
        <input
          v-model="query"
          type="search"
          placeholder="Search snippets"
          aria-label="Search snippets"
          autofocus
          @keydown.down.prevent="move(1)"
          @keydown.up.prevent="move(-1)"
          @keydown.enter.prevent="run(matches[index])"
          @keydown.esc.prevent="emit('close')"
        />
      </label>
      <ul v-if="matches.length" ref="list" class="picker-list">
        <li v-for="(snippet, i) in matches" :key="snippet.id">
          <button
            type="button"
            class="picker-item"
            :class="{ active: i === index }"
            :disabled="!!problem"
            @click="run(snippet)"
            @mousemove="index = i"
          >
            <span class="truncate font-medium">{{ snippet.name }}</span>
            <span class="mono-meta">{{ snippet.command }}</span>
          </button>
        </li>
      </ul>
      <p v-else-if="snippets.items.length" class="text-muted">No snippets match.</p>
      <p v-else class="text-muted">No snippets yet. Add them in Snippets on the left.</p>
    </div>
  </Modal>
</template>
