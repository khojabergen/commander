<script setup lang="ts">
import { Channel } from "@tauri-apps/api/core";
import { readText, writeText } from "@tauri-apps/plugin-clipboard-manager";
import { openUrl } from "@tauri-apps/plugin-opener";
import { ClipboardAddon } from "@xterm/addon-clipboard";
import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { WebglAddon } from "@xterm/addon-webgl";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import {
  ChevronDown,
  ChevronRight,
  ChevronUp,
  ClipboardCopy,
  ClipboardPaste,
  FolderOpen,
  LoaderCircle,
  RotateCw,
  ScrollText,
  X,
} from "lucide-vue-next";
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { open as openLocal } from "../../api/localSessions";
import * as api from "../../api/sessions";
import { keys, shortcut } from "../../shortcuts";
import { useLocalSessionsStore } from "../../stores/localSessions";
import { useSessionsStore } from "../../stores/sessions";
import { useSettingsStore } from "../../stores/settings";
import { useSnippetsStore } from "../../stores/snippets";
import { useUiStore } from "../../stores/ui";
import type { Tab } from "../../types";

const props = defineProps<{ tab: Tab; active: boolean }>();
const sessions = useSessionsStore();
const settings = useSettingsStore();
const snippets = useSnippetsStore();
const ui = useUiStore();
const local = props.tab.kind === "local";
const localSessions = useLocalSessionsStore();
const folder = computed(() => localSessions.items.find((item) => item.id === props.tab.target)?.folder ?? "");

const host = ref<HTMLDivElement>();
const menuEl = ref<HTMLDivElement>();
const menu = ref<{ x: number; y: number; copy: boolean } | null>(null);
const subEl = ref<HTMLDivElement>();
const snippetsItem = ref<HTMLButtonElement>();
const sub = ref<{ x: number; y: number } | null>(null);
const searchInput = ref<HTMLInputElement>();
const searching = ref(false);
const query = ref("");
const state = computed(() => sessions.status(props.tab));

const options = () => ({
  cursorBlink: settings.cursorBlink,
  cursorStyle: settings.cursorStyle,
  fontFamily: settings.fontFamily,
  fontSize: settings.fontSize,
  lineHeight: settings.lineHeight,
  scrollback: settings.scrollback,
  theme: { ...settings.theme.colors, cursorAccent: settings.theme.colors.background },
});

const term = new Terminal({ allowProposedApi: true, ...options() });
const fit = new FitAddon();
const search = new SearchAddon();
term.loadAddon(fit);
term.loadAddon(search);
term.loadAddon(new Unicode11Addon());
term.unicode.activeVersion = "11";
term.loadAddon(new WebLinksAddon((_, uri) => openUrl(uri).catch(() => {})));
term.loadAddon(new ClipboardAddon(undefined, { readText: () => "", writeText: (_, text) => writeText(text) }));

const encoder = new TextEncoder();
let queued: number[] = [];
let flushing = false;

async function send(bytes: Uint8Array) {
  queued = queued.concat(Array.from(bytes));
  const id = props.tab.sessionId;
  if (!id || flushing) return;
  flushing = true;
  while (queued.length) {
    const chunk = queued;
    queued = [];
    await api.write(id, chunk).catch(() => {});
  }
  flushing = false;
}

term.onData((data) => send(encoder.encode(data)));
term.onBinary((data) => send(Uint8Array.from(data, (char) => char.charCodeAt(0))));
term.onResize(({ cols, rows }) => {
  if (props.tab.sessionId) api.resize(props.tab.sessionId, cols, rows).catch(() => {});
});

function copy() {
  const text = term.getSelection();
  term.clearSelection();
  if (text) writeText(text).catch(ui.fail);
}

function paste() {
  readText()
    .then((text) => text && term.paste(text))
    .catch(ui.fail);
  term.focus();
}

