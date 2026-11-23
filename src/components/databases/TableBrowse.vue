<script setup lang="ts">
import { ask } from "@tauri-apps/plugin-dialog";
import { ArrowDown, ArrowUp, ChevronLeft, ChevronRight, Pencil, Plus, RotateCw, Trash2 } from "lucide-vue-next";
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from "vue";
import * as api from "../../api/databases";
import { formatSize } from "../../files";
import type { Cell, Filter, FilterOp, ForeignKey, RowsPage, RowsQuery, Sort, Structure, TablePlace } from "../../types";
import RowEditor from "./RowEditor.vue";

const props = defineProps<{
  sessionId: string;
  db: string;
  schema: string | null;
  table: string;
  active: boolean;
  system: boolean;
  start?: RowsQuery | null;
}>();
const emit = defineEmits<{ follow: [to: TablePlace, from: RowsQuery] }>();
const adding = defineModel<boolean>("adding", { default: false });

const sizes = [25, 50, 100, 500];
const perPage = ref(props.start?.per_page ?? 50);
const pageIndex = ref(props.start?.page ?? 0);
const sort = ref<Sort | null>(props.start?.sort ?? null);
const drafts = reactive(new Map<string, { op: FilterOp; value: string }>());
const filters = ref<Filter[]>(props.start?.filters ?? []);
for (const filter of filters.value) drafts.set(filter.column, { op: filter.op, value: filter.value });
const page = ref<RowsPage | null>(null);
const structure = ref<Structure | null>(null);
const selected = reactive(new Set<string>());
const editing = ref<{ key: [string, string][] | null; focus: string | null } | null>(null);
const error = ref("");
const writeError = ref("");
const structureError = ref("");
const loading = ref(false);
const live = ref(false);
let latest = 0;
let timer: number | undefined;

const total = computed(() => (page.value ? `${page.value.estimated ? "~" : ""}${page.value.total.toLocaleString()}` : ""));
const range = computed(() => {
  const rows = page.value?.rows.length ?? 0;
  const first = pageIndex.value * perPage.value;
  return rows ? `${first + 1}–${first + rows} of ${total.value}` : `0 of ${total.value}`;
});
const hasNext = computed(() => {
  const now = page.value;
  if (!now || now.rows.length < perPage.value) return false;
  return now.estimated || (pageIndex.value + 1) * perPage.value < now.total;
});
const editable = computed(() => !props.system && !!structure.value?.key);
const readOnlyReason = computed(() => {
  if (structureError.value) return `Rows can't be edited because the table's structure didn't load: ${structureError.value}`;
  if (!structure.value) return "";
  if (props.system) return "The server's own databases are read-only here.";
  return structure.value.key ? "" : "This table has no primary or unique key, so its rows can't be edited safely.";
});
const links = computed(() => {
  const links = new Map<string, ForeignKey>();
  for (const key of structure.value?.foreign_keys ?? []) {
    for (const column of key.columns) if (!links.has(column)) links.set(column, key);
  }
  return links;
});
const rows = computed(() => {
  const columns = page.value?.columns ?? [];
  return (page.value?.rows ?? []).map((cells) => {
    const key = keyOf(columns, cells);
    const targets = columns.map((column) => targetOf(columns, cells, links.value.get(column)));
    return { cells, key, id: key ? JSON.stringify(key) : null, targets };
  });
});
const pickable = computed(() => rows.value.filter((row) => row.id));
const allPicked = computed(() => pickable.value.length > 0 && pickable.value.every((row) => selected.has(row.id!)));

function keyOf(columns: string[], cells: Cell[]): [string, string][] | null {
  const key = structure.value?.key;
  if (!key) return null;
  const pairs: [string, string][] = [];
  for (const column of key) {
    const cell = cells[columns.indexOf(column)];
    if (cell?.kind !== "text" || cell.truncated) return null;
    pairs.push([column, cell.text]);
  }
  return pairs;
}

function targetOf(columns: string[], cells: Cell[], key: ForeignKey | undefined): TablePlace | null {
  if (!key) return null;
  const filters: Filter[] = [];
  for (const [index, column] of key.columns.entries()) {
    const cell = cells[columns.indexOf(column)];
    if (cell?.kind !== "text" || cell.truncated) return null;
    filters.push({ column: key.ref_columns[index], op: "eq", value: cell.text });
  }
  const query = { page: 0, per_page: perPage.value, sort: null, filters };
  return { db: key.ref_db, schema: key.ref_schema, table: key.ref_table, query };
}

