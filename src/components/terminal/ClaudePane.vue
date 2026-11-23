<script setup lang="ts">
import { openUrl } from "@tauri-apps/plugin-opener";
import { FitAddon } from "@xterm/addon-fit";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import { Bot, Check, Square, X } from "lucide-vue-next";
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref, watch } from "vue";
import { useClaudeStore } from "../../stores/claude";
import { useSettingsStore } from "../../stores/settings";
import type { Tab } from "../../types";

const props = defineProps<{ tab: Tab; active: boolean }>();
const claude = useClaudeStore();
const settings = useSettingsStore();
const host = ref<HTMLDivElement>();
const notes = reactive<Record<string, string>>({});
const calls = computed(() => claude.forHost(props.tab.target));
const modes = [
  { value: "step", label: "Step by step" },
  { value: "auto", label: "Auto" },
] as const;

const options = () => ({
  fontFamily: settings.fontFamily,
  fontSize: settings.fontSize,
  lineHeight: settings.lineHeight,
  scrollback: settings.scrollback,
  theme: { ...settings.theme.colors, cursor: settings.theme.colors.background },
});

const term = new Terminal({ ...options(), allowProposedApi: true, convertEol: true, disableStdin: true, cursorBlink: false });
const fit = new FitAddon();
term.loadAddon(fit);
term.loadAddon(new Unicode11Addon());
term.unicode.activeVersion = "11";
term.loadAddon(new WebLinksAddon((_, uri) => openUrl(uri).catch(() => {})));

function refit() {
  if (props.active && host.value?.clientWidth) fit.fit();
}

const observer = new ResizeObserver(() => requestAnimationFrame(refit));

watch(options, (next) => {
  term.options = next;
  refit();
});

watch(
  () => props.active,
  (active) => {
    if (active) nextTick(refit);
  },
);

onMounted(() => {
  term.open(host.value!);
  observer.observe(host.value!);
  refit();
  claude.attach(props.tab.target, (text) => term.write(text));
});

onBeforeUnmount(() => {
  for (const call of calls.value.filter((item) => item.waiting)) claude.answer(call, "deny");
  claude.detach(props.tab.target);
  observer.disconnect();
  term.dispose();
});
</script>

<template>
  <div v-show="active" class="terminal-pane" :style="{ '--term-bg': settings.theme.colors.background }">
    <header class="pane-header">
      <Bot :size="14" class="shrink-0 text-accent" />
      <span class="truncate">{{ tab.title }}</span>
      <fieldset class="claude-mode" aria-label="Approval mode">
        <label v-for="mode in modes" :key="mode.value">
          <input
            type="radio"
            :name="`claude-mode-${tab.key}`"
            :value="mode.value"
            :checked="claude.mode === mode.value"
            @change="claude.setMode(mode.value)"
          />
          {{ mode.label }}
        </label>
      </fieldset>
    </header>
    <div v-for="call in calls" :key="call.key" class="claude-call" :class="{ waiting: call.waiting }" role="group" :aria-label="call.waiting ? 'Waiting for approval' : 'Running'">
      <div class="min-w-0 flex-1">
        <p v-if="call.explanation" class="claude-why">{{ call.explanation }}</p>
        <p class="claude-command selectable">{{ call.tool === "run_command" ? `$ ${call.detail}` : `${call.tool} ${call.detail}` }}</p>
        <input
          v-if="call.waiting"
          v-model="notes[call.key]"
          class="input mt-1.5"
          type="text"
          autocomplete="off"
          placeholder="Note to Claude (optional, sent with Deny)"
          :aria-label="`Note to Claude about ${call.detail}`"
          @keydown.enter.prevent="claude.answer(call, 'deny', notes[call.key] ?? null)"
        />
      </div>
      <template v-if="call.waiting">
        <button class="btn btn-primary" @click="claude.answer(call, 'approve')">
          <Check :size="14" />
          Run
        </button>
        <button class="btn btn-danger" @click="claude.answer(call, 'deny', notes[call.key] ?? null)">
          <X :size="14" />
          Deny
        </button>
      </template>
      <button v-else-if="call.tool !== 'write_file'" class="btn" @click="claude.answer(call, 'stop')">
        <Square :size="13" />
        Stop
      </button>
    </div>
    <div class="terminal-body">
      <div ref="host" class="h-full w-full" />
    </div>
  </div>
</template>
