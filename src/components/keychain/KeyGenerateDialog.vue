<script setup lang="ts">
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { Check, Copy } from "lucide-vue-next";
import { computed, ref } from "vue";
import { useKeysStore } from "../../stores/keys";
import type { KeyKind, SshKey } from "../../types";
import Modal from "../common/Modal.vue";

const emit = defineEmits<{ close: [] }>();
const keys = useKeysStore();

const name = ref("");
const kind = ref<KeyKind>("ed25519");
const passphrase = ref("");
const confirm = ref("");
const created = ref<SshKey | null>(null);
const copied = ref(false);
const error = ref("");
const busy = ref(false);

const mismatch = computed(() => !!passphrase.value && !!confirm.value && passphrase.value !== confirm.value);
const ready = computed(() => name.value.trim() && (!passphrase.value || passphrase.value === confirm.value) && !busy.value);

async function submit() {
  busy.value = true;
  error.value = "";
  try {
    created.value = await keys.generate(name.value, kind.value, passphrase.value || null);
  } catch (e) {
    error.value = String(e);
  } finally {
    busy.value = false;
  }
}

async function copy() {
  if (!created.value) return;
  try {
    await writeText(created.value.public_key);
    copied.value = true;
    window.setTimeout(() => (copied.value = false), 1500);
  } catch (e) {
    error.value = String(e);
  }
}
</script>

<template>
  <Modal :title="created ? 'Key generated' : 'Generate key'" @close="emit('close')">
    <div v-if="created" class="flex flex-col gap-4">
      <div class="field">
        <span>Public key of {{ created.name }}</span>
        <p class="public-key">{{ created.public_key }}</p>
        <small class="text-xs text-muted">Add this line to ~/.ssh/authorized_keys on the server.</small>
      </div>
      <p v-if="error" class="form-error" role="alert">{{ error }}</p>
      <footer class="mt-2 flex justify-end gap-2">
        <button type="button" class="btn" @click="copy">
          <Check v-if="copied" :size="14" class="text-accent" />
          <Copy v-else :size="14" />
          {{ copied ? "Copied" : "Copy" }}
        </button>
        <button type="button" class="btn btn-primary" @click="emit('close')">Done</button>
      </footer>
    </div>

    <form v-else class="flex flex-col gap-4" @submit.prevent="submit">
      <label class="field">
        <span>Name</span>
        <input v-model="name" class="input font-mono" placeholder="Work laptop" required autofocus />
      </label>
      <div class="field">
        <span>Type</span>
        <div class="segmented self-start" role="radiogroup" aria-label="Type">
          <button type="button" role="radio" :aria-checked="kind === 'ed25519'" @click="kind = 'ed25519'">
            Ed25519
          </button>
          <button type="button" role="radio" :aria-checked="kind === 'rsa'" @click="kind = 'rsa'">
            RSA 4096
          </button>
        </div>
      </div>
      <label class="field">
        <span>Passphrase</span>
        <input
          v-model="passphrase"
          class="input"
          type="password"
          autocomplete="new-password"
          placeholder="Optional, saved with the key"
        />
      </label>
      <label v-if="passphrase" class="field">
        <span>Confirm passphrase</span>
        <input v-model="confirm" class="input" type="password" autocomplete="new-password" required />
      </label>

      <p v-if="mismatch" class="form-error" role="alert">The passphrases do not match.</p>
      <p v-if="error" class="form-error" role="alert">{{ error }}</p>

      <footer class="mt-2 flex justify-end gap-2">
        <button type="button" class="btn" @click="emit('close')">Cancel</button>
        <button type="submit" class="btn btn-primary" :disabled="!ready">
          {{ busy ? "Generating" : "Generate" }}
        </button>
      </footer>
    </form>
  </Modal>
</template>