async function openMenu(e: MouseEvent) {
  sub.value = null;
  menu.value = { x: e.clientX, y: e.clientY, copy: term.hasSelection() };
  await nextTick();
  const el = menuEl.value;
  if (!el || !menu.value) return;
  menu.value.x = Math.max(0, Math.min(e.clientX, innerWidth - el.offsetWidth));
  menu.value.y = Math.max(0, Math.min(e.clientY, innerHeight - el.offsetHeight));
  el.querySelector("button")?.focus();
}

function closeMenu() {
  menu.value = null;
}

async function openSub(focus = false) {
  const box = menuEl.value?.getBoundingClientRect();
  if (!box) return;
  sub.value = { x: 0, y: box.top };
  await nextTick();
  const el = subEl.value;
  if (!el || !sub.value) return;
  sub.value.x = box.right + el.offsetWidth <= innerWidth ? box.right : Math.max(0, box.left - el.offsetWidth);
  sub.value.y = Math.max(0, Math.min(box.top, innerHeight - el.offsetHeight));
  if (focus) el.querySelector("button")?.focus();
}

function closeSub() {
  sub.value = null;
  snippetsItem.value?.focus();
}

function act(action: () => unknown) {
  menu.value = null;
  action();
  term.focus();
}

function toggleSearch() {
  searching.value = !searching.value;
  if (searching.value) nextTick(() => searchInput.value?.select());
  else closeSearch();
}

function closeSearch() {
  searching.value = false;
  search.clearDecorations();
  term.focus();
}

function find(step: number) {
  if (!query.value) return;
  if (step > 0) search.findNext(query.value);
  else search.findPrevious(query.value);
}

term.attachCustomKeyEventHandler((e) => {
  const action = shortcut(e);
  if (!action || (action === "copy" && !term.hasSelection())) return true;
  if (e.type === "keydown" && (action === "copy" || action === "paste" || action === "search")) {
    e.preventDefault();
    if (action === "copy") copy();
    else if (action === "paste") paste();
    else toggleSearch();
  }
  return false;
});

function refit() {
  if (props.active && host.value?.clientWidth) fit.fit();
}

async function connect() {
  const channel = new Channel<ArrayBuffer>((data) => term.write(new Uint8Array(data)));
  const { cols, rows } = term;
  queued = [];
  term.focus();
  await sessions.connect(props.tab, () => (local ? openLocal : api.open)(props.tab.target, cols, rows, channel));
  send(new Uint8Array());
  const id = props.tab.sessionId;
  if (id && (term.cols !== cols || term.rows !== rows)) api.resize(id, term.cols, term.rows).catch(() => {});
}

function onWindowKey(e: KeyboardEvent) {
  if (!props.active || e.defaultPrevented || shortcut(e) !== "search") return;
  e.preventDefault();
  toggleSearch();
}

const observer = new ResizeObserver(() => requestAnimationFrame(refit));

onMounted(() => {
  window.addEventListener("keydown", onWindowKey);
  window.addEventListener("mousedown", closeMenu);
  window.addEventListener("blur", closeMenu);
  term.open(host.value!);
  try {
    const webgl = new WebglAddon();
    webgl.onContextLoss(() => webgl.dispose());
    term.loadAddon(webgl);
  } catch {}
  observer.observe(host.value!);
  refit();
  connect();
});

watch(options, (next) => {
  term.options = next;
  refit();
});

watch(
  () => props.active,
  (active) => {
    menu.value = null;
    if (active)
      nextTick(() => {
        refit();
        term.focus();
      });
  },
);

onBeforeUnmount(() => {
  window.removeEventListener("keydown", onWindowKey);
  window.removeEventListener("mousedown", closeMenu);
  window.removeEventListener("blur", closeMenu);
  observer.disconnect();
  term.dispose();
});
</script>

