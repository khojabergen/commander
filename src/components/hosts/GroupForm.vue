<script setup lang="ts">
import { ask } from "@tauri-apps/plugin-dialog";
import { ref } from "vue";
import { useGroupsStore } from "../../stores/groups";
import type { Group } from "../../types";
import ColorPicker from "../common/ColorPicker.vue";
import Modal from "../common/Modal.vue";

const props = defineProps<{ group: Group | null }>();
const emit = defineEmits<{ close: [] }>();

const groups = useGroupsStore();
const name = ref(props.group?.name ?? "");
const color = ref(props.group?.color ?? null);
const error = ref("");

async function save() {
  error.value = "";
  try {
    await groups.save(props.group?.id ?? null, name.value, color.value);
    emit("close");
  } catch (e) {
    error.value = String(e);
  }
}

async function remove() {
  const group = props.group;
  const message = `Delete ${group?.name}? Its hosts stay, without a group.`;
  if (!group || !(await ask(message, { title: "Delete group", kind: "warning" }))) return;
  try {
    await groups.remove(group.id);
    emit("close");
  } catch (e) {
    error.value = String(e);
  }
}
</script>

<template>
  <Modal :title="group ? 'Edit group' : 'New group'" @close="emit('close')">
    <form class="flex flex-col gap-4" @submit.prevent="save">
      <label class="field">
        <span>Name</span>
        <input v-model="name" class="input" placeholder="Production" required autofocus />
      </label>
      <div class="field">
        <span>Color</span>
        <ColorPicker v-model="color" />
      </div>
      <p v-if="error" class="form-error" role="alert">{{ error }}</p>
      <footer class="mt-2 flex items-center gap-2">
        <button v-if="group" type="button" class="btn btn-danger" @click="remove">Delete</button>
        <button type="button" class="btn ml-auto" @click="emit('close')">Cancel</button>
        <button type="submit" class="btn btn-primary">Save</button>
      </footer>
    </form>
  </Modal>
</template>
