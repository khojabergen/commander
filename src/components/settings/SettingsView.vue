<script setup lang="ts">
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { Check, Copy } from "lucide-vue-next";
import { computed, onMounted, ref } from "vue";
import { toolsDetect } from "../../api/databases";
import { mcpBinaryPath } from "../../api/settings";
import { useClaudeStore } from "../../stores/claude";
import { clamp, type Limited, limits, useSettingsStore } from "../../stores/settings";
import { useUiStore } from "../../stores/ui";
import type { DbEngine, McpBinary } from "../../types";
import TerminalAppearance from "./TerminalAppearance.vue";

const ui = useUiStore();
const settings = useSettingsStore();
const claude = useClaudeStore();
const terminal: { key: Limited; label: string; unit: string; step: number }[] = [
  { key: "terminal.font_size", label: "Font size", unit: "px", step: 1 },
  { key: "terminal.line_height", label: "Line height", unit: "%", step: 10 },
  { key: "terminal.scrollback", label: "Scrollback", unit: "lines", step: 1000 },
];
const binary = ref<McpBinary | null>(null);
const copied = ref<string | null>(null);
const folders: { engine: DbEngine; key: string; label: string }[] = [
  { engine: "mysql", key: "mysql.tools_dir", label: "MySQL tools folder" },
  { engine: "postgres", key: "postgres.tools_dir", label: "PostgreSQL tools folder" },
];
const detected = ref<Record<DbEngine, string>>({ mysql: "", postgres: "" });

function toolsDir(key: string) {
  const value = settings.values[key];
  return typeof value === "string" ? value : "";
}

const setups = computed(() => {
  const path = binary.value?.path ?? "";
  return [
    { label: "Claude Code", text: `claude mcp add commander -- "${path}"` },
    { label: "Other clients", text: JSON.stringify({ mcpServers: { commander: { command: path } } }) },
  ];
});

onMounted(() => {
  mcpBinaryPath().then((found) => (binary.value = found), ui.fail);
  for (const folder of folders) detectTools(folder.engine);
});

function detectTools(engine: DbEngine) {
  toolsDetect(engine).then((line) => (detected.value[engine] = line), ui.fail);
}

async function saveToolsDir(engine: DbEngine, key: string, event: Event) {
  const input = event.target as HTMLInputElement;
  input.value = input.value.trim();
  try {
    await settings.set(key, input.value);
    detectTools(engine);
  } catch (e) {
    ui.fail(e);
  }
}

function save(key: Limited, event: Event) {
  const input = event.target as HTMLInputElement;
  const value = clamp(key, input.value);
  input.value = String(value);
  settings.set(key, value).catch(ui.fail);
}

async function copy(text: string) {
  try {
    await writeText(text);
    copied.value = text;
    window.setTimeout(() => {
      if (copied.value === text) copied.value = null;
    }, 1500);
  } catch (e) {
    ui.fail(e);
  }
}
</script>

<template>
  <section class="flex min-h-0 flex-1 flex-col">
    <header class="view-header">
      <h1>Settings</h1>
    </header>
    <div class="min-h-0 flex-1 overflow-y-auto">
      <section class="settings-section" aria-labelledby="settings-terminal">
        <h2 id="settings-terminal">Terminal</h2>
        <p>Changes apply to every open terminal right away.</p>
        <dl>
          <TerminalAppearance />
          <div v-for="field in terminal" :key="field.key" class="setting-row">
            <dt>
              <label :for="field.key">{{ field.label }}</label>
            </dt>
            <dd class="setting-number">
              <input
                :id="field.key"
                class="input font-mono"
                type="number"
                :min="limits[field.key].min"
                :max="limits[field.key].max"
                :step="field.step"
                :value="clamp(field.key, settings.values[field.key])"
                @change="save(field.key, $event)"
              />
              <span>{{ field.unit }}, {{ limits[field.key].min }} to {{ limits[field.key].max }}</span>
            </dd>
          </div>
        </dl>
      </section>
      <section class="settings-section" aria-labelledby="settings-databases">
        <h2 id="settings-databases">Databases</h2>
        <p>
          Export runs the database's own tools, mysqldump or pg_dump: on the server for connections through SSH, on
          this computer for direct ones. Commander looks for them on PATH and in the usual install folders unless a folder
          is set here.
        </p>
        <dl>
          <div v-for="folder in folders" :key="folder.key" class="setting-row">
            <dt>
              <label :for="folder.key">{{ folder.label }}</label>
            </dt>
            <dd>
              <input
                :id="folder.key"
                class="input font-mono"
                type="text"
                autocomplete="off"
                spellcheck="false"
                placeholder="Found automatically"
                :value="toolsDir(folder.key)"
                @change="saveToolsDir(folder.engine, folder.key, $event)"
              />
              <span v-if="detected[folder.engine]" class="setting-note selectable">{{ detected[folder.engine] }}</span>
            </dd>
          </div>
        </dl>
      </section>
      <section class="settings-section" aria-labelledby="settings-claude-code">
        <h2 id="settings-claude-code">Claude Code</h2>
        <p>
          The commander-mcp server lets Claude Code run commands and move files on your saved hosts. Passwords and keys
          stay in Commander. Set <code>COMMANDER_MCP_READ_ONLY=1</code> in its environment to block commands, writes and
          uploads.
        </p>
        <dl>
          <div class="setting-row">
            <dt>Mode</dt>
            <dd>
              <fieldset class="flex flex-wrap items-center gap-4" aria-label="Approval mode">
                <label class="flex items-center gap-1.5">
                  <input
                    type="radio"
                    name="mcp-mode"
                    value="step"
                    :checked="claude.mode === 'step'"
                    @change="claude.setMode('step')"
                  />
                  Step by step
                </label>
                <label class="flex items-center gap-1.5">
                  <input
                    type="radio"
                    name="mcp-mode"
                    value="auto"
                    :checked="claude.mode === 'auto'"
                    @change="claude.setMode('auto')"
                  />
                  Auto
                </label>
              </fieldset>
              <span class="setting-note">
                Step by step: each command, file write and upload waits in the Claude tab for Run or Deny, and nothing
                runs while Commander is closed. Auto: everything runs at once and only shows.
              </span>
            </dd>
          </div>
        </dl>
        <dl v-if="binary">
          <div class="setting-row">
            <dt>Server</dt>
            <dd>
              <span class="setting-value selectable">{{ binary.path }}</span>
              <span v-if="!binary.exists" class="setting-note">
                Not built yet. Run <code>cargo build --release -p commander-mcp</code> in the project folder, then
                reopen Settings.
              </span>
            </dd>
          </div>
          <div v-for="setup in setups" :key="setup.label" class="setting-row">
            <dt>{{ setup.label }}</dt>
            <dd>
              <span class="setting-value selectable">{{ setup.text }}</span>
            </dd>
            <button
              class="icon-btn"
              :aria-label="`Copy the ${setup.label} setup`"
              title="Copy"
              @click="copy(setup.text)"
            >
              <Check v-if="copied === setup.text" :size="14" class="text-accent" />
              <Copy v-else :size="14" />
            </button>
          </div>
        </dl>
      </section>
    </div>
  </section>
</template>
