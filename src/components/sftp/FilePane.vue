<script setup lang="ts">
import {
  ArrowDown,
  ArrowUp,
  CornerLeftUp,
  Download,
  Eye,
  EyeOff,
  File,
  FileSymlink,
  Folder,
  FolderPlus,
  FolderSymlink,
  House,
  Pencil,
  RefreshCw,
  Trash2,
  Upload,
} from "lucide-vue-next";
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { formatDate, formatSize, joinPath, parentPath } from "../../files";
import { isMac } from "../../shortcuts";
import { useUiStore } from "../../stores/ui";
import type { Entry, PaneFs } from "../../types";
import Modal from "../common/Modal.vue";

type SortKey = "name" | "size" | "modified";

const props = defineProps<{
  title: string;
  fs: PaneFs | null;
  sep: string;
  ready: boolean;
  remote: boolean;
  dropping?: boolean;
}>();
const emit = defineEmits<{ transfer: [entries: Entry[]] }>();
const ui = useUiStore();

const root = ref<HTMLElement>();
const path = ref("");
const draft = ref("");
const entries = ref<Entry[]>([]);
const roots = ref<string[]>([]);
const loading = ref(false);
const error = ref<string | null>(null);
const showHidden = ref(false);
const sortKey = ref<SortKey>("name");
const sortDir = ref(1);
const selected = ref(new Set<string>());
const renaming = ref<string | null>(null);
const renameValue = ref("");
const creating = ref(false);
const newName = ref("");
const menu = ref<{ x: number; y: number } | null>(null);
const deleting = ref<Entry[] | null>(null);
let anchor = -1;

const columns: { key: SortKey; label: string }[] = [
  { key: "name", label: "Name" },
  { key: "size", label: "Size" },
  { key: "modified", label: "Modified" },
];
const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

const visible = computed(() => {
  const list = showHidden.value ? entries.value : entries.value.filter((entry) => !entry.hidden);
  const key = sortKey.value;
  return [...list].sort((a, b) => {
    if (a.is_dir !== b.is_dir) return a.is_dir ? -1 : 1;
    const order = key === "name" ? 0 : (a[key] ?? 0) - (b[key] ?? 0);
    return (order || collator.compare(a.name, b.name)) * sortDir.value;
  });
});
const chosen = computed(() => visible.value.filter((entry) => selected.value.has(entry.path)));
const parent = computed(() => (path.value ? parentPath(path.value, props.sep) : null));
const currentRoot = computed(
  () => roots.value.find((item) => path.value.toLowerCase().startsWith(item.toLowerCase())) ?? "",
);

const vFocus = {
  mounted: (el: HTMLInputElement) => {
    el.focus();
    el.select();
  },
};

async function go(target: string, resolve = false) {
  const fs = props.fs;
  if (!fs) return;
  loading.value = true;
  try {
    const next = resolve ? await fs.resolve(target) : target;
    const list = await fs.list(next);
    if (fs !== props.fs) return;
    const kept = next === path.value ? [...selected.value].filter((p) => list.some((e) => e.path === p)) : [];
    path.value = next;
    entries.value = list;
    selected.value = new Set(kept);
    error.value = null;
  } catch (e) {
    error.value = String(e);
  } finally {
    draft.value = path.value;
    loading.value = false;
  }
}

const refresh = () => go(path.value);

async function goHome() {
  if (!props.fs) return;
  try {
    await go(await props.fs.home());
  } catch (e) {
    error.value = String(e);
  }
}

watch(
  () => [props.ready, props.fs] as const,
  async ([ready, fs]) => {
    if (!ready || !fs) return;
    roots.value = await fs.roots().catch(() => []);
    if (path.value) await go(path.value);
    else await goHome();
  },
  { immediate: true },
);

function sortBy(key: SortKey) {
  if (sortKey.value === key) sortDir.value = -sortDir.value;
  else {
    sortKey.value = key;
    sortDir.value = key === "name" ? 1 : -1;
  }
}

function select(e: MouseEvent, entry: Entry, index: number) {
  const toggle = isMac ? e.metaKey : e.ctrlKey;
  if (e.shiftKey && anchor >= 0) {
    const range = visible.value.slice(Math.min(anchor, index), Math.max(anchor, index) + 1).map((item) => item.path);
    selected.value = new Set(toggle ? [...selected.value, ...range] : range);
    return;
  }
  anchor = index;
  if (!toggle) selected.value = new Set([entry.path]);
  else if (selected.value.has(entry.path)) selected.value.delete(entry.path);
  else selected.value.add(entry.path);
}