<template>
  <div v-show="active" class="terminal-pane" :style="{ '--term-bg': settings.theme.colors.background }">
    <header class="pane-header">
      <span class="truncate">{{ tab.title }}</span>
      <span v-if="local" class="selectable mono-meta" :title="folder">{{ folder }}</span>
      <button
        v-else
        class="btn btn-sm"
        title="Browse this host's files over SFTP"
        @click="sessions.open(tab.target, tab.title, tab.color, 'sftp')"
      >
        <FolderOpen :size="14" />
        SFTP
      </button>
    </header>
    <div class="terminal-body">
      <div ref="host" class="h-full w-full" @contextmenu.prevent="openMenu" />
    </div>

    <div
      v-if="menu"
      ref="menuEl"
      class="context-menu max-w-80"
      role="menu"
      :style="{ left: `${menu.x}px`, top: `${menu.y}px` }"
      @mousedown.stop
      @contextmenu.prevent.stop
      @keydown.esc.prevent="act(() => {})"
    >
      <button
        ref="snippetsItem"
        role="menuitem"
        aria-haspopup="menu"
        :aria-expanded="!!sub"
        @mouseenter="openSub()"
        @click="openSub(true)"
        @keydown.right.prevent="openSub(true)"
      >
        <ScrollText :size="14" />
        Snippets
        <ChevronRight :size="14" class="ml-auto" />
      </button>
      <div
        v-if="sub"
        ref="subEl"
        class="context-menu max-h-64 max-w-80 overflow-y-auto"
        role="menu"
        aria-label="Snippets"
        :style="{ left: `${sub.x}px`, top: `${sub.y}px` }"
        @keydown.left.prevent="closeSub"
        @keydown.esc.prevent.stop="closeSub"
      >
        <button
          v-for="snippet in snippets.items"
          :key="snippet.id"
          class="shrink-0"
          role="menuitem"
          :title="snippet.command"
          @click="act(() => term.paste(snippet.command))"
        >
          <ScrollText :size="14" class="shrink-0" />
          <span class="truncate">{{ snippet.name }}</span>
        </button>
        <span v-if="!snippets.items.length" class="px-2.5 py-1.5 text-muted">No snippets yet</span>
      </div>
      <div class="my-0.5 border-t border-line" role="separator" />
      <button v-if="menu.copy" role="menuitem" @click="act(copy)">
        <ClipboardCopy :size="14" />
        Copy
        <span class="mono-meta ml-auto pl-4">{{ keys.copy }}</span>
      </button>
      <button role="menuitem" @click="act(paste)">
        <ClipboardPaste :size="14" />
        Paste
        <span class="mono-meta ml-auto pl-4">{{ keys.paste }}</span>
      </button>
    </div>

    <form v-if="searching" class="terminal-search" @submit.prevent="find(1)">
      <input
        ref="searchInput"
        v-model="query"
        class="input"
        placeholder="Find"
        aria-label="Find in terminal"
        spellcheck="false"
        @keydown.shift.enter.prevent="find(-1)"
        @keydown.esc.prevent="closeSearch"
      />
      <button type="button" class="icon-btn" aria-label="Previous match" @click="find(-1)">
        <ChevronUp :size="15" />
      </button>
      <button type="submit" class="icon-btn" aria-label="Next match">
        <ChevronDown :size="15" />
      </button>
      <button type="button" class="icon-btn" aria-label="Close search" @click="closeSearch">
        <X :size="15" />
      </button>
    </form>

    <div v-if="state.status === 'connecting'" class="terminal-notice" role="status">
      <LoaderCircle :size="15" class="animate-spin text-accent" />
      {{ local ? "Starting" : "Connecting to" }} {{ tab.title }}
    </div>
    <div v-else-if="state.status === 'closed'" class="terminal-notice" role="status">
      <span class="min-w-0 flex-1 break-words">{{ state.reason ?? (local ? "Process exited" : "Connection closed") }}</span>
      <button class="btn btn-primary" @click="connect">
        <RotateCw :size="14" />
        {{ local ? "Restart" : "Reconnect" }}
      </button>
    </div>
  </div>
</template>
