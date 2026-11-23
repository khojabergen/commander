<script setup lang="ts">
import { ask } from "@tauri-apps/plugin-dialog";
import { Copy, Trash2 } from "lucide-vue-next";
import { computed } from "vue";
import { reducedMotion, useSettingsStore } from "../../stores/settings";
import { useUiStore } from "../../stores/ui";
import { type ColorKey, colorKeys, installedFonts, presets, type TermTheme } from "../../themes";

const settings = useSettingsStore();
const ui = useUiStore();
const fonts = installedFonts();
const themes = computed(() => [...presets, ...settings.ownThemes]);
const own = computed(() => settings.ownThemes.find((t) => t.id === settings.theme.id));
const colors = computed(() => settings.theme.colors);
const fontName = computed(() => {
  const value = settings.values["terminal.font_family"];
  return typeof value === "string" ? value : "";
});
const base = colorKeys.slice(0, 4);
const ansi = [colorKeys.slice(4, 12), colorKeys.slice(12)];
const swatch = ["red", "green", "yellow", "blue", "magenta", "cyan"] as const;
const cursors = [
  { value: "block", label: "Block" },
  { value: "bar", label: "Bar" },
  { value: "underline", label: "Underline" },
] as const;
const names: Partial<Record<ColorKey, string>> = {
  background: "Background",
  foreground: "Text",
  cursor: "Cursor",
  selectionBackground: "Selection",
};

function label(key: ColorKey) {
  const text = names[key] ?? key.replace(/[A-Z]/g, (c) => ` ${c.toLowerCase()}`);
  return text[0].toUpperCase() + text.slice(1);
}

function save(key: string, value: unknown) {
  settings.set(key, value).catch(ui.fail);
}

function update(theme: TermTheme) {
  save(
    "terminal.themes",
    settings.ownThemes.map((t) => (t.id === theme.id ? theme : t)),
  );
}

async function copyTheme() {
  const from = settings.theme;
  const copy = { id: `own-${Date.now().toString(36)}`, name: `${from.name} copy`, colors: { ...from.colors } };
  try {
    await settings.set("terminal.themes", [...settings.ownThemes, copy]);
    await settings.set("terminal.theme", copy.id);
  } catch (e) {
    ui.fail(e);
  }
}

async function removeTheme() {
  const theme = own.value;
  if (!theme || !(await ask(`Delete ${theme.name}?`, { title: "Delete theme", kind: "warning" }))) return;
  try {
    await settings.set("terminal.theme", "panel");
    await settings.set(
      "terminal.themes",
      settings.ownThemes.filter((t) => t.id !== theme.id),
    );
  } catch (e) {
    ui.fail(e);
  }
}

function rename(event: Event) {
  const input = event.target as HTMLInputElement;
  const name = input.value.trim();
  if (!own.value) return;
  if (!name) {
    input.value = own.value.name;
    return;
  }
  update({ ...own.value, name });
}

function setColor(key: ColorKey, event: Event) {
  if (!own.value) return;
  const value = (event.target as HTMLInputElement).value + own.value.colors[key].slice(7);
  update({ ...own.value, colors: { ...own.value.colors, [key]: value } });
}

