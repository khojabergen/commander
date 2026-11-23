<script setup lang="ts">
import { ArrowLeft, ChevronRight, Database, Download, Eye, LoaderCircle, Plus, RotateCw, Table2, Trash2 } from "lucide-vue-next";
import { computed, onMounted, reactive, ref, watch } from "vue";
import * as api from "../../api/databases";
import { useDatabasesStore } from "../../stores/databases";
import { useSessionsStore } from "../../stores/sessions";
import { useUiStore } from "../../stores/ui";
import type { DatabaseInfo, DdlOp, RowsQuery, ServerInfo, Tab, TableInfo, TablePlace } from "../../types";
import Modal from "../common/Modal.vue";
import ExportDialog from "./ExportDialog.vue";
import SqlConfirm from "./SqlConfirm.vue";
import TableBrowse from "./TableBrowse.vue";
import TableList from "./TableList.vue";
import TableStructure from "./TableStructure.vue";

const props = defineProps<{ tab: Tab; active: boolean }>();
const sessions = useSessionsStore();
const connections = useDatabasesStore();
const ui = useUiStore();

const state = computed(() => sessions.status(props.tab));
const sessionId = computed(() => (state.value.status === "connected" ? props.tab.sessionId : null));
const server = ref<ServerInfo | null>(null);
const databases = ref<DatabaseInfo[]>([]);
const tables = reactive(new Map<string, TableInfo[]>());
const expanded = reactive(new Set<string>());
const selected = ref<{ db: string; schema: string | null; table: string | null } | null>(null);
const mode = ref<"browse" | "structure">("browse");
const adding = ref(false);
const creating = ref<{ name: string; collation: string; collations: string[] } | null>(null);
const pending = ref<DdlOp | null>(null);
const exporting = ref<string | null>(null);
const start = ref<RowsQuery | null>(null);
const trail = ref<TablePlace[]>([]);
const visits = ref(0);

const flavors = { mysql: "MySQL", mariadb: "MariaDB", postgres: "PostgreSQL" };
const serverLabel = computed(() => {
  if (!server.value) return "";
  const { flavor, version, current_user } = server.value;
  const shown = flavor === "postgres" ? version.slice(0, 2) : version;
  return `${flavors[flavor]} ${shown.join(".")} as ${current_user}`;
});
const postgres = computed(() => server.value?.flavor === "postgres");
const ssh = computed(() => connections.items.find((item) => item.id === props.tab.target)?.via !== "direct");
const system = computed(() => !!databases.value.find((item) => item.name === selected.value?.db)?.system);
const view = computed(() => {
  const now = selected.value;
  const found = now && tables.get(now.db)?.find((table) => table.name === now.table && table.schema === now.schema);
  return !!found?.view;
});
const groups = computed(() =>
  [
    { label: "", items: databases.value.filter((item) => !item.system) },
    { label: "System", items: databases.value.filter((item) => item.system) },
  ].filter((group) => group.items.length),
);

function schemaGroups(db: string) {
  const groups = new Map<string, TableInfo[]>();
  for (const table of tables.get(db) ?? []) {
    const schema = table.schema ?? "";
    groups.set(schema, [...(groups.get(schema) ?? []), table]);
  }
  const labelled = groups.size > 1 || !["", "public"].includes([...groups.keys()][0] ?? "");
  return [...groups].map(([schema, items]) => ({ label: labelled ? schema : "", items }));
}

function qualified(schema: string | null, table: string) {
  return schema && schema !== "public" ? `${schema}.${table}` : table;
}

function connect() {
  sessions.connect(props.tab, () => api.open(props.tab.target));
}

async function loadDatabases() {
  const id = sessionId.value;
  if (!id) return;
  try {
    databases.value = await api.databases(id);
  } catch (e) {
    ui.fail(e);
  }
}

async function loadTables(db: string) {
  const id = sessionId.value;
  if (!id) return;
  try {
    tables.set(db, await api.tables(id, db));
  } catch (e) {
    ui.fail(e);
  }
}

function pickDatabase(db: string) {
  trail.value = [];
  const current = selected.value?.db === db && !selected.value.table;
  selected.value = { db, schema: null, table: null };
  if (current && expanded.has(db)) {
    expanded.delete(db);
    return;
  }
  expanded.add(db);
  loadTables(db);
}

