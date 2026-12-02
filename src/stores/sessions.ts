import { listen } from "@tauri-apps/api/event";
import { defineStore } from "pinia";
import { computed, reactive, ref, watch } from "vue";
import * as databases from "../api/databases";
import * as api from "../api/sessions";
import * as sftp from "../api/sftp";
import type { Host, HostKeyRequest, PromptRequest, SessionStatus, StatusEvent, Tab, TabKind } from "../types";
import { useHostsStore } from "./hosts";
import { useTransfersStore } from "./transfers";

export const useSessionsStore = defineStore("sessions", () => {
  const tabs = ref<Tab[]>([]);
  const activeKey = ref<number | null>(null);
  const states = reactive<Record<string, { status: SessionStatus; reason: string | null }>>({});
  const hostKeys = ref<HostKeyRequest[]>([]);
  const prompts = ref<PromptRequest[]>([]);
  let lastKey = 0;

  const active = computed(() => tabs.value.find((tab) => tab.key === activeKey.value) ?? null);
  const lastTerminalKey = ref<number | null>(null);
  const lastTerminal = computed(() => tabs.value.find((tab) => tab.key === lastTerminalKey.value) ?? null);

  watch(active, (tab) => {
    if (tab?.kind === "terminal" || tab?.kind === "local") lastTerminalKey.value = tab.key;
  });

  function forget(id: string) {
    hostKeys.value = hostKeys.value.filter((request) => request.id !== id);
    prompts.value = prompts.value.filter((request) => request.id !== id);
  }

  listen<StatusEvent>("session:status", ({ payload }) => {
    states[payload.id] = { status: payload.status, reason: payload.reason };
    if (payload.status === "closed") forget(payload.id);
    if (payload.status === "connected") useHostsStore().load().catch(() => {});
  });
  listen<HostKeyRequest>("session:host-key", ({ payload }) => hostKeys.value.push(payload));
  listen<PromptRequest>("session:prompt", ({ payload }) => prompts.value.push(payload));

  function status(tab: Tab) {
    if (tab.error) return { status: "closed" as const, reason: tab.error };
    const state = tab.sessionId ? states[tab.sessionId] : undefined;
    return state ?? { status: "connecting" as const, reason: null };
  }

  function contextOf(request: HostKeyRequest | PromptRequest) {
    const owner = request.tunnel
      ? `Tunnel ${request.tunnel}`
      : (tabs.value.find((tab) => tab.sessionId === request.id)?.title ?? null);
    if (!request.jump) return owner;
    return owner ? `Jump host ${request.jump} for ${owner}` : `Jump host ${request.jump}`;
  }

  function open(target: string, title: string, color: string | null = null, kind: TabKind = "terminal", focus = true) {
    const tab: Tab = { key: ++lastKey, kind, target, title, color, sessionId: null, error: null };
    tabs.value.push(tab);
    if (focus) activeKey.value = tab.key;
    return tab.key;
  }

  function terminalFor(host: Host) {
    const existing = tabs.value.find(
      (tab) => tab.kind === "terminal" && tab.target === host.id && status(tab).status !== "closed",
    );
    return existing?.key ?? open(host.id, host.name, host.color);
  }

  function connected(key: number) {
    const state = () => {
      const tab = tabs.value.find((item) => item.key === key);
      return tab ? { id: tab.sessionId, ...status(tab) } : null;
    };
    return new Promise<string>((resolve, reject) => {
      const settle = (now: ReturnType<typeof state>) => {
        if (now?.status === "connected" && now.id) resolve(now.id);
        else if (!now || now.status === "closed") reject(now?.reason ?? "The terminal was closed");
        else return false;
        return true;
      };
      if (settle(state())) return;
      const stop = watch(state, (now) => settle(now) && stop());
    });
  }

  const closers: Record<TabKind, (id: string) => Promise<void>> = {
    terminal: api.close,
    sftp: sftp.close,
    database: databases.close,
    claude: async () => {},
    local: api.close,
  };

  function disconnect(kind: TabKind, id: string) {
    closers[kind](id).catch(() => {});
  }

  function release(tab: Tab) {
    tab.error = null;
    if (!tab.sessionId) return;
    disconnect(tab.kind, tab.sessionId);
    if (tab.kind === "sftp") useTransfersStore().forget(tab.sessionId);
    forget(tab.sessionId);
    delete states[tab.sessionId];
    tab.sessionId = null;
  }

  async function connect(tab: Tab, opening: () => Promise<string>) {
    release(tab);
    try {
      const id = await opening();
      if (tabs.value.some((open) => open.key === tab.key)) tab.sessionId = id;
      else disconnect(tab.kind, id);
    } catch (e) {
      tab.error = String(e);
    }
  }

  function listedWith(tab: Tab | null) {
    const local = tab?.kind === "local";
    return tabs.value.filter((item) => (item.kind === "local") === local);
  }

  function close(key: number) {
    const index = tabs.value.findIndex((tab) => tab.key === key);
    if (index < 0) return;
    const peers = listedWith(tabs.value[index]);
    const at = peers.findIndex((tab) => tab.key === key);
    release(tabs.value[index]);
    tabs.value.splice(index, 1);
    if (activeKey.value === key) activeKey.value = (peers[at + 1] ?? peers[at - 1])?.key ?? null;
  }

  function cycle(step: number) {
    const peers = listedWith(active.value);
    const count = peers.length;
    if (!count) return;
    const index = peers.findIndex((tab) => tab.key === activeKey.value);
    const next = index < 0 ? (step > 0 ? 0 : count - 1) : (index + step + count) % count;
    activeKey.value = peers[next].key;
  }

  function answerHostKey(request: HostKeyRequest, accept: boolean, remember: boolean) {
    hostKeys.value = hostKeys.value.filter((item) => item !== request);
    return api.answerHostKey(request.id, accept, remember);
  }

  function answerPrompt(request: PromptRequest, value: string | null) {
    prompts.value = prompts.value.filter((item) => item !== request);
    return api.answerPrompt(request.id, value);
  }

  return {
    tabs,
    activeKey,
    active,
    states,
    hostKeys,
    prompts,
    lastTerminal,
    status,
    contextOf,
    open,
    terminalFor,
    connected,
    connect,
    close,
    cycle,
    answerHostKey,
    answerPrompt,
  };
});
