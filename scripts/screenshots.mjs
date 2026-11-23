import { execFile } from "node:child_process";
import { existsSync, mkdirSync, statSync } from "node:fs";
import { createServer as createProbe } from "node:net";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";

// Renders demo.html?screen=<name> (the app on mocked IPC and fake data) to docs/screenshots/<name>.png.
const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const out = join(root, "docs", "screenshots");
const profile = join(root, "target", "screenshots-profile");
const screens = ["hosts", "terminal", "sftp", "databases", "claude", "themes"];
const minBytes = 60_000;
const browsers = [
  process.env.BROWSER_BIN,
  "C:/Program Files/Google/Chrome/Application/chrome.exe",
  "C:/Program Files (x86)/Google/Chrome/Application/chrome.exe",
  "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
  "C:/Program Files/Microsoft/Edge/Application/msedge.exe",
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
];

const browser = browsers.find((path) => path && existsSync(path));
if (!browser) {
  console.error("No Chrome or Edge found. Set BROWSER_BIN to a Chromium-based browser.");
  process.exit(1);
}

function freePort() {
  return new Promise((resolve, reject) => {
    const probe = createProbe();
    probe.once("error", reject).listen(0, "127.0.0.1", () => {
      const { port } = probe.address();
      probe.close(() => resolve(port));
    });
  });
}

function capture(url, png) {
  const args = [
    "--headless=new",
    `--screenshot=${png}`,
    "--window-size=1280,800",
    "--force-device-scale-factor=2",
    "--hide-scrollbars",
    "--lang=en-US",
    "--virtual-time-budget=12000",
    `--user-data-dir=${profile}`,
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-extensions",
    url,
  ];
  return new Promise((resolve) => {
    execFile(browser, args, { timeout: 120_000 }, (error, stdout, stderr) => resolve({ error, output: stderr || stdout }));
  });
}

mkdirSync(out, { recursive: true });
mkdirSync(profile, { recursive: true });
const port = await freePort();
const server = await createServer({
  root,
  logLevel: "warn",
  server: { port, strictPort: true, hmr: false, watch: { ignored: ["**/target/**"] } },
});
await server.listen();

const failed = [];
try {
  for (const screen of screens) {
    const png = join(out, `${screen}.png`);
    const started = Date.now();
    const { error, output } = await capture(`http://localhost:${port}/demo.html?screen=${screen}`, png);
    const stat = existsSync(png) ? statSync(png) : null;
    if (!stat || stat.mtimeMs < started - 1000 || stat.size < minBytes) {
      failed.push(screen);
      console.error(`${screen}: no usable PNG (${stat ? `${stat.size} bytes` : "missing"})`);
      if (error) console.error(String(error.message).trim());
      if (output) console.error(output.trim());
    } else {
      console.log(`${screen}: ${png} (${Math.round(stat.size / 1024)} KB)`);
    }
  }
} finally {
  await server.close();
}

if (failed.length) {
  console.error(`Failed: ${failed.join(", ")}`);
  process.exit(1);
}