function enter(entry: Entry) {
  if (entry.is_dir) go(entry.path);
}

function openMenu(e: MouseEvent, entry?: Entry) {
  if (!props.ready) return;
  if (!entry) selected.value = new Set();
  else if (!selected.value.has(entry.path)) {
    selected.value = new Set([entry.path]);
    anchor = visible.value.indexOf(entry);
  }
  menu.value = { x: Math.min(e.clientX, innerWidth - 200), y: Math.min(e.clientY, innerHeight - 220) };
}

function closeMenu() {
  menu.value = null;
}

function act(action: () => unknown) {
  menu.value = null;
  action();
}

async function run(action: () => Promise<void>) {
  try {
    await action();
  } catch (e) {
    ui.fail(e);
  }
  await refresh();
}

function startCreate() {
  newName.value = "";
  creating.value = true;
}

function create() {
  if (!creating.value) return;
  creating.value = false;
  const name = newName.value.trim();
  if (name && props.fs) run(() => props.fs!.mkdir(joinPath(path.value, name, props.sep)));
}

function startRename() {
  renameValue.value = chosen.value[0].name;
  renaming.value = chosen.value[0].path;
}

function rename(entry: Entry) {
  if (renaming.value !== entry.path) return;
  renaming.value = null;
  const name = renameValue.value.trim();
  if (name && name !== entry.name && props.fs)
    run(() => props.fs!.rename(entry.path, joinPath(path.value, name, props.sep)));
}

function askDelete() {
  deleting.value = chosen.value;
}

function remove() {
  const targets = deleting.value ?? [];
  deleting.value = null;
  run(async () => {
    for (const entry of targets) await props.fs!.remove(entry.path);
  });
}

function transferChosen() {
  emit("transfer", chosen.value);
}

function iconOf(entry: Entry) {
  if (entry.is_dir) return entry.is_symlink ? FolderSymlink : Folder;
  return entry.is_symlink ? FileSymlink : File;
}

function blurTarget(e: KeyboardEvent) {
  (e.target as HTMLInputElement).blur();
}

function onKey(e: KeyboardEvent) {
  if (e.key === "Escape") closeMenu();
}

onMounted(() => {
  window.addEventListener("mousedown", closeMenu);
  window.addEventListener("blur", closeMenu);
  window.addEventListener("keydown", onKey);
});
onBeforeUnmount(() => {
  window.removeEventListener("mousedown", closeMenu);
  window.removeEventListener("blur", closeMenu);
  window.removeEventListener("keydown", onKey);
});

defineExpose({ path, refresh, root });
</script>

