<script setup lang="ts">
import { ArrowDown, ArrowUp, X } from "lucide-vue-next";
import { computed } from "vue";
import { baseName, formatSize } from "../../files";
import { type TransferItem, useTransfersStore } from "../../stores/transfers";
import { useUiStore } from "../../stores/ui";

const props = defineProps<{ sftpId: string | null; items: TransferItem[] }>();
const transfers = useTransfersStore();
const ui = useUiStore();

const active = computed(() => props.items.filter((item) => !transfers.finished(item)).length);

const source = (item: TransferItem) => (item.direction === "upload" ? item.local_path : item.remote_path);

function percent(item: TransferItem) {
  if (item.state === "done") return 100;
  return item.bytes_total ? Math.min(100, (item.bytes_done / item.bytes_total) * 100) : 0;
}

function status(item: TransferItem) {
  switch (item.state) {
    case "queued":
      return "Queued";
    case "running":
      return `${formatSize(item.bytes_done)} of ${formatSize(item.bytes_total)}, ${formatSize(Math.max(0, Math.round(item.speed)))}/s`;
    case "done":
      return `Done, ${formatSize(item.bytes_total)}`;
    case "failed":
      return item.reason || "Failed";
    default:
      return "Cancelled";
  }
}

function cancel(id: string) {
  transfers.cancel(id).catch(ui.fail);
}

function clearFinished() {
  if (props.sftpId) transfers.clearFinished(props.sftpId);
}
</script>

<template>
  <section class="transfer-queue" aria-label="Transfers">
    <header>
      <h2>Transfers</h2>
      <span v-if="active" class="text-xs text-muted">{{ active }} active</span>
      <button class="btn btn-sm ml-auto" :disabled="items.length === active" @click="clearFinished">
        Clear finished
      </button>
    </header>
    <ul v-if="items.length">
      <li v-for="item in items" :key="item.id" class="transfer-row" :class="item.state">
        <component
          :is="item.direction === 'upload' ? ArrowUp : ArrowDown"
          :size="14"
          class="shrink-0 text-muted"
          :aria-label="item.direction === 'upload' ? 'Upload' : 'Download'"
        />
        <div class="min-w-0 flex-1">
          <div class="flex items-baseline gap-3">
            <span class="truncate" :title="source(item)">{{ baseName(source(item)) }}</span>
            <span class="transfer-status" :title="status(item)">{{ status(item) }}</span>
          </div>
          <div
            class="progress"
            role="progressbar"
            aria-valuemin="0"
            aria-valuemax="100"
            :aria-valuenow="Math.round(percent(item))"
          >
            <div :style="{ width: `${percent(item)}%` }" />
          </div>
          <div
            v-if="(item.state === 'running' || item.state === 'failed') && item.current_file && item.current_file !== source(item)"
            class="truncate text-xs text-muted"
          >
            {{ item.current_file }}
          </div>
        </div>
        <button
          v-if="!transfers.finished(item)"
          class="icon-btn"
          aria-label="Cancel transfer"
          title="Cancel"
          @click="cancel(item.id)"
        >
          <X :size="14" />
        </button>
      </li>
    </ul>
    <p v-else class="transfer-empty">
      No transfers yet. Drop files on the remote side, or right-click a selection to upload or download it.
    </p>
  </section>
</template>