function saveFont(event: Event) {
  const input = event.target as HTMLInputElement;
  input.value = input.value.replace(/["\\]/g, "").trim();
  save("terminal.font_family", input.value);
}
</script>

<template>
  <div class="setting-row">
    <dt>Theme</dt>
    <dd>
      <fieldset class="theme-grid" aria-label="Terminal theme">
        <label v-for="t in themes" :key="t.id" class="theme-card" :class="{ selected: t.id === settings.theme.id }">
          <input
            type="radio"
            name="terminal-theme"
            class="sr-only"
            :value="t.id"
            :checked="t.id === settings.theme.id"
            @change="save('terminal.theme', t.id)"
          />
          <span class="theme-swatch" :style="{ background: t.colors.background, color: t.colors.foreground }">
            Aa
            <span v-for="key in swatch" :key="key" class="theme-dot" :style="{ background: t.colors[key] }" />
          </span>
          <span class="truncate">{{ t.name }}</span>
        </label>
      </fieldset>
      <div class="flex gap-2">
        <button class="btn btn-sm" title="Make your own theme from this one" @click="copyTheme">
          <Copy :size="14" />
          Copy
        </button>
        <button v-if="own" class="btn btn-sm btn-danger" @click="removeTheme">
          <Trash2 :size="14" />
          Delete
        </button>
      </div>
    </dd>
  </div>
  <div class="setting-row">
    <dt>Preview</dt>
    <dd>
      <div
        class="term-preview"
        :style="{
          background: colors.background,
          color: colors.foreground,
          fontFamily: settings.fontFamily,
          fontSize: `${settings.fontSize}px`,
          lineHeight: settings.lineHeight,
        }"
        aria-hidden="true"
      >
        <div>
          <span :style="{ color: colors.green }">user@host</span>:<span :style="{ color: colors.blue }">~</span>$ ls
        </div>
        <div class="flex flex-wrap gap-x-[2ch]">
          <span :style="{ color: colors.blue }">app</span>
          <span :style="{ background: colors.selectionBackground }">backup.sql</span>
          <span :style="{ color: colors.green }">deploy.sh</span>
          <span :style="{ color: colors.cyan }">current</span>
          <span :style="{ color: colors.magenta }">logo.png</span>
        </div>
        <div :style="{ color: colors.yellow }">warning: disk 91% full</div>
        <div :style="{ color: colors.red }">cat: missing.txt: No such file or directory</div>
        <div>
          <span :style="{ color: colors.green }">user@host</span>:<span :style="{ color: colors.blue }">~</span>$
          <span class="term-preview-cursor" :class="`shape-${settings.cursorStyle}`" :style="{ '--cursor': colors.cursor }"
            >&nbsp;</span
          >
        </div>
      </div>
    </dd>
  </div>
  <template v-if="own">
    <div class="setting-row">
      <dt>
        <label for="terminal-theme-name">Name</label>
      </dt>
      <dd>
        <input
          id="terminal-theme-name"
          :key="own.id"
          class="input"
          type="text"
          autocomplete="off"
          :value="own.name"
          @change="rename"
        />
      </dd>
    </div>
    <div class="setting-row">
      <dt>Colors</dt>
      <dd>
        <div class="color-row">
          <label v-for="key in base" :key="key" class="color-field">
            <input type="color" :value="own.colors[key].slice(0, 7)" @change="setColor(key, $event)" />
            {{ label(key) }}
          </label>
        </div>
        <div v-for="(row, i) in ansi" :key="i" class="color-row">
          <span class="color-row-label">{{ i ? "Bright" : "Normal" }}</span>
          <input
            v-for="key in row"
            :key="key"
            type="color"
            :value="own.colors[key].slice(0, 7)"
            :title="label(key)"
            :aria-label="label(key)"
            @change="setColor(key, $event)"
          />
        </div>
      </dd>
    </div>
  </template>
  <div class="setting-row">
    <dt>
      <label for="terminal-font">Font</label>
    </dt>
    <dd>
      <input
        id="terminal-font"
        class="input font-mono"
        type="text"
        list="terminal-fonts"
        autocomplete="off"
        spellcheck="false"
        placeholder="IBM Plex Mono"
        :value="fontName"
        @change="saveFont"
      />
      <datalist id="terminal-fonts">
        <option v-for="font in fonts" :key="font" :value="font" />
      </datalist>
    </dd>
  </div>
  <div class="setting-row">
    <dt>Cursor</dt>
    <dd>
      <fieldset class="flex flex-wrap items-center gap-4" aria-label="Cursor">
        <label v-for="c in cursors" :key="c.value" class="flex items-center gap-1.5">
          <input
            type="radio"
            name="terminal-cursor"
            :value="c.value"
            :checked="settings.cursorStyle === c.value"
            @change="save('terminal.cursor_style', c.value)"
          />
          {{ c.label }}
        </label>
        <label class="flex items-center gap-1.5" :title="reducedMotion ? 'Off while the system asks for reduced motion' : ''">
          <input
            type="checkbox"
            :disabled="reducedMotion"
            :checked="settings.cursorBlink"
            @change="save('terminal.cursor_blink', ($event.target as HTMLInputElement).checked)"
          />
          Blink
        </label>
      </fieldset>
    </dd>
  </div>
</template>