function describe(target: TablePlace) {
  return `Open ${target.table} where ${target.query.filters.map((f) => `${f.column} = ${f.value}`).join(" and ")}`;
}

function labelOf(column: string, cell: Cell) {
  return cell.kind === "text" ? (page.value?.labels[column]?.[cell.text] ?? "") : "";
}

function query(): RowsQuery {
  return { page: pageIndex.value, per_page: perPage.value, sort: sort.value, filters: filters.value };
}

async function load() {
  const request = ++latest;
  loading.value = true;
  try {
    const result = await api.rows(props.sessionId, props.db, props.schema, props.table, query());
    if (request !== latest) return;
    page.value = result;
    error.value = "";
    for (const column of result.columns) if (!drafts.has(column)) drafts.set(column, { op: "contains", value: "" });
    const present = new Set(rows.value.map((row) => row.id));
    for (const id of selected) if (!present.has(id)) selected.delete(id);
  } catch (e) {
    if (request === latest) error.value = String(e);
  } finally {
    if (request === latest) loading.value = false;
  }
}

function restart() {
  pageIndex.value = 0;
  load();
}

function go(step: number) {
  pageIndex.value += step;
  load();
}

function toggleSort(column: string) {
  const now = sort.value;
  if (now?.column !== column) sort.value = { column, desc: false };
  else sort.value = now.desc ? null : { column, desc: true };
  restart();
}

function applyFilters() {
  filters.value = [...drafts]
    .filter(([, draft]) => draft.value !== "")
    .map(([column, draft]) => ({ column, op: draft.op, value: draft.value }));
  restart();
}

function pickAll() {
  const on = !allPicked.value;
  for (const row of pickable.value) if (on) selected.add(row.id!);
  else selected.delete(row.id!);
}

function toggle(id: string) {
  if (!selected.delete(id)) selected.add(id);
}

function edit(key: [string, string][] | null, focus: string | null = null) {
  if (editable.value) editing.value = { key, focus };
}

function pickCell(key: [string, string][] | null, column: string) {
  if (key && !window.getSelection()?.toString()) edit(key, column);
}

function saved() {
  editing.value = null;
  writeError.value = "";
  load();
}

async function removeSelected() {
  const keys = [...selected].map((id) => JSON.parse(id) as [string, string][]);
  const count = keys.length === 1 ? "1 row" : `${keys.length} rows`;
  if (!(await ask(`Delete ${count} from ${props.table}?`, { title: "Delete rows", kind: "warning" }))) return;
  writeError.value = "";
  try {
    await api.deleteRows(props.sessionId, props.db, props.schema, props.table, keys);
    selected.clear();
  } catch (e) {
    writeError.value = String(e);
    return;
  }
  load();
}

watch(live, (on) => {
  window.clearInterval(timer);
  if (!on) return;
  timer = window.setInterval(() => {
    if (props.active && document.visibilityState === "visible" && !loading.value && !editing.value) load();
  }, 5000);
});

onMounted(async () => {
  load();
  try {
    structure.value = await api.structure(props.sessionId, props.db, props.schema, props.table);
  } catch (e) {
    structureError.value = String(e);
  }
  if (adding.value) {
    adding.value = false;
    edit(null);
  }
});
onBeforeUnmount(() => window.clearInterval(timer));
</script>

