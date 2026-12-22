/**
 * The Tauri implementation of `Transport`. The only module in the app
 * that imports `@tauri-apps/*`.
 */

import { convertFileSrc, invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { confirm, open, save } from "@tauri-apps/plugin-dialog";

import type { Transport } from "./index";

export const tauriTransport: Transport = {
  invoke: <T>(command: string, args?: Record<string, unknown>) =>
    args === undefined ? invoke<T>(command) : invoke<T>(command, args),

  listen: <T>(event: string, handler: (e: { payload: T }) => void) =>
    listen<T>(event, (e) => handler({ payload: e.payload })),

  fileUrl: (path) => convertFileSrc(path),

  isNative: () => isTauri(),

  openDialog: (options) => open(options),

  saveDialog: (options) => save(options),

  confirm: (message) => confirm(message, { kind: "warning" }),

  async onFileDrop(handler) {
    let webview;
    try {
      webview = getCurrentWebview();
    } catch {
      // Outside a Tauri runtime (vitest, a plain browser): nothing to drop on.
      return () => undefined;
    }
    return await webview.onDragDropEvent((event) => {
      if (event.payload.type !== "drop") return;
      const paths = event.payload.paths ?? [];
      if (paths.length === 0) return;
      handler(paths);
    });
  },

  // The file is already where the person chose to save it.
  reveal: () => Promise.resolve(),
};
