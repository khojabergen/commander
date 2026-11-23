<script setup lang="ts">
import { ask } from "@tauri-apps/plugin-dialog";
import { Monitor, Server } from "lucide-vue-next";
import { computed, reactive, ref } from "vue";
import { useDatabasesStore } from "../../stores/databases";
import { useHostsStore } from "../../stores/hosts";
import { useUiStore } from "../../stores/ui";
import type { DbConnection, DbConnectionInput } from "../../types";
import ColorPicker from "../common/ColorPicker.vue";
import Modal from "../common/Modal.vue";

const props = defineProps<{ connection: DbConnection | null; draft?: Partial<DbConnectionInput> }>();
const emit = defineEmits<{ close: [] }>();

const databases = useDatabasesStore();
const hosts = useHostsStore();
const ui = useUiStore();

const source = props.connection ?? props.draft ?? {};
const form = reactive<DbConnectionInput>({
  name: source.name ?? hosts.items.find((host) => host.id === source.host_id)?.name ?? "",
  engine: source.engine ?? "mysql",
  via: source.via ?? "ssh",
  host_id: source.host_id ?? null,
  endpoint: source.endpoint ?? "",
  username: source.username ?? "",
  database: source.database ?? "",
  color: source.color ?? null,
});
const port = computed(() => (form.engine === "postgres" ? 5432 : 3306));
const savedId = ref(props.connection?.id ?? null);
const password = ref("");
const forgetPassword = ref(false);
const error = ref("");
const busy = ref(false);

async function save() {
  busy.value = true;
  error.value = "";
  try {
    const saved = await databases.save(savedId.value, { ...form, host_id: form.via === "ssh" ? form.host_id : null });
    savedId.value = saved.id;
    if (!forgetPassword.value && password.value) await databases.setPassword(saved.id, password.value);
    else if (saved.has_password && forgetPassword.value) await databases.clearPassword(saved.id);
    emit("close");
  } catch (e) {
    error.value = String(e);
  } finally {
    busy.value = false;
  }
}

async function remove() {
  const connection = props.connection;
  if (!connection || !(await ask(`Delete ${connection.name}?`, { title: "Delete connection", kind: "warning" })))
    return;
  try {
    await databases.remove(connection.id);
    emit("close");
  } catch (e) {
    ui.fail(e);
  }
}
</script>

<template>
  <Modal :title="connection ? 'Edit database connection' : 'New database connection'" class="modal-wide" @close="emit('close')">
    <form class="flex flex-col gap-4" @submit.prevent="save">
      <label class="field">
        <span>Label</span>
        <input v-model="form.name" class="input" placeholder="shop on web-1" required autofocus />
      </label>

      <div class="field">
        <span>Engine</span>
        <div class="segmented self-start" role="radiogroup" aria-label="Engine">
          <button type="button" role="radio" :aria-checked="form.engine === 'mysql'" @click="form.engine = 'mysql'">
            MySQL / MariaDB
          </button>
          <button type="button" role="radio" :aria-checked="form.engine === 'postgres'" @click="form.engine = 'postgres'">
            PostgreSQL
          </button>
        </div>
      </div>

      <div class="field">
        <span>Connect</span>
        <div class="segmented self-start" role="radiogroup" aria-label="Connect">
          <button type="button" role="radio" :aria-checked="form.via === 'ssh'" @click="form.via = 'ssh'">
            <Server :size="14" />
            Through an SSH host
          </button>
          <button type="button" role="radio" :aria-checked="form.via === 'direct'" @click="form.via = 'direct'">
            <Monitor :size="14" />
            Direct
          </button>
        </div>
      </div>

      <label v-if="form.via === 'ssh'" class="field">
        <span>SSH host</span>
        <select v-model="form.host_id" class="input" required>
          <option :value="null" disabled>Choose a host</option>
          <option v-for="host in hosts.items" :key="host.id" :value="host.id">{{ host.name }}</option>
        </select>
      </label>

      <label class="field">
        <span>Endpoint</span>
        <input
          v-model="form.endpoint"
          class="input font-mono"
          :placeholder="
            form.via === 'ssh' && form.engine === 'mysql' ? 'auto: 127.0.0.1:3306, then socket' : `127.0.0.1:${port}`
          "
          autocomplete="off"
        />
        <small v-if="form.via === 'ssh'" class="text-xs text-muted">
          {{
            form.engine === "mysql"
              ? "As the server sees it: host:port, or a socket path such as /run/mysqld/mysqld.sock."
              : "As the server sees it: host:port."
          }}
        </small>
      </label>

      <label class="field">
        <span>User</span>
        <input
          v-model="form.username"
          class="input font-mono"
          :placeholder="form.engine === 'postgres' ? 'postgres' : 'root'"
          autocomplete="off"
          required
        />
      </label>

      <label v-if="form.engine === 'postgres'" class="field">
        <span>Database to log in to</span>
        <input v-model="form.database" class="input font-mono" placeholder="postgres" autocomplete="off" />
      </label>

      <div class="field">
        <label class="field">
          <span>Password</span>
          <input
            v-model="password"
            class="input"
            type="password"
            autocomplete="new-password"
            :disabled="forgetPassword"
            :placeholder="connection?.has_password ? (forgetPassword ? 'Will be removed' : 'Saved, type to replace') : 'No password'"
          />
        </label>
        <button
          v-if="connection?.has_password"
          type="button"
          class="self-start text-xs text-muted hover:text-fg"
          @click="forgetPassword = !forgetPassword"
        >
          {{ forgetPassword ? "Keep saved password" : "Remove saved password" }}
        </button>
      </div>

      <div class="field">
        <span>Color</span>
        <ColorPicker v-model="form.color" />
      </div>

      <p v-if="error" class="form-error" role="alert">{{ error }}</p>

      <footer class="mt-2 flex items-center gap-2">
        <button v-if="connection" type="button" class="btn btn-danger" @click="remove">Delete</button>
        <button type="button" class="btn ml-auto" @click="emit('close')">Cancel</button>
        <button type="submit" class="btn btn-primary" :disabled="busy">Save</button>
      </footer>
    </form>
  </Modal>
</template>
