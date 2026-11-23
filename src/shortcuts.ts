export const isMac = navigator.userAgent.includes("Mac");

export type Shortcut =
  | "close-tab"
  | "next-tab"
  | "prev-tab"
  | "quick-connect"
  | "search"
  | "snippets"
  | "copy"
  | "paste";

export const keys = isMac
  ? {
      closeTab: "⌘W",
      quickConnect: "⌘K",
      nextTab: "Ctrl+Tab",
      search: "⌘⇧F",
      snippets: "⌘⇧S",
      copy: "⌘C",
      paste: "⌘V",
    }
  : {
      copy: "Ctrl+C",
      paste: "Ctrl+V",
      closeTab: "Ctrl+Shift+W",
      quickConnect: "Ctrl+Shift+K",
      nextTab: "Ctrl+Tab",
      search: "Ctrl+Shift+F",
      snippets: "Ctrl+Shift+S",
    };

export function shortcut(e: KeyboardEvent): Shortcut | null {
  const key = /^[a-z]$/i.test(e.key) ? e.key.toLowerCase() : e.code.replace(/^Key/, "").toLowerCase();
  if (e.ctrlKey && !e.altKey && key === "tab") return e.shiftKey ? "prev-tab" : "next-tab";
  if (!(isMac ? e.metaKey : e.ctrlKey) || e.altKey) return null;
  if (key === "w" && e.shiftKey !== isMac) return "close-tab";
  if (key === "k" && e.shiftKey !== isMac) return "quick-connect";
  if (key === "f" && e.shiftKey) return "search";
  if (key === "s" && e.shiftKey) return "snippets";
  if (key === "c" && !(isMac && e.shiftKey)) return "copy";
  if (key === "v" && !(isMac && e.shiftKey)) return "paste";
  return null;
}
