import { defineStore } from "pinia";
import { computed, ref } from "vue";
import * as api from "../api/settings";
import { fontStack, ownThemes, pickTheme } from "../themes";
import type { Settings } from "../types";

export const limits = {
  "terminal.font_size": { min: 10, max: 24, fallback: 13 },
  "terminal.line_height": { min: 100, max: 200, fallback: 100 },
  "terminal.scrollback": { min: 1000, max: 100000, fallback: 5000 },
};

export const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)").matches;
const cursorStyles = ["block", "bar", "underline"] as const;

export type Limited = keyof typeof limits;

export function clamp(key: Limited, raw: unknown) {
  const { min, max, fallback } = limits[key];
  const value = raw === "" || raw === null ? NaN : Math.round(Number(raw));
  return Number.isFinite(value) ? Math.min(max, Math.max(min, value)) : fallback;
}

export const useSettingsStore = defineStore("settings", () => {
  const values = ref<Settings>({});
  const loaded = ref(false);
  const fontSize = computed(() => clamp("terminal.font_size", values.value["terminal.font_size"]));
  const scrollback = computed(() => clamp("terminal.scrollback", values.value["terminal.scrollback"]));
  const lineHeight = computed(() => clamp("terminal.line_height", values.value["terminal.line_height"]) / 100);
  const own = computed(() => ownThemes(values.value["terminal.themes"]));
  const theme = computed(() => pickTheme(values.value["terminal.theme"], own.value));
  const fontFamily = computed(() => fontStack(values.value["terminal.font_family"]));
  const cursorStyle = computed(
    () => cursorStyles.find((style) => style === values.value["terminal.cursor_style"]) ?? "block",
  );
  const cursorBlink = computed(() => values.value["terminal.cursor_blink"] !== false && !reducedMotion);

  async function load() {
    values.value = await api.getAll();
    loaded.value = true;
  }

  async function set(key: string, value: unknown) {
    await api.set(key, value);
    values.value[key] = value;
  }

  return {
    values,
    loaded,
    fontSize,
    scrollback,
    lineHeight,
    ownThemes: own,
    theme,
    fontFamily,
    cursorStyle,
    cursorBlink,
    load,
    set,
  };
});
