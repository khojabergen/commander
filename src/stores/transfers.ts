import { listen } from "@tauri-apps/api/event";
import { defineStore } from "pinia";
import { ref } from "vue";
import * as api from "../api/sftp";
import type { Direction, Transfer } from "../types";
import { useSessionsStore } from "./sessions";

export interface TransferItem extends Transfer {
  speed: number;
}

export const useTransfersStore = defineStore("transfers", () => {
  const items = ref<TransferItem[]>([]);
  const samples = new Map<string, { at: number; bytes: number }>();
  const sessions = useSessionsStore();

  listen<Transfer>("transfer:progress", ({ payload }) => {
    if (!sessions.tabs.some((tab) => tab.sessionId === payload.sftp_id)) return;
    const index = items.value.findIndex((item) => item.id === payload.id);
    const sample = samples.get(payload.id);
    const now = performance.now();
    let speed = index >= 0 ? items.value[index].speed : 0;
    if (payload.state === "running" && sample && now > sample.at) {
      const rate = ((payload.bytes_done - sample.bytes) * 1000) / (now - sample.at);
      speed = speed ? speed * 0.7 + rate * 0.3 : rate;
    }
    samples.set(payload.id, { at: now, bytes: payload.bytes_done });
    const item = { ...payload, speed };
    if (index >= 0) items.value[index] = item;
    else items.value.push(item);
  });

  const of = (sftpId: string | null) => items.value.filter((item) => item.sftp_id === sftpId);

  const start = (sftpId: string, direction: Direction, localPath: string, remotePath: string) =>
    api.startTransfer(sftpId, direction, localPath, remotePath);

  const cancel = (id: string) => api.cancelTransfer(id);

  function drop(remove: (item: TransferItem) => boolean) {
    for (const item of items.value) if (remove(item)) samples.delete(item.id);
    items.value = items.value.filter((item) => !remove(item));
  }

  const finished = (item: TransferItem) => item.state !== "queued" && item.state !== "running";
  const clearFinished = (sftpId: string) => drop((item) => item.sftp_id === sftpId && finished(item));
  const forget = (sftpId: string) => drop((item) => item.sftp_id === sftpId);

  return { items, of, finished, start, cancel, clearFinished, forget };
});
