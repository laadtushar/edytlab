//! `load` tool — decode a file and add a new track to the session.
//!
//! Phase 1 simplification was: `load` REPLACES the head's session state
//! with a fresh single-track session. M21 lifts that — a `load` against
//! an existing session APPENDS a new track. There is still no head?
//! Then we create a new session as before. The session-rate stays at the
//! first-loaded source's rate (subsequent loads at a different rate are
//! resampled to the project rate at render time, per M21 acceptance #3).
//!
//! Render-graph invariant: the M22 streaming renderer opens every clip
//! source via `WavStreamReader` (hound, WAV-only). The decoder opens more
//! formats (`audio_decoder::supported_extensions()`: mp3, flac, ogg, opus, aiff,
//! and M4A: ALAC everywhere, AAC on macOS and Windows, ...), so a load of a non-WAV source would
//! resolve here but blow up at render with
//! "Ill-formed WAVE file: no RIFF tag found". To keep the renderer
//! contract honest, anything that fails to open as a WAV is transcoded
//! to a CAS-addressed WAV under `<project>/.audiograph/derived/<hash>.wav`
//! and the clip is pointed at that path instead.
//!
//! A WAV that does open stays where it is, with one exception: a file
//! inside the project's own `.audiograph/` that the store does not own is
//! copied into `derived/` as well (#580). `previews/` and `auditions/` are
//! bounded caches that evict their oldest entries, so a clip that named
//! one would lose its audio the next time the cache filled.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};
use session::{
    BusGraph, Clip, KeyMap, SessionNode, SessionState, TempoMap, Track, TrackId, Transcript,
};

use audio_decoder::{DecodedAudio, WavStreamReader};
use session::audio_store::{AudioFolder, AudioName, AudioStore};

use crate::schema::{anthropic_tool, object_schema};
use crate::tool::util::{
    attach_render_warnings, copy_cut_short_into, copy_wav_into, parse_args, set_session_length,
};
use crate::{Tool, ToolContext, ToolResult};

#[derive(Debug, Deserialize)]
struct Args {
    path: String,
    /// The new track's name; the file's name when absent or blank.
    #[serde(default)]
    name: Option<String>,
}

pub struct LoadTool;

