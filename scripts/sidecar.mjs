import { execFileSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

// shortcut: host triple only; read TAURI_ENV_TARGET_TRIPLE and build with --target once cross-compiling.
const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const ext = process.platform === "win32" ? ".exe" : "";
const triple = execFileSync("rustc", ["--print", "host-tuple"], { encoding: "utf8" }).trim();
const source = join(root, "target", "release", `commander-mcp${ext}`);
const target = join(root, "src-tauri", "binaries", `commander-mcp-${triple}${ext}`);

execFileSync("cargo", ["build", "--release", "-p", "commander-mcp"], { cwd: root, stdio: "inherit" });
mkdirSync(dirname(target), { recursive: true });
if (!existsSync(target) || !readFileSync(source).equals(readFileSync(target))) {
  copyFileSync(source, target);
}
console.log(`sidecar: ${target}`);
