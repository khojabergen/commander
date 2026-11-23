<script setup lang="ts">
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { LoaderCircle, RotateCw } from "lucide-vue-next";
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { localFs } from "../../api/local";
import * as api from "../../api/sftp";
import { baseName, isWindows, joinPath } from "../../files";
import { useSessionsStore } from "../../stores/sessions";
import { useTransfersStore } from "../../stores/transfers";
import { useUiStore } from "../../stores/ui";
import type { Direction, Entry, Tab } from "../../types";
import FilePane from "./FilePane.vue";
import TransferQueue from "./TransferQueue.vue";

const props = defineProps<{ tab: Tab; active: boolean }>();
const sessions = useSessionsStore();
const transfers = useTransfersStore();
const ui = useUiStore();

const localSep = isWindows ? "\\" : "/";
const unsafeName = isWindows ? /^\.{0,2}$|[\\/]/ : /^\.{0,2}$|\//;
const localPane = ref<InstanceType<typeof FilePane>>();
const remotePane = ref<InstanceType<typeof FilePane>>();
const dropping = ref(false);
const state = computed(() => sessions.status(props.tab));
const connected = computed(() => state.value.status === "connected");
const remoteFs = computed(() => (props.tab.sessionId ? api.remoteFs(props.tab.sessionId) : null));
const items = computed(() => transfers.of(props.tab.sessionId));

function connect() {
  sessions.connect(props.tab, () => api.open(props.tab.target));
}

function transfer(direction: Direction, sources: Pick<Entry, "name" | "path">[]) {
  const id = props.tab.sessionId;
  const target = direction === "upload" ? remotePane.value?.path : localPane.value?.path;
  if (!id || !target) return;
  for (const source of sources) {
    if (direction === "download" && unsafeName.test(source.name)) {
      ui.fail(`'${source.name}' is not a valid file name on this computer`);
      continue;
    }
    const dest = joinPath(target, source.name, direction === "upload" ? "/" : localSep);
    const [local, remote] = direction === "upload" ? [source.path, dest] : [dest, source.path];
    transfers.start(id, direction, local, remote).catch(ui.fail);
  }
}

const finished = (direction: Direction) =>
  items.value.filter((item) => item.direction === direction && item.state === "done").length;
watch(
  () => finished("upload"),
  (count, before) => count > before && remotePane.value?.refresh(),
);
watch(
  () => finished("download"),
  (count, before) => count > before && localPane.value?.refresh(),
);

function overRemote({ x, y }: { x: number; y: number }) {
  const rect = remotePane.value?.root?.getBoundingClientRect();
  const [left, top] = [x / devicePixelRatio, y / devicePixelRatio];
  return !!rect && left >= rect.left && left <= rect.right && top >= rect.top && top <= rect.bottom;
}

let unlisten: (() => void) | undefined;
let unmounted = false;

onMounted(() => {
  connect();
  try {
    getCurrentWebview()
      .onDragDropEvent(({ payload }) => {
        const inside = props.active && connected.value && payload.type !== "leave" && overRemote(payload.position);
        dropping.value = inside && payload.type !== "drop";
        if (inside && payload.type === "drop")
          transfer(
            "upload",
            payload.paths.map((path) => ({ path, name: baseName(path) })),
          );
      })
      .then((stop) => (unmounted ? stop() : (unlisten = stop)), ui.fail);
  } catch {}
});

onBeforeUnmount(() => {
  unmounted = true;
  unlisten?.();
});
</script>

<template>
  <div v-show="active" class="sftp-view">
    <div class="sftp-panes">
      <FilePane
        ref="localPane"
        title="Local"
        :fs="localFs"
        :sep="localSep"
        :ready="true"
        :remote="false"
        @transfer="transfer('upload', $event)"
      />
      <FilePane
        ref="remotePane"
        :title="tab.title"
        :fs="remoteFs"
        sep="/"
        :ready="connected"
        remote
        :dropping="dropping"
        @transfer="transfer('download', $event)"
      />
    </div>
    <TransferQueue :sftp-id="tab.sessionId" :items="items" />

    <div v-if="state.status === 'connecting'" class="terminal-notice sftp-notice" role="status">
      <LoaderCircle :size="15" class="animate-spin text-accent" />
      Connecting to {{ tab.title }}
    </div>
    <div v-else-if="state.status === 'closed'" class="terminal-notice sftp-notice" role="status">
      <span class="min-w-0 flex-1 break-words">{{ state.reason ?? "Connection closed" }}</span>
      <button class="btn btn-primary" @click="connect">
        <RotateCw :size="14" />
        Reconnect
      </button>
    </div>
  </div>
</template>