impl Tool for LoadTool {
    fn name(&self) -> &'static str {
        "load"
    }

    fn schema(&self) -> Value {
        anthropic_tool(
            "load",
            "Decode an audio file and add it to the session as a new track. Opens WAV, MP3, FLAC, Ogg Vorbis, Opus (mono or stereo), AIFF and Apple Lossless (ALAC) M4A everywhere, and AAC M4A on macOS and Windows; AAC M4A on Linux and multichannel Opus are not supported (ask the user to convert only those). With no current head this creates a fresh single-track session; otherwise the file is appended as a new track on the current head, leaving existing tracks intact. `name` names the new track (default: the file's name). Returns the new session node id, the new track's index, and the source's sample rate, length, and channel count.",
            object_schema(&[("path", "string", true), ("name", "string", false)]),
        )
    }

    // Reads a file outside the session and appends one node. Run again on a
    // newer head it adds the track there; its transcode is put in place whole
    // under its content hash (#421).
    fn runs_off_the_lock(&self) -> bool {
        true
    }

    fn invoke(&self, args: Value, ctx: &mut ToolContext) -> crate::Result<ToolResult> {
        let args: Args = match parse_args(args) {
            Ok(a) => a,
            Err(r) => return Ok(r),
        };
        // A name the caller gave is checked before any audio is read; a
        // blank one means "use the file's name", as it always has.
        let given_name = match args.name.as_deref().map(str::trim) {
            Some(n) if !n.is_empty() => match crate::names::checked_name("the track name", n) {
                Ok(n) => Some(n),
                Err(e) => return Ok(ToolResult::Error(e)),
            },
            _ => None,
        };

        let path = PathBuf::from(&args.path);
        if !path.exists() {
            return Ok(ToolResult::Error(format!(
                "file not found: {}",
                path.display()
            )));
        }

        let (decoded, _held) = match crate::audio_budget::decode_file(&path) {
            Ok(d) => d,
            Err(e) => return Ok(ToolResult::Error(crate::audio_budget::decode_refused(e))),
        };

        let chans = decoded.channels as usize;
        if chans == 0 {
            return Ok(ToolResult::Error("decoded source has 0 channels".into()));
        }
        let length_samples = (decoded.samples.len() / chans) as u64;
        // A track past the ceiling could be loaded but never edited.
        if let Err(msg) = crate::output_size::check_loaded(length_samples, decoded.sample_rate) {
            return Ok(ToolResult::Error(msg));
        }
        let source_hash =
            crate::provenance::audio_hash(&decoded.samples, decoded.sample_rate, decoded.channels);

        // The renderer opens clip sources via the WAV-only streaming
        // reader. If the original file isn't a WAV the streaming reader
        // can open, transcode `decoded` to a CAS-addressed WAV in the
        // project and point the clip there. WAV sources that the streaming
        // reader accepts are used as-is so the byte-identity guarantee
        // for unity-passthrough renders still holds — unless the file is
        // one of the project's own caches' entries, which is copied
        // (#580).
        // On a server a clip may only name a file in the project's audio
        // store, the rule its open holds it to (#1367), so anything else, a
        // file elsewhere in the user's folder or in the project's exports
        // included, is imported, as an upload is (ADR 0013 §4). The copy is
        // asked of the storage limit first, like any write.
        let placed = if crate::tool::util::server_project_rules()
            && !session::audio_store::in_store(ctx.store.project_dir(), &path)
        {
            match crate::output_size::admit_stored(
                length_samples as f64,
                decoded.channels as usize,
                decoded.sample_rate,
            ) {
                Ok(()) => import_into_project(ctx.store.project_dir(), &path, &decoded),
                Err(refusal) => Err(refusal),
            }
        } else {
            ensure_streamable_wav(ctx.store.project_dir(), &path, &decoded)
        };
        let source_path = match placed {
            Ok(p) => p,
            Err(msg) => return Ok(ToolResult::Error(msg)),
        };

        // A caller's name wins: a take the window recorded is stored under
        // the hash of its bytes (#1201), which is no name for a track.
        let name = match &given_name {
            Some(n) => n.clone(),
            None => name_from_file(&path),
        };
        let track = Track {
            id: TrackId::new(),
            name,
            clips: vec![Clip {
                source_path,
                start_in_track: 0,
                source_offset: 0,
                length: length_samples,
                content_hash: None,
                time_stretch_factor: None,
                pitch_shift_semitones: None,
                beat_grid: None,
                volume_envelope: Vec::new(),
                volume_envelope_frames: session::EnvelopeFrames::default(),
            }],
            gain_db: 0.0,
            pan: 0.0,
            muted: false,
            soloed: false,
            effects: Vec::new(),
            sends: Vec::new(),
        };

        // If there's already a head, append; otherwise create a fresh session.
        let (mut state, track_index) = match ctx.store.head() {
            Some(head) => match ctx.store.get(head) {
                Ok(node) => {
                    let mut s = node.state;
                    let new_index = s.tracks.len();
                    s.tracks.push(track);
                    // The session's `length_samples` is the furthest any
                    // clip reaches in session frames (#678). Project sample
                    // rate is whatever the first load established —
                    // mismatched sources are resampled at render time, so
                    // this track's frames are converted, not compared.
                    set_session_length(&mut s);
                    (s, new_index)
                }
                Err(e) => return Ok(ToolResult::Error(format!("failed to read head node: {e}"))),
            },
            None => {
                let s = SessionState {
                    tracks: vec![track],
                    bus_routing: BusGraph::default(),
                    master_chain: Vec::new(),
                    tempo_map: TempoMap::default(),
                    key_map: None::<KeyMap>,
                    transcript: None::<Transcript>,
                    sample_rate: decoded.sample_rate,
                    length_samples,
                    annotations: Vec::new(),
                    sync_lock: false,
                };
                (s, 0)
            }
        };

        // On a server, a track past the project's cap is refused before
        // anything is appended (#1351).
        if let Err(refusal) = crate::tool::util::admit_project_state(ctx.store, &mut state) {
            return Ok(ToolResult::Error(refusal));
        }
        let node = SessionNode {
            // `parent` and `id` are overwritten by `Store::append`.
            id: session::NodeId([0u8; 32]),
            parent: None,
            created_at: Utc::now(),
            label: Some(format!("load {}", path.display())),
            reasoning: None,
            state,
            op: None,
        };

        let id = match ctx.store.append(node) {
            Ok(id) => id,
            Err(e) => return Ok(ToolResult::Error(format!("session append failed: {e}"))),
        };

        // Close the op over the file it read (#163). `load` reads from
        // outside the session by definition, and until this was recorded
        // every chain was unreplayable at its root — which is why
        // `storage_report` showed zero rebuildable history for an
        // ordinary session. Pinning the *audio* rather than the path
        // means a source that moved is still recognised, and one that
        // changed is refused by name rather than silently substituted.
        // A name the caller gave is recorded with the op, so a replay
        // (`apply_recipe`, a rebuild) names the track the same; with none,
        // the params stay `{path}`, as every node before #1201 has them.
        let params = match &given_name {
            Some(n) => json!({ "path": args.path, "name": n }),
            None => json!({ "path": args.path }),
        };
        let op = session::NodeOp::new(
            "load".to_string(),
            params,
            env!("CARGO_PKG_VERSION").to_string(),
        )
        .with_inputs(json!({
            "source": {
                "path": path.display().to_string(),
                "audio_hash": source_hash,
            }
        }));
        if let Err(e) = ctx.store.set_op(id, op) {
            tracing::warn!(error = %e, "failed to record load provenance");
        }

        let mut out = json!({
            "node_id": id.to_hex(),
            "track_index": track_index,
            "sample_rate": decoded.sample_rate,
            "length_samples": length_samples,
            "channels": decoded.channels,
            "summary": format!(
                "Loaded {} ({} ch, {} Hz, {} samples) as track {} on session head {}",
                path.display(),
                decoded.channels,
                decoded.sample_rate,
                length_samples,
                track_index,
                id.to_hex(),
            ),
        });
        // Audio of the file that did not make it into the track.
        attach_render_warnings(&mut out, &decoded.warnings);
        Ok(ToolResult::Ok(out))
    }
}

