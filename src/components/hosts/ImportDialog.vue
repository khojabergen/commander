<script setup lang="ts">
import { computed, onMounted, ref } from "vue";
import * as api from "../../api/import";
import { useGroupsStore } from "../../stores/groups";
import { useHostsStore } from "../../stores/hosts";
import { useKeysStore } from "../../stores/keys";
import type { ImportOutcome, ImportPreview } from "../../types";
import Modal from "../common/Modal.vue";

const props = defineProps<{ groupId: string | null }>();
const emit = defineEmits<{ close: [] }>();

const hosts = useHostsStore();
const groups = useGroupsStore();
const keys = useKeysStore();

const entries = ref<ImportPreview[] | null>(null);
const selected = ref<string[]>([]);
const groupId = ref(props.groupId);
const outcome = ref<ImportOutcome | null>(null);
const error = ref("");
const busy = ref(false);

const importable = computed(() => entries.value?.filter((entry) => !entry.exists) ?? []);

onMounted(async () => {
  try {
    entries.value = await api.preview();
    selected.value = importable.value.map((entry) => entry.alias);
  } catch (e) {
    error.value = String(e);
  }
});

const target = (entry: ImportPreview) => `${entry.user ? `${entry.user}@` : ""}${entry.host_name}:${entry.port}`;

function keyStatus(entry: ImportPreview) {
  if (!entry.identity_file) return "Password";
  return entry.key_found ? "Key" : "Key not found";
}

async function submit() {
  busy.value = true;
  error.value = "";
  try {
    outcome.value = await api.apply(selected.value, groupId.value);
    await Promise.all([hosts.load(), keys.load()]);
  } catch (e) {
    error.value = String(e);
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <Modal title="Import from ~/.ssh/config" class="modal-wide" @close="emit('close')">
    <div v-if="outcome" class="flex flex-col gap-3">
      <p>Created {{ outcome.created.length }} {{ outcome.created.length === 1 ? "host" : "hosts" }}.</p>
      <p v-if="outcome.created.length" class="font-mono selectable">{{ outcome.created.join(", ") }}</p>
      <p v-if="outcome.skipped.length" class="text-muted">
        Skipped, a host with that name exists: <span class="font-mono">{{ outcome.skipped.join(", ") }}</span>
      </p>
      <ul v-if="outcome.notes.length" class="import-notes selectable">
        <li v-for="note in outcome.notes" :key="note">{{ note }}</li>
      </ul>
      <footer class="mt-2 flex justify-end">
        <button type="button" class="btn btn-primary" @click="emit('close')">Done</button>
      </footer>
    </div>

    <form v-else class="flex flex-col gap-4" @submit.prevent="submit">
      <p v-if="!entries && !error" class="text-muted">Reading ~/.ssh/config</p>
      <p v-else-if="entries && !entries.length" class="text-muted">
        No hosts to import. Entries with * or ? patterns are skipped.
      </p>
      <ul v-if="entries?.length" class="import-list">
        <li v-for="entry in entries" :key="entry.alias">
          <label
            class="import-row"
            :class="{ disabled: entry.exists }"
            :title="entry.exists ? 'A host with this name exists' : entry.identity_file ?? undefined"
          >
            <input v-model="selected" type="checkbox" :value="entry.alias" :disabled="entry.exists" />
            <span class="flex min-w-0 items-center gap-1.5">
              <span class="truncate font-medium">{{ entry.alias }}</span>
              <span v-if="entry.exists" class="text-xs text-muted">exists</span>
            </span>
            <span class="mono-meta">{{ target(entry) }}</span>
            <span class="import-flag" :class="{ missing: entry.identity_file && !entry.key_found }">
              {{ keyStatus(entry) }}
            </span>
            <span class="mono-meta">{{ entry.proxy_jump ? `via ${entry.proxy_jump}` : "" }}</span>
          </label>
        </li>
      </ul>

      <label v-if="entries?.length" class="field">
        <span>Group</span>
        <select v-model="groupId" class="input">
          <option :value="null">No group</option>
          <option v-for="group in groups.items" :key="group.id" :value="group.id">{{ group.name }}</option>
        </select>
      </label>

      <p v-if="error" class="form-error" role="alert">{{ error }}</p>

      <footer class="mt-2 flex justify-end gap-2">
        <button type="button" class="btn" @click="emit('close')">Cancel</button>
        <button type="submit" class="btn btn-primary" :disabled="!selected.length || busy">
          {{ busy ? "Importing" : `Import ${selected.length || ""}`.trim() }}
        </button>
      </footer>
    </form>
  </Modal>
</template>
