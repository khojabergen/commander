<script setup lang="ts">
import { Pencil, Search } from "lucide-vue-next";
import { computed, ref } from "vue";
import { useDatabasesStore } from "../../stores/databases";
import { useGroupsStore } from "../../stores/groups";
import { useHostsStore } from "../../stores/hosts";
import { keys } from "../../shortcuts";
import { useSessionsStore } from "../../stores/sessions";
import { useUiStore } from "../../stores/ui";
import type { Group, Host } from "../../types";
import GroupForm from "./GroupForm.vue";
import HostCard from "./HostCard.vue";
import HostForm from "./HostForm.vue";
import ImportDialog from "./ImportDialog.vue";

const hosts = useHostsStore();
const groups = useGroupsStore();
const sessions = useSessionsStore();
const databases = useDatabasesStore();
const ui = useUiStore();

const query = ref("");
const groupId = ref<string | null>(null);
const editingHost = ref<Host | "new" | null>(null);
const editingGroup = ref<Group | "new" | null>(null);
const importing = ref(false);

const activeGroup = computed(() => groups.items.find((group) => group.id === groupId.value) ?? null);

const visible = computed(() => {
  const needle = query.value.trim().toLowerCase();
  return hosts.items.filter(
    (host) =>
      (!activeGroup.value || host.group_id === activeGroup.value.id) &&
      [host.name, host.address, host.username].some((field) => field.toLowerCase().includes(needle)),
  );
});

const countIn = (id: string) => hosts.items.filter((host) => host.group_id === id).length;
const groupName = (id: string | null) => groups.items.find((group) => group.id === id)?.name;

function openDatabase(host: Host) {
  const saved = databases.items.find((item) => item.host_id === host.id);
  if (saved) return sessions.open(saved.id, saved.name, saved.color, "database");
  ui.dbDraft = { via: "ssh", host_id: host.id };
  ui.view = "databases";
}
</script>

<template>
  <section class="flex min-h-0 flex-1 flex-col">
    <header class="view-header">
      <h1>Hosts</h1>
      <label class="search">
        <Search :size="15" />
        <input v-model="query" type="search" placeholder="Search hosts" aria-label="Search hosts" />
      </label>
      <button class="btn btn-primary ml-auto" @click="editingHost = 'new'">
        New host
      </button>
      <button class="btn" @click="editingGroup = 'new'">
        New group
      </button>
      <button class="btn" title="Import hosts from ~/.ssh/config" @click="importing = true">
        Import
      </button>
    </header>

    <div v-if="groups.items.length" class="filters">
      <button class="chip" :class="{ active: !activeGroup }" @click="groupId = null">
        All
        <span class="count">{{ hosts.items.length }}</span>
      </button>
      <button
        v-for="group in groups.items"
        :key="group.id"
        class="chip"
        :class="{ active: activeGroup?.id === group.id }"
        @click="groupId = group.id"
      >
        {{ group.name }}
        <span class="count">{{ countIn(group.id) }}</span>
      </button>
      <button
        v-if="activeGroup"
        class="icon-btn self-center"
        aria-label="Edit group"
        title="Edit group"
        @click="editingGroup = activeGroup"
      >
        <Pencil :size="14" />
      </button>
    </div>

    <div v-if="visible.length" class="table-head hosts-table">
      <span>Name</span>
      <span>Address</span>
      <span>Group</span>
      <span class="text-right">Last connected</span>
    </div>
    <div class="hosts-table flex min-h-0 flex-1 flex-col overflow-y-auto">
      <template v-if="visible.length">
        <HostCard
          v-for="host in visible"
          :key="host.id"
          :host="host"
          :group="groupName(host.group_id)"
          @connect="sessions.open(host.id, host.name, host.color)"
          @sftp="sessions.open(host.id, host.name, host.color, 'sftp')"
          @database="openDatabase(host)"
          @snippet="ui.picker = { host }"
          @edit="editingHost = host"
        />
      </template>
      <div v-else-if="!hosts.items.length" class="empty">
        <p>No hosts yet. Add one, or press {{ keys.quickConnect }} to connect.</p>
        <button class="btn btn-primary" @click="editingHost = 'new'">
          New host
        </button>
      </div>
      <p v-else class="empty">No hosts match. Try another search or pick a different group.</p>
    </div>

    <HostForm
      v-if="editingHost"
      :host="editingHost === 'new' ? null : editingHost"
      :group-id="activeGroup?.id ?? null"
      @close="editingHost = null"
    />
    <ImportDialog v-if="importing" :group-id="activeGroup?.id ?? null" @close="importing = false" />
    <GroupForm
      v-if="editingGroup"
      :group="editingGroup === 'new' ? null : editingGroup"
      @close="editingGroup = null"
    />
  </section>
</template>