/// Return a path to a WAV the M22 streaming renderer can read.
///
/// If `src` already opens cleanly via `WavStreamReader`, returns it
/// unchanged so the unity-passthrough byte-identity path still applies —
/// unless it is a file the project's own bounded caches hold (see
/// [`is_unowned_store_file`]). Those are copied, byte for byte, into the
/// project's CAS storage instead (#580).
///
/// Otherwise, writes `decoded` to a CAS-addressed WAV at
/// `<project>/.audiograph/derived/<hash>.wav` and returns that path. The hash is
/// over sample-rate, channel count and little-endian sample bytes, so
/// the same audio always lands on the same name — whether it is the same
/// file re-loaded or a copy of it from somewhere else.
fn ensure_streamable_wav(
    project_dir: &Path,
    src: &Path,
    decoded: &DecodedAudio,
) -> Result<PathBuf, String> {
    let streamable = WavStreamReader::open(src).is_ok();
    if streamable && !is_unowned_store_file(project_dir, src) {
        return Ok(src.to_path_buf());
    }
    let how = if streamable {
        Into::Copy
    } else {
        Into::Transcode
    };
    copy_into_derived(project_dir, src, decoded, how, Existing::Keep)
}

/// Put the audio of `src` into the project's `derived/` folder and return
/// the file there, even when `src` is a WAV the renderer could read where it
/// is: the import the hosted version does for an upload (ADR 0013 §4,
/// "Uploads are imported, not referenced"). A clip that named the staged
/// upload would be a file Save As does not carry and a delete of the
/// project's original would take with it; the store's own file is carried
/// and rebound like every edit's output.
///
/// The same file as `load` makes of a non-WAV source, or of a WAV in one of
/// the project's caches, under the same name, so an upload of audio the
/// project already has lands on the file it already has.
///
/// Copied byte for byte when a render can seek in it
/// ([`WavStreamReader::open_seekable`]), so a render can close it between
/// reads and open it again where it stopped (`audio_engine::open_sources`).
/// A WAV whose data chunk runs past the end of the file (a copy cut short,
/// a recording a crash stopped) is copied with a header that counts the
/// whole frames it holds, at its own depth, which makes it one a render can
/// seek in. Any other WAV the renderer can read only from its start is
/// transcoded like any other format. Either way the hosted version never
/// holds a file it must keep open for a whole render, and never writes a
/// copy bigger than a 16-bit transcode or the upload itself.
pub fn import_into_project(
    project_dir: &Path,
    src: &Path,
    decoded: &DecodedAudio,
) -> Result<PathBuf, String> {
    let how = if WavStreamReader::open_seekable(src).is_some() {
        Into::Copy
    } else if WavStreamReader::open(src).is_ok() {
        Into::CopyCountingFrames
    } else {
        Into::Transcode
    };
    copy_into_derived(project_dir, src, decoded, how, Existing::KeepIfSeekable)
}

