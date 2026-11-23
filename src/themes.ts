export const colorKeys = [
  "background",
  "foreground",
  "cursor",
  "selectionBackground",
  "black",
  "red",
  "green",
  "yellow",
  "blue",
  "magenta",
  "cyan",
  "white",
  "brightBlack",
  "brightRed",
  "brightGreen",
  "brightYellow",
  "brightBlue",
  "brightMagenta",
  "brightCyan",
  "brightWhite",
] as const;

export type ColorKey = (typeof colorKeys)[number];
export type TermColors = Record<ColorKey, string>;

export interface TermTheme {
  id: string;
  name: string;
  colors: TermColors;
}

export const isColor = (value: unknown): value is string =>
  typeof value === "string" && /^#[0-9a-f]{6}([0-9a-f]{2})?$/i.test(value);

const bundledFont = "IBM Plex Mono";
const defaultStack = `"${bundledFont}", "Cascadia Mono", Menlo, Consolas, monospace`;

function theme(id: string, name: string, list: string): TermTheme {
  const values = list.trim().split(/\s+/);
  return { id, name, colors: Object.fromEntries(colorKeys.map((key, i) => [key, values[i]])) as TermColors };
}

export const panel = theme(
  "panel",
  "Panel",
  `#141311 #ece7dd #e0a93b #e0a93b40
   #1b1a18 #d9534f #8fb36a #e0a93b #6d9ac4 #b48ead #7fb8b0 #d8d2c6
   #807970 #e57773 #a8c98a #ecc06a #8fb3d6 #c9a6c4 #9dcdc6 #f4f0e8`,
);

export const presets: TermTheme[] = [
  panel,
  theme(
    "dracula",
    "Dracula",
    `#282a36 #f8f8f2 #f8f8f2 #44475a
     #21222c #ff5555 #50fa7b #f1fa8c #bd93f9 #ff79c6 #8be9fd #f8f8f2
     #6272a4 #ff6e6e #69ff94 #ffffa5 #d6acff #ff92df #a4ffff #ffffff`,
  ),
  theme(
    "nord",
    "Nord",
    `#2e3440 #d8dee9 #d8dee9 #434c5e
     #3b4252 #bf616a #a3be8c #ebcb8b #81a1c1 #b48ead #88c0d0 #e5e9f0
     #4c566a #bf616a #a3be8c #ebcb8b #81a1c1 #b48ead #8fbcbb #eceff4`,
  ),
  theme(
    "one-dark",
    "One Dark",
    `#282c34 #abb2bf #528bff #3e4451
     #1e2127 #e06c75 #98c379 #e5c07b #61afef #c678dd #56b6c2 #abb2bf
     #5c6370 #e06c75 #98c379 #d19a66 #61afef #c678dd #56b6c2 #ffffff`,
  ),
  theme(
    "tokyo-night",
    "Tokyo Night",
    `#1a1b26 #c0caf5 #c0caf5 #33467c
     #15161e #f7768e #9ece6a #e0af68 #7aa2f7 #bb9af7 #7dcfff #a9b1d6
     #414868 #f7768e #9ece6a #e0af68 #7aa2f7 #bb9af7 #7dcfff #c0caf5`,
  ),
  theme(
    "gruvbox-dark",
    "Gruvbox Dark",
    `#282828 #ebdbb2 #ebdbb2 #504945
     #282828 #cc241d #98971a #d79921 #458588 #b16286 #689d6a #a89984
     #928374 #fb4934 #b8bb26 #fabd2f #83a598 #d3869b #8ec07c #ebdbb2`,
  ),
  theme(
    "solarized-dark",
    "Solarized Dark",
    `#002b36 #839496 #93a1a1 #073642
     #073642 #dc322f #859900 #b58900 #268bd2 #d33682 #2aa198 #eee8d5
     #002b36 #cb4b16 #586e75 #657b83 #839496 #6c71c4 #93a1a1 #fdf6e3`,
  ),
  theme(
    "solarized-light",
    "Solarized Light",
    `#fdf6e3 #657b83 #586e75 #eee8d5
     #073642 #dc322f #859900 #b58900 #268bd2 #d33682 #2aa198 #eee8d5
     #002b36 #cb4b16 #586e75 #657b83 #839496 #6c71c4 #93a1a1 #fdf6e3`,
  ),
  theme(
    "github-light",
    "GitHub Light",
    `#ffffff #24292f #0969da #0969da33
     #24292f #cf222e #116329 #4d2d00 #0969da #8250df #1b7c83 #6e7781
     #57606a #a40e26 #1a7f37 #633c01 #218bff #a475f9 #3192aa #8c959f`,
  ),
  theme(
    "monokai",
    "Monokai",
    `#272822 #f8f8f2 #f8f8f0 #49483e
     #272822 #f92672 #a6e22e #f4bf75 #66d9ef #ae81ff #a1efe4 #f8f8f2
     #75715e #f92672 #a6e22e #f4bf75 #66d9ef #ae81ff #a1efe4 #f9f8f5`,
  ),
];

export function ownThemes(raw: unknown): TermTheme[] {
  if (!Array.isArray(raw)) return [];
  return raw.flatMap((entry) => {
    const { id, name, colors } = (entry ?? {}) as Record<string, unknown>;
    if (typeof id !== "string" || !id || typeof name !== "string" || !name) return [];
    const given = (colors && typeof colors === "object" ? colors : {}) as Record<string, unknown>;
    const merged = Object.fromEntries(
      colorKeys.map((key) => [key, isColor(given[key]) ? given[key] : panel.colors[key]]),
    ) as TermColors;
    return [{ id, name, colors: merged }];
  });
}

export function pickTheme(id: unknown, own: TermTheme[]): TermTheme {
  return presets.find((t) => t.id === id) ?? own.find((t) => t.id === id) ?? panel;
}

export function fontStack(family: unknown): string {
  const name = typeof family === "string" ? family.replace(/["\\]/g, "").trim() : "";
  return name ? `"${name}", "${bundledFont}", monospace` : defaultStack;
}

const candidates = [
  "Cascadia Mono",
  "Cascadia Code",
  "Consolas",
  "JetBrains Mono",
  "Fira Code",
  "Source Code Pro",
  "Hack",
  "Menlo",
  "SF Mono",
  "Monaco",
  "Courier New",
];

export function installedFonts(): string[] {
  const ctx = document.createElement("canvas").getContext("2d");
  if (!ctx) return [bundledFont];
  const width = (font: string) => {
    ctx.font = font;
    return ctx.measureText("mmmmmmmmmmlli").width;
  };
  const found = candidates.filter((name) =>
    ["monospace", "serif"].some((base) => width(`72px "${name}", ${base}`) !== width(`72px ${base}`)),
  );
  return [bundledFont, ...found];
}
