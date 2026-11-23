<script setup lang="ts">
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { save } from "@tauri-apps/plugin-dialog";
import { Check, LoaderCircle } from "lucide-vue-next";
import { computed, onMounted, onUnmounted, ref } from "vue";
import * as api from "../../api/databases";
import { formatSize } from "../../files";
import type { DbProgress, DumpKind, DumpStage, ExportReport, PgDumpObjects, PgDumpSummary, Preflight } from "../../types";
import Modal from "../common/Modal.vue";

const props = defineProps<{ sessionId: string; db: string; ssh: boolean; postgres: boolean }>();
const emit = defineEmits<{ close: [] }>();

const step = ref<"checking" | "unreadable" | "running" | "done" | "failed">("checking");
const preflight = ref<Preflight | PgDumpObjects | null>(null);
const progress = ref<DbProgress | null>(null);
const report = ref<ExportReport | ExportReport<PgDumpSummary> | null>(null);
const error = ref("");
const started = ref(false);
let unlisten: UnlistenFn | undefined;
let closed = false;

const stages: Record<DumpStage, string> = {
  backup: "Backing up",
  dump: "Dumping",
  download: "Downloading",
  fix: "Fixing",
  upload: "Uploading",
  import: "Importing",
  check: "Checking the file",
};

const skipped = computed(() => (preflight.value && "unreadable" in preflight.value ? preflight.value.unreadable : []));
const skippedText = computed(() => skipped.value.join(" and "));
const percent = computed(() => {
  const now = progress.value;
  return now?.total ? Math.min(100, (now.done / now.total) * 100) : null;
});

const checks = computed(() => {
  const done = report.value;
  if (!done) return [];
  const s = done.summary;
  const sha = props.ssh ? `SHA-256 equals the dump on the server: ${done.sha256}` : `SHA-256: ${done.sha256}`;
  if ("sequences" in s) {
    const rows = Object.values(s.rows).reduce((sum, count) => sum + count, 0);
    return [
      "pg_dump exited with code 0 and reported no errors",
      "The file ends with pg_dump's “-- PostgreSQL database dump complete” line",
      sha,
      `${s.tables.length} tables, ${s.views.length} views and ${s.sequences.length} sequences, exactly the ones the server lists`,
      "No psql command that an import would refuse",
      `${rows.toLocaleString()} rows, ${formatSize(done.bytes)}`,
    ];
  }
  const counted = (kind: DumpKind, count: number) =>
    skipped.value.includes(kind)
      ? `${count} ${kind}: left out, as you chose`
      : `${count} ${kind}, as many as the server shows this account`;
  const rows = Object.values(s.rows).reduce((sum, count) => sum + (count === "uncountable" ? 0 : count.exact), 0);
  return [
    "mysqldump exited with code 0 and reported no errors",
    "The file ends with mysqldump's “-- Dump completed” line",
    sha,
    `${s.tables.length} tables and ${s.views.length} views, exactly the ones the server lists, as this account sees them`,
    counted("routines", s.routines),
    counted("triggers", s.triggers),
    counted("events", s.events),
    "Nothing left out for missing privileges",
    `${rows.toLocaleString()} rows, ${formatSize(done.bytes)}`,
  ];
});

function stamp(now = new Date()) {
  const pad = (n: number) => String(n).padStart(2, "0");
  const date = `${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}`;
  return `${date}-${pad(now.getHours())}${pad(now.getMinutes())}${pad(now.getSeconds())}`;
}

async function start() {
  if (closed) return;
  const path = await save({
    defaultPath: `${props.db}-${stamp()}.sql`,
    filters: [{ name: "SQL", extensions: ["sql"] }],
  });
  if (!path || closed) {
    emit("close");
    return;
  }
  step.value = "running";
  started.value = true;
  try {
    report.value = await api.exportDb(props.sessionId, props.db, path, skipped.value);
    step.value = "done";
  } catch (e) {
    error.value = String(e);
    step.value = "failed";
  }
}

function close() {
  closed = true;
  if (step.value === "running") api.cancel(props.sessionId).catch(() => {});
  emit("close");
}

onMounted(async () => {
  unlisten = await listen<DbProgress>("db:progress", ({ payload }) => {
    if (payload.id === props.sessionId) progress.value = payload;
  });
  if (closed) unlisten();
  try {
    preflight.value = await api.exportPreflight(props.sessionId, props.db);
  } catch (e) {
    error.value = String(e);
    step.value = "failed";
    return;
  }
  if (closed) return;
  if (skipped.value.length) step.value = "unreadable";
  else await start();
});

onUnmounted(() => unlisten?.());
</script>

<template>
  <Modal :title="`Export ${db}`" class="modal-wide" @close="close">
    <div class="flex flex-col gap-4">
      <p v-if="step === 'checking'" class="flex items-center gap-2 text-muted" role="status">
        <LoaderCircle :size="15" class="animate-spin text-accent" />
        {{ postgres ? "Checking the PostgreSQL tools" : "Checking the MySQL tools and what this account can read" }}
      </p>

      <template v-else-if="step === 'unreadable'">
        <p>
          This account can't read the {{ skippedText }} of <strong class="font-mono">{{ db }}</strong>. mysqldump
          would leave them out, so the file will not include them.
        </p>
        <footer class="mt-2 flex items-center gap-2">
          <button type="button" class="btn ml-auto" @click="close">Cancel</button>
          <button type="button" class="btn btn-primary" @click="start">Export without them</button>
        </footer>
      </template>

      <template v-else-if="step === 'running'">
        <p class="flex items-center gap-2" role="status">
          <LoaderCircle :size="15" class="animate-spin text-accent" />
          {{ progress ? stages[progress.stage] : "Starting" }}
          <span v-if="progress?.done" class="mono-meta ml-auto">
            {{ formatSize(progress.done) }}<template v-if="progress.total"> of {{ formatSize(progress.total) }}</template>
          </span>
        </p>
        <div
          v-if="percent !== null"
          class="progress"
          role="progressbar"
          aria-valuemin="0"
          aria-valuemax="100"
          :aria-valuenow="Math.round(percent)"
        >
          <div :style="{ width: `${percent}%` }" />
        </div>
        <footer class="mt-2 flex items-center gap-2">
          <button type="button" class="btn ml-auto" @click="close">Cancel</button>
        </footer>
      </template>

      <template v-else-if="step === 'done' && report">
        <p class="min-w-0 break-words">
          Saved <span class="font-mono selectable">{{ report.path }}</span>
        </p>
        <ul class="flex flex-col gap-1.5">
          <li v-for="check in checks" :key="check" class="flex items-start gap-2">
            <Check :size="14" class="mt-0.5 shrink-0 text-accent" />
            <span class="min-w-0 break-words selectable">{{ check }}</span>
          </li>
        </ul>
        <footer class="mt-2 flex items-center gap-2">
          <button type="button" class="btn btn-primary ml-auto" @click="emit('close')">Done</button>
        </footer>
      </template>

      <template v-else>
        <p v-if="!started" class="text-muted">Export is not available for this database.</p>
        <p class="form-error selectable whitespace-pre-line" role="alert">{{ error }}</p>
        <p v-if="started" class="text-muted">No file was saved, and temporary files were removed.</p>
        <footer class="mt-2 flex items-center gap-2">
          <button type="button" class="btn ml-auto" @click="emit('close')">Close</button>
        </footer>
      </template>
    </div>
  </Modal>
</template>
