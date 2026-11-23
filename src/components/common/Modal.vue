<script setup lang="ts">
import { X } from "lucide-vue-next";
import { onMounted, ref } from "vue";

defineProps<{ title: string }>();
const emit = defineEmits<{ close: [] }>();
const dialog = ref<HTMLDialogElement>();

onMounted(() => dialog.value?.showModal());
</script>

<template>
  <dialog ref="dialog" class="modal" @cancel.prevent="emit('close')">
    <header class="-mt-1 -mr-2 mb-4 flex items-center justify-between">
      <h2>{{ title }}</h2>
      <button type="button" class="icon-btn" aria-label="Close" title="Close" @click="emit('close')">
        <X :size="16" />
      </button>
    </header>
    <slot />
  </dialog>
</template>
