import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import type { Settings } from "../types";
import { handler } from "./ipc";

const screen = new URLSearchParams(location.search).get("screen") ?? "hosts";
const settings: Settings = {
  "ui.sessions_panel": false,
  ...(screen === "themes" ? { "terminal.theme": "tokyo-night" } : { "terminal.cursor_blink": false }),
};

Object.defineProperty(navigator, "userAgent", {
  value: navigator.userAgent.replace(/\([^)]*\)/, "(Macintosh; Intel Mac OS X 10_15_7)"),
});
document.hasFocus = () => true;
const still = document.createElement("style");
still.textContent = "*, *::before, *::after { transition: none !important; }";
document.head.append(still);
mockWindows("main");
mockIPC(handler(settings), { shouldMockEvents: true });

import("../main")
  .then(() => import("./screens"))
  .then(({ show }) => show(screen))
  .catch((e) => console.error("demo:", e));
