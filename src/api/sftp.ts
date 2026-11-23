import { invoke } from "@tauri-apps/api/core";
import type { Direction, PaneFs } from "../types";

export const open = (target: string) => invoke<string>("sftp_open", { target });
export const close = (id: string) => invoke<void>("sftp_close", { id });

export const remoteFs = (id: string): PaneFs => ({
  list: (path) => invoke("sftp_list", { id, path }),
  mkdir: (path) => invoke("sftp_mkdir", { id, path }),
  rename: (from, to) => invoke("sftp_rename", { id, from, to }),
  remove: (path) => invoke("sftp_remove", { id, path }),
  home: () => invoke("sftp_home", { id }),
  resolve: (path) => invoke("sftp_realpath", { id, path }),
  roots: async () => ["/"],
});

export const startTransfer = (sftpId: string, direction: Direction, localPath: string, remotePath: string) =>
  invoke<string>("transfer_start", { sftpId, direction, localPath, remotePath });
export const cancelTransfer = (transferId: string) => invoke<void>("transfer_cancel", { transferId });
