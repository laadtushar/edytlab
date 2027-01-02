# Importable formats

Read before touching which audio files import: the decoders, M4A/AAC through the operating system, Opus.

## Which files import

**Importable formats (#764)** are `audio_decoder::SUPPORTED_EXTENSIONS` (wav, mp3, flac, ogg, opus, aif, aiff: every platform), `audio_decoder::OS_DECODER_EXTENSIONS` (`m4a`: offered on every platform since #1120, because ALAC in it decodes in the app everywhere; AAC in it decodes only where the operating system does, `OS_DECODER_AVAILABLE`, macOS and Windows) the symphonia features in `crates/audio-decoder/Cargo.toml`, and `src/opus.rs`.

`audio_decoder::supported_extensions()` is the list for the platform the code runs on; `batch_apply`'s folder filter reads it, and the window repeats the lists in `lib/importFormats.ts` (the picker, `lib/file-open.ts`, and the landing screen, `EmptyState.tsx`, both read it, and offer the same list on every platform; drag-and-drop and the agent's `load` take any path and leave the decision to the decoder). `crates/audio-decoder/tests/supported_extensions.rs` fails if a copy differs or an entry of `supported_extensions()` has no decoding fixture on the platform it runs on, so every leg of CI decodes a real `.m4a` (the AAC fixture on macOS and Windows, an ALAC one on Linux).

**WAV valid bits narrower than their container (#1379)** (`WAVE_FORMAT_EXTENSIBLE` with `wValidBitsPerSample` below `wBitsPerSample`: 24 in 4 bytes, 20 in 3, 12 in 2) sit at the top of each container, the bits below them zero, by the format's own rule (https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ksmedia/ns-ksmedia-waveformatextensible). `WavStreamReader` reads an integer sample as its whole container (the block alignment's share of a channel), as `decode_file` (symphonia) and libsndfile do, so the two readers stay bit-equal and such a file opens seekable and is used where it is. Hound reads 24 in 4 bytes from the bottom three and its writer puts them there: never compare against hound for these, and no writer of ours makes them (all write full containers). Changing what a render reads from an unchanged file means bumping `session::RENDER_GENERATION`, which the lane copies' names and the preview and audition cache names carry; old lane copies are orphans the next project open sweeps, old previews are evicted by the cap. Fixtures with samples placed by ffmpeg and SoX: `crates/audio-decoder/tests/fixtures/README.md`.

## M4A and AAC: the operating system's decoder

### The licence rule

**M4A/AAC is decoded only by the operating system's own decoder, and no AAC decoder is built into the app**: Via LA's AAC programme requires a licence of "manufacturers or developers of end-user encoder and/or decoder products", Audacity does not ship FFmpeg, its AAC route, "due to patent restrictions" (https://support.audacityteam.org/basics/installing-ffmpeg), and the project has no AAC licence on record, so the owner decided on issue #764 that macOS and Windows hand the file to the vendor's own licensed decoder.

Do not add symphonia's `aac` feature, FFmpeg, fdk-aac or faad2, or `m4a` to `SUPPORTED_EXTENSIONS`, without the owner's decision on the licence; whether calling the system decoder keeps the app outside "decoder product" status is a legal question that has not been answered.

### The macOS and Windows backends

`crates/audio-decoder/src/os_aac/`: `macos.rs` uses AudioToolbox's Extended Audio File Services (`ExtAudioFileOpenURL`, a client format of interleaved 32-bit float at the file's rate and channel count, `ExtAudioFileRead`) through `objc2-audio-toolbox`, `objc2-core-audio-types` and `objc2-core-foundation` (0.3.2); `media_foundation.rs` uses Media Foundation's Source Reader and the Microsoft AAC decoder MFT (AAC-LC, HE-AAC v1/v2, up to 6 channels, 8 to 48 kHz; float output requested, rate and channels the decoder's own) through the `windows` crate (0.62, the version Tauri already pulls). Both are target-specific dependencies, so a Linux build pulls neither.

### Media Foundation on Windows

**Windows looks Media Foundation up at run time** (`LoadLibraryExW` from System32 and `GetProcAddress` for `MFStartup`, `MFShutdown`, `MFCreateMediaType`, `MFCreateSourceReaderFromURL`; everything else is a COM vtable call): Windows N and KN editions ship without `mfplat.dll` and `mfreadwrite.dll` until the Media Feature Pack is installed, and a program that imports them does not start at all, so never call another `Win32::Media::MediaFoundation` free function (it would add a load-time import) and keep `Session` (COM and `MFStartup` per call, stopped on drop) around any use.

