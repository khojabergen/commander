<script setup lang="ts">
import { computed, onMounted, ref } from "vue";
import * as api from "../../api/databases";
import type { DdlOp } from "../../types";
import Modal from "../common/Modal.vue";

const props = defineProps<{ sessionId: string; op: DdlOp; ssh: boolean }>();
const emit = defineEmits<{ close: []; done: [] }>();

const titles: Record<DdlOp["op"], string> = {
  create_database: "Create database",
  drop_database: "Drop database",
  create_table: "Create table",
  rename_table: "Rename table",
  empty_table: "Empty table",
  drop_table: "Drop table",
  add_column: "Add column",
  change_column: "Change column",
  drop_column: "Drop column",
};

const sql = ref("");
const typed = ref("");
const error = ref("");
const busy = ref(false);

const destructive = computed(() => ["drop_database", "empty_table", "drop_table", "drop_column"].includes(props.op.op));
const mustType = computed(() => {
  const op = props.op;
  if (op.op === "drop_database") return op.name;
  if ((op.op === "drop_table" || op.op === "empty_table") && props.ssh) return op.name;
  return null;
});

async function run() {
  busy.value = true;
  error.value = "";
  try {
    await api.ddlRun(props.sessionId, props.op, sql.value);
    emit("done");
  } catch (e) {
    error.value = String(e);
  } finally {
    busy.value = false;
  }
}

onMounted(async () => {
  try {
    sql.value = await api.ddlPreview(props.sessionId, props.op);
  } catch (e) {
    error.value = String(e);
  }
});
</script>

<template>
  <Modal :title="titles[op.op]" class="modal-wide" @close="emit('close')">
    <form class="flex flex-col gap-4" @submit.prevent="run">
      <p class="text-muted">This SQL runs when you confirm:</p>
      <pre v-if="sql" class="db-sql selectable">{{ sql }}</pre>
      <label v-if="mustType !== null" class="field">
        <span>Type <strong class="font-mono text-fg">{{ mustType }}</strong> to confirm</span>
        <input v-model="typed" class="input font-mono" autocomplete="off" spellcheck="false" autofocus />
      </label>
      <p v-if="error" class="form-error selectable" role="alert">{{ error }}</p>
      <footer class="mt-2 flex items-center gap-2">
        <button type="button" class="btn ml-auto" @click="emit('close')">Cancel</button>
        <button
          type="submit"
          class="btn"
          :class="destructive ? 'btn-danger' : 'btn-primary'"
          :disabled="busy || !sql || (mustType !== null && typed !== mustType)"
        >
          {{ titles[op.op] }}
        </button>
      </footer>
    </form>
  </Modal>
</template>