function pickTable(db: string, schema: string | null, table: string, add = false) {
  trail.value = [];
  openTable({ db, schema, table, query: null });
  adding.value = add;
}

function openTable({ db, schema, table, query }: Omit<TablePlace, "query"> & { query: RowsQuery | null }) {
  selected.value = { db, schema, table };
  mode.value = "browse";
  adding.value = false;
  start.value = query;
  visits.value++;
  if (expanded.has(db)) return;
  expanded.add(db);
  loadTables(db);
}

function follow(to: TablePlace, from: RowsQuery) {
  const now = selected.value;
  if (!now?.table) return;
  trail.value.push({ db: now.db, schema: now.schema, table: now.table, query: from });
  openTable(to);
}

function goBack() {
  const place = trail.value.pop();
  if (place) openTable(place);
}

async function startCreate() {
  const id = sessionId.value;
  if (!id) return;
  creating.value = { name: "", collation: postgres.value ? "" : "utf8mb4_unicode_ci", collations: [] };
  if (postgres.value) return;
  try {
    const collations = await api.collations(id);
    if (creating.value) creating.value.collations = collations;
  } catch (e) {
    ui.fail(e);
  }
}

function previewCreate() {
  const now = creating.value;
  if (now) pending.value = { op: "create_database", name: now.name, collation: now.collation };
}

function done() {
  const op = pending.value;
  pending.value = null;
  creating.value = null;
  if (op?.op === "drop_database") {
    expanded.delete(op.name);
    tables.delete(op.name);
    if (selected.value?.db === op.name) selected.value = null;
  }
  loadDatabases();
}

watch(sessionId, async (id) => {
  server.value = null;
  databases.value = [];
  expanded.clear();
  selected.value = null;
  trail.value = [];
  tables.clear();
  if (!id) return;
  try {
    [server.value, databases.value] = await Promise.all([api.server(id), api.databases(id)]);
  } catch (e) {
    ui.fail(e);
  }
});

onMounted(connect);
</script>

