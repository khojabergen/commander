<script setup lang="ts">
import { Pencil } from "lucide-vue-next";
import { ref, watch } from "vue";
import { useDatabasesStore } from "../../stores/databases";
import { useHostsStore } from "../../stores/hosts";
import { useSessionsStore } from "../../stores/sessions";
import { useUiStore } from "../../stores/ui";
import type { DbConnection, DbConnectionInput } from "../../types";
import DbConnectionForm from "./DbConnectionForm.vue";

const databases = useDatabasesStore();
const hosts = useHostsStore();
const sessions = useSessionsStore();
const ui = useUiStore();
const editing = ref<DbConnection | "new" | null>(null);
const draft = ref<Partial<DbConnectionInput>>({});

function add(from: Partial<DbConnectionInput> = {}) {
  draft.value = from;
  editing.value = "new";
}

watch(
  () => ui.dbDraft,
  (from) => {
    if (!from) return;
    add(from);
    ui.dbDraft = null;
  },
  { immediate: true },
);

const route = (item: DbConnection) =>
  item.via === "ssh" ? `via ${hosts.items.find((host) => host.id === item.host_id)?.name ?? "a deleted host"}` : "direct";
</script>

<template>
  <section class="flex min-h-0 flex-1 flex-col">
    <header class="view-header">
      <h1>Databases</h1>
      <button class="btn btn-primary ml-auto" @click="add()">New connection</button>
    </header>

    <div v-if="databases.items.length" class="table-head databases-table">
      <span>Name</span>
      <span>Route</span>
      <span>Endpoint</span>
      <span>User</span>
    </div>
    <div class="databases-table flex min-h-0 flex-1 flex-col overflow-y-auto">
      <template v-if="databases.items.length">
        <div
          v-for="item in databases.items"
          :key="item.id"
          class="data-row"
          :style="{ '--host': item.color ?? undefined }"
        >
          <button
            class="db-open"
            :title="`Open ${item.name}`"
            @click="sessions.open(item.id, item.name, item.color, 'database')"
          >
            <span class="truncate font-medium">{{ item.name }}</span>
            <span class="truncate text-muted">{{ route(item) }}</span>
            <span class="mono-meta">{{ item.endpoint || "auto" }}</span>
            <span class="mono-meta">{{ item.username }}</span>
          </button>
          <span class="row-actions">
            <button class="icon-btn" aria-label="Edit connection" title="Edit" @click="editing = item">
              <Pencil :size="14" />
            </button>
          </span>
        </div>
      </template>
      <div v-else class="empty">
        <p>No database connections yet. Reach MySQL, MariaDB or PostgreSQL through a saved SSH host, or directly on this computer.</p>
        <button class="btn btn-primary" @click="add()">New connection</button>
      </div>
    </div>

    <DbConnectionForm
      v-if="editing"
      :connection="editing === 'new' ? null : editing"
      :draft="draft"
      @close="editing = null"
    />
  </section>
</template>
