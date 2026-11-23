import { invoke } from "@tauri-apps/api/core";
import type { McpBinary, Settings } from "../types";

export const getAll = () => invoke<Settings>("settings_get_all");
export const set = (key: string, value: unknown) => invoke<void>("settings_set", { key, value });
export const mcpBinaryPath = () => invoke<McpBinary>("mcp_binary_path");
