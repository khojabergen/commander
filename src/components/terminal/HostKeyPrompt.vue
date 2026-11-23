<script setup lang="ts">
import { computed } from "vue";
import { useSessionsStore } from "../../stores/sessions";
import { useUiStore } from "../../stores/ui";
import type { HostKeyRequest } from "../../types";
import Modal from "../common/Modal.vue";

const props = defineProps<{ request: HostKeyRequest }>();
const sessions = useSessionsStore();
const ui = useUiStore();

const mismatch = computed(() => props.request.kind === "mismatch");
const endpoint = computed(() => `${props.request.host}:${props.request.port}`);
const context = computed(() => sessions.contextOf(props.request));

function answer(accept: boolean, remember: boolean) {
  sessions.answerHostKey(props.request, accept, remember).catch(ui.fail);
}
</script>

<template>
  <Modal :title="mismatch ? 'Host key changed' : 'Unknown host'" @close="answer(false, false)">
    <div class="flex flex-col gap-4">
      <p v-if="context" class="text-muted">{{ context }}</p>
      <p v-if="mismatch" class="form-error">
        The key presented by {{ endpoint }} differs from the one you saved. Someone may be intercepting the
        connection, or the server was reinstalled. Replace the stored key only if you expected this change.
      </p>
      <p v-else class="text-muted">
        The authenticity of <span class="font-mono text-fg">{{ endpoint }}</span> can't be established. Compare the
        fingerprint with the one the server admin gave you.
      </p>
      <dl class="fingerprints">
        <template v-if="mismatch">
          <dt>Stored fingerprint</dt>
          <dd class="selectable">{{ request.stored_fingerprint }}</dd>
        </template>
        <dt>{{ mismatch ? "New fingerprint" : "Fingerprint" }} ({{ request.key_type }})</dt>
        <dd class="selectable">{{ request.fingerprint }}</dd>
      </dl>
      <footer class="mt-2 flex justify-end gap-2">
        <button type="button" class="btn" @click="answer(false, false)">Cancel</button>
        <button v-if="mismatch" type="button" class="btn btn-danger" @click="answer(true, true)">
          Replace stored key
        </button>
        <template v-else>
          <button type="button" class="btn" @click="answer(true, false)">Accept once</button>
          <button type="button" class="btn btn-primary" @click="answer(true, true)">Accept and remember</button>
        </template>
      </footer>
    </div>
  </Modal>
</template>