<template>
  <div v-show="active" class="db-view">
    <header class="pane-toolbar">
      <template v-if="selected">
        <button
          v-if="selected.table && trail.length"
          class="icon-btn"
          aria-label="Back"
          :title="`Back to ${qualified(trail[trail.length - 1].schema, trail[trail.length - 1].table)}`"
          @click="goBack"
        >
          <ArrowLeft :size="14" />
        </button>
        <button class="db-crumb" @click="pickDatabase(selected.db)">{{ selected.db }}</button>
        <template v-if="selected.table">
          <span class="text-muted">/</span>
          <span class="db-crumb">{{ qualified(selected.schema, selected.table) }}</span>
          <div class="segmented ml-3" role="radiogroup" aria-label="Table view">
            <button type="button" role="radio" :aria-checked="mode === 'browse'" @click="mode = 'browse'">Browse</button>
            <button type="button" role="radio" :aria-checked="mode === 'structure'" @click="mode = 'structure'">
              Structure
            </button>
          </div>
        </template>
        <button v-else-if="sessionId && !system" class="btn btn-sm ml-3" @click="exporting = selected.db">
          <Download :size="13" />
          Export
        </button>
      </template>
      <span v-else class="pane-title">{{ tab.title }}</span>
      <span class="mono-meta ml-auto pl-3">{{ serverLabel }}</span>
    </header>

    <div class="db-body">
      <nav class="db-tree" aria-label="Databases">
        <div v-if="sessionId" class="db-tree-head">
          Databases
          <button class="icon-btn" aria-label="Create database" title="Create database" @click="startCreate">
            <Plus :size="14" />
          </button>
        </div>
        <template v-for="group in groups" :key="group.label">
          <p v-if="group.label" class="db-tree-label">{{ group.label }}</p>
          <template v-for="item in group.items" :key="item.name">
            <div class="db-tree-row" :class="{ active: selected?.db === item.name && !selected.table }">
              <button
                class="db-tree-item"
                :aria-expanded="expanded.has(item.name)"
                :title="item.name"
                @click="pickDatabase(item.name)"
              >
                <ChevronRight :size="13" class="db-chevron" :class="{ open: expanded.has(item.name) }" />
                <Database :size="14" class="shrink-0 text-muted" />
                <span class="truncate">{{ item.name }}</span>
              </button>
              <button
                v-if="!item.system"
                class="icon-btn danger"
                :aria-label="`Drop database ${item.name}`"
                title="Drop database"
                @click="pending = { op: 'drop_database', name: item.name }"
              >
                <Trash2 :size="13" />
              </button>
            </div>
            <template v-if="expanded.has(item.name)">
              <template v-for="schema in schemaGroups(item.name)" :key="schema.label">
                <p v-if="schema.label" class="db-tree-label db-tree-schema" :title="schema.label">{{ schema.label }}</p>
                <button
                  v-for="table in schema.items"
                  :key="table.name"
                  class="db-tree-item db-tree-table"
                  :class="{
                    active: selected?.db === item.name && selected.schema === table.schema && selected.table === table.name,
                  }"
                  :title="table.name"
                  @click="pickTable(item.name, table.schema, table.name)"
                >
                  <Eye v-if="table.view" :size="13" class="shrink-0 text-muted" aria-label="View" />
                  <Table2 v-else :size="13" class="shrink-0 text-muted" />
                  <span class="truncate">{{ table.name }}</span>
                </button>
              </template>
            </template>
          </template>
        </template>
      </nav>

      <section class="db-main">
        <template v-if="selected && sessionId">
          <TableList
            v-if="!selected.table"
            :session-id="sessionId"
            :db="selected.db"
            :tables="tables.get(selected.db) ?? null"
            :ssh="ssh"
            :locked="system"
            :postgres="postgres"
            @open="(schema, table) => pickTable(selected!.db, schema, table)"
            @insert="(schema, table) => pickTable(selected!.db, schema, table, true)"
            @changed="loadTables(selected.db)"
          />
          <TableBrowse
            v-else-if="mode === 'browse'"
            :key="`${sessionId}/${selected.db}/${selected.schema}/${selected.table}/${visits}`"
            v-model:adding="adding"
            :session-id="sessionId"
            :db="selected.db"
            :schema="selected.schema"
            :table="selected.table"
            :active="active"
            :system="system"
            :start="start"
            @follow="follow"
          />
          <TableStructure
            v-else
            :key="`${sessionId}/${selected.db}/${selected.schema}/${selected.table}/structure`"
            :session-id="sessionId"
            :db="selected.db"
            :schema="selected.schema"
            :table="selected.table"
            :ssh="ssh"
            :locked="system || view"
          />
        </template>
        <p v-else-if="sessionId" class="empty">Pick a database on the left.</p>
      </section>
    </div>

    <Modal v-if="creating" title="Create database" @close="creating = null">
      <form class="flex flex-col gap-4" @submit.prevent="previewCreate">
        <label class="field">
          <span>Name</span>
          <input v-model="creating.name" class="input font-mono" autocomplete="off" spellcheck="false" required autofocus />
        </label>
        <label v-if="!postgres" class="field">
          <span>Collation</span>
          <select v-model="creating.collation" class="input font-mono">
            <option v-if="!creating.collations.includes(creating.collation)" :value="creating.collation">
              {{ creating.collation }}
            </option>
            <option v-for="collation in creating.collations" :key="collation" :value="collation">{{ collation }}</option>
          </select>
        </label>
        <footer class="mt-2 flex items-center gap-2">
          <button type="button" class="btn ml-auto" @click="creating = null">Cancel</button>
          <button type="submit" class="btn btn-primary">Preview SQL</button>
        </footer>
      </form>
    </Modal>
    <SqlConfirm
      v-if="pending && sessionId"
      :session-id="sessionId"
      :op="pending"
      :ssh="ssh"
      @close="pending = null"
      @done="done"
    />
    <ExportDialog
      v-if="exporting && sessionId"
      :session-id="sessionId"
      :db="exporting"
      :ssh="ssh"
      :postgres="postgres"
      @close="exporting = null"
    />

    <div v-if="state.status === 'connecting'" class="terminal-notice sftp-notice" role="status">
      <LoaderCircle :size="15" class="animate-spin text-accent" />
      Connecting to {{ tab.title }}
    </div>
    <div v-else-if="state.status === 'closed'" class="terminal-notice sftp-notice" role="status">
      <span class="min-w-0 flex-1 break-words">{{ state.reason ?? "Connection closed" }}</span>
      <button class="btn btn-primary" @click="connect">
        <RotateCw :size="14" />
        Reconnect
      </button>
    </div>
  </div>
</template>
