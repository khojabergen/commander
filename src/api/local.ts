import { invoke } from "@tauri-apps/api/core";
import { isWindows } from "../files";
import type { PaneFs } from "../types";

export const localFs: PaneFs = {
  list: (path) => invoke("local_list", { path }),
  mkdir: (path) => invoke("local_mkdir", { path }),
  rename: (from, to) => invoke("local_rename", { from, to }),
  remove: (path) => invoke("local_remove", { path }),
  home: () => invoke("local_home"),
  resolve: async (path) => (isWindows ? path.replace(/\//g, "\\").replace(/^[A-Za-z]:$/, "$&\\") : path),
  roots: () => invoke("local_roots"),
};