<template>
  <section ref="root" class="file-pane" :class="{ dropping }" :aria-label="title">
    <header class="pane-toolbar">
      <span class="pane-title" :title="title">{{ title }}</span>
      <select
        v-if="roots.length > 1"
        class="input root-select"
        :value="currentRoot"
        aria-label="Drive"
        @change="go(($event.target as HTMLSelectElement).value)"
      >
        <option v-for="item in roots" :key="item" :value="item">{{ item }}</option>
      </select>
      <form class="path-bar" @submit.prevent="go(draft.trim() || path, true)">
        <input
          v-model="draft"
          class="input"
          spellcheck="false"
          autocomplete="off"
          aria-label="Path"
          :disabled="!ready"
          @keydown.esc="draft = path"
        />
      </form>
      <button class="icon-btn" title="Up one folder" aria-label="Up one folder" :disabled="!parent" @click="parent && go(parent)">
        <CornerLeftUp :size="15" />
      </button>
      <button class="icon-btn" title="Home folder" aria-label="Home folder" :disabled="!ready" @click="goHome">
        <House :size="15" />
      </button>
      <button
        class="icon-btn"
        :title="showHidden ? 'Hide hidden files' : 'Show hidden files'"
        aria-label="Show hidden files"
        :aria-pressed="showHidden"
        @click="showHidden = !showHidden"
      >
        <Eye v-if="showHidden" :size="15" />
        <EyeOff v-else :size="15" />
      </button>
      <button class="icon-btn" title="Refresh" aria-label="Refresh" :disabled="!ready" @click="refresh">
        <RefreshCw :size="15" :class="{ 'animate-spin': loading }" />
      </button>
    </header>

    <div class="file-head">
      <button
        v-for="column in columns"
        :key="column.key"
        :class="`col-${column.key}`"
        :aria-sort="sortKey === column.key ? (sortDir > 0 ? 'ascending' : 'descending') : undefined"
        @click="sortBy(column.key)"
      >
        {{ column.label }}
        <template v-if="sortKey === column.key">
          <ArrowUp v-if="sortDir > 0" :size="12" />
          <ArrowDown v-else :size="12" />
        </template>
      </button>
    </div>

    <p v-if="error" class="form-error pane-error" role="alert">{{ error }}</p>

    <ul
      class="file-list"
      role="listbox"
      aria-multiselectable="true"
      :aria-label="`${title} files`"
      @click.self="selected = new Set()"
      @contextmenu.prevent="openMenu($event)"
    >
      <li v-if="creating" class="file-row">
        <Folder :size="15" class="file-icon dir" />
        <input
          v-model="newName"
          v-focus
          class="input file-input"
          placeholder="Folder name"
          aria-label="New folder name"
          @blur="create"
          @keydown.enter.prevent="blurTarget"
          @keydown.esc.prevent="creating = false"
        />
      </li>
      <li
        v-for="(entry, index) in visible"
        :key="entry.path"
        role="option"
        class="file-row"
        :class="{ selected: selected.has(entry.path) }"
        :aria-selected="selected.has(entry.path)"
        :title="entry.path"
        @click="select($event, entry, index)"
        @dblclick="enter(entry)"
        @contextmenu.prevent.stop="openMenu($event, entry)"
      >
        <component :is="iconOf(entry)" :size="15" class="file-icon" :class="{ dir: entry.is_dir }" />
        <input
          v-if="renaming === entry.path"
          v-model="renameValue"
          v-focus
          class="input file-input"
          aria-label="New name"
          @click.stop
          @dblclick.stop
          @blur="rename(entry)"
          @keydown.enter.prevent="blurTarget"
          @keydown.esc.prevent="renaming = null"
        />
        <span v-else class="truncate" :class="{ 'opacity-60': entry.hidden }">{{ entry.name }}</span>
        <span class="file-size">{{ entry.is_dir ? "" : formatSize(entry.size) }}</span>
        <span class="file-date">{{ formatDate(entry.modified) }}</span>
      </li>
      <li v-if="ready && !loading && !error && !creating && !visible.length" class="file-empty">This folder is empty</li>
    </ul>

    <div
      v-if="menu"
      class="context-menu"
      role="menu"
      :style="{ left: `${menu.x}px`, top: `${menu.y}px` }"
      @mousedown.stop
      @contextmenu.prevent.stop
    >
      <button role="menuitem" @click="act(startCreate)">
        <FolderPlus :size="14" />
        New folder
      </button>
      <button v-if="chosen.length" role="menuitem" @click="act(transferChosen)">
        <component :is="remote ? Download : Upload" :size="14" />
        {{ remote ? "Download" : "Upload" }}
      </button>
      <button v-if="chosen.length === 1" role="menuitem" @click="act(startRename)">
        <Pencil :size="14" />
        Rename
      </button>
      <button v-if="chosen.length" role="menuitem" class="danger" @click="act(askDelete)">
        <Trash2 :size="14" />
        Delete
      </button>
      <button role="menuitem" @click="act(refresh)">
        <RefreshCw :size="14" />
        Refresh
      </button>
    </div>

    <Modal v-if="deleting" title="Delete" @close="deleting = null">
      <p class="text-muted">
        Delete
        <span class="text-fg">{{ deleting.length === 1 ? deleting[0].name : `${deleting.length} items` }}</span>
        {{ remote ? "from the server" : "from this computer" }}? Folders go with everything inside. This cannot be undone.
      </p>
      <footer class="mt-6 flex justify-end gap-2">
        <button type="button" class="btn" @click="deleting = null">Cancel</button>
        <button type="button" class="btn btn-danger" @click="remove">Delete</button>
      </footer>
    </Modal>
  </section>
</template>
