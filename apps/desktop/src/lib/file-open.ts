/**
 * file-open — small helpers around the Tauri 2 file-picker dialog and
 * native drag-and-drop event.
 *
 * The toolbar button, the native `File > Open Audio…` menu entry and
 * OS-level drag-and-drop all hand their paths to one place, App's
 * `loadFiles`, which loads them straight into the session through
 * `batch_load` (#321). Loading used to be a chat message the agent was
 * expected to act on, which needed a working model to do anything.
 */

import { transport } from "./transport";
import { importExtensions } from "./importFormats";

// What the decoder opens on this computer, and nothing more: a type the
// picker offers but the decoder cannot open fails after the person chose it.
// The list is `importFormats.ts`, which `crates/audio-decoder/tests/
// supported_extensions.rs` holds equal to the decoder's own. M4A is in it on
// every platform (#1120: ALAC decodes in the app; AAC by the system's decoder
// on macOS and Windows, #764, and is refused by name on Linux); Opus is on
// every platform (a pure-Rust codec).
const audioFilters = () => [{ name: "Audio", extensions: importExtensions() }];

/**
 * Show the OS file picker. Returns the absolute path the user chose,
 * or `null` if they cancelled. Multi-select is intentionally off —
 * the timeline currently loads a single mix.
 */
export async function pickAudioFile(): Promise<string | null> {
  const result = await transport.openDialog({
    multiple: false,
    directory: false,
    filters: audioFilters(),
  });
  // Tauri 2 returns the path as `string | null` when `multiple: false`.
  if (typeof result === "string") return result;
  return null;
}

/**
 * Show the OS file picker with multi-select enabled. Returns an array of
 * absolute paths, or `null` if the user cancelled. When `multiple` is
 * `false` this is equivalent to `pickAudioFile` but wrapped in an array.
 */
export async function pickAudioFiles(
  multiple: boolean = true,
): Promise<string[] | null> {
  const result = await transport.openDialog({
    multiple,
    directory: false,
    filters: audioFilters(),
  });
  if (!result) return null;
  return Array.isArray(result) ? result : [result];
}

/**
 * Show the OS picker for a *project* directory (#156).
 *
 * A project is a folder — the store lives in `.audiograph/` inside it —
 * so this is a directory picker rather than a file one. Returns the
 * absolute path, or `null` if the user cancelled.
 */
export async function pickProjectDirectory(): Promise<string | null> {
  const result = await transport.openDialog({ multiple: false, directory: true });
  return typeof result === "string" ? result : null;
}

/**
 * Subscribe to native (OS-level) drag-and-drop. Tauri 2's webview
 * intercepts file drops itself, so HTML5 `onDrop` never sees them on
 * Windows or Linux.
 *
 * The callback receives **every** dropped path. It used to receive only
 * `paths[0]`: dropping five files loaded one and discarded the rest
 * without saying so, which is the kind of silence that reads as a
 * broken drop rather than a deliberate limit.
 *
 * Returns an unlisten function. Safe to call outside a Tauri runtime
 * (e.g. in vitest / jsdom): the transport then returns a no-op unlisten so callers don't have to special-case
 * the test environment.
 */
export async function listenToFileDrops(
  onDropped: (paths: string[]) => void,
): Promise<() => void> {
  return transport.onFileDrop(onDropped);
}
