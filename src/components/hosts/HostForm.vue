<script setup lang="ts">
import { ask } from "@tauri-apps/plugin-dialog";
import { KeyRound, Lock, Plus, Trash2 } from "lucide-vue-next";
import { computed, onMounted, reactive, ref } from "vue";
import * as forwardsApi from "../../api/forwards";
import { useForwardsStore } from "../../stores/forwards";
import { useGroupsStore } from "../../stores/groups";
import { useHostsStore } from "../../stores/hosts";
import { useKeysStore } from "../../stores/keys";
import { useUiStore } from "../../stores/ui";
import type { ForwardInput, Host, HostInput } from "../../types";
import ColorPicker from "../common/ColorPicker.vue";
import Modal from "../common/Modal.vue";

const props = defineProps<{ host: Host | null; groupId: string | null }>();
const emit = defineEmits<{ close: [] }>();

const hosts = useHostsStore();
const groups = useGroupsStore();
const keys = useKeysStore();
const forwards = useForwardsStore();
const ui = useUiStore();

interface RuleDraft {
  key: number;
  id: string | null;
  name: string;
  bind_addr: string;
  bind_port: number | "";
  target_host: string;
  target_port: number | "";
  auto_start: boolean;
}

const form = reactive<HostInput>({
  name: props.host?.name ?? "",
  address: props.host?.address ?? "",
  port: props.host?.port ?? 22,
  username: props.host?.username ?? "",
  auth_kind: props.host?.auth_kind ?? "password",
  key_id: props.host?.key_id ?? null,
  group_id: props.host ? props.host.group_id : props.groupId,
  color: props.host?.color ?? null,
  jump_host_id: props.host?.jump_host_id ?? null,
});
const savedId = ref(props.host?.id ?? null);
const password = ref("");
const forgetPassword = ref(false);
const error = ref("");
const busy = ref(false);
const rules = ref<RuleDraft[]>([]);
const savedRules = new Map<string, string>();
let lastKey = 0;

const jumpHosts = computed(() => hosts.items.filter((item) => item.id !== savedId.value && !item.jump_host_id));

const inputOf = (rule: RuleDraft): ForwardInput => ({
  name: rule.name,
  bind_addr: rule.bind_addr,
  bind_port: Number(rule.bind_port),
  target_host: rule.target_host,
  target_port: Number(rule.target_port),
  auto_start: rule.auto_start,
});

onMounted(async () => {
  if (!props.host) return;
  try {
    for (const rule of await forwardsApi.list(props.host.id)) {
      const draft = { ...rule, key: ++lastKey };
      savedRules.set(rule.id, JSON.stringify(inputOf(draft)));
      rules.value.push(draft);
    }
  } catch (e) {
    error.value = String(e);
  }
});

function addRule() {
  rules.value.push({
    key: ++lastKey,
    id: null,
    name: "",
    bind_addr: "127.0.0.1",
    bind_port: "",
    target_host: "localhost",
    target_port: "",
    auto_start: false,
  });
}

function removeRule(rule: RuleDraft) {
  rules.value = rules.value.filter((item) => item !== rule);
}

async function saveRules(hostId: string) {
  const kept = new Set(rules.value.map((rule) => rule.id));
  for (const id of [...savedRules.keys()].filter((id) => !kept.has(id))) {
    await forwardsApi.remove(id);
    savedRules.delete(id);
  }
  for (const rule of rules.value) {
    const input = inputOf(rule);
    const json = JSON.stringify(input);
    if (rule.id && savedRules.get(rule.id) === json) continue;
    if (rule.id) await forwardsApi.update(rule.id, input);
    else rule.id = (await forwardsApi.create(hostId, input)).id;
    savedRules.set(rule.id, json);
  }
}

async function save() {
  busy.value = true;
  error.value = "";
  try {
    const usesKey = form.auth_kind === "key";
    const host = await hosts.save(savedId.value, { ...form, key_id: usesKey ? form.key_id : null });
    savedId.value = host.id;
    if (!usesKey && !forgetPassword.value && password.value) {
      await hosts.setPassword(host.id, password.value);
    } else if (host.has_password && (usesKey || forgetPassword.value)) {
      await hosts.clearPassword(host.id);
    }
    await saveRules(host.id);
    emit("close");
  } catch (e) {
    error.value = String(e);
  } finally {
    busy.value = false;
    forwards.load().catch(ui.fail);
  }
}

async function remove() {
  const host = props.host;
  if (!host || !(await ask(`Delete ${host.name}?`, { title: "Delete host", kind: "warning" }))) return;
  try {
    await hosts.remove(host.id);
    await forwards.load();
    emit("close");
  } catch (e) {
    ui.fail(e);
  }
}
</script>

