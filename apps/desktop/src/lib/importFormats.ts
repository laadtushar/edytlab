/**
 * importFormats — which audio files the app can open.
 *
 * This repeats `audio_decoder::SUPPORTED_EXTENSIONS` and
 * `audio_decoder::OS_DECODER_EXTENSIONS`;
 * `crates/audio-decoder/tests/supported_extensions.rs` fails if a copy
 * differs. A type the picker offers but the decoder cannot open fails after
 * the person chose it, so nothing is offered that is not opened.
 *
 * M4A is offered on every platform (#1120). ALAC (Apple Lossless) in it is
 * decoded in the app everywhere (#867). AAC in it is opened by the operating
 * system's own decoder (AudioToolbox on macOS, Media Foundation on Windows,
 * #764), because an AAC decoder built into the app would need a patent licence
 * the project does not hold; on Linux, which has none, an AAC file is refused
 * with a message that names AAC and Linux. Opus is opened everywhere, by a
 * pure-Rust codec.
 */

/** Decoded in the app on every platform. */
export const BASE_EXTENSIONS = ["wav", "mp3", "flac", "ogg", "opus", "aif", "aiff"];

/** Decoded by codec: ALAC in the app everywhere, AAC by the system on macOS and Windows. */
export const OS_DECODER_EXTENSIONS = ["m4a"];

/** The formats' short names, as the landing screen says them (`aif` and `aiff` are one format). */
export const BASE_FORMAT_NAMES = ["wav", "mp3", "flac", "ogg", "opus", "aiff"];

/** The extensions the file picker offers. */
export function importExtensions(): string[] {
  return [...BASE_EXTENSIONS, ...OS_DECODER_EXTENSIONS];
}

/** The format names the landing screen lists. */
export function importFormatNames(): string[] {
  return [...BASE_FORMAT_NAMES, ...OS_DECODER_EXTENSIONS];
}
