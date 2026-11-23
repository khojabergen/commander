<script setup lang="ts">
import { KeyRound, Pencil, Plus, Trash2 } from "lucide-vue-next";
import { onMounted, ref } from "vue";
import * as api from "../../api/databases";
import type { ColumnDef, ColumnInfo, DdlOp, Structure } from "../../types";
import Modal from "../common/Modal.vue";
import ColumnForm from "./ColumnForm.vue";
import SqlConfirm from "./SqlConfirm.vue";

const props = defineProps<{
  sessionId: string;
  db: string;
  schema: string | null;
  table: string;
  ssh: boolean;
  locked: boolean;
}>();
const postgres = props.schema !== null;
const structure = ref<Structure | null>(null);
const error = ref("");
const form = ref<{ from: string | null; column: ColumnDef; after: string | null; readOnly: string } | null>(null);
const pending = ref<DdlOp | null>(null);

async function load() {
  try {
    structure.value = await api.structure(props.sessionId, props.db, props.schema, props.table);
    error.value = "";
  } catch (e) {
    error.value = String(e);
  }
}

function readOnlyReason(info: ColumnInfo) {
  if (info.generated) return "Generated columns can't be changed here.";
  if (/INVISIBLE/i.test(info.extra)) return "Invisible columns can't be changed here.";
  const expression = /DEFAULT_GENERATED/i.test(info.extra) && !/^(current_timestamp|now\()/i.test(info.default ?? "");
  return expression ? "This column's default is an expression, which can't be restated here." : "";
}

function add() {
  const column: ColumnDef = {
    name: "",
    column_type: "",
    nullable: false,
    default: null,
    auto_increment: false,
    on_update_current_timestamp: false,
    collation: null,
    comment: "",
  };
  form.value = { from: null, column, after: null, readOnly: "" };
}

function change(info: ColumnInfo) {
  const column: ColumnDef = {
    name: info.name,
    column_type: info.column_type,
    nullable: info.nullable,
    default: info.default,
    auto_increment: /auto_increment|identity/i.test(info.extra),
    on_update_current_timestamp: /on update current_timestamp/i.test(info.extra),
    collation: info.collation,
    comment: info.comment,
  };
  form.value = { from: info.name, column, after: null, readOnly: readOnlyReason(info) };
}

function preview() {
  const now = form.value;
  if (!now) return;
  const { db, schema, table } = props;
  const column = { ...now.column };
  pending.value =
    now.from === null
      ? { op: "add_column", db, schema, table, column, after: now.after }
      : { op: "change_column", db, schema, table, from: now.from, column };
}

function done() {
  pending.value = null;
  form.value = null;
  load();
}

onMounted(load);
</script>

<template>
  <div class="min-h-0 flex-1 overflow-y-auto">
    <p v-if="error" class="form-error pane-error selectable" role="alert">{{ error }}</p>
    <template v-if="structure">
      <div v-if="!locked" class="pane-toolbar">
        <button class="btn btn-sm" @click="add">
          <Plus :size="13" />
          Add column
        </button>
      </div>
      <div class="table-head db-columns">
        <span>Column</span>
        <span>Type</span>
        <span>Null</span>
        <span>Default</span>
        <span>Extra</span>
        <span>Comment</span>
        <span />
      </div>
      <div v-for="column in structure.columns" :key="column.name" class="data-row db-columns selectable">
        <span class="flex min-w-0 items-center gap-1.5 font-medium">
          <span class="truncate">{{ column.name }}</span>
          <KeyRound
            v-if="structure.key?.includes(column.name)"
            :size="12"
            class="shrink-0 text-accent"
            aria-label="Row key"
          />
        </span>
        <span class="mono-meta">{{ column.column_type }}</span>
        <span class="text-muted">{{ column.nullable ? "Yes" : "No" }}</span>
        <span class="mono-meta" :class="{ 'db-null': column.default === null }">
          {{ column.default ?? (column.nullable ? "NULL" : "None") }}
        </span>
        <span class="mono-meta">{{ column.extra }}</span>
        <span class="truncate text-muted">{{ column.comment }}</span>
        <span class="row-actions">
          <template v-if="!locked">
            <button class="icon-btn" :aria-label="`Change column ${column.name}`" title="Change" @click="change(column)">
              <Pencil :size="13" />
            </button>
            <button
              class="icon-btn danger"
              :aria-label="`Drop column ${column.name}`"
              title="Drop"
              @click="pending = { op: 'drop_column', db, schema, table, name: column.name }"
            >
              <Trash2 :size="13" />
            </button>
          </template>
        </span>
      </div>

      <h2 class="db-section">Indexes</h2>
      <div v-if="structure.indexes.length" class="table-head db-indexes">
        <span>Index</span>
        <span>Unique</span>
        <span>Columns</span>
      </div>
      <div v-for="index in structure.indexes" :key="index.name" class="data-row db-indexes selectable">
        <span class="truncate font-medium">{{ index.name }}</span>
        <span class="text-muted">{{ index.unique ? "Yes" : "No" }}</span>
        <span class="mono-meta pr-4">{{ index.columns.map((column) => column || "(expression)").join(", ") }}</span>
      </div>
      <p v-if="!structure.indexes.length" class="empty">No indexes.</p>

      <p class="setting-note m-4">
        {{
          structure.key
            ? `Rows are picked by ${structure.key.join(", ")}.`
            : "No primary key or unique NOT NULL key: rows can be browsed but not edited."
        }}
      </p>
    </template>

    <Modal
      v-if="form"
      :title="form.from === null ? `Add column to ${table}` : `Column ${form.from}`"
      class="modal-wide"
      @close="form = null"
    >
      <form class="flex flex-col gap-4" @submit.prevent="preview">
        <ColumnForm v-model="form.column" :disabled="!!form.readOnly" :postgres="postgres" />
        <label v-if="form.from === null && structure && !postgres" class="field">
          <span>Position</span>
          <select v-model="form.after" class="input">
            <option :value="null">At the end</option>
            <option v-for="column in structure.columns" :key="column.name" :value="column.name">After {{ column.name }}</option>
          </select>
        </label>
        <p v-if="form.readOnly" class="setting-note">{{ form.readOnly }}</p>
        <footer class="mt-2 flex items-center gap-2">
          <button type="button" class="btn ml-auto" @click="form = null">{{ form.readOnly ? "Close" : "Cancel" }}</button>
          <button v-if="!form.readOnly" type="submit" class="btn btn-primary">Preview SQL</button>
        </footer>
      </form>
    </Modal>
    <SqlConfirm v-if="pending" :session-id="sessionId" :op="pending" :ssh="ssh" @close="pending = null" @done="done" />
  </div>
</template>