<template>
  <Modal :title="host ? 'Edit host' : 'New host'" class="modal-wide" @close="emit('close')">
    <form class="flex flex-col gap-4" @submit.prevent="save">
      <label class="field">
        <span>Label</span>
        <input v-model="form.name" class="input" placeholder="Same as address" autofocus />
      </label>
      <label class="field">
        <span>Address</span>
        <input v-model="form.address" class="input font-mono" placeholder="example.com or 10.0.0.5" required />
      </label>
      <label class="field">
        <span>Port</span>
        <input v-model.number="form.port" class="input w-28 font-mono" type="number" min="1" max="65535" required />
      </label>
      <label class="field">
        <span>Username</span>
        <input v-model="form.username" class="input font-mono" placeholder="root" autocomplete="off" />
      </label>
      <label class="field">
        <span>Group</span>
        <select v-model="form.group_id" class="input">
          <option :value="null">No group</option>
          <option v-for="group in groups.items" :key="group.id" :value="group.id">{{ group.name }}</option>
        </select>
      </label>
      <label class="field">
        <span>Jump host</span>
        <select v-model="form.jump_host_id" class="input">
          <option :value="null">None, connect directly</option>
          <option v-for="item in jumpHosts" :key="item.id" :value="item.id">{{ item.name }}</option>
        </select>
      </label>

      <div class="field">
        <span>Authentication</span>
        <div class="segmented self-start" role="radiogroup" aria-label="Authentication">
          <button
            type="button"
            role="radio"
            :aria-checked="form.auth_kind === 'password'"
            @click="form.auth_kind = 'password'"
          >
            <Lock :size="14" />
            Password
          </button>
          <button type="button" role="radio" :aria-checked="form.auth_kind === 'key'" @click="form.auth_kind = 'key'">
            <KeyRound :size="14" />
            Key
          </button>
        </div>
      </div>

      <div v-if="form.auth_kind === 'password'" class="field">
        <label class="field">
          <span>Password</span>
          <input
            v-model="password"
            class="input"
            type="password"
            autocomplete="new-password"
            :disabled="forgetPassword"
            :placeholder="host?.has_password ? (forgetPassword ? 'Will be removed' : 'Saved, type to replace') : 'Ask when connecting'"
          />
        </label>
        <button
          v-if="host?.has_password"
          type="button"
          class="self-start text-xs text-muted hover:text-fg"
          @click="forgetPassword = !forgetPassword"
        >
          {{ forgetPassword ? "Keep saved password" : "Remove saved password" }}
        </button>
      </div>
      <label v-else class="field">
        <span>Key</span>
        <select v-model="form.key_id" class="input" required>
          <option :value="null" disabled>Choose a key</option>
          <option v-for="key in keys.items" :key="key.id" :value="key.id">{{ key.name }} ({{ key.kind }})</option>
        </select>
        <small v-if="!keys.items.length" class="text-xs text-muted">No keys yet. Import one in Keychain first.</small>
      </label>

      <div class="field">
        <span>Color</span>
        <ColorPicker v-model="form.color" />
      </div>

      <div class="field">
        <span>Port forwarding</span>
        <div v-if="rules.length" class="forward-rules">
          <div class="forward-grid forward-head" aria-hidden="true">
            <span>Name</span>
            <span>Bind address</span>
            <span>Local port</span>
            <span>Remote host</span>
            <span>Remote port</span>
            <span title="Start when a session to this host connects">Auto</span>
          </div>
          <div v-for="rule in rules" :key="rule.key" class="forward-grid">
            <input v-model="rule.name" class="input" placeholder="Optional" aria-label="Name" />
            <input v-model="rule.bind_addr" class="input font-mono" aria-label="Bind address" required />
            <input
              v-model.number="rule.bind_port"
              class="input font-mono"
              type="number"
              min="1"
              max="65535"
              placeholder="5432"
              aria-label="Local port"
              required
            />
            <input
              v-model="rule.target_host"
              class="input font-mono"
              aria-label="Remote host, as the server sees it"
              required
            />
            <input
              v-model.number="rule.target_port"
              class="input font-mono"
              type="number"
              min="1"
              max="65535"
              placeholder="5432"
              aria-label="Remote port"
              required
            />
            <input
              v-model="rule.auto_start"
              type="checkbox"
              class="justify-self-center"
              aria-label="Start when a session to this host connects"
              title="Start when a session to this host connects"
            />
            <button
              type="button"
              class="icon-btn danger"
              aria-label="Delete rule"
              title="Delete rule"
              @click="removeRule(rule)"
            >
              <Trash2 :size="14" />
            </button>
          </div>
        </div>
        <small v-else class="text-xs text-muted">
          Reach a port on the server, or a machine behind it, through a port on this computer.
        </small>
        <button type="button" class="btn btn-sm self-start" @click="addRule">
          <Plus :size="14" />
          Add rule
        </button>
      </div>

      <p v-if="error" class="form-error" role="alert">{{ error }}</p>

      <footer class="mt-2 flex items-center gap-2">
        <button v-if="host" type="button" class="btn btn-danger" @click="remove">Delete</button>
        <button type="button" class="btn ml-auto" @click="emit('close')">Cancel</button>
        <button type="submit" class="btn btn-primary" :disabled="busy">Save</button>
      </footer>
    </form>
  </Modal>
</template>
