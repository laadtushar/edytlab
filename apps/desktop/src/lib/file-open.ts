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
 * The track names for paths the picker or a drop handed over, for
 * `batch_load`: each file's name as the person chose it, without its
 * extension, as the desktop names a track after its file's stem. In the
 * browser the paths are stored uploads named by the server (#1282); on the
 * desktop the paths already carry the name, so this is `undefined` and
 * `batch_load` keeps its own. A blank entry keeps that file's own name.
 */
export function trackNamesFor(paths: string[]): string[] | undefined {
  const chosen = transport.originalNames(paths);
  if (!chosen) return undefined;
  const names = paths.map((_, i) => {
    const name = chosen[i] ?? "";
    const dot = name.lastIndexOf(".");
    return fitTrackName(dot > 0 ? name.slice(0, dot) : name);
  });
  return names.some((name) => name !== "") ? names : undefined;
}

/**
 * The most characters a track name may have: `tools::names::MAX_NAME_CHARS`,
 * counted in code points. `batch_load` refuses the whole load over a longer
 * name, or one holding a control character, so a file's name is fitted here.
 */
export const MAX_TRACK_NAME_CHARS = 120;

/** `name` trimmed, without control characters, cut to the cap in code points. */
function fitTrackName(name: string): string {
  // eslint-disable-next-line no-control-regex
  const plain = name.replace(/[\u0000-\u001f\u007f-\u009f]/g, "").trim();
  return Array.from(plain).slice(0, MAX_TRACK_NAME_CHARS).join("").trim();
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
 * `onFailed` hears why a drop could not be loaded, where it can fail (the
 * browser uploads it first, #1350).
 *
 * Returns an unlisten function. Safe to call outside a Tauri runtime
 * (e.g. in vitest / jsdom): the transport then returns a no-op unlisten so callers don't have to special-case
 * the test environment.
 */
export async function listenToFileDrops(
  onDropped: (paths: string[]) => void,
  onFailed?: (message: string) => void,
): Promise<() => void> {
  return transport.onFileDrop(onDropped, onFailed);
}
