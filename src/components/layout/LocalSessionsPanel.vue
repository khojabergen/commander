<script setup lang="ts">
import { ask, open } from "@tauri-apps/plugin-dialog";
import { Ellipsis, Pencil, Plus, RotateCw, Square, Trash2 } from "lucide-vue-next";
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from "vue";
import { baseName } from "../../files";
import { useLocalSessionsStore } from "../../stores/localSessions";
import { useSessionsStore } from "../../stores/sessions";
import { useUiStore } from "../../stores/ui";
import type { LocalSession, SessionStatus } from "../../types";
import LocalSessionForm from "./LocalSessionForm.vue";

const localSessions = useLocalSessionsStore();
const sessions = useSessionsStore();
const ui = useUiStore();

const menuEl = ref<HTMLDivElement>();
const menu = ref<{ session: LocalSession; x: number; y: number } | null>(null);
const editing = ref<{ session: LocalSession | null; folder: string } | null>(null);
const labels: Record<SessionStatus, string> = { connecting: "Starting", connected: "Running", closed: "Stopped" };
let returnFocus: HTMLElement | null = null;

const folders = computed(() => {
  const groups = new Map<string, LocalSession[]>();
  for (const session of localSessions.items) groups.set(session.folder, [...(groups.get(session.folder) ?? []), session]);
  return [...groups];
});

const tabOf = (id: string) => sessions.tabs.find((tab) => tab.kind === "local" && tab.target === id);

function status(id: string) {
  const tab = tabOf(id);
  return tab ? sessions.status(tab).status : "closed";
}

function show(session: LocalSession) {
  const tab = tabOf(session.id);
  if (tab) sessions.activeKey = tab.key;
  else sessions.open(session.id, session.name, null, "local");
}

function stop(session: LocalSession) {
  const tab = tabOf(session.id);
  if (tab) sessions.close(tab.key);
}

function restart(session: LocalSession) {
  stop(session);
  show(session);
}

function edit(session: LocalSession) {
  editing.value = { session, folder: session.folder };
}

async function remove(session: LocalSession) {
  const message = `Delete ${session.name}? The folder and its files stay as they are.`;
  if (!(await ask(message, { title: "Delete session", kind: "warning" }))) return;
  stop(session);
  localSessions.remove(session.id).catch(ui.fail);
}

async function pick() {
  try {
    const folder = await open({ title: "Choose a folder", directory: true, multiple: false });
    if (folder) editing.value = { session: null, folder };
  } catch (e) {
    ui.fail(e);
  }
}

async function openMenu(e: MouseEvent, session: LocalSession) {
  const anchor = (e.currentTarget as HTMLElement).getBoundingClientRect();
  const x = e.type === "contextmenu" ? e.clientX : anchor.left;
  const y = e.type === "contextmenu" ? e.clientY : anchor.bottom;
  returnFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  menu.value = { session, x, y };
  await nextTick();
  const el = menuEl.value;
  if (!el || !menu.value) return;
  menu.value.x = Math.max(0, Math.min(x, innerWidth - el.offsetWidth));
  menu.value.y = Math.max(0, Math.min(y, innerHeight - el.offsetHeight));
  el.querySelector("button")?.focus();
}

function closeMenu() {
  menu.value = null;
}

function dismiss() {
  menu.value = null;
  returnFocus?.focus();
}

function act(action: (session: LocalSession) => unknown) {
  const session = menu.value?.session;
  dismiss();
  if (session) action(session);
}

onMounted(() => {
  window.addEventListener("mousedown", closeMenu);
  window.addEventListener("blur", closeMenu);
});
onBeforeUnmount(() => {
  window.removeEventListener("mousedown", closeMenu);
  window.removeEventListener("blur", closeMenu);
});
</script>

<template>
  <aside class="sessions-panel" aria-label="Local sessions">
    <header>
      <h2>Local sessions</h2>
      <button class="icon-btn" aria-label="New session" title="New session" @click="pick">
        <Plus :size="15" />
      </button>
    </header>

    <ul v-if="folders.length" class="sessions-list">
      <li v-for="[folder, items] in folders" :key="folder">
        <div class="sessions-folder">
          <span class="truncate" :title="folder">{{ baseName(folder) }}</span>
          <button
            class="icon-btn"
            :aria-label="`New session in ${baseName(folder)}`"
            title="New session in this folder"
            @click="editing = { session: null, folder }"
          >
            <Plus :size="13" />
          </button>
        </div>
        <ul>
          <li
            v-for="session in items"
            :key="session.id"
            class="sessions-row"
            :class="{
              active: tabOf(session.id)?.key === sessions.activeKey,
              open: menu?.session.id === session.id,
            }"
            @contextmenu.prevent="openMenu($event, session)"
          >
            <button
              class="sessions-item"
              :aria-label="`${session.name}, ${labels[status(session.id)]}`"
              :aria-current="tabOf(session.id)?.key === sessions.activeKey ? 'page' : undefined"
              :title="session.name"
              @click="show(session)"
            >
              <span class="session-dot" :class="status(session.id)" :title="labels[status(session.id)]" />
              <span class="truncate">{{ session.name }}</span>
            </button>
            <button
              class="icon-btn"
              aria-haspopup="menu"
              :aria-expanded="menu?.session.id === session.id"
              :aria-label="`Actions for ${session.name}`"
              title="Actions"
              @click="openMenu($event, session)"
            >
              <Ellipsis :size="14" />
            </button>
          </li>
        </ul>
      </li>
    </ul>
    <div v-else class="empty px-3">
      <p>Start a shell in a folder on this computer.</p>
      <button class="btn btn-sm" @click="pick">
        <Plus :size="14" />
        New session
      </button>
    </div>

    <div
      v-if="menu"
      ref="menuEl"
      class="context-menu"
      role="menu"
      :aria-label="menu.session.name"
      :style="{ left: `${menu.x}px`, top: `${menu.y}px` }"
      @mousedown.stop
      @contextmenu.prevent.stop
      @keydown.esc.prevent="dismiss"
    >
      <template v-if="tabOf(menu.session.id)">
        <button role="menuitem" @click="act(restart)">
          <RotateCw :size="14" />
          Restart
        </button>
        <button role="menuitem" @click="act(stop)">
          <Square :size="14" />
          Stop
        </button>
      </template>
      <button role="menuitem" @click="act(edit)">
        <Pencil :size="14" />
        Edit
      </button>
      <button role="menuitem" class="danger" @click="act(remove)">
        <Trash2 :size="14" />
        Delete
      </button>
    </div>

    <LocalSessionForm v-if="editing" :session="editing.session" :folder="editing.folder" @close="editing = null" />
  </aside>
</template>
