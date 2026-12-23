/**
 * Transport — the one seam between the frontend and whatever runs its
 * backend.
 *
 * Everything the app needs from outside the page goes through this
 * interface: commands (`invoke`), backend events (`listen`), URLs for
 * audio files on disk (`fileUrl`), native dialogs and OS drag-and-drop.
 * The desktop build implements it over Tauri (`./tauri.ts`, the only
 * module allowed to import `@tauri-apps/*`; `transportImports.test.ts`
 * holds that). The browser build for the hosted mode (#389, ADR 0013)
 * implements it over HTTP (`./http.ts`, the only module allowed to call
 * `fetch` or open an `EventSource`). Which one a build uses is chosen when
 * it is built, by `VITE_EDYTLAB_TRANSPORT` (below); the desktop is Tauri.
 */

import { httpTransport } from "./http";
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
  /**
   * A URL a media element can stream the audio file at `path` from, with
   * byte ranges, without the page ever holding the whole file (#1220). The
   * desktop answers with its loopback media server, because WebKitGTK cannot
   * stream from `asset:`; the browser answers with `fileUrl`, which already
   * streams.
   */
  mediaUrl(path: string): Promise<string>;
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
   * Resolves to a no-op unlisten where there is no native webview. The
   * browser uploads a drop first, and tells `onError` the server's string
   * when it refuses one (#1350); the desktop's drops cannot fail.
   */
  onFileDrop(handler: (paths: string[]) => void, onError?: (message: string) => void): Promise<Unlisten>;
  /**
   * The names the files had on the person's machine, in order, for a list of
   * paths `openDialog` or `onFileDrop` handed over (the list itself, as
   * handed over: identical files share one stored path, so only the list
   * tells them apart, #1354). The browser uploads each file to a stored name
   * (#1282); the desktop's paths are the files themselves, so it answers
   * `undefined` and each stem stands.
   */
  originalNames(paths: readonly string[]): (string | undefined)[] | undefined;
  /**
   * Hand a file the app just wrote to the person: nothing on the desktop,
   * where it is already on their disk; a download in the browser.
   */
  reveal(path: string): Promise<void>;
  /**
   * Hand the whole open project to the person as one ZIP they can open in
   * the desktop app (#1389). The browser only: on the desktop the project
   * is already a folder on their disk, so this is absent there.
   *
   * `name` is the file name offered, before the server's own. `prepare`
   * runs once the person has chosen where it goes and before the archive
   * is asked for (the page flushes its view there): after, so the save
   * picker opens while the click still counts as theirs. Resolves
   * "started" once the download is under way (or, where the browser can
   * write a chosen file, written), "cancelled" if the person closed the
   * save picker. Rejects with the server's error string: the day's download
   * allowance, a download already running, no project open.
   */
  downloadProject?(name: string, prepare?: () => Promise<void>): Promise<"started" | "cancelled">;
}

export type TransportKind = "tauri" | "http";

/**
 * Which transport this build uses: `VITE_EDYTLAB_TRANSPORT=http` at build
 * time for the browser, unset (every desktop build) for Tauri. Vite
 * replaces the variable with its value when it builds, so a typo would
 * otherwise ship a desktop transport to the browser without a word.
 */
export function transportKindOf(value: string | undefined): TransportKind {
  if (value === undefined || value === "" || value === "tauri") return "tauri";
  if (value === "http") return "http";
  throw new Error(`VITE_EDYTLAB_TRANSPORT must be "tauri" or "http", not "${value}"`);
}

export const transportKind: TransportKind = transportKindOf(import.meta.env.VITE_EDYTLAB_TRANSPORT);

/** The transport this build uses. */
export const transport: Transport = transportKind === "http" ? httpTransport : tauriTransport;
