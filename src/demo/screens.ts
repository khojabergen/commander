import { emit } from "@tauri-apps/api/event";
import { nextTick } from "vue";
import { useDatabasesStore } from "../stores/databases";
import { useHostsStore } from "../stores/hosts";
import { useSessionsStore } from "../stores/sessions";
import { useUiStore } from "../stores/ui";
import type { TabKind } from "../types";
import { claudeEvents, transfers } from "./data";

const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

async function until<T>(check: () => T | null | undefined | false): Promise<T> {
  for (let i = 0; i < 400; i++) {
    const value = check();
    if (value) return value;
    await wait(25);
  }
  throw new Error("demo: the page never reached the expected state");
}

const element = <T extends HTMLElement>(selector: string) => until(() => document.querySelector<T>(selector));

export async function show(screen: string) {
  await element(".statusbar");
  const hosts = useHostsStore();
  const connections = useDatabasesStore();
  const sessions = useSessionsStore();
  const ui = useUiStore();
  await until(() => hosts.items.length && connections.items.length);

  function open(name: string, kind: TabKind = "terminal", focus = true) {
    const host = hosts.items.find((item) => item.name === name)!;
    return sessions.open(host.id, host.name, host.color, kind, focus);
  }

  async function ready(key: number) {
    const tab = sessions.tabs.find((item) => item.key === key)!;
    await until(() => sessions.status(tab).status === "connected" && tab.sessionId);
    return tab.sessionId!;
  }

  if (screen === "hosts") {
    await Promise.all([ready(open("web-01")), ready(open("db-01", "terminal", false))]);
    sessions.activeKey = null;
    ui.view = "hosts";
    await nextTick();
  } else if (screen === "terminal") {
    const key = open("web-01");
    open("db-01", "terminal", false);
    open("web-01", "sftp", false);
    await ready(key);
    const input = await element(".terminal-pane:not([style*='none']) .xterm-helper-textarea");
    input.dispatchEvent(new FocusEvent("focus"));
  } else if (screen === "sftp") {
    open("web-01", "terminal", false);
    const id = await ready(open("web-01", "sftp"));
    const list = transfers(id);
    for (const item of list) await emit("transfer:progress", item);
    await wait(500);
    const running = list.find((item) => item.state === "running")!;
    await emit("transfer:progress", { ...running, bytes_done: running.bytes_done + 5_976_883 });
    const rows = ".file-pane:last-child .file-row";
    await element(rows);
    [...document.querySelectorAll<HTMLElement>(rows)].find((row) => row.textContent?.includes("db-shop"))?.click();
  } else if (screen === "databases") {
    open("db-01", "terminal", false);
    const shop = connections.items.find((item) => item.name === "shop")!;
    await ready(sessions.open(shop.id, shop.name, shop.color, "database"));
    (await element('.db-tree-item[title="shop"]')).click();
    (await element('.db-tree-table[title="orders"]')).click();
    await element(".db-grid tbody tr");
  } else if (screen === "claude") {
    await ready(open("web-01"));
    for (const event of claudeEvents) {
      await emit("mcp-activity", { conn: 1, event });
      const tab = sessions.tabs.find((item) => item.kind === "claude");
      if (tab && sessions.activeKey !== tab.key) {
        sessions.activeKey = tab.key;
        await nextTick();
      }
      await wait(event.t === "end" ? 1400 : 120);
    }
  } else if (screen === "themes") {
    await ready(open("web-01"));
    sessions.activeKey = null;
    ui.view = "settings";
  }
}
