<script setup lang="ts">
import { nextTick, onMounted, ref } from "vue";
import * as api from "../../api/databases";
import { formatSize } from "../../files";
import type { Cell, ColumnInfo, Structure } from "../../types";
import Modal from "../common/Modal.vue";

const props = defineProps<{
  sessionId: string;
  db: string;
  schema: string | null;
  table: string;
  structure: Structure;
  rowKey: [string, string][] | null;
  focus: string | null;
}>();
const emit = defineEmits<{ close: []; saved: [] }>();

interface Field {
  value: string;
  isNull: boolean;
}

const columns = props.structure.columns;
const fields = ref<Field[]>(columns.map(() => ({ value: "", isNull: false })));
const cells = ref<(Cell | undefined)[]>([]);
let original: Field[] = fields.value.map((field) => ({ ...field }));
const loaded = ref(props.rowKey === null);
const form = ref<HTMLFormElement>();
const error = ref("");
const busy = ref(false);

const isBinary = (column: ColumnInfo) =>
  props.schema === null
    ? /blob|binary|geom|point|linestring|polygon/.test(column.data_type)
    : column.data_type === "bytea";
const readOnly = (column: ColumnInfo) => column.generated || isBinary(column);
const multiline = (column: ColumnInfo, index: number) =>
  /text|json/.test(column.data_type) || original[index].value.length > 80 || original[index].value.includes("\n");

function placeholder(column: ColumnInfo) {
  if (column.generated) return "generated";
  if (props.rowKey) return "";
  if (column.default !== null) return `default: ${column.default}`;
  if (/auto_increment/i.test(column.extra)) return "auto_increment";
  return /identity/.test(column.extra) ? "identity" : "";
}

function binaryText(index: number) {
  const cell = cells.value[index];
  if (cell?.kind === "binary") return `binary, ${formatSize(cell.len)}, not editable here`;
  if (cell?.kind === "null") return "NULL";
  return "binary, not editable here";
}

const crlf = (text: string) => text.includes("\r\n") && !/(^|[^\r])\n/.test(text);

function changes(): [string, string | null][] {
  return columns.flatMap((column, index): [string, string | null][] => {
    const now = fields.value[index];
    const was = original[index];
    const value = crlf(was.value) ? now.value.replace(/\r?\n/g, "\r\n") : now.value;
    if (readOnly(column) || (now.isNull === was.isNull && (now.isNull || value === was.value))) return [];
    return [[column.name, now.isNull ? null : value]];
  });
}

async function save() {
  const changed = changes();
  if (props.rowKey && !changed.length) return emit("close");
  busy.value = true;
  error.value = "";
  try {
    const { sessionId, db, schema, table } = props;
    if (props.rowKey) await api.updateRow(sessionId, db, schema, table, props.rowKey, changed);
    else await api.insertRow(sessionId, db, schema, table, changed);
    emit("saved");
  } catch (e) {
    error.value = String(e);
  } finally {
    busy.value = false;
  }
}

onMounted(async () => {
  if (props.rowKey) {
    try {
      const row = new Map(await api.row(props.sessionId, props.db, props.schema, props.table, props.rowKey));
      cells.value = columns.map((column) => row.get(column.name));
      fields.value = cells.value.map((cell) => ({
        value: cell?.kind === "text" ? cell.text : "",
        isNull: cell?.kind === "null",
      }));
      original = fields.value.map((field) => ({ ...field }));
      loaded.value = true;
    } catch (e) {
      error.value = String(e);
      return;
    }
  }
  await nextTick();
  const wanted = columns.findIndex((column) => column.name === props.focus);
  const index = wanted >= 0 ? wanted : columns.findIndex((column) => !readOnly(column));
  form.value?.querySelector<HTMLElement>(`[data-index="${index}"]`)?.focus();
});
</script>

<template>
  <Modal :title="rowKey ? `Edit row in ${table}` : `Add row to ${table}`" class="modal-wide" @close="emit('close')">
    <form ref="form" class="flex flex-col gap-3" @submit.prevent="save">
      <template v-if="loaded">
        <div v-for="(column, index) in columns" :key="column.name" class="field">
          <span class="flex items-center gap-2">
            <span class="truncate text-fg">{{ column.name }}</span>
            <span class="mono-meta">{{ column.column_type }}</span>
            <label v-if="column.nullable && !readOnly(column)" class="ml-auto flex items-center gap-1.5">
              <input v-model="fields[index].isNull" type="checkbox" />
              NULL
            </label>
          </span>
          <p v-if="isBinary(column)" class="db-null">{{ binaryText(index) }}</p>
          <textarea
            v-else-if="multiline(column, index)"
            v-model="fields[index].value"
            class="input font-mono"
            :data-index="index"
            :aria-label="column.name"
            :placeholder="fields[index].isNull ? 'NULL' : placeholder(column)"
            :disabled="column.generated || fields[index].isNull"
          />
          <input
            v-else
            v-model="fields[index].value"
            class="input font-mono"
            :data-index="index"
            :aria-label="column.name"
            :placeholder="fields[index].isNull ? 'NULL' : placeholder(column)"
            :disabled="column.generated || fields[index].isNull"
          />
        </div>
      </template>
      <p v-else-if="!error" class="text-muted">Loading the row…</p>

      <p v-if="error" class="form-error selectable" role="alert">{{ error }}</p>

      <footer class="mt-2 flex items-center gap-2">
        <button type="button" class="btn ml-auto" @click="emit('close')">Cancel</button>
        <button type="submit" class="btn btn-primary" :disabled="busy || !loaded">{{ rowKey ? "Save" : "Add row" }}</button>
      </footer>
    </form>
  </Modal>
</template>