/// What becomes of a file already under the name an import takes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Existing {
    /// Kept: the name is the audio's.
    Keep,
    /// Kept only if a render can seek in it; replaced otherwise. An upload
    /// an earlier version stored byte for byte that a render can read only
    /// from its start is replaced by this import, so "import those files
    /// again" (`audio_engine::Error::TooManySources`) clears the refusal.
    KeepIfSeekable,
}

/// How a source becomes the project's file.
#[derive(Clone, Copy)]
enum Into {
    /// Byte for byte: the renderer reads it as it is.
    Copy,
    /// Its bytes, with a header that counts the frames the file holds, if
    /// its data chunk runs past its end; transcoded if not.
    CopyCountingFrames,
    /// Decoded and written again as a 16-bit WAV.
    Transcode,
}

fn copy_into_derived(
    project_dir: &Path,
    src: &Path,
    decoded: &DecodedAudio,
    how: Into,
    existing: Existing,
) -> Result<PathBuf, String> {
    // Inside the project (#156). A transcode is derived audio, and
    // derived audio that lives beside the user's source file is audio
    // the project does not contain. The audio store makes the folder.

    // The source path is deliberately NOT hashed (#160). It used to be,
    // which meant the same audio imported from two locations — a copy, a
    // move, a re-download — produced two different names and was stored
    // twice, at roughly 55 MB per re-import for a five-minute stereo
    // file. That defeats content addressing for exactly the case it
    // exists to serve: two files whose samples, rate and channel count
    // all match *are* the same audio for every purpose this store has.
    //
    // Dropping it does not risk collisions. The hash still covers every
    // property of the decoded audio, so two genuinely different files
    // cannot land on one name without colliding blake3 itself.
    //
    // The convention — rate, channels, then samples as little-endian
    // bytes — lives in `provenance::audio_hash` and is shared with the
    // hash `load` records in the node op, so the name a transcode lands
    // on and the identity a replay checks are the same number.
    let stem = AudioName::of_samples(&decoded.samples, decoded.sample_rate, decoded.channels);
    let audio_store = AudioStore::new(project_dir);
    let cas_path = audio_store.path_of(AudioFolder::Derived, &stem);

    let put = |fill: &dyn Fn(&Path) -> Result<(), String>| match existing {
        Existing::Keep => audio_store.put_with(AudioFolder::Derived, &stem, fill),
        Existing::KeepIfSeekable => audio_store.put_verified(
            AudioFolder::Derived,
            &stem,
            |there| WavStreamReader::open_seekable(there).is_some(),
            fill,
        ),
    };
    let transcode = || {
        put(&|tmp: &Path| {
            audio_engine::write_wav(&decoded.samples, decoded.sample_rate, decoded.channels, tmp)
                .map_err(|e| e.to_string())
        })
        .map_err(|e| format!("failed to transcode {} -> {cas_path}: {e}", src.display()))
    };
    // A copy takes the name a transcode of it would take, so a cache entry
    // and the file it was rendered from are one file here.
    match how {
        Into::Copy => put(&|tmp: &Path| copy_wav_into(src, tmp))
            .map_err(|e| format!("failed to copy {} -> {cas_path}: {e}", src.display())),
        Into::CopyCountingFrames => {
            let frames = (decoded.samples.len() / usize::from(decoded.channels.max(1))) as u64;
            put(&|tmp: &Path| copy_cut_short_into(src, tmp, frames)).or_else(|_| transcode())
        }
        Into::Transcode => transcode(),
    }
}

