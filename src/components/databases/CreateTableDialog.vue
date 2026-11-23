<script setup lang="ts">
import { Plus, Trash2 } from "lucide-vue-next";
import { ref } from "vue";
import type { ColumnDef, DdlOp } from "../../types";
import Modal from "../common/Modal.vue";
import ColumnForm from "./ColumnForm.vue";
import SqlConfirm from "./SqlConfirm.vue";

const props = defineProps<{ sessionId: string; db: string; ssh: boolean; postgres: boolean }>();
const emit = defineEmits<{ close: []; done: [] }>();

const blank = (column: Partial<ColumnDef> = {}): ColumnDef => ({
  name: "",
  column_type: "",
  nullable: false,
  default: null,
  auto_increment: false,
  on_update_current_timestamp: false,
  collation: null,
  comment: "",
  ...column,
});

const name = ref("");
const idType = props.postgres ? "integer" : "int unsigned";
const rows = ref([{ column: blank({ name: "id", column_type: idType, auto_increment: true }), primary: true }]);
const pending = ref<DdlOp | null>(null);

function preview() {
  pending.value = {
    op: "create_table",
    db: props.db,
    schema: null,
    name: name.value,
    columns: rows.value.map((row) => ({ ...row.column })),
    primary_key: rows.value.filter((row) => row.primary).map((row) => row.column.name),
  };
}
</script>

<template>
  <Modal :title="`Create table in ${db}`" class="modal-wide" @close="emit('close')">
    <form class="flex flex-col gap-4" @submit.prevent="preview">
      <label class="field">
        <span>Table name</span>
        <input v-model="name" class="input font-mono" autocomplete="off" spellcheck="false" required autofocus />
      </label>
      <div v-for="(row, index) in rows" :key="index" class="db-column-box">
        <ColumnForm v-model="row.column" :postgres="postgres" />
        <div class="flex items-center gap-2">
          <label class="flex items-center gap-1.5"><input v-model="row.primary" type="checkbox" /> Primary key</label>
          <button
            type="button"
            class="icon-btn danger ml-auto"
            aria-label="Remove column"
            title="Remove column"
            :disabled="rows.length === 1"
            @click="rows.splice(index, 1)"
          >
            <Trash2 :size="14" />
          </button>
        </div>
      </div>
      <button type="button" class="btn self-start" @click="rows.push({ column: blank(), primary: false })">
        <Plus :size="14" />
        Add column
      </button>
      <footer class="mt-2 flex items-center gap-2">
        <button type="button" class="btn ml-auto" @click="emit('close')">Cancel</button>
        <button type="submit" class="btn btn-primary">Preview SQL</button>
      </footer>
    </form>
    <SqlConfirm v-if="pending" :session-id="sessionId" :op="pending" :ssh="ssh" @close="pending = null" @done="emit('done')" />
  </Modal>
</template>
