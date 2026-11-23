<script setup lang="ts">
import { computed } from "vue";
import type { ColumnDef } from "../../types";

defineProps<{ disabled?: boolean; postgres?: boolean }>();
const column = defineModel<ColumnDef>({ required: true });

const timed = computed(() => /^(timestamp|datetime)/i.test(column.value.column_type.trim()));

function toggleDefault() {
  column.value.default = column.value.default === null ? "" : null;
}
</script>

<template>
  <fieldset class="db-column-form" :disabled="disabled">
    <label class="field">
      <span>Name</span>
      <input v-model="column.name" class="input font-mono" autocomplete="off" spellcheck="false" required />
    </label>
    <label class="field">
      <span>Type</span>
      <input
        v-model="column.column_type"
        class="input font-mono"
        placeholder="varchar(255)"
        autocomplete="off"
        spellcheck="false"
        required
      />
    </label>
    <div class="field">
      <span>Default</span>
      <div class="flex items-center gap-2">
        <input type="checkbox" aria-label="Has a default" :checked="column.default !== null" @change="toggleDefault" />
        <input
          v-model="column.default"
          class="input font-mono"
          aria-label="Default value"
          :placeholder="column.default === null ? 'none' : 'a value, NULL or CURRENT_TIMESTAMP'"
          :disabled="column.default === null"
          autocomplete="off"
          spellcheck="false"
        />
      </div>
    </div>
    <label v-if="!postgres" class="field">
      <span>Collation</span>
      <input
        v-model="column.collation"
        class="input font-mono"
        placeholder="the table's"
        autocomplete="off"
        spellcheck="false"
      />
    </label>
    <label class="field db-column-wide">
      <span>Comment</span>
      <input v-model="column.comment" class="input" autocomplete="off" />
    </label>
    <div class="db-column-wide flex flex-wrap items-center gap-x-5 gap-y-2">
      <label class="flex items-center gap-1.5"><input v-model="column.nullable" type="checkbox" /> Null</label>
      <label class="flex items-center gap-1.5"><input v-model="column.auto_increment" type="checkbox" /> Auto increment</label>
      <label v-if="!postgres && (timed || column.on_update_current_timestamp)" class="flex items-center gap-1.5">
        <input v-model="column.on_update_current_timestamp" type="checkbox" /> On update CURRENT_TIMESTAMP
      </label>
    </div>
  </fieldset>
</template>
