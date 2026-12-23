/**
 * The Tauri implementation of `Transport`. The only module in the app
 * that imports `@tauri-apps/*`.
 */

import { convertFileSrc, invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { confirm, open, save } from "@tauri-apps/plugin-dialog";

import type { Transport } from "./index";

/**
 * The loopback media server's base URL, asked for once per run: the server
 * starts on the first `media_server_url` call and keeps its port and token
 * until the app exits. A failed start is forgotten, so the next mix load
 * asks again.
 */
let mediaBase: Promise<string> | null = null;
function mediaServerBase(): Promise<string> {
  mediaBase ??= invoke<unknown>("media_server_url").then((base) => {
    if (typeof base !== "string") throw new Error("media_server_url gave no URL");
    return base;
  });
  mediaBase.catch(() => {
    mediaBase = null;
  });
  return mediaBase;
}

/** `<base>/file?p=<path>`, the media server's URL for one file. */
export function mediaServerUrl(base: string, path: string): string {
  return `${base}/file?p=${encodeURIComponent(path)}`;
}

/**
 * The URL a media element streams `path` from (#1220): the media server's,
 * or, when the server cannot start (no port to bind, say), the asset
 * protocol's. That still streams on macOS and Windows; on WebKitGTK it fails
 * with the media error the mix player shows, which says more than a load
 * that never starts.
 */
export async function tauriMediaUrl(path: string): Promise<string> {
  try {
    return mediaServerUrl(await mediaServerBase(), path);
  } catch {
    return convertFileSrc(path);
  }
}

/** Forget the server's base, for tests that start it more than once. */
export function forgetMediaServerForTests(): void {
  mediaBase = null;
}

export const tauriTransport: Transport = {
  invoke: <T>(command: string, args?: Record<string, unknown>) =>
    args === undefined ? invoke<T>(command) : invoke<T>(command, args),

  listen: <T>(event: string, handler: (e: { payload: T }) => void) =>
    listen<T>(event, (e) => handler({ payload: e.payload })),

  fileUrl: (path) => convertFileSrc(path),

  mediaUrl: tauriMediaUrl,

  isNative: () => isTauri(),

  originalNames: () => undefined,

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
