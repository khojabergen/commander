<script setup lang="ts">
import { Database, FolderOpen, Pencil, Play, SquareTerminal } from "lucide-vue-next";
import { computed } from "vue";
import { formatAgo } from "../../files";
import { useForwardsStore } from "../../stores/forwards";
import type { Host } from "../../types";

const props = defineProps<{ host: Host; group?: string }>();
defineEmits<{ connect: []; sftp: []; database: []; snippet: []; edit: [] }>();
const forwards = useForwardsStore();

const target = computed(() => {
  const { username, address, port } = props.host;
  return `${username ? `${username}@` : ""}${address}:${port}`;
});
</script>

<template>
  <div class="data-row" :style="{ '--host': host.color ?? undefined }">
    <button class="host-connect" :title="`Connect to ${target}`" @click="$emit('connect')">
      <span class="flex min-w-0 items-center gap-1.5">
        <span class="truncate font-medium">{{ host.name }}</span>
        <span
          v-if="forwards.activeHosts.has(host.id)"
          class="tunnel-dot"
          role="img"
          aria-label="Tunnel active"
          title="Tunnel active"
        />
      </span>
      <span class="mono-meta">{{ target }}</span>
      <span class="truncate text-muted">{{ group }}</span>
      <span class="host-seen">{{ formatAgo(host.last_connected_at) }}</span>
    </button>
    <div class="row-actions">
      <button class="icon-btn" aria-label="Open terminal" title="Terminal" @click="$emit('connect')">
        <SquareTerminal :size="14" />
      </button>
      <button class="icon-btn" aria-label="Open SFTP" title="SFTP" @click="$emit('sftp')">
        <FolderOpen :size="14" />
      </button>
      <button class="icon-btn" aria-label="Open database" title="Database" @click="$emit('database')">
        <Database :size="14" />
      </button>
      <button class="icon-btn" aria-label="Run snippet" title="Run snippet" @click="$emit('snippet')">
        <Play :size="14" />
      </button>
      <button class="icon-btn" aria-label="Edit host" title="Edit" @click="$emit('edit')">
        <Pencil :size="14" />
      </button>
    </div>
  </div>
</template>