/// Whether `src` is a file inside this project's `.audiograph/` that the
/// store does not own (#580), and so must not be the source a clip names.
///
/// What the store owns there is `derived/` and `clipboard/`: content-
/// addressed audio that the clips and the history name, that Save As
/// carries to a copy of the project (`relocate::rebind` finds either by
/// name), and that reclaim only removes under rules that start from which
/// nodes name it. A clip pointing into one is a clip pointing at the
/// project's own audio, as every edit's output does.
///
/// Everything else under `.audiograph/` is a cache, a record or a
/// scratch area, and is the store's to delete without asking what names
/// it: `previews/` and `auditions/` evict their oldest entries to stay
/// under a cap, and the ML tools' `stem-cache/` and `inference-cache/` are
/// the same kind of thing. Deciding by "not one of the two the store
/// owns" rather than by listing the caches means the next cache someone
/// adds is covered without anyone remembering this function.
///
/// Judged by where the path resolves to, not how it was spelled: a `..`
/// or a link from outside the project to an entry in a cache dangles
/// when the entry is evicted as surely as the entry's own path does. Only
/// *this* project's store counts: a folder that happens to be called
/// `previews` is the user's own.
fn is_unowned_store_file(project_dir: &Path, src: &Path) -> bool {
    let store = project_dir.join(session::STORE_DIR);
    let store = std::fs::canonicalize(&store).unwrap_or(store);
    let Ok(src) = std::fs::canonicalize(src) else {
        return false;
    };
    let Ok(inside) = src.strip_prefix(&store) else {
        return false;
    };
    // The store's folders by name (`derived/`, `clipboard/`; `generated/`
    // never sits under `.audiograph/`, so naming it here changes nothing).
    let owned: Vec<&str> = AudioFolder::ALL.iter().map(|f| f.name()).collect();
    !inside
        .components()
        .next()
        .is_some_and(|top| owned.iter().any(|dir| top.as_os_str() == OsStr::new(dir)))
}

