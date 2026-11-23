import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow, UserAttentionType } from "@tauri-apps/api/window";
import { defineStore } from "pinia";
import { computed, ref } from "vue";
import * as api from "../api/live";
import type { Activity, LiveEvent } from "../types";
import { useHostsStore } from "./hosts";
import { useSessionsStore } from "./sessions";
import { useSettingsStore } from "./settings";
import { useUiStore } from "./ui";

export interface ClaudeCall {
  key: string;
  conn: number;
  id: number;
  hostId: string;
  host: string;
  tool: string;
  detail: string;
  explanation: string | null;
  waiting: boolean;
}

const bufferLimit = 4000;
const dim = (text: string) => `\x1b[2m${text}\x1b[22m`;
const red = (text: string) => `\x1b[31m${text}\x1b[39m`;
const clock = () => new Date().toLocaleTimeString([], { hour12: false });
const plain = (text: string) => text.replace(/[\u0000-\u0008\u000b-\u001f\u007f-\u009f]/g, "");

function command(call: Pick<ClaudeCall, "tool" | "detail">) {
  const detail = plain(call.detail);
  return call.tool === "run_command" ? `$ ${detail}` : `${call.tool} ${detail}`;
}

export const useClaudeStore = defineStore("claude", () => {
  const sessions = useSessionsStore();
  const settings = useSettingsStore();
  const calls = ref<ClaudeCall[]>([]);
  const buffers = new Map<string, string[]>();
  const writers = new Map<string, (text: string) => void>();
  const lineStart = new Map<string, boolean>();
  const mode = computed(() => (settings.values["mcp.mode"] === "auto" ? "auto" : "step"));

  function write(hostId: string, text: string) {
    if (!text) return;
    lineStart.set(hostId, text.endsWith("\n"));
    const writer = writers.get(hostId);
    if (writer) return writer(text);
    const buffer = buffers.get(hostId) ?? [];
    buffer.push(text);
    if (buffer.length > bufferLimit) buffer.splice(0, buffer.length - bufferLimit);
    buffers.set(hostId, buffer);
  }

  function attach(hostId: string, writer: (text: string) => void) {
    writers.set(hostId, writer);
    for (const text of buffers.get(hostId) ?? []) writer(text);
    buffers.delete(hostId);
  }

  function detach(hostId: string) {
    writers.delete(hostId);
    buffers.delete(hostId);
    lineStart.delete(hostId);
  }

  function showTab(hostId: string, name: string) {
    const open = sessions.tabs.some((tab) => tab.kind === "claude" && tab.target === hostId);
    if (open) return;
    const color = useHostsStore().items.find((host) => host.id === hostId)?.color ?? null;
    sessions.open(hostId, `Claude · ${name}`, color, "claude", false);
  }

  function started(conn: number, event: Extract<LiveEvent, { t: "start" }>) {
    const call: ClaudeCall = {
      key: `${conn}-${event.id}`,
      conn,
      id: event.id,
      hostId: event.host_id,
      host: event.host,
      tool: event.tool,
      detail: event.detail,
      explanation: event.explanation,
      waiting: event.approval,
    };
    calls.value.push(call);
    showTab(call.hostId, event.host);
    const why = call.explanation ? `${dim(`# ${plain(call.explanation)}`)}\r\n` : "";
    const head = `${lineStart.get(call.hostId) === false ? "\r\n" : ""}\r\n${dim(clock())}\r\n`;
    const wait = call.waiting ? dim("  waiting for Run or Deny") : "";
    write(call.hostId, `${head}${why}${command(call)}${wait}\r\n`);
    if (call.waiting) getCurrentWindow().requestUserAttention(UserAttentionType.Informational).catch(() => {});
  }

  function ended(call: ClaudeCall, line: string) {
    calls.value = calls.value.filter((item) => item.key !== call.key);
    write(call.hostId, `${lineStart.get(call.hostId) === false ? "\r\n" : ""}${line}\r\n`);
  }

  function receive({ conn, event }: Activity) {
    if (!event) {
      for (const call of calls.value.filter((item) => item.conn === conn)) {
        ended(call, red("Claude Code disconnected"));
      }
      return;
    }
    if (event.t === "start") return started(conn, event);
    const call = calls.value.find((item) => item.key === `${conn}-${event.id}`);
    if (!call) return;
    if (event.t === "output") {
      showTab(call.hostId, call.host);
      return write(call.hostId, event.err ? red(event.data) : event.data);
    }
    const took = `${(event.ms / 1000).toFixed(1)} s`;
    ended(call, event.error ? red(`${event.error} · ${took}`) : dim(`${event.outcome} · ${took}`));
  }

  listen<Activity>("mcp-activity", ({ payload }) => receive(payload));

  function forHost(hostId: string) {
    return calls.value.filter((call) => call.hostId === hostId);
  }

  async function answer(call: ClaudeCall, kind: "approve" | "deny" | "stop", note: string | null = null) {
    try {
      if (kind === "deny") await api.answer(call.conn, { t: "deny", id: call.id, note: note?.trim() || null });
      else await api.answer(call.conn, { t: kind, id: call.id });
      if (kind === "approve") call.waiting = false;
    } catch (e) {
      useUiStore().fail(e);
    }
  }

  function setMode(value: "auto" | "step") {
    settings.set("mcp.mode", value).catch(useUiStore().fail);
  }

  return { calls, mode, attach, detach, forHost, answer, setMode };
});
