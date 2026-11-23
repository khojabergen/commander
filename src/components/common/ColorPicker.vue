<script setup lang="ts">
import { X } from "lucide-vue-next";

const model = defineModel<string | null>({ required: true });
const colors = ["#d9534f", "#d9822b", "#e0a93b", "#8fb36a", "#7fb8b0", "#b48ead", "#d48aa0"];
</script>

<template>
  <div class="flex flex-wrap gap-2">
    <button
      type="button"
      class="swatch none"
      aria-label="No color"
      :aria-pressed="model === null"
      @click="model = null"
    >
      <X :size="12" />
    </button>
    <button
      v-for="color in colors"
      :key="color"
      type="button"
      class="swatch"
      :style="{ background: color }"
      :aria-label="color"
      :aria-pressed="model === color"
      @click="model = color"
    />
  </div>
</template>