<template>
  <div class="flex min-h-0 flex-1 flex-col">
    <div class="pane-toolbar">
      <select v-model.number="perPage" class="input root-select" aria-label="Rows per page" @change="restart">
        <option v-for="size in sizes" :key="size" :value="size">{{ size }} rows</option>
      </select>
      <button class="icon-btn" aria-label="Previous page" title="Previous page" :disabled="pageIndex === 0" @click="go(-1)">
        <ChevronLeft :size="15" />
      </button>
      <span class="db-num">{{ range }}</span>
      <button class="icon-btn" aria-label="Next page" title="Next page" :disabled="!hasNext" @click="go(1)">
        <ChevronRight :size="15" />
      </button>
      <template v-if="editable">
        <button class="btn btn-sm ml-3" @click="edit(null)">
          <Plus :size="13" />
          Add row
        </button>
        <button v-if="selected.size" class="btn btn-sm btn-danger" @click="removeSelected">
          <Trash2 :size="13" />
          Delete {{ selected.size === 1 ? "1 row" : `${selected.size} rows` }}
        </button>
      </template>
      <span class="ml-auto flex items-center gap-2 text-xs text-muted">
        Auto-refresh
        <button
          type="button"
          role="switch"
          class="switch"
          :aria-checked="live"
          aria-label="Refresh every 5 seconds"
          title="Refresh every 5 seconds while this tab is visible"
          @click="live = !live"
        />
      </span>
      <button class="icon-btn" aria-label="Refresh" title="Refresh" @click="load">
        <RotateCw :size="14" :class="{ 'animate-spin': loading }" />
      </button>
    </div>

    <p v-if="error" class="form-error pane-error selectable" role="alert">{{ error }}</p>
    <p v-if="writeError" class="form-error pane-error selectable" role="alert">{{ writeError }}</p>
    <p v-if="readOnlyReason" class="db-note selectable">{{ readOnlyReason }}</p>
    <div v-if="page" class="db-grid-wrap">
      <table class="db-grid">
        <thead>
          <tr>
            <th v-if="editable" class="db-pick">
              <input
                type="checkbox"
                aria-label="Select all rows on this page"
                :checked="allPicked"
                :disabled="!pickable.length"
                @change="pickAll"
              />
            </th>
            <th v-for="column in page.columns" :key="column" scope="col">
              <button
                class="db-sort"
                :class="{ active: sort?.column === column }"
                :title="`Sort by ${column}`"
                @click="toggleSort(column)"
              >
                <span class="truncate">{{ column }}</span>
                <ArrowDown v-if="sort?.column === column && sort.desc" :size="12" />
                <ArrowUp v-else-if="sort?.column === column" :size="12" />
              </button>
            </th>
          </tr>
          <tr>
            <th v-if="editable" class="db-pick" />
            <th v-for="column in page.columns" :key="column" class="db-filter">
              <form v-if="drafts.has(column)" @submit.prevent="applyFilters">
                <select v-model="drafts.get(column)!.op" :aria-label="`How to filter ${column}`">
                  <option value="contains">contains</option>
                  <option value="eq">=</option>
                </select>
                <input v-model="drafts.get(column)!.value" type="search" :aria-label="`Filter ${column}`" placeholder="Filter" />
              </form>
            </th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="(row, index) in rows" :key="index">
            <td v-if="editable" class="db-pick">
              <span class="flex items-center gap-1">
                <input
                  type="checkbox"
                  aria-label="Select row"
                  :checked="!!row.id && selected.has(row.id)"
                  :disabled="!row.id"
                  @change="toggle(row.id!)"
                />
                <button class="icon-btn" aria-label="Edit row" title="Edit row" :disabled="!row.key" @click="edit(row.key)">
                  <Pencil :size="12" />
                </button>
              </span>
            </td>
            <td
              v-for="(cell, column) in row.cells"
              :key="column"
              :class="{ 'db-editable': editable && row.key }"
              @click="pickCell(row.key, page.columns[column])"
            >
              <span v-if="cell.kind === 'null'" class="db-null">NULL</span>
              <span v-else-if="cell.kind === 'binary'" class="db-null">binary, {{ formatSize(cell.len) }}</span>
              <template v-else-if="row.targets[column]">
                <button
                  class="db-link"
                  :title="describe(row.targets[column])"
                  @click.stop="emit('follow', row.targets[column], query())"
                >{{ cell.text }}</button>
                <span v-if="labelOf(page.columns[column], cell)" class="db-ref">{{ labelOf(page.columns[column], cell) }}</span>
              </template>
              <template v-else>{{ cell.truncated ? `${cell.text}…` : cell.text }}</template>
            </td>
          </tr>
        </tbody>
      </table>
      <p v-if="!page.rows.length" class="empty">{{ filters.length ? "No rows match the filters." : "No rows." }}</p>
    </div>

    <RowEditor
      v-if="editing && structure"
      :session-id="sessionId"
      :db="db"
      :schema="schema"
      :table="table"
      :structure="structure"
      :row-key="editing.key"
      :focus="editing.focus"
      @close="editing = null"
      @saved="saved"
    />
  </div>
</template>
