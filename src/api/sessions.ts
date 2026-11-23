import { type Channel, invoke } from "@tauri-apps/api/core";

export const open = (target: string, cols: number, rows: number, onData: Channel<ArrayBuffer>) =>
  invoke<string>("session_open", { target, cols, rows, onData });
export const write = (id: string, data: number[]) => invoke<void>("session_write", { id, data });
export const resize = (id: string, cols: number, rows: number) => invoke<void>("session_resize", { id, cols, rows });
export const close = (id: string) => invoke<void>("session_close", { id });
export const answerHostKey = (id: string, accept: boolean, remember: boolean) =>
  invoke<void>("session_answer_host_key", { id, accept, remember });
export const answerPrompt = (id: string, value: string | null) => invoke<void>("session_answer_prompt", { id, value });
