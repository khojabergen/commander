<script setup lang="ts">
import { onMounted } from "vue";
import { useForwardsStore } from "../../stores/forwards";
import { useHostsStore } from "../../stores/hosts";
import { useUiStore } from "../../stores/ui";
import type { ForwardRow } from "../../types";
import Modal from "../common/Modal.vue";

const emit = defineEmits<{ close: [] }>();
const forwards = useForwardsStore();
const hosts = useHostsStore();
const ui = useUiStore();

const hostName = (id: string) => hosts.items.find((host) => host.id === id)?.name ?? "Unknown host";

function stateLabel(row: ForwardRow) {
  switch (row.state) {
    case "active":
      return `Active, ${row.connections} ${row.connections === 1 ? "connection" : "connections"}`;
    case "starting":
      return "Starting";
    case "error":
      return "Failed";
    default:
      return "Stopped";
  }
}

function toggle(row: ForwardRow) {
  forwards.toggle(row).catch(ui.fail);
}

onMounted(() => forwards.load().catch(ui.fail));
</script>

<template>
  <Modal title="Tunnels" class="modal-wide" @close="emit('close')">
    <ul v-if="forwards.items.length" class="tunnel-list">
      <li v-for="row in forwards.items" :key="row.id" class="tunnel-row" :class="row.state">
        <div class="min-w-0">
          <div class="flex items-baseline gap-2">
            <span class="truncate font-medium">{{ hostName(row.host_id) }}</span>
            <span v-if="row.name" class="truncate text-muted">{{ row.name }}</span>
          </div>
          <div class="mono-meta selectable">
            {{ row.bind_addr }}:{{ row.bind_port }} → {{ row.target_host }}:{{ row.target_port }}
          </div>
          <p v-if="row.reason" class="tunnel-error selectable">{{ row.reason }}</p>
        </div>
        <span class="tunnel-state">{{ stateLabel(row) }}</span>
        <button
          type="button"
          role="switch"
          class="switch"
          :aria-checked="forwards.running(row)"
          :aria-label="`Tunnel ${row.bind_port} to ${row.target_host}:${row.target_port}`"
          :title="forwards.running(row) ? 'Stop' : 'Start'"
          @click="toggle(row)"
        />
      </li>
    </ul>
    <p v-else class="text-muted">No tunnels yet. Add port forwarding rules in a host's settings.</p>
  </Modal>
</template>
