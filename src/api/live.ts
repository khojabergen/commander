import { invoke } from "@tauri-apps/api/core";
import type { LiveAnswer } from "../types";

export const answer = (conn: number, answer: LiveAnswer) => invoke<void>("mcp_answer", { conn, answer });
