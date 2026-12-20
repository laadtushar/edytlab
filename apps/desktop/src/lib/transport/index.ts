/**
 * Transport — the one seam between the frontend and whatever runs its
 * backend.
 *
 * Everything the app needs from outside the page goes through this
 * interface: commands (`invoke`), backend events (`listen`), URLs for
 * audio files on disk (`fileUrl`), native dialogs and OS drag-and-drop.
 * The desktop build implements it over Tauri (`./tauri.ts`, the only
 * module allowed to import `@tauri-apps/*`; `transportImports.test.ts`
 * holds that). An HTTP transport for the hosted mode (#389,
 * `docs/saas-evaluation.md` §4(d)) will implement the same interface
 * later; it is not written yet, and `transport` below is always the
 * Tauri one.
 */

import { tauriTransport } from "./tauri";

/** Stops a subscription. */
export type Unlisten = () => void;

/** A backend event as handlers see it. */
export interface TransportEvent<T> {
  payload: T;
}

export interface FileFilter {
  name: string;
  extensions: string[];
}

export interface OpenDialogOptions {
  multiple?: boolean;
  directory?: boolean;
  filters?: FileFilter[];
}

export interface SaveDialogOptions {
  title?: string;
  filters?: FileFilter[];
  defaultPath?: string;
}

export interface Transport {
  /** Run a backend command. */
  invoke<T>(command: string, args?: Record<string, unknown>): Promise<T>;
  /** Subscribe to a backend event. */
  listen<T>(event: string, handler: (event: TransportEvent<T>) => void): Promise<Unlisten>;
  /** A URL the page can load for an audio file at `path` on the backend's disk. */
  fileUrl(path: string): string;
  /** True when a native shell (native dialogs, drag-drop) is present. */
  isNative(): boolean;
  /** File or directory picker. `null` when cancelled; an array when `multiple`. */
  openDialog(options: OpenDialogOptions): Promise<string | string[] | null>;
  /** Save-as picker. `null` when cancelled. */
  saveDialog(options: SaveDialogOptions): Promise<string | null>;
  /** Native yes/no warning dialog. Rejects if it cannot be shown. */
  confirm(message: string): Promise<boolean>;
  /**
   * Subscribe to OS-level file drops, handing over every dropped path.
   * Resolves to a no-op unlisten where there is no native webview.
   */
  onFileDrop(handler: (paths: string[]) => void): Promise<Unlisten>;
}

/** The transport this build uses. */
export const transport: Transport = tauriTransport;
