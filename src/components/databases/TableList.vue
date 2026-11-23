<script setup lang="ts">
import { Eraser, ListPlus, Pencil, Plus, Trash2 } from "lucide-vue-next";
import { ref } from "vue";
import { formatSize } from "../../files";
import type { DdlOp, TableInfo } from "../../types";
import Modal from "../common/Modal.vue";
import CreateTableDialog from "./CreateTableDialog.vue";
import SqlConfirm from "./SqlConfirm.vue";

const props = defineProps<{
  sessionId: string;
  db: string;
  tables: TableInfo[] | null;
  ssh: boolean;
  locked: boolean;
  postgres: boolean;
}>();
const emit = defineEmits<{
  open: [schema: string | null, table: string];
  insert: [schema: string | null, table: string];
  changed: [];
}>();

const creating = ref(false);
const renaming = ref<{ schema: string | null; from: string; to: string } | null>(null);
const pending = ref<DdlOp | null>(null);

const shown = (table: TableInfo) =>
  table.schema && table.schema !== "public" ? `${table.schema}.${table.name}` : table.name;

function rename() {
  const now = renaming.value;
  if (!now) return;
  pending.value = { op: "rename_table", db: props.db, schema: now.schema, from: now.from, to: now.to };
  renaming.value = null;
}

function done() {
  pending.value = null;
  creating.value = false;
  emit("changed");
}
</script>

<template>
  <div class="flex min-h-0 flex-1 flex-col">
    <div v-if="!locked" class="pane-toolbar">
      <button class="btn btn-sm" @click="creating = true">
        <Plus :size="13" />
        Create table
      </button>
    </div>
    <div class="table-head db-tables">
      <span>Table</span>
      <span class="text-right">Rows</span>
      <span class="text-right">Size</span>
      <span>Engine</span>
      <span>Collation</span>
      <span />
    </div>
    <div class="db-tables flex min-h-0 flex-1 flex-col overflow-y-auto">
      <div v-for="table in tables ?? []" :key="`${table.schema}.${table.name}`" class="data-row">
        <button class="db-open" :title="`Browse ${shown(table)}`" @click="$emit('open', table.schema, table.name)">
          <span class="truncate font-medium">{{ shown(table) }}</span>
          <span class="db-num">{{ table.rows_estimate === null ? "" : `~${table.rows_estimate.toLocaleString()}` }}</span>
          <span class="db-num">{{ table.size_bytes === null ? "" : formatSize(table.size_bytes) }}</span>
          <span class="truncate text-muted">{{ table.view ? "view" : table.engine }}</span>
          <span class="mono-meta">{{ table.collation }}</span>
        </button>
        <span class="row-actions">
          <template v-if="!locked">
            <button
              class="icon-btn"
              :aria-label="`Rename ${shown(table)}`"
              title="Rename"
              @click="renaming = { schema: table.schema, from: table.name, to: table.name }"
            >
              <Pencil :size="13" />
            </button>
            <template v-if="!table.view">
              <button
                class="icon-btn"
                :aria-label="`Insert a row into ${shown(table)}`"
                title="Insert"
                @click="$emit('insert', table.schema, table.name)"
              >
                <ListPlus :size="13" />
              </button>
              <button
                class="icon-btn danger"
                :aria-label="`Empty ${shown(table)}`"
                title="Empty"
                @click="pending = { op: 'empty_table', db, schema: table.schema, name: table.name }"
              >
                <Eraser :size="13" />
              </button>
              <button
                class="icon-btn danger"
                :aria-label="`Drop ${shown(table)}`"
                title="Drop"
                @click="pending = { op: 'drop_table', db, schema: table.schema, name: table.name }"
              >
                <Trash2 :size="13" />
              </button>
            </template>
          </template>
        </span>
      </div>
      <p v-if="tables && !tables.length" class="empty">No tables in {{ db }}.</p>
    </div>

    <Modal v-if="renaming" :title="`Rename ${renaming.from}`" @close="renaming = null">
      <form class="flex flex-col gap-4" @submit.prevent="rename">
        <label class="field">
          <span>New name</span>
          <input v-model="renaming.to" class="input font-mono" autocomplete="off" spellcheck="false" required autofocus />
        </label>
        <footer class="mt-2 flex items-center gap-2">
          <button type="button" class="btn ml-auto" @click="renaming = null">Cancel</button>
          <button type="submit" class="btn btn-primary" :disabled="renaming.to === renaming.from">Preview SQL</button>
        </footer>
      </form>
    </Modal>
    <CreateTableDialog
      v-if="creating"
      :session-id="sessionId"
      :db="db"
      :ssh="ssh"
      :postgres="postgres"
      @close="creating = false"
      @done="done"
    />
    <SqlConfirm v-if="pending" :session-id="sessionId" :op="pending" :ssh="ssh" @close="pending = null" @done="done" />
  </div>
</template>
