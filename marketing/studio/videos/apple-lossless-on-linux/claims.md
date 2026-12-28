# Claims: Apple Lossless opens on Linux

Every claim the brief implies, where it is true, and how sure. Checked 2026-12-20 on `origin/main` at `2bd85e0d` (the release commit).

[Certain] = checked in code, a test or a command I ran. [Likely] = follows from code or docs I read, not run end to end. [Guessing] = not checked.

## What I ran (Linux)

1. `cargo test -p audio-decoder --test alac`: 6 passed (16- and 24-bit, mono and stereo, bit-exact against the source WAVs; found by its bytes, not its extension; a truncated file is an error or a short decode, not a crash).
2. A synthetic 4 s stereo 44.1 kHz ALAC file and an AAC one made with ffmpeg (`ffprobe`: `codec_name=alac`, `codec_name=aac`), put in a project folder, loaded through `edytlab-mcp --mode edit` with the `load` tool, the same tool the window's drop uses (`batch_load` → `load`, `apps/desktop/src-tauri/src/commands/import.rs`):
   - ALAC: loaded, "2 ch, 44100 Hz, 176400 samples ... as track 0"; `list_session` then showed track `"tone-alac": 0.00-4.00s`; the store wrote a WAV for it under `.audiograph/derived/`.
   - AAC: refused, "decode failed: M4A and MP4 files are not supported yet. Convert the file to WAV, FLAC, MP3, Ogg Vorbis, Opus or AIFF and load that".

## Claims in the media

| # | Claim | Where it is true | Confidence |
|---|---|---|---|
| 1 | An Apple Lossless `.m4a` opens on Linux | Run 2; `tests/alac.rs` (run 1); `docs/agents/formats.md` ("ALAC (Apple Lossless) in M4A is decoded in the app on every platform") | [Certain] |
| 2 | It opens by drag-and-drop | Drops go to `loadFiles` → `batch_load` with no extension filter in the window (`App.tsx` `listenToFileDrops((paths) => void loadFiles(paths))`, `lib/file-open.ts`), and `load` decodes by the bytes (run 2) | [Likely]: the code path is the one run 2 used, but no drop was performed in the real window here |
| 3 | It plays | Playback plays the rendered preview mix of the session; the ALAC is a WAV in the store after load (run 2) | [Likely]: not played here |
| 4 | "M4A opens on Linux" (any M4A) | **False.** AAC M4A is refused on Linux (run 2; `docs/agents/formats.md`). Only say "Apple Lossless" | **fails** |
| 5 | It opens from the file picker on Linux | **True from v0.10.1** (published 2026-12-21); false on v0.10.0. The picker's filter leaves `.m4a` out on Linux (`lib/importFormats.ts`, `osDecodesM4a()`); #867 leaves that to the owner. #1140 (#1120) offers `.m4a` on every platform, and shipped in v0.10.1 | [Certain] on v0.10.1; **fails** on v0.10.0 |
| 6 | Opens on macOS and Windows too ("everywhere") | `tests/alac.rs` runs on every CI leg; `docs/agents/formats.md`. Not shown in this footage | [Likely]; keep it out of the media |
| 7 | No converting first | Run 2: the load needs no step from the user | [Certain] for ALAC |
| 8 | No assistant involved in the drop | `loadFiles` comment in `App.tsx` ("Straight into the session, through `batch_load` ... with no model involved (#321)") | [Certain] |

## Problems found on the way (not media; for the owner)

#1140 (#1120) fixes all three: the `load` description names ALAC, the Linux AAC refusal names AAC and says Apple Lossless opens, and the landing screen and picker list m4a. The fix shipped in v0.10.1 (2026-12-21), so footage recorded on v0.10.0 still shows the old behaviour.

- **The `load` tool tells the model M4A does not work on Linux.** Its description (`crates/tools/src/tool/load.rs:58`) says "M4A/AAC on Linux ... not supported (ask the user to convert)" and does not mention ALAC. A user who asks the assistant to load an ALAC file by name on Linux may be told to convert it. This affects any by-name story and the MCP server too. Fix before any footage that loads ALAC by asking.
- **The Linux refusal for AAC says "M4A and MP4 files are not supported yet"**, though ALAC M4A files are. The message could say "AAC in M4A" so it does not contradict this video.
- **The landing screen on Linux lists "wav · mp3 · flac · ogg · opus · aiff"** (`EmptyState.tsx:218`), so a drop onto it shows a list without m4a in the same frame.

## Claims the brief must not make

- Not "M4A on Linux" without "Apple Lossless".
- Not "from the file picker" on Linux.
- No other product named or said to fail.
- No version, no date, no "now".

## Release gate (evidence, not media: C1 hits in this section are expected)

| Check | Result |
|---|---|
| ALAC import shipped | "Shipped in" table, `docs/agents/ci-release.md`: "ALAC import (#867) \| v0.10.0"; changelog v0.10.0 entry: "New: Apple Lossless (ALAC) M4A files import on every platform, Linux included." PR #1070 (closed). [Certain] on `main` |
| v0.10.0 published | **Not yet** at 22:40 UTC on 2026-12-20 (`releases/latest` = `v0.9.5`; `v0.10.0` a draft with 6 of 9 assets). Record after Release day step 5 passes. |
| #867 | Still open (`gh api repos/laadtushar/edytlab/issues/867`: "M4A on Windows: HE-AAC untested, priming-trim edge case, N editions not run, ALAC"); the picker question is in it. |