/// The track name a file gives when the caller named none: its stem, with
/// control characters dropped and cut to [`crate::names::MAX_NAME_CHARS`].
/// A file is not refused for its name, which the person did not type here.
/// The cut is by character, so a name whose 120th character falls inside a
/// combined glyph (an accent, a joined emoji) shows that glyph broken.
fn name_from_file(path: &Path) -> String {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let name: String = stem
        .chars()
        .filter(|c| !c.is_control())
        .take(crate::names::MAX_NAME_CHARS)
        .collect();
    let name = name.trim();
    if name.is_empty() {
        "track".to_string()
    } else {
        name.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// Audio the decoder had to leave out is in the load's own answer.
    #[test]
    fn a_load_says_what_of_the_file_was_left_out() {
        let dir = TempDir::new().unwrap();
        let fixtures = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../audio-decoder/tests/fixtures"
        );
        let mut joined =
            std::fs::read(format!("{fixtures}/tones_440_880_stereo_48000.ogg")).unwrap();
        joined.extend(std::fs::read(format!("{fixtures}/tone_440_mono_44100.ogg")).unwrap());
        let path = dir.path().join("joined.ogg");
        std::fs::write(&path, joined).unwrap();
        let mut store = session::Store::open(dir.path()).unwrap();
        let mut clipboard = None;
        let mut ctx = ToolContext {
            store: &mut store,
            user_message: "",
            clipboard: &mut clipboard,
            allowed_tools: None,
        };
        let args = json!({ "path": path });
        let ToolResult::Ok(out) = LoadTool.invoke(args, &mut ctx).unwrap() else {
            panic!("the load failed");
        };
        assert_eq!(out["warnings"].as_array().unwrap().len(), 1, "{out}");
        assert!(
            out["summary"].as_str().unwrap().contains("Warning:"),
            "{out}"
        );
    }

    fn write_wav(path: &Path, samples: &[f32], sr: u32, ch: u16) {
        let spec = hound::WavSpec {
            channels: ch,
            sample_rate: sr,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for &s in samples {
            w.write_sample((s * i16::MAX as f32) as i16).unwrap();
        }
        w.finalize().unwrap();
    }

    #[test]
    fn wav_source_is_passed_through() {
        let dir = TempDir::new().unwrap();
        let wav = dir.path().join("a.wav");
        write_wav(&wav, &[0.0; 1024], 44_100, 1);
        let decoded = audio_decoder::decode_file(&wav).unwrap();
        let out = ensure_streamable_wav(dir.path(), &wav, &decoded).unwrap();
        assert_eq!(out, wav, "real WAV must not be re-encoded");
    }

    #[test]
    fn non_wav_source_is_transcoded_to_cas_wav() {
        let dir = TempDir::new().unwrap();
        // A bogus path that pretends to be mp3. `decode_file` is not
        // called here — we hand-build a `DecodedAudio` and rely on the
        // `WavStreamReader::open` probe to fail because the file is
        // either absent or not a WAV.
        let fake = dir.path().join("song.mp3");
        std::fs::write(&fake, b"not a wav").unwrap();
        let decoded = DecodedAudio {
            samples: vec![0.0; 2048],
            sample_rate: 48_000,
            channels: 2,
            warnings: Vec::new(),
        };
        let out = ensure_streamable_wav(dir.path(), &fake, &decoded).unwrap();
        assert_ne!(out, fake, "non-WAV source must be transcoded");
        // The renderer must be able to open the result.
        WavStreamReader::open(&out).expect("transcoded file is a valid WAV");
        assert!(
            out.starts_with(dir.path().join(".audiograph").join("derived")),
            "a transcode belongs inside the project: {}",
            out.display()
        );
    }

    /// A WAV at `<project>/.audiograph/<sub>/<name>`.
    fn wav_in_store(project: &Path, sub: &str, name: &str) -> PathBuf {
        let folder = project.join(".audiograph").join(sub);
        std::fs::create_dir_all(&folder).unwrap();
        let wav = folder.join(name);
        write_wav(&wav, &[0.25; 1024], 44_100, 1);
        wav
    }

    /// What `load` would point a clip at for `src`.
    fn source_for(project: &Path, src: &Path) -> PathBuf {
        let decoded = audio_decoder::decode_file(src).unwrap();
        ensure_streamable_wav(project, src, &decoded).unwrap()
    }

    fn derived_of(project: &Path) -> PathBuf {
        project.join(".audiograph").join("derived")
    }

    /// **#580.** Every place under `.audiograph/` that the store does not own
    /// is copied, not only the two caches that exist today: the next cache
    /// someone adds evicts its entries the same way.
    #[test]
    fn a_wav_the_store_does_not_own_is_copied_into_derived() {
        for sub in [
            "previews",
            "auditions",
            "stem-cache/htdemucs/abc123",
            "inference-cache",
            // A file directly in the store folder, beside `head`.
            "",
            // A cache that does not exist yet.
            "some-future-cache",
        ] {
            let dir = TempDir::new().unwrap();
            let wav = wav_in_store(dir.path(), sub, "entry.wav");

            let out = source_for(dir.path(), &wav);

            assert_ne!(out, wav, "{sub:?}: a cache entry must not be referenced");
            assert_eq!(out.parent().unwrap(), derived_of(dir.path()), "{sub:?}");
            assert_eq!(
                std::fs::read(&out).unwrap(),
                std::fs::read(&wav).unwrap(),
                "{sub:?}: the copy is the file's own bytes"
            );
            // The source is left alone: it is the cache's to evict.
            assert!(wav.is_file(), "{sub:?}");
        }
    }

    /// The store's own audio is already where a clip should point, and
    /// reclaim knows which nodes name it. Copying it would make a second
    /// file for no reason.
    #[test]
    fn the_stores_own_audio_is_referenced_in_place() {
        for sub in ["derived", "clipboard"] {
            let dir = TempDir::new().unwrap();
            let wav = wav_in_store(dir.path(), sub, "0123abcd.wav");

            let out = source_for(dir.path(), &wav);

            assert_eq!(out, wav, "{sub}: the store's own file stays where it is");
        }
    }

    /// A folder called `previews` that is not under the project's
    /// `.audiograph/` is a user's folder.
    #[test]
    fn a_user_folder_named_like_a_cache_is_not_a_cache() {
        let dir = TempDir::new().unwrap();
        for name in ["previews", "auditions", "derived", "stem-cache"] {
            let folder = dir.path().join(name);
            std::fs::create_dir_all(&folder).unwrap();
            let wav = folder.join("take.wav");
            write_wav(&wav, &[0.25; 1024], 44_100, 1);

            assert_eq!(source_for(dir.path(), &wav), wav, "{}", wav.display());
        }
        assert!(!derived_of(dir.path()).exists(), "nothing was copied");
    }

    /// A path is judged by where it resolves to, not how it is spelled.
    #[test]
    fn a_path_that_climbs_into_a_cache_is_still_copied() {
        let dir = TempDir::new().unwrap();
        let wav = wav_in_store(dir.path(), "previews", "entry.wav");
        std::fs::create_dir_all(derived_of(dir.path())).unwrap();
        let climbing = derived_of(dir.path())
            .join("..")
            .join("previews")
            .join("entry.wav");

        let out = source_for(dir.path(), &climbing);

        assert_ne!(out, climbing);
        assert_eq!(out.parent().unwrap(), derived_of(dir.path()));
        assert!(wav.is_file());
    }

    /// A link from outside the project to a cache entry dangles when the
    /// entry goes, as the entry's own path does.
    #[cfg(unix)]
    #[test]
    fn a_symlink_to_a_cache_entry_is_copied() {
        let dir = TempDir::new().unwrap();
        let wav = wav_in_store(dir.path(), "auditions", "entry.wav");
        let elsewhere = TempDir::new().unwrap();
        let link = elsewhere.path().join("take.wav");
        std::os::unix::fs::symlink(&wav, &link).unwrap();

        let out = source_for(dir.path(), &link);

        assert_ne!(out, link);
        assert_eq!(out.parent().unwrap(), derived_of(dir.path()));
    }

    /// The same audio from two cache entries (or an entry and a transcode
    /// of it) is one file, whichever way it arrived.
    #[test]
    fn an_import_copies_even_a_wav_that_could_stay_where_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path().join("upload.wav");
        write_wav(&staged, &[0.0, 0.25, -0.25, 0.5], 48_000, 1);
        let decoded = audio_decoder::decode_file(&staged).unwrap();
        let out = import_into_project(dir.path(), &staged, &decoded).unwrap();
        assert_eq!(out.parent().unwrap(), derived_of(dir.path()));
        assert_eq!(
            std::fs::read(&out).unwrap(),
            std::fs::read(&staged).unwrap()
        );
        // What `load` would make of the same audio from a cache: one name.
        assert_eq!(out, source_for(dir.path(), &out));
    }

    /// A WAV in `spec` holding `frames` frames of a loud ramp (floats past
    /// full scale), cut `cut` bytes short of what its header says.
    fn write_cut_short_as(path: &Path, spec: hound::WavSpec, frames: u32, cut: usize) {
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for n in 0..frames * u32::from(spec.channels) {
            let x = ((n % 200) as f32 / 100.0 - 1.0) * 1.5;
            match spec.sample_format {
                hound::SampleFormat::Float => w.write_sample(x).unwrap(),
                hound::SampleFormat::Int => w
                    .write_sample((x.clamp(-1.0, 1.0) * 8_388_607.0) as i32)
                    .unwrap(),
            }
        }
        w.finalize().unwrap();
        let bytes = std::fs::read(path).unwrap();
        std::fs::write(path, &bytes[..bytes.len() - cut]).unwrap();
        assert!(WavStreamReader::open(path).is_ok());
        assert!(WavStreamReader::open_seekable(path).is_none());
    }

    fn stream_all(path: &Path) -> Vec<f32> {
        let mut r = WavStreamReader::open(path).unwrap();
        let channels = usize::from(r.channels());
        let mut all = Vec::new();
        let mut block = vec![0.0; 1024 * channels];
        loop {
            let got = r.read_frames(&mut block).unwrap();
            if got == 0 {
                return all;
            }
            all.extend_from_slice(&block[..got * channels]);
        }
    }

    /// An upload cut short of what its header says (a copy cut short, a
    /// recording a crash stopped) keeps its depth: it is stored with a
    /// header that counts the whole frames it holds, a render can seek in
    /// it, and it plays and decodes as the upload does, floats past full
    /// scale included. Cut mid-frame, mid-sample, and with an odd number of
    /// bytes left (the pad byte).
    #[test]
    fn an_import_of_a_cut_short_wav_keeps_its_depth() {
        let spec = |channels, bits, sample_format| hound::WavSpec {
            channels,
            sample_rate: 48_000,
            bits_per_sample: bits,
            sample_format,
        };
        for (spec, frames, cut) in [
            (spec(2, 24, hound::SampleFormat::Int), 3_001, 4),
            (spec(1, 32, hound::SampleFormat::Float), 3_000, 1),
            (spec(1, 24, hound::SampleFormat::Int), 3_002, 3),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let staged = dir.path().join("upload.wav");
            write_cut_short_as(&staged, spec, frames, cut);
            let decoded = audio_decoder::decode_file(&staged).unwrap();

            let out = import_into_project(dir.path(), &staged, &decoded).unwrap();

            assert_eq!(out.parent().unwrap(), derived_of(dir.path()));
            assert!(WavStreamReader::open_seekable(&out).is_some(), "{spec:?}");
            let stored = hound::WavReader::open(&out).unwrap().spec();
            assert_eq!(
                (stored.bits_per_sample, stored.sample_format),
                (spec.bits_per_sample, spec.sample_format)
            );
            let (upload, copy) = (
                std::fs::read(&staged).unwrap(),
                std::fs::read(&out).unwrap(),
            );
            assert!(copy.len() <= upload.len() + 1, "{spec:?}");
            // What a render reads of the copy, to its end, is what the
            // upload decodes to. (Read past its last whole frame, the upload
            // itself answers an error; a render never asks it to, since a
            // clip is as long as the frames the file holds.)
            assert_eq!(stream_all(&out), decoded.samples, "{spec:?}");
            let again = audio_decoder::decode_file(&out).unwrap();
            assert_eq!(again.samples, decoded.samples, "{spec:?}");
            if spec.sample_format == hound::SampleFormat::Float {
                assert!(again.samples.iter().any(|x| *x > 1.0));
            }
            let stem =
                AudioName::of_samples(&decoded.samples, decoded.sample_rate, decoded.channels);
            assert_eq!(out.file_stem().unwrap().to_string_lossy(), stem.as_str());
        }
    }

    /// A copy an earlier version stored byte for byte from a cut-short
    /// upload, which a render can read only from its start, is replaced when
    /// the same file is imported again, so "import those files again"
    /// clears the refusal. A seekable file under the name is kept.
    #[test]
    fn importing_again_replaces_a_stored_copy_a_render_cannot_seek_in() {
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 24,
            sample_format: hound::SampleFormat::Int,
        };
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path().join("upload.wav");
        write_cut_short_as(&staged, spec, 3_001, 6);
        let decoded = audio_decoder::decode_file(&staged).unwrap();
        let stem = AudioName::of_samples(&decoded.samples, decoded.sample_rate, decoded.channels);
        let stored = AudioStore::new(dir.path())
            .path_of(AudioFolder::Derived, &stem)
            .as_path()
            .to_path_buf();
        std::fs::create_dir_all(stored.parent().unwrap()).unwrap();
        std::fs::copy(&staged, &stored).unwrap();
        assert!(WavStreamReader::open_seekable(&stored).is_none());

        let out = import_into_project(dir.path(), &staged, &decoded).unwrap();

        assert_eq!(out, stored);
        assert!(WavStreamReader::open_seekable(&out).is_some());
        let kept = std::fs::read(&out).unwrap();
        import_into_project(dir.path(), &staged, &decoded).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), kept);
    }

    /// 24 valid bits in 4-byte samples, written as the WAV format places
    /// them, can be read in parts since #1379: an upload of one is kept byte
    /// for byte.
    #[test]
    fn an_import_keeps_a_24_bit_file_in_4_byte_samples_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path().join("upload.wav");
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../audio-decoder/tests/fixtures/wav_24_in_32_ffmpeg.wav"),
            &staged,
        )
        .unwrap();
        let decoded = audio_decoder::decode_file(&staged).unwrap();
        let out = import_into_project(dir.path(), &staged, &decoded).unwrap();
        assert_eq!(
            std::fs::read(&out).unwrap(),
            std::fs::read(&staged).unwrap()
        );
    }

    #[test]
    fn copies_of_the_same_audio_share_a_name() {
        let dir = TempDir::new().unwrap();
        let a = wav_in_store(dir.path(), "previews", "a.wav");
        let b = wav_in_store(dir.path(), "auditions", "b.wav");

        let out_a = source_for(dir.path(), &a);
        let out_b = source_for(dir.path(), &b);

        assert_eq!(out_a, out_b);
        assert_eq!(
            std::fs::read_dir(derived_of(dir.path())).unwrap().count(),
            1
        );
    }
}