A missing library or a failed `MFStartup` is `DecodeError::OsDecoderUnavailable` with the Media Feature Pack text; `MF_E_TOPO_CODEC_NOT_FOUND` (no decoder for this file's audio: AAC above 48 kHz or over six channels, AC-3 or Opus in an MP4, ALAC) is the same variant with a "Windows has no decoder for the audio in this file" text, and more than eight channels is `UnsupportedCodec`. `tests/no_media_foundation_imports.rs` lexes `media_foundation.rs` on every platform and fails on any `Win32::Media::MediaFoundation` free function outside the four looked up.

**M4A without Media Foundation** (an N or KN edition before the Media Feature Pack) is checked by `tests/windows_without_media_foundation.rs`, an ignored test, because no GitHub runner is an N edition. On a throwaway Windows machine only (a GitHub runner is fine; never a real one), as administrator: `takeown /f` and `icacls <file> /grant Administrators:F` on `%SystemRoot%\System32\mfplat.dll` and `mfreadwrite.dll`, rename both, then `cargo test -p audio-decoder --test windows_without_media_foundation -- --ignored`. It fails while either file is still there. Last run, and what it does not cover (a real N edition's other missing parts, such as WebView2's own media), are on #867.

### Recognising an M4A

A file is M4A/MP4 **by its bytes** (an `ftyp` box, `os_aac::is_m4a`), never by its extension, and only such a file reaches the system decoder (`decode_file`, `decode_bytes` through a temporary file, and `probe_sample_rate`, which decodes it, because clips never name an M4A: `load` makes a WAV of it).

### Linux

**Linux has no system decoder**, so an AAC M4A there (an `mp4a` sample entry, read by `isom::is_aac` from the boxes, never decided by the extension) fails with `DecodeError::OsDecoderUnavailable`, whose text (`os_aac::aac_unavailable`) names AAC and the platform, says Apple Lossless M4A opens there, and says what to convert to (#1120); an M4A whose audio is neither ALAC nor AAC still fails with `UnsupportedFormat("M4A and MP4")`. `load`'s description tells the model the same, so it never asks someone to convert an ALAC file.

### Frames returned

**Both systems return exactly the edit list's frames** (the fixtures: 22,050 and 24,000, asserted on each): macOS's ExtAudioFile trims priming and padding itself; Media Foundation does not, and returned every packet (23,552 and 25,600 measured in CI), so `media_foundation.rs` drops the priming (the gap between the frames decoded and the time the second sample starts at, the first's time being clamped to zero) and cuts the end to the source's `MF_PD_DURATION`, each only when under 8,192 frames. HE-AAC v1 and v2 are tested on both: three fixtures made with macOS's `afconvert` (commands and macOS version in the fixtures README) decode on macOS and Windows (`he_aac_*_fixture_*` in `tests/formats.rs`, #867), and on macOS `he_aac_macos` also encodes fresh files with the Mac's current `afconvert` at test time (CI fails if `afconvert` is missing). Windows has no stock HE-AAC encoder, which is why the files are committed. Media Foundation decodes the mono HE-AAC v1 fixture as two identical channels (its AAC decoder reports channels after parametric stereo, which a mono SBR stream may carry), so `media_foundation.rs` folds them back to one (#1477, `os_aac/mono.rs`) only when the file's own `AudioSpecificConfig` says mono (channel configuration 1, no PS signalled: `isom::aac_declares_mono`) and the two channels match within 1e-4. The `mp4a` entry's channel count is not used: `afconvert` writes 2 there for mono. A file that declares stereo stays stereo even when its channels are identical, and one whose PS is signalled only in the audio keeps two differing channels. The fixtures test asserts the file's own channel count on every platform. The macOS and Windows code is built and tested only by CI's macOS and Windows legs (it is type-checked on Linux with shims, which is not a run).

## ALAC in M4A

**ALAC (Apple Lossless) in M4A is decoded in the app on every platform** (owner's decision on #867): symphonia's `isomp4` and `alac` features are on, `aac` is not. ALAC is not AAC and needs no patent licence.

`src/isom.rs` reads the boxes (`moov/trak/mdia/minf/stbl/stsd`, by seeking, headers only) for the first audio track's sample entry, and only `alac` goes to symphonia: `os_aac::decode_file_if_m4a` and `decode_bytes_if_m4a` hand the system decoder an M4A only when it is not ALAC, so an AAC file takes the OS path exactly as before. On Linux an AAC M4A is refused before symphonia sees it (`decode_file_if_m4a` and `decode_bytes_if_m4a` without a system decoder return the AAC refusal, and `probe_sample_rate` goes through the first), and any other non-ALAC M4A by `probe_sample_rate`'s `isom::is_alac` check (isomp4 would otherwise answer with the rate of a file the app cannot decode). `tests/alac.rs` decodes 16- and 24-bit, mono and stereo ALAC bit for bit against the `alac_source_*.wav` it was encoded from.

Since #1120 `supported_extensions()` and the window's picker and landing screen offer `.m4a` on every platform (`SUPPORTED_EXTENSIONS` itself still leaves it out, and `batch_apply` takes an `.m4a` everywhere, reporting an AAC one on Linux as a failure with that text, not skipping it).

## Opus

**Opus is decoded** (owner's decision on #764) although no published symphonia (0.5.5 or 0.6.1) has an Opus codec: symphonia's Ogg demuxer already yields the packets, and `src/opus.rs` registers an `AudioDecoder` for `CODEC_ID_OPUS` beside symphonia's own (`codecs()` in `lib.rs`; `CodecRegistry::register_audio_decoder`) that wraps the decoder of `rusty-opus` 1.x (pure Rust, BSD-3-Clause, bit-exact on the 12 RFC 6716 / RFC 8251 decoder vectors, `unsafe` only in its SIMD kernels, listed in its `UNSAFE.md`; the crate `audio-engine` already writes Opus with; libopus bindings stay out to keep a C build out of the three installers). Until #1285 it wrapped `opus-decoder` 0.1, whose CELT inverse transform computed every sine and cosine per call (an O(n²) transform), so a 5-minute stereo file took 162 s to decode; `rusty-opus` takes about 1 s, and its samples differ from `opus-decoder`'s by at most 2e-5 (16-bit rounding: `opus-decoder` gave 16-bit PCM, `rusty-opus` gives float as libopus's float decoder does). It is still a young crate, so every packet is decoded behind `catch_unwind` and a packet that fails stays in place as silence (in a shipped build too: the release profile unwinds, #908, and `opus.rs` refuses to compile under `panic = "abort"`).

Per RFC 7845 the output is always 48 kHz, the `OpusHead` pre-skip is dropped and its output gain (Q7.8 dB) applied by `opus.rs`, and the end is cut to `last granule - pre_skip` frames read from the file's last Ogg page (`last_granule`; symphonia's own delay and padding for Opus are not used, they misread a one-page file), so a file's length is `ffprobe`'s less the pre-skip, to the frame.

Only mono and stereo are opened (mapping family 0, or family 1 with a plain one- or two-channel table); surround, ambisonics and any other family fail with `DecodeError::UnsupportedOpusLayout`, which names the layout. A chained Ogg (two logical streams) or a damaged file is not end-trimmed. WebM and Matroska (`.webm`, `.mka`) are not importable extensions, but the `mkv` feature (a default of symphonia 0.5.5, named in `Cargo.toml` since 0.6.1) opens one whose bytes reach the decoder, Opus in WebM included.

## Other formats

Not decoded anywhere: a bare `.aac` (ADTS) file.

## symphonia and pinned output

**symphonia 0.6.1 decodes every file to 0.5.5's samples** (measured bit for bit on the fixtures and on files of every format above; `tests/pinned_output.rs` pins each fixture's frames and an FNV-1a hash of its samples), because the features are named with the defaults off (0.6's default `opt-simd` moves Vorbis samples by up to 3e-7) and `src/compat.rs` keeps what 0.6 changed: gapless playback off (0.6 trims an MP3's LAME delay and padding and Ogg's end padding by default), no audio for a Vorbis stream's first packet, MP3 and Vorbis clamped to [-1, 1], and AIFF read forward-only (0.6, given a seekable source, skips over the sound data to read later chunks and refuses a file cut short inside it).

Dropping one of these changes what an import gives and is the owner's call. 0.6.1 differs from 0.5.5 only where 0.5.5 was wrong or refused: an AIFF with a chunk after its sound data no longer ends in 8 bytes of that chunk's header read as audio, Matroska PCM opens, and a few files that fail in both fail with another variant (an AIFF whose COMM chunk follows SSND: `NoAudioTrack` in 0.5.5, `Corrupt` now; an RF64 WAV or a 300-byte MP3 fragment: `Corrupt` in 0.5.5, `UnsupportedCodec` now).

## Fixtures

Fixtures are in `crates/audio-decoder/tests/fixtures/` with the ffmpeg commands that made them in its README (ffmpeg has no HE-AAC encoder, so the three HE-AAC files were made with `afconvert` on a GitHub macOS runner; their commands are there too).
