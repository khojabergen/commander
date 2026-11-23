<script setup lang="ts">
import { computed, ref } from "vue";
import { quit, startFresh } from "../../api/vault";
import mark from "../../assets/mark.svg";
import { isMac } from "../../shortcuts";

const emit = defineEmits<{ unlocked: [] }>();
const word = "RESET";
const keychain = isMac
  ? "the macOS Keychain"
  : navigator.userAgent.includes("Windows")
    ? "Windows Credential Manager"
    : "the system keyring";
const typed = ref("");
const busy = ref(false);
const error = ref<string | null>(null);
const confirmed = computed(() => typed.value.trim() === word);

async function reset() {
  if (!confirmed.value || busy.value) return;
  busy.value = true;
  error.value = null;
  try {
    await startFresh(typed.value);
    emit("unlocked");
  } catch (e) {
    error.value = String(e);
  } finally {
    busy.value = false;
  }
}

function leave() {
  quit().catch((e) => (error.value = String(e)));
}
</script>

<template>
  <main class="recovery">
    <form class="recovery-panel" aria-labelledby="recovery-title" @submit.prevent="reset">
      <img :src="mark" alt="" class="recovery-mark" />
      <h1 id="recovery-title">Vault key not found</h1>
      <p>
        Commander keeps the key that encrypts your saved passwords and private keys in {{ keychain }}. That entry is
        gone, so the secrets in this database can no longer be decrypted. This happens after reinstalling the system,
        resetting the user profile, or deleting the entry by hand.
      </p>
      <p>
        If you can restore the entry (service <code>commander</code>, account <code>vault-data-key</code>), quit now,
        restore it and open Commander again.
      </p>
      <p>
        Start fresh deletes every saved password, private key and passphrase and creates a new key. Hosts, groups,
        tunnels, snippets and known host keys stay.
      </p>
      <label class="field">
        <span>Type {{ word }} to confirm</span>
        <input v-model="typed" class="input font-mono" autocomplete="off" spellcheck="false" autofocus />
      </label>
      <p v-if="error" class="form-error" role="alert">{{ error }}</p>
      <footer>
        <button type="button" class="btn" @click="leave">Quit</button>
        <button type="submit" class="btn btn-danger" :disabled="!confirmed || busy">Start fresh</button>
      </footer>
    </form>
  </main>
</template>
