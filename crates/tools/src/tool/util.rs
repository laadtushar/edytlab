//! Shared helpers for individual tools.
//!
//! Tools that mutate state need to (1) load the current head's state,
//! (2) clone-and-modify it, and (3) append a new node. Argument
//! validation also has a few common patterns (track index in range,
//! sample range well-formed). Centralised here so each tool stays
//! focused on its semantics.

use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::Value;
use session::audio_store::{AudioFolder, AudioName, AudioStore};
use session::{Clip, EnvelopePoint, NodeId, SessionNode, SessionState, Track};

use crate::{ToolContext, ToolResult};

/// Gain of a volume envelope at `frame`, matching the render engine's
/// interpolation exactly: flat before the first point, flat after the
/// last, linear in between.
///
/// Duplicated here rather than shared with `audio-engine` because the
/// engine's copy is `pub(crate)` and this crate only needs it to *slice*
/// a curve, never to render one. If the two ever disagree, the engine is
/// the authority — a slice that interpolates differently would shift the
/// automation by a fraction of a dB at the boundary.
fn envelope_gain_db_at(points: &[EnvelopePoint], frame: u64) -> f32 {
    if points.is_empty() {
        return 0.0;
    }
    if frame <= points[0].time_samples {
        return points[0].gain_db;
    }
    let last = &points[points.len() - 1];
    if frame >= last.time_samples {
        return last.gain_db;
    }
    let pos = points.partition_point(|p| p.time_samples <= frame);
    let a = &points[pos - 1];
    let b = &points[pos];
    let alpha = (frame - a.time_samples) as f32 / (b.time_samples - a.time_samples) as f32;
    a.gain_db + alpha * (b.gain_db - a.gain_db)
}

/// Put the stored volume envelopes that are counted in project frames into
/// the clip's own frames (#677), where the slicing and merging helpers in
/// this file read them.
///
/// An envelope written before #677 carries no unit and means project
/// frames (see `session::EnvelopePoint`). On a clip at the session's rate
/// that is the same number as the clip's own frames, so it is left as it
/// is. On a clip at another rate it is converted, once, here: `cut_range`,
/// `trim`, `split_clip` and the rest cut by the clip's frames, and would
/// otherwise move the curve by the ratio between the two rates.
///
/// A clip whose source cannot be read keeps its envelope as it was: it
/// cannot be rendered either, and a read of the head is not the place to
/// fail.
pub(crate) fn envelopes_to_clip_frames(state: &mut SessionState) {
    let project_rate = u64::from(state.sample_rate.max(1));
    for clip in state
        .tracks
        .iter_mut()
        .flat_map(|t| t.clips.iter_mut())
        .filter(|c| {
            !c.volume_envelope.is_empty()
                && c.volume_envelope_frames == session::EnvelopeFrames::Project
        })
    {
        let Ok(rate) = clip_source_rate(clip) else {
            continue;
        };
        let rate = u64::from(rate);
        if rate == project_rate {
            continue;
        }
        let points = clip
            .volume_envelope
            .iter()
            .map(|p| EnvelopePoint {
                // Nearest frame: `u128` so a long envelope at a high rate
                // cannot overflow the multiply.
                time_samples: ((u128::from(p.time_samples) * u128::from(rate)
                    + u128::from(project_rate) / 2)
                    / u128::from(project_rate)) as u64,
                gain_db: p.gain_db,
            })
            .collect();
        clip.set_envelope(points);
    }
}

/// Restrict a clip's volume envelope to the window
/// `[from_frames, from_frames + len_frames)` and re-base it to zero.
///
/// Envelope times are relative to the clip's own start, so a tool that
/// cuts or splits a clip has to move them. Copying the points across
/// verbatim — which `split_clip` did — leaves the second half playing
/// the *beginning* of the curve: a fade-out written across a clip
/// restarts at full volume after the split.
///
/// Boundary points are synthesised at both ends so the surviving curve
/// keeps its shape. Without the one at 0 the sub-clip would start at
/// whatever gain the first *retained* point holds rather than the gain
/// the curve actually had there; without the one at `len_frames` the
/// tail would flatten off instead of continuing its ramp.
pub(crate) fn slice_envelope(
    points: &[EnvelopePoint],
    from_frames: u64,
    len_frames: u64,
) -> Vec<EnvelopePoint> {
    if points.is_empty() || len_frames == 0 {
        return Vec::new();
    }
    let end = from_frames.saturating_add(len_frames);
    let mut out = Vec::with_capacity(points.len() + 2);

    out.push(EnvelopePoint {
        time_samples: 0,
        gain_db: envelope_gain_db_at(points, from_frames),
    });
    for p in points {
        if p.time_samples > from_frames && p.time_samples < end {
            out.push(EnvelopePoint {
                time_samples: p.time_samples - from_frames,
                gain_db: p.gain_db,
            });
        }
    }
    out.push(EnvelopePoint {
        time_samples: len_frames,
        gain_db: envelope_gain_db_at(points, end),
    });

    // A window that lands entirely inside one flat segment produces the
    // same gain at both ends and nothing between; two identical points
    // say no more than one does.
    if out.len() == 2 && out[0].gain_db == out[1].gain_db {
        out.truncate(1);
    }
    out
}

/// Where [`flattened_track_wav`] keeps the flattened audio for `clips`,
/// without writing it.
///
/// No node names these files — they are a cache keyed by the clip list —
/// so the derived-audio sweep has to be told which ones the timeline is
/// showing, or it would take them for orphans (#98).
pub fn flattened_track_path(project_dir: &Path, clips: &[Clip]) -> PathBuf {
    // Inside the project (#156), not beside whichever source happened to
    // be first: a project has to contain the audio it points at, or it
    // is not a thing anyone can copy or move.
    // A read: the lane copy is looked up by path (`put_with` writes it).
    AudioStore::new(project_dir)
        .path_of(AudioFolder::Derived, &AudioName::of_lane(clips))
        .as_path()
        .to_path_buf()
}

/// Materialise a track's timeline as one WAV and return its path.
///
/// A track with a single clip already *is* a file on disk, and callers
/// that only need something to draw can use `source_path` directly. A
/// track split by a cut is not any single file, which is why the desktop
/// app's `list_tracks` reported no audio path for one at all and the
/// timeline lane came back blank.
///
/// The CAS name is hashed from the **clip descriptors**, not the audio.
/// That is what keeps this cheap enough to call from a listing: the same
/// clip list always yields the same audio, so a repeat call finds the
/// file already there and never touches the sources. Only a genuine miss
/// pays for a decode.
///
/// A miss streams: it reads each clip's source a chunk at a time and
/// writes the file as it goes, so memory does not grow with the track.
/// It used to decode every source whole first — for a one-hour stereo
/// recording, over a gigabyte of samples held at once to draw a lane.
pub fn flattened_track_wav(project_dir: &Path, clips: &[Clip]) -> Result<PathBuf, String> {
    flatten_track_file(project_dir, clips).map_err(|e| match e {
        FlattenError::OverBudget(sentence) | FlattenError::Failed(sentence) => sentence,
    })
}

/// Why [`flatten_track_file`] wrote no copy.
#[derive(Debug, Clone, PartialEq)]
pub enum FlattenError {
    /// The render meter in scope refused the copy: its sentence.
    OverBudget(String),
    /// Anything else.
    Failed(String),
}

/// [`flattened_track_wav`], telling a meter's refusal from a failure.
///
/// Every caller that makes a track copy comes through here (the lane,
/// `analyze_track`, `generate_click_track`, `transcribe`, `local_model`),
/// so this is the one place it is counted. A call that holds an edit slot
/// charged to the user's editing minutes (`edit_slot::paid_by_editing_time`:
/// a lane drawing, #1369, or an editing tool such as `analyze_track`,
/// #1372) already pays for the copy by that time, so it charges no render
/// time as well: before, one drawing or analysis of a cut hour cost half a
/// day's render allowance on top. Any other copy not yet written is charged
/// to the render meter in scope ([`audio_engine::meter::current`]; the
/// hosted server's, #1284) the time it takes to write, as a render is, and
/// refused before it starts when no render time is left. A copy has no stop
/// checks, so it is not stopped partway; laying out even thousands of clips
/// takes a fraction of a second (#1376). That
/// includes a model tool's: its heavy-job meter is in scope around every
/// tool call and charges nothing until the tool's permit is granted, after
/// the copy is laid out, so it cannot vouch for the copy (#1372). A copy
/// already written costs nothing, and with no meter in scope (the desktop,
/// the CLI) nothing is charged.
pub fn flatten_track_file(project_dir: &Path, clips: &[Clip]) -> Result<PathBuf, FlattenError> {
    let charge_render = !crate::edit_slot::paid_by_editing_time();
    if clips.is_empty() {
        return Err(FlattenError::Failed("track has no clips".to_string()));
    }

    // Through the store (#719): written to a temporary file and renamed
    // into place once whole. The name is trusted on sight, so a write cut
    // short (a crash, a full disk) must never be left under it: every later
    // listing would hand the timeline a truncated file and never write it
    // again. A lost race with another writer of the same clip list (a
    // listing and an analysis tool running off the store lock can, #421) is
    // not an error: the name is the hash of the clip list.
    let name = AudioName::of_lane(clips);
    let store = AudioStore::new(project_dir);
    let cas_path = store.path_of(AudioFolder::Derived, &name);
    let mut timed: Option<audio_engine::meter::Timed> = None;
    let mut refused: Option<String> = None;
    let put = store.put_with(AudioFolder::Derived, &name, |tmp| {
        // Only a miss reaches here: the store answers a written copy
        // without calling this.
        if charge_render {
            match audio_engine::meter::Timed::start() {
                Ok(t) => timed = Some(t),
                Err(sentence) => {
                    refused = Some(sentence.clone());
                    return Err(sentence);
                }
            }
        }
        let file = std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(tmp)
            .map_err(|e| e.to_string())?;
        write_track_timeline(clips, file, TIMELINE_CHUNK_FRAMES).map_err(|e| e.to_string())
    });
    match put {
        Ok(path) => Ok(path),
        Err(_) if refused.is_some() => Err(FlattenError::OverBudget(refused.unwrap_or_default())),
        Err(e) => {
            drop(timed);
            Err(FlattenError::Failed(format!(
                "failed to write {cas_path}: {e}"
            )))
        }
    }
}

/// The file a timeline lane draws for a track: its audio on the
/// *session's* time axis, so that second *t* of the file is second *t*
/// of the session (#348).
///
/// A single clip hands its source over untouched only when the source
/// *is* the clip at that place: placed at zero, read from the start, and
/// running to the source's end. That is the overwhelmingly common case —
/// a file just loaded — and it costs one header read. Anything else is
/// flattened. A clip moved to 0:30, or trimmed at the head, used to hand
/// over its whole source as well, and the lane drew 0:00 of the source
/// under 0:00 of the ruler — audio from some other time.
///
/// A source whose header cannot be read is handed over as it is, so the
/// lane reports the failure against the file, which says more than a
/// blank lane does. A flatten that fails leaves the lane blank, as a
/// multi-clip track always has.
pub fn lane_audio_path(project_dir: &Path, clips: &[Clip]) -> Option<PathBuf> {
    match clips {
        [] => None,
        [clip] if !lane_needs_flatten(clips) => Some(clip.source_path.clone()),
        _ => flattened_track_wav(project_dir, clips).ok(),
    }
}

/// Whether [`lane_audio_path`] writes a flattened copy of `clips` rather
/// than handing over a source as it is: any track but one clip that is its
/// whole source at zero. A caller that must meter or refuse the write asks
/// first (#1245); whether the copy is already written is
/// [`flattened_track_path`]'s `exists()`.
pub fn lane_needs_flatten(clips: &[Clip]) -> bool {
    match clips {
        [] => false,
        [clip] if clip.start_in_track == 0 && clip.source_offset == 0 => {
            matches!(
                audio_decoder::WavStreamReader::open(&clip.source_path),
                Ok(reader) if reader.total_frames() != clip.length
            )
        }
        _ => true,
    }
}

/// Frames per chunk when streaming a track's timeline: 64 Ki frames is
/// half a mebibyte of stereo samples per buffer, and a few hundred
/// chunks for an hour of audio.
const TIMELINE_CHUNK_FRAMES: usize = 1 << 16;

/// Write a track's timeline — every clip at its place, silence before
/// and between — to `out` as 16-bit PCM, `chunk_frames` at a time.
///
/// The same audio [`flatten_track`] lays out, sample for sample:
/// overlapping clips sum in clip order, and a source shorter than its
/// clip claims runs out into silence. Only the memory differs — two
/// chunk buffers, and a reader open only for the clips under the chunk
/// being written, so a track cut into a thousand clips does not hold a
/// thousand files open. Clips stacked over one another are bounded too:
/// past `audio_engine::open_sources::MAX_OPEN_SOURCES` open at once, a
/// clip's file is closed after each read and opened again at the same
/// frame for the next.
///
/// Clip sources are WAVs the streaming reader can open, which `load`
/// guarantees and the render engine already requires.
pub(crate) fn write_track_timeline(
    clips: &[Clip],
    out: std::fs::File,
    chunk_frames: usize,
) -> Result<(), String> {
    use audio_decoder::WavStreamReader;
    use audio_engine::open_sources::{OpenSources, Source, MAX_OPEN_SOURCES};

    let open = |clip: &Clip| {
        WavStreamReader::open(&clip.source_path)
            .map_err(|e| format!("failed to read {}: {e}", clip.source_path.display()))
    };

    // Every header first: a disagreement is reported before anything is
    // written, exactly as `flatten_track` reports it.
    let mut format: Option<(u32, u16)> = None;
    for clip in clips {
        let reader = open(clip)?;
        let (rate, channels) = (reader.sample_rate(), reader.channels());
        if channels == 0 {
            return Err(format!(
                "source {} has zero channels",
                clip.source_path.display()
            ));
        }
        match format {
            None => format = Some((rate, channels)),
            Some((r, c)) if (r, c) != (rate, channels) => {
                return Err(format!(
                    "track mixes formats across clips ({r} Hz / {c} ch vs \
                     {rate} Hz / {channels} ch in {}); split the edit per clip or render the track first",
                    clip.source_path.display()
                ));
            }
            Some(_) => {}
        }
    }
    let Some((sample_rate, channels)) = format else {
        return Err("track has no clips".to_string());
    };

    let stride = channels as usize;
    let chunk_frames = chunk_frames.max(1);
    let total = clips
        .iter()
        .map(|c| c.start_in_track.saturating_add(c.length))
        .max()
        .unwrap_or(0);

    let mut writer =
        audio_engine::WavChunkWriter::new(out, sample_rate, channels).map_err(|e| e.to_string())?;
    let mut mix = vec![0.0f32; chunk_frames * stride];
    let mut scratch = vec![0.0f32; chunk_frames * stride];
    // One slot per clip: opened at the first chunk it reaches, dropped
    // after the last, and closed between reads while too many are open.
    let budget = OpenSources::new(MAX_OPEN_SOURCES);
    let mut readers: Vec<Option<Source>> = clips.iter().map(|_| None).collect();

    let mut t = 0u64;
    while t < total {
        let n = (total - t).min(chunk_frames as u64);
        let chunk_end = t + n;
        let mix = &mut mix[..n as usize * stride];
        mix.fill(0.0);

        for (clip, slot) in clips.iter().zip(readers.iter_mut()) {
            let clip_end = clip.start_in_track.saturating_add(clip.length);
            let from = t.max(clip.start_in_track);
            let to = chunk_end.min(clip_end);
            if from >= to {
                continue;
            }
            if slot.is_none() {
                let mut reader = open(clip)?;
                reader
                    .skip_frames(clip.source_offset)
                    .map_err(|e| format!("failed to read {}: {e}", clip.source_path.display()))?;
                *slot = Some(
                    Source::new(reader, &clip.source_path, Some(&budget))
                        .map_err(|e| e.to_string())?,
                );
            }
            let Some(source) = slot.as_mut() else {
                continue;
            };
            // Chunks advance in order and a clip's frames are contiguous,
            // so the reader is always at `from`: nothing to seek.
            let want = (to - from) as usize * stride;
            let got = source
                .reader()
                .and_then(|reader| reader.read_frames(&mut scratch[..want]))
                .map_err(|e| format!("failed to read {}: {e}", clip.source_path.display()))?
                * stride;
            let at = (from - t) as usize * stride;
            for (d, s) in mix[at..at + got].iter_mut().zip(&scratch[..got]) {
                *d += *s;
            }
            if to == clip_end {
                *slot = None;
            } else {
                source.park_if_over();
            }
        }

        writer.write(mix).map_err(|e| e.to_string())?;
        t = chunk_end;
    }
    writer.finalize().map_err(|e| e.to_string())
}

/// A path the model gave for a file to write: an absolute one as given, a
/// relative one inside the project folder (#1452), as `export_transcript`
/// and `export_multiple` already read theirs. Relative to the process's
/// working directory, an export landed wherever the app happened to start.
pub(crate) fn path_in_project(ctx: &ToolContext, raw: &str) -> std::path::PathBuf {
    let path = std::path::Path::new(raw);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        ctx.store.project_dir().join(path)
    }
}

/// Refuse a range that starts at or after the end of `track` (#1452): the
/// edit would change nothing and still append a node, and a tool that
/// reports what it did would report work that never happened. A track index
/// out of range is left to the tool's own check.
pub(crate) fn refuse_start_past_end(
    ctx: &ToolContext,
    track: usize,
    start_sec: f64,
) -> Result<(), String> {
    let state = load_head_state(ctx)?;
    let Some(t) = state.tracks.get(track) else {
        return Ok(());
    };
    let len_sec = timeline_end(&t.clips) as f64 / track_clip_rate(t, state.sample_rate)?;
    if start_sec >= len_sec {
        return Err(format!(
            "nothing changed: {start_sec:.2}s is past the end of track {track}, which is \
             {len_sec:.2}s long"
        ));
    }
    Ok(())
}

/// Where a track's timeline ends: the furthest point any clip reaches.
///
/// Not `max(clip.length)`, which is what `cut_range` and `trim` used to
/// measure. On a track split into a 2 000-frame head and a 5 000-frame
/// tail, that reads 5 000 — so a range at 6 000, which is squarely
/// inside the timeline, came back "out of range".
pub(crate) fn timeline_end(clips: &[Clip]) -> u64 {
    clips
        .iter()
        .map(|c| c.start_in_track.saturating_add(c.length))
        .max()
        .unwrap_or(0)
}

/// How far the arrangement reaches, in session frames (#678): each clip's
/// end converted from the frames of its own file to the frames of the
/// session's rate, then the maximum over every clip on every track.
///
/// A clip's `start_in_track` and `length` are counted in its source's frames
/// (#234), so a bare maximum over them compares numbers in different units
/// when a 16 kHz voice sits under a 48 kHz bed. The conversion is the
/// renderer's own (start and length each scaled and truncated, then added),
/// so the number equals the length of a full render. A clip whose file's
/// header cannot be read counts at the session's rate, which is what every
/// caller did for every clip before.
pub(crate) fn session_length_frames(state: &SessionState) -> u64 {
    let session_rate = u64::from(state.sample_rate.max(1));
    let mut rates: std::collections::HashMap<&std::path::Path, u64> =
        std::collections::HashMap::new();
    let mut longest = 0u64;
    for clip in state.tracks.iter().flat_map(|t| &t.clips) {
        let rate = *rates.entry(clip.source_path.as_path()).or_insert_with(|| {
            audio_decoder::probe_sample_rate(&clip.source_path)
                .map(|r| u64::from(r.max(1)))
                .unwrap_or(session_rate)
        });
        let to_session = |frames: u64| -> u64 {
            if rate == session_rate {
                frames
            } else {
                (u128::from(frames) * u128::from(session_rate) / u128::from(rate))
                    .min(u128::from(u64::MAX)) as u64
            }
        };
        let end = to_session(clip.start_in_track).saturating_add(to_session(clip.length));
        longest = longest.max(end);
    }
    longest
}

/// Set `SessionState::length_samples` from the clips. The one way it is
/// written (#678): a tool that changes a clip, a track or the rate calls
/// this last and never adds to or subtracts from the stored number.
pub(crate) fn set_session_length(state: &mut SessionState) {
    state.length_samples = session_length_frames(state);
}

/// The rate each track's clips are counted in, one per track in order, for
/// carrying a time on one track over to the others (#234, #673).
///
/// A track with no clips answers the session's rate; it has nothing to edit.
/// `Err` when any track mixes rates (see [`track_clip_rate`]), so a caller
/// asks before it edits anything.
pub(crate) fn track_clip_rates(state: &SessionState) -> Result<Vec<f64>, String> {
    state
        .tracks
        .iter()
        .map(|t| track_clip_rate(t, state.sample_rate))
        .collect()
}

/// A time in seconds as a frame count at `rate`, rounded to the nearest frame.
pub(crate) fn seconds_to_frames(seconds: f64, rate: f64) -> u64 {
    (seconds * rate).round().max(0.0) as u64
}

/// A call's arguments as the tool's own `Args`, or the message of the
/// `ToolResult::Error` when they are not that. This is the one place the
/// "invalid arguments: …" text is written (#934): [`parse_args`] and
/// [`args_and_head`] wrap it, and a tool written as a `run` returning
/// `Result<_, String>` (`diarize`, `separate_stems`) calls it with `?`.
/// `crates/tools/tests/tool_args_preamble.rs` fails a tool that spells it out again.
pub(crate) fn parse_args_message<T: DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|e| format!("invalid arguments: {e}"))
}

/// Parse a tool's arguments, for a tool that does not read the head next
/// (it validates them first, reads the head some other way, or hands them
/// to [`EffectEdit`]). The failure is the `ToolResult::Error` the model is
/// shown, so a tool writes
/// `let args: Args = match parse_args(args) { Ok(a) => a, Err(r) => return Ok(r) };`.
pub(crate) fn parse_args<T: DeserializeOwned>(args: Value) -> Result<T, ToolResult> {
    parse_args_message(args).map_err(ToolResult::Error)
}

/// Parse a tool's arguments and read the head state, the two steps nearly
/// every editing tool opens with. Either failure is the `ToolResult::Error`
/// the model is shown, so a tool writes
/// `let (args, mut state) = match args_and_head::<Args>(args, ctx) { Ok(v) => v, Err(r) => return Ok(r) };`.
pub(crate) fn args_and_head<T: DeserializeOwned>(
    args: Value,
    ctx: &ToolContext,
) -> Result<(T, SessionState), ToolResult> {
    let args = parse_args(args)?;
    let state = load_head_state(ctx).map_err(ToolResult::Error)?;
    Ok((args, state))
}

/// Load the current head's [`SessionState`]. Returns `Err(message)`
/// shaped for [`crate::ToolResult::Error`] when there is no head or the
/// store can't materialise the node.
pub(crate) fn load_head_state(ctx: &ToolContext) -> Result<SessionState, String> {
    head_state(ctx.store)
}

/// [`load_head_state`] for a caller that holds a store and no tool context:
/// what the `edytlab-mcp` resources read (ADR 0010, stage 4), so a resource
/// and `list_session` describe the same state.
pub fn head_state(store: &session::Store) -> Result<SessionState, String> {
    let head = store
        .head()
        .ok_or_else(|| "no session loaded; call `load` first".to_string())?;
    let node = store
        .get(head)
        .map_err(|e| format!("failed to read head node: {e}"))?;
    let mut state = node.state;
    envelopes_to_clip_frames(&mut state);
    Ok(state)
}

/// Rate of the empty session a generator starts when the project has no head
/// (#743): the rate of the "Start from template" projects, and the rate most
/// consumer audio is at. `load` takes its first file's rate instead.
pub(crate) const EMPTY_SESSION_RATE: u32 = 44_100;

/// [`load_head_state`], except that a project with no head yields an empty
/// session at [`EMPTY_SESSION_RATE`] (#743). For tools that need no input
/// audio (the generators): their node becomes the project's first.
pub(crate) fn load_head_state_or_empty(ctx: &ToolContext) -> Result<SessionState, String> {
    if ctx.store.head().is_some() {
        return load_head_state(ctx);
    }
    Ok(SessionState {
        tracks: Vec::new(),
        bus_routing: session::BusGraph::default(),
        master_chain: Vec::new(),
        tempo_map: session::TempoMap::default(),
        key_map: None,
        transcript: None,
        sample_rate: EMPTY_SESSION_RATE,
        length_samples: 0,
        annotations: Vec::new(),
        sync_lock: false,
    })
}

/// The most tracks a project on a shared server may hold (#1351).
pub const SERVER_MAX_TRACKS: usize = 256;
/// The most clips, across all its tracks, a project on a shared server may
/// hold (#1351).
pub const SERVER_MAX_CLIPS: usize = 20_000;
/// The most labels (markers and regions) a project on a shared server may
/// hold (#1351). `add_markers` caps one call at 500; this caps the total.
pub const SERVER_MAX_LABELS: usize = 5_000;
/// The most effects one chain (a track's, a bus's or the master's) may hold
/// in a project on a shared server (#1376). Each one costs every render a
/// pass over that chain's whole length, and renders run one at a time for
/// everyone. The renderer runs five kinds, and the bundled skills build
/// chains of at most four, so 16 leaves room for every kind more than
/// three times over.
pub const SERVER_MAX_EFFECTS_PER_CHAIN: usize = 16;
/// The most buses a project on a shared server may hold (#1376). Every bus
/// runs its chain over the render's whole length, reached by a send or not.
pub const SERVER_MAX_BUSES: usize = 32;
/// The most sends one track may hold on a shared server (#1376): one per
/// bus, as `set_send` keeps them.
pub const SERVER_MAX_SENDS_PER_TRACK: usize = SERVER_MAX_BUSES;

thread_local! {
    static TEST_PROJECT_LIMITS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `f` with the server's project caps on for this thread only, so a test
/// can reach them without configuring a server for the whole process. Reads
/// are confined as on a server too (`session::relocate::with_confined_reads`).
#[doc(hidden)]
pub fn with_project_limits<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            TEST_PROJECT_LIMITS.with(|c| c.set(self.0));
        }
    }
    let _restore = Restore(TEST_PROJECT_LIMITS.with(|c| c.replace(true)));
    session::relocate::with_confined_reads(f)
}

/// What the server's caps count in a state, in the order of `CAPS` in
/// [`admit`]: tracks, clips, labels, buses, and for chains and sends the
/// entries past their cap, summed over every chain or track. A count past
/// its cap is refused only when it grows, so a per-chain cap is counted by
/// its excess: a project with one chain over the cap still edits, but no
/// chain may go further past it.
type Counts = [usize; 6];

fn project_counts(state: &SessionState) -> Counts {
    let excess = |n: usize, cap: usize| n.saturating_sub(cap);
    let chains = std::iter::once(&state.master_chain)
        .chain(state.tracks.iter().map(|t| &t.effects))
        .chain(state.bus_routing.buses.iter().map(|b| &b.effects));
    [
        state.tracks.len(),
        state.tracks.iter().map(|t| t.clips.len()).sum(),
        state.annotations.len(),
        state.bus_routing.buses.len(),
        chains
            .map(|c| excess(c.len(), SERVER_MAX_EFFECTS_PER_CHAIN))
            .sum(),
        state
            .tracks
            .iter()
            .map(|t| excess(t.sends.len(), SERVER_MAX_SENDS_PER_TRACK))
            .sum(),
    ]
}

/// Whether `next` may be saved in `store`, by the rules a shared server holds
/// every project state to (#1351, #1367):
///
/// * **Its audio is the project's own.** Every clip names a file in the
///   project's audio store (`session::audio_store::in_store`: `derived/`,
///   `clipboard/` or `generated/`), the same rule opening a project holds
///   it to, so whatever is saved opens again ([`own_sources`]). A clip that
///   read another user's file would let a render or a measurement read it
///   back. A clip naming a content-named file of another project (a Save As
///   copy's history) is pointed at this project's file of that name first.
/// * **It stays within the caps.** No save makes a project hold more
///   tracks, clips, labels or buses than its cap, or puts more effects in a
///   chain or sends on a track than theirs (#1376), unless that count was already
///   over it and does not grow. So a project that is over a cap (made
///   before the cap, or by an operator's template) still opens and edits,
///   and a save that removes things always goes through.
///
/// The desktop has neither rule: a clip there may point anywhere the user
/// chose, and the light edits that grow a project cost nothing there that
/// the user does not pay themselves.
///
/// "Grows" is measured against the head, which is read only when `next` is
/// over a cap. A save that is not a child of the head (`apply_diff`'s
/// branches) uses [`admit_project_branch`] instead. Called before the node
/// is written, wherever one is written for an edit ([`append_state`],
/// `load`, `apply_diff`, a template, the window's labels), so a refused
/// save leaves nothing behind.
pub fn admit_project_state(store: &session::Store, next: &mut SessionState) -> Result<(), String> {
    admit(store, next, || match store.head() {
        Some(_) => head_state(store).map_or([0; 6], |s| project_counts(&s)),
        None => [0; 6],
    })
}

/// [`admit_project_state`] for a state saved as a child of `parent`, not of
/// the head: "grows" is measured against `parent`.
pub fn admit_project_branch(
    store: &session::Store,
    parent: &SessionState,
    next: &mut SessionState,
) -> Result<(), String> {
    admit(store, next, || project_counts(parent))
}

fn admit(
    store: &session::Store,
    next: &mut SessionState,
    before: impl FnOnce() -> Counts,
) -> Result<(), String> {
    if !server_project_rules() {
        return Ok(());
    }
    own_sources(store.project_dir(), next)?;
    // Each cap, the count it is held to (0 for an excess), and the refusal.
    let refusal = |what: &str, cap: usize, n: usize, remedy: &str| {
        format!(
            "a project on this server can hold at most {cap} {what}; this edit would \
             make {n}. To go on, {remedy} first."
        )
    };
    type Refuse = Box<dyn Fn(usize) -> String>;
    let caps: [(usize, Refuse); 6] = [
        (
            SERVER_MAX_TRACKS,
            Box::new(move |n| refusal("tracks", SERVER_MAX_TRACKS, n, "delete a track")),
        ),
        (
            SERVER_MAX_CLIPS,
            Box::new(move |n| refusal("clips", SERVER_MAX_CLIPS, n, "delete or join some clips")),
        ),
        (
            SERVER_MAX_LABELS,
            Box::new(move |n| {
                refusal(
                    "labels",
                    SERVER_MAX_LABELS,
                    n,
                    "remove some markers or regions",
                )
            }),
        ),
        (
            SERVER_MAX_BUSES,
            Box::new(move |n| {
                refusal(
                    "buses",
                    SERVER_MAX_BUSES,
                    n,
                    "send to one of the existing buses",
                )
            }),
        ),
        (
            0,
            Box::new(move |_| {
                format!(
                    "a chain on this server can hold at most {SERVER_MAX_EFFECTS_PER_CHAIN} \
                     effects (a track's, a bus's or the master's); this edit would put more in \
                     one. To go on, remove an effect from that chain first."
                )
            }),
        ),
        (
            0,
            Box::new(move |_| {
                format!(
                    "a track on this server can hold at most {SERVER_MAX_SENDS_PER_TRACK} \
                     sends; this edit would give one more. To go on, remove a send from that \
                     track first."
                )
            }),
        ),
    ];
    let after = project_counts(next);
    if after.iter().zip(&caps).all(|(n, (cap, _))| n <= cap) {
        return Ok(());
    }
    // A state that cannot be read counts as empty, so a save past a cap is
    // refused rather than let through.
    let before = before();
    for ((n, was), (cap, refuse)) in after.into_iter().zip(before).zip(&caps) {
        if n > *cap && n > was {
            return Err(refuse(n));
        }
    }
    Ok(())
}

/// Run `f`, a replay of `project`'s history in a scratch project
/// (`rederive::replay`), with `project`'s audio counted as the scratch
/// project's own: by [`admit_project_state`], and by the reads of a server
/// (`session::relocate::replaying_from`).
pub(crate) fn replaying_into<R>(project: &Path, f: impl FnOnce() -> R) -> R {
    session::relocate::replaying_from(project, f)
}

/// Whether the server's rules for a project's state hold here: on a server,
/// or in a test inside [`with_project_limits`].
pub(crate) fn server_project_rules() -> bool {
    crate::output_size::on_server() || TEST_PROJECT_LIMITS.with(std::cell::Cell::get)
}

/// Every clip in `state` names a file in `project_dir`'s audio store
/// (#1367), the rule the project's open holds it to.
///
/// A clip that names a file in a content-named folder of another project
/// (`.audiograph/derived/`, `.audiograph/clipboard/` or `generated/`) is
/// pointed at this project's file of that name: the name is the audio's
/// hash, so it is the same audio. That is how a Save As copy's history
/// names its audio, and a copy whose own file a sweep removed still names
/// the original's. The swap is made from how the path is spelt alone: the
/// other path is never opened, looked at or copied, so naming another
/// user's file gains nothing but this project's own file of that name, and
/// the answer is the same whether that file exists or not. A file the swap
/// points at that is not there is rebuilt by name before anything renders
/// the node (`rederive::materialize`), which refuses in words when it
/// cannot; the open allows it, as it allows any missing store file.
pub(crate) fn own_sources(project_dir: &Path, state: &mut SessionState) -> Result<(), String> {
    use session::audio_store::in_store;
    // A replay of a project's history runs in a scratch project
    // (`rederive::replay`): its states read the real project's audio beside
    // what the replay writes, and both are that project's own.
    let replayed = session::relocate::replayed_project();
    let own = |p: &Path| {
        in_store(project_dir, p) || replayed.as_deref().is_some_and(|dir| in_store(dir, p))
    };
    for clip in state.tracks.iter_mut().flat_map(|t| t.clips.iter_mut()) {
        if own(&clip.source_path) {
            continue;
        }
        match session::audio_store::counterpart_in(project_dir, &clip.source_path) {
            Some(local) if in_store(project_dir, &local) => clip.source_path = local,
            _ => {
                return Err(
                    "a clip can only use audio stored in this project; this edit names a file \
                     outside it"
                        .into(),
                )
            }
        }
    }
    Ok(())
}

/// Wrap `state` in a [`SessionNode`] and append it to the store. The
/// store overwrites `parent` and `id`, so we leave them at sentinel
/// values. On a server, an edit that would take the project past a cap is
/// refused here, before anything is appended ([`admit_project_state`]).
pub(crate) fn append_state(
    ctx: &mut ToolContext,
    state: SessionState,
    label: impl Into<String>,
) -> Result<NodeId, String> {
    let mut state = state;
    admit_project_state(ctx.store, &mut state)?;
    let node = SessionNode {
        id: NodeId([0u8; 32]),
        parent: None,
        created_at: Utc::now(),
        label: Some(label.into()),
        reasoning: None,
        state,
        op: None,
    };
    ctx.store
        .append(node)
        .map_err(|e| format!("session append failed: {e}"))
}

/// Look up `track_index` against `tracks`, producing an actionable
/// error message when out of range (matches the format pinned by the
/// M08 acceptance criteria).
pub(crate) fn check_track_index(tracks: &[Track], track_index: usize) -> Result<(), String> {
    if track_index >= tracks.len() {
        return Err(format!(
            "track index {track_index} out of range; session has {} track{}",
            tracks.len(),
            if tracks.len() == 1 { "" } else { "s" },
        ));
    }
    Ok(())
}

/// The head's state, once `track_index` is known to be one of its tracks.
/// The pair every tool that names a track begins with, with its two errors
/// in their order: no head, then an index out of range.
pub(crate) fn load_track_state(
    ctx: &ToolContext,
    track_index: usize,
) -> Result<SessionState, String> {
    let state = load_head_state(ctx)?;
    check_track_index(&state.tracks, track_index)?;
    Ok(state)
}

/// [`load_track_state`] and the rate the track's own frames are counted in
/// (#234, [`track_clip_rate`]), for the edits that cut by sample. The window
/// is in the track's frames, but the labels and words it moves are in
/// seconds, so the session's rate is no use to them.
pub(crate) fn load_track_state_and_rate(
    ctx: &ToolContext,
    track_index: usize,
) -> Result<(SessionState, f64), String> {
    let state = load_track_state(ctx, track_index)?;
    let rate = track_clip_rate(&state.tracks[track_index], state.sample_rate)?;
    Ok((state, rate))
}

/// The first clip on `track_index` at the head, for a tool that has to learn
/// something from its source file before it edits (the interleave stride).
pub(crate) fn first_clip(ctx: &ToolContext, track_index: usize) -> Result<Clip, String> {
    let state = load_track_state(ctx, track_index)?;
    state.tracks[track_index]
        .clips
        .first()
        .cloned()
        .ok_or_else(|| format!("track {track_index} has no clips"))
}

/// A track as the read-only analysis tools see it: every clip decoded and
/// laid out on one timeline ([`flatten_track`]), so seconds mean positions on
/// the track and not in a source file.
pub(crate) fn load_track_audio(
    ctx: &ToolContext,
    track_index: usize,
) -> Result<TrackAudio, String> {
    let state = load_track_state(ctx, track_index)?;
    let clips = &state.tracks[track_index].clips;
    if clips.is_empty() {
        return Err(format!("track {track_index} has no clips"));
    }
    flatten_track(clips)
}

/// The track an edit by words (`cut_words`, `remove_fillers`) cuts, from the
/// `track` argument and what the session's transcript says it was made from
/// (#384).
///
/// A transcript's word times are seconds of the audio it was made from. Cut
/// at those times in another track's audio and the wrong audio goes, with a
/// success to say so. So:
///
/// * made from a **track**: that track is the default, and a different
///   `track` is refused, saying which track the words are of. A track that is
///   gone from the session leaves nothing to cut, so it is refused too;
/// * made from a **file**: the times are the file's, so the caller has to say
///   which track they line up with;
/// * **no source** (a transcript written before the field existed, or built
///   by hand): `track`, else 0, as before;
/// * no transcript at all: `track`, else 0. The caller's own "no transcript"
///   message follows.
pub(crate) fn transcript_edit_track(
    state: &SessionState,
    explicit: Option<usize>,
) -> Result<usize, String> {
    use session::TranscriptSource;

    let source = state.transcript.as_ref().and_then(|t| t.source.as_ref());
    let track = match source {
        None => explicit.unwrap_or(0),
        Some(TranscriptSource::File) => explicit.ok_or_else(|| {
            "this transcript was made from a file, not from a track of the session, so its word \
             times are the file's. Pass `track` to say which track they line up with, or \
             transcribe the track itself"
                .to_string()
        })?,
        Some(TranscriptSource::Track { track: id }) => {
            let Some(at) = state.tracks.iter().position(|t| &t.id == id) else {
                return Err(
                    "the track this transcript was made from is no longer in the session, so its \
                     word times describe no audio here. Transcribe the track again"
                        .to_string(),
                );
            };
            match explicit {
                Some(t) if t != at => {
                    return Err(format!(
                        "this transcript is of track {at} (\"{}\"), and its word times are that \
                         track's. Cutting track {t} by them would remove other audio. Pass track \
                         {at}, or transcribe track {t} first",
                        state.tracks[at].name
                    ))
                }
                _ => at,
            }
        }
    };
    check_track_index(&state.tracks, track)?;
    Ok(track)
}

/// Refuse an effect kind the renderer cannot run in a chain (#520), with a
/// message that lists the kinds that work so the model can choose one.
///
/// The answer comes from `audio_engine::effect_chain`, the registry the
/// renderer builds chains from, and not from a list kept here: a chain
/// holding a kind it cannot stream renders without it (with a warning,
/// since a stored one must not fail the render), so an effect added that
/// way would do nothing, and the two must not be able to disagree. Every way an effect
/// gets into a chain goes through this: `add_effect`, and
/// `set_effect_bypassed` when it switches an effect back on.
/// `set_effect_params` cannot change a kind and does not need it, but it
/// does write parameters, and [`check_effect_params`] is its check.
pub(crate) fn check_effect_kind(kind: &str) -> Result<(), String> {
    use audio_engine::effect_chain::{streamable_kinds, support, KindSupport};

    let works = streamable_kinds().collect::<Vec<_>>().join(", ");
    match support(kind) {
        KindSupport::Streamable => Ok(()),
        KindSupport::NotYetStreamable => Err(format!(
            "'{kind}' can't go in an effect chain yet: the renderer streams a chain, and \
             '{kind}' needs state it can't carry across the stream, so the renderer would leave it \
             out and the mix would sound as if it were not there. Kinds that work in a chain: \
             {works}. To use '{kind}' now, call \
             the `{kind}` tool, which applies it to the audio directly (undoable, but its \
             parameters can't be edited afterwards)."
        )),
        KindSupport::Unknown => Err(format!(
            "unknown effect kind '{kind}'. Kinds that work in a chain: {works}."
        )),
    }
}

/// Refuse a parameter name the effect `kind` does not read (#579), with a
/// message that names the key and lists the ones that work so the model can
/// correct itself.
///
/// The renderer reads a parameter by name and falls back to its default when
/// the name is not there, so a name it never reads is not an error to it:
/// `{"gain_db": 4.9}` on a gain, whose level is `db`, was stored, reported as
/// done and heard as 0 dB. The names come from
/// `audio_engine::effect_chain::params_of`, the table the renderer reads
/// them through, so the two cannot disagree.
///
/// This is for a call that writes parameters (`add_effect`, `audition_effect`
/// and `set_effect_params`) and for the keys that call carries, not for what
/// is already stored: a project saved by an older build can hold a name that
/// is not a parameter, and it still opens, renders and is edited.
///
/// A kind the renderer cannot run (a stored `reverb`, say) has no list of
/// names, so there is nothing to check against and its parameters are
/// accepted as given. `add_effect` and `audition_effect` refuse such a kind
/// before they get here.
pub(crate) fn check_effect_params(kind: &str, params: &Value) -> Result<(), String> {
    use audio_engine::effect_chain::params_of;

    let Some(object) = params.as_object() else {
        return Err("params must be an object of parameter names to values".to_string());
    };
    let Some(known) = params_of(kind) else {
        return Ok(());
    };
    let unknown: Vec<String> = object
        .keys()
        .filter(|key| !known.iter().any(|p| p.name == key.as_str()))
        .map(|key| format!("'{key}'"))
        .collect();
    if unknown.is_empty() {
        return Ok(());
    }
    let takes = if known.is_empty() {
        "no parameters".to_string()
    } else {
        known
            .iter()
            .map(|p| format!("{} (default {})", p.name, p.default))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let (s, it) = if unknown.len() == 1 {
        ("", "it")
    } else {
        ("s", "them")
    };
    Err(format!(
        "unknown parameter{s} {} for '{kind}': the renderer does not read {it}, so the effect \
         would ignore {it} and run on its defaults. '{kind}' takes: {takes}. Names are exact. \
         Nothing was changed; send the call again with only those names.",
        unknown.join(", "),
    ))
}

/// The parameter names of every kind the renderer streams, written for a
/// tool's `params` description (#579): `gain: db; limiter: ceiling_db,
/// release_ms; ...`, one entry per kind, in the registry's order.
///
/// A refusal is a second try, and the model reads the schema before the
/// first one. Before this the schema gave two examples and a gain's `db` was
/// a guess, so `gain_db` was the natural one. The text is generated from the
/// same table the renderer reads and [`check_effect_params`] checks against,
/// so a kind or a parameter added to it shows up here with nothing else to
/// edit, and the three can't disagree. The table carries names and defaults
/// but no units, so none are written; the suffixes (`_db`, `_hz`, `_ms`) say
/// what they are.
///
/// There is no full stop in the text. A small model's tool list is cut to a
/// description's first sentence, and the table has to be inside it.
pub(crate) fn effect_param_names() -> String {
    use audio_engine::effect_chain::{params_of, streamable_kinds};

    streamable_kinds()
        .map(|kind| {
            let names = params_of(kind)
                .unwrap_or_default()
                .iter()
                .map(|p| p.name)
                .collect::<Vec<_>>()
                .join(", ");
            format!("{kind}: {}", if names.is_empty() { "none" } else { &names })
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Put a render's warnings in a tool's result (#520).
///
/// A stored effect the renderer cannot run is left out of the render, not
/// a reason to fail it, so the render reports it instead, and whoever asked
/// for the render has to be told or the omission is the silent wrong output
/// the old failure existed to prevent. The sentences go in a `warnings`
/// array for anything reading the JSON, and onto the end of `summary`,
/// which is what the model reads first. A render with nothing to say adds
/// nothing: no key, and the summary as it always was.
pub(crate) fn attach_render_warnings(out: &mut Value, warnings: &[String]) {
    if warnings.is_empty() {
        return;
    }
    out["warnings"] = serde_json::json!(warnings);
    if let Some(summary) = out["summary"].as_str() {
        let note = warnings
            .iter()
            .map(|w| format!("Warning: {w}"))
            .collect::<Vec<_>>()
            .join(" ");
        out["summary"] = Value::String(format!("{summary} {note}"));
    }
}

/// The render warnings of `state` that bear on a render of only `tracks`
/// (indices into `state.tracks`): their own, the buses' and the master's.
///
/// For the tools that render a selection by building a smaller state, where
/// the report's warnings would number the tracks by their place in the
/// smaller one. This asks the state the model knows, so a track is named by
/// the index it has in the session.
pub(crate) fn render_warnings_for_tracks(state: &SessionState, tracks: &[usize]) -> Vec<String> {
    use audio_engine::effect_chain::{skipped_effects, ChainScope};

    skipped_effects(state)
        .into_iter()
        .filter(|skipped| match &skipped.scope {
            ChainScope::Track { index, .. } => tracks.contains(index),
            ChainScope::Bus { .. } | ChainScope::Master => true,
        })
        .map(|skipped| skipped.to_string())
        .collect()
}

/// Write `samples` to the content-addressed WAV `stem` in `folder`, unless it
/// is already there, so that the name is only ever on a whole file.
///
/// The name is trusted on sight: an existing file under it is reused
/// without a look, and a node names it as audio that exists. So a write
/// cut short — a crash, a full disk — must never be left under it, and
/// neither may one that another writer is half-way through. The audio goes
/// to a temporary file in the same directory and is renamed into place
/// once whole, as [`flattened_track_wav`] does for the same reason.
///
/// The second reason became real when tools stopped holding the store's
/// lock while they run (#421): a user's `batch_load` can write the very
/// file an agent tool is writing, and an agent run that lost a race to a
/// user edit writes it again on its retry.
pub(crate) fn write_cas_wav(
    store: &AudioStore,
    folder: AudioFolder,
    name: &AudioName,
    samples: &[f32],
    sample_rate: u32,
    channels: u16,
) -> Result<PathBuf, String> {
    store.put_with(folder, name, |tmp| {
        audio_engine::write_wav(samples, sample_rate, channels, tmp).map_err(|e| e.to_string())
    })
}

/// Copy the WAV at `src` to `tmp` byte for byte: a fill for
/// [`AudioStore::put_with`], for a WAV the renderer can open as it is but
/// that cannot stay where it is (#580), or an upload. The bytes are kept
/// rather than decoded and written again: [`write_cas_wav`] quantises to
/// 16 bits, and a copy that sounded different, or stopped being the file a
/// render of an untouched track reproduces byte for byte, would be a worse
/// stand-in than the file.
pub(crate) fn copy_wav_into(src: &Path, tmp: &Path) -> Result<(), String> {
    let mut from =
        std::fs::File::open(src).map_err(|e| format!("failed to read {}: {e}", src.display()))?;
    let mut to = std::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(tmp)
        .map_err(|e| format!("failed to write {}: {e}", tmp.display()))?;
    std::io::copy(&mut from, &mut to)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Copy the WAV at `src`, cut short of what its header says it holds, to
/// `tmp` with a header that counts the whole frames it holds
/// ([`session::audio_store::copy_cut_short_wav`]): its samples keep their
/// depth, which a transcode ([`write_cas_wav`], 16 bits) would not. The
/// copy is kept only if a render can seek in it and it holds `frames`
/// frames, the count the decoder read from `src`; otherwise this fails and
/// the caller transcodes.
pub(crate) fn copy_cut_short_into(src: &Path, tmp: &Path, frames: u64) -> Result<(), String> {
    session::audio_store::copy_cut_short_wav(src, tmp).map_err(|e| e.to_string())?;
    match audio_decoder::WavStreamReader::open_seekable(tmp) {
        Some(copy) if copy.total_frames() == frames => Ok(()),
        Some(_) => Err("the repaired copy does not hold what the decoder read".into()),
        None => Err("the repaired copy cannot be read in parts".into()),
    }
}

/// Run a destructive sample-buffer edit against the first clip of
/// `state.tracks[track_idx]`, write the result to a CAS-addressed WAV
/// under the source's sibling `derived/` directory, swap the clip to
/// point at the new file, and append a new session node.
///
/// The `edit_fn` receives the clip's interleaved sample window and the
/// source sample rate. It mutates the buffer in place (length changes
/// allowed — `insert_silence` extends, the others preserve length).
///
/// Returns a [`ToolResult::Ok`] with `{ node_id, summary }` on success
/// or a [`ToolResult::Error`] with a human-readable message on any
/// validation / IO failure. The dispatcher contract is "all tool-level
/// failures are surfaced as `ToolResult::Error`", same as `gain` and
/// `cut_range`.
pub(crate) fn destructive_edit<F>(
    ctx: &mut ToolContext,
    track_idx: usize,
    edit_fn: F,
    label: impl Into<String>,
) -> ToolResult
where
    F: FnOnce(&mut Vec<f32>, u32),
{
    // The overwhelming majority of edits leave the channel layout
    // alone, so they keep the two-argument closure and simply hand the
    // incoming count straight back.
    destructive_edit_rechannel(
        ctx,
        track_idx,
        |samples, sample_rate, channels| {
            edit_fn(samples, sample_rate);
            channels
        },
        label,
    )
}

/// A track's clips decoded and laid out on one timeline.
pub(crate) struct TrackAudio {
    /// Interleaved samples from track frame 0 to the last clip's end.
    pub(crate) window: Vec<f32>,
    pub(crate) sample_rate: u32,
    pub(crate) channels: u16,
    /// The window's bytes on the server's audio budget (nothing on the
    /// desktop). Keep it as long as the window, or its replacement, lives:
    /// through the edit and the write that follows.
    pub(crate) held: crate::audio_budget::Held,
}

/// Decode every clip on a track and lay them out on a single buffer,
/// starting at track frame 0.
///
/// A track is a `Vec<Clip>`, and both `cut_range` with an interior range
/// and `split_clip` leave two of them behind. Editing only `clips[0]` —
/// which is what this used to do — reverbs the first half of a cut track
/// and leaves the second half dry, with a hard seam at the join.
///
/// The buffer starts at frame 0 rather than at the first clip so the
/// seconds a tool was handed still mean what the user meant. `fade
/// 0s–2s` has to fade the first two seconds *of the track*; if the
/// buffer began at a clip that starts at 0:05, the same call would fade
/// 0:05–0:07 instead. Gaps between clips — and any lead-in before the
/// first — are silence, exactly as the render engine treats them.
///
/// Clips are required to agree on sample rate and channel count. In
/// practice they always do, because multiple clips only ever arise from
/// splitting one source, and mixing rates here would need a resampler
/// the tool layer doesn't have. Disagreement is reported rather than
/// papered over.
///
/// Read-only tools want this too. Analysing `clips[0]`'s *source file*
/// answers a question about the file on disk, not about the track: after
/// a cut the file still contains the audio the cut removed, and after a
/// split it contains only the part the first clip happens to point at.
/// What the user asked about is the timeline.
pub(crate) fn flatten_track(clips: &[session::Clip]) -> Result<TrackAudio, String> {
    flatten_clips(clips, false, &|m| {
        format!(
            "track mixes formats across clips ({} Hz / {} ch vs {} Hz / {} ch in {}); split the \
             edit per clip or render the track first",
            m.first.0,
            m.first.1,
            m.found.0,
            m.found.1,
            m.path.display()
        )
    })
}

/// The first clip's format, and the format of the clip that disagreed with
/// it, for [`flatten_clips`]'s caller to word.
pub(crate) struct FormatMismatch<'a> {
    /// (sample rate, channels) of the first clip.
    pub first: (u32, u16),
    /// (sample rate, channels) of the clip that differs.
    pub found: (u32, u16),
    pub path: &'a std::path::Path,
}

/// [`flatten_track`] with two choices a caller can make.
///
/// `bake_envelopes` applies each clip's own volume envelope to its samples
/// before they are summed, as the renderer does for each clip before it
/// mixes them (same interpolation, same `10^(dB/20)` factor, in the clip's
/// own frames, where [`load_head_state`] has put the points). A caller that
/// puts the result into a new clip and gives it no envelope needs this: the
/// sum of two overlapping clips with one curve laid over it is not the sum
/// of two clips each with its own. `on_mismatch` words the refusal when the
/// clips are not of one format, so a tool can say it in its own terms.
pub(crate) fn flatten_clips(
    clips: &[session::Clip],
    bake_envelopes: bool,
    on_mismatch: &dyn Fn(&FormatMismatch) -> String,
) -> Result<TrackAudio, String> {
    // Each source is decoded once, however many clips read it: a track split
    // a hundred times is a hundred clips of one file, and decoding the file
    // for each clip held a hundred copies at once. Each decode takes its
    // memory from the server's audio budget (nothing on the desktop), and
    // the window does too before it is allocated, so a timeline that does
    // not fit is refused rather than taking the process down.
    let mut sources: Vec<(&Path, audio_decoder::DecodedAudio)> = Vec::new();
    let mut source_holds: Vec<crate::audio_budget::Held> = Vec::new();
    let mut source_of: Vec<usize> = Vec::with_capacity(clips.len());
    let mut sample_rate = 0u32;
    let mut channels = 0u16;

    for clip in clips {
        if let Some(i) = sources
            .iter()
            .position(|(p, _)| *p == clip.source_path.as_path())
        {
            source_of.push(i);
            continue;
        }
        let (decoded, held) = crate::audio_budget::decode_file(&clip.source_path)
            .map_err(|e| crate::audio_budget::decode_failed(&clip.source_path, e))?;
        if decoded.channels == 0 {
            return Err(format!(
                "source {} has zero channels",
                clip.source_path.display()
            ));
        }
        if sample_rate == 0 {
            sample_rate = decoded.sample_rate;
            channels = decoded.channels;
        } else if decoded.sample_rate != sample_rate || decoded.channels != channels {
            return Err(on_mismatch(&FormatMismatch {
                first: (sample_rate, channels),
                found: (decoded.sample_rate, decoded.channels),
                path: &clip.source_path,
            }));
        }
        source_of.push(sources.len());
        sources.push((clip.source_path.as_path(), decoded));
        source_holds.push(held);
    }

    let stride = channels as usize;
    let total_frames = clips
        .iter()
        .map(|c| c.start_in_track.saturating_add(c.length))
        .max()
        .unwrap_or(0);
    // The window is as long as the furthest clip end, which a chain of
    // allowed edits (paste after paste, a clip moved far out) can push past
    // anything memory holds: checked before it is allocated.
    let total_frames = if sources.is_empty() {
        0
    } else {
        crate::output_size::check_frames(total_frames, stride, sample_rate)?.frames as usize
    };
    let held = crate::audio_budget::hold_bytes(4 * (total_frames * stride) as u64)?;
    let mut window = vec![0.0f32; total_frames * stride];

    for (clip, &source) in clips.iter().zip(&source_of) {
        let decoded = &sources[source].1;
        let src_total = (decoded.samples.len() / stride) as u64;
        let src_start = clip.source_offset.min(src_total);
        let src_end = clip
            .source_offset
            .saturating_add(clip.length)
            .min(src_total);
        let frames = src_end.saturating_sub(src_start) as usize;
        if frames == 0 {
            continue;
        }
        let src = &decoded.samples[(src_start as usize) * stride..(src_end as usize) * stride];
        let dst_start = (clip.start_in_track as usize) * stride;
        // `total_frames` is the furthest clip end, so a clip can only
        // overrun it when its source is shorter than its declared length
        // — already handled by clamping to `src_total` above. The `min`
        // is belt and braces against a malformed session.
        let dst_end = (dst_start + frames * stride).min(window.len());
        let copied = dst_end.saturating_sub(dst_start);
        // Overlapping clips sum, matching how the render engine mixes
        // them; a plain copy would silently drop whichever came first.
        if bake_envelopes && !clip.volume_envelope.is_empty() {
            for (f, (d, s)) in window[dst_start..dst_end]
                .chunks_mut(stride)
                .zip(src[..copied].chunks(stride))
                .enumerate()
            {
                let db = envelope_gain_db_at(&clip.volume_envelope, f as u64);
                let linear = 10.0_f32.powf(db / 20.0);
                for (d, s) in d.iter_mut().zip(s) {
                    *d += *s * linear;
                }
            }
        } else {
            for (d, s) in window[dst_start..dst_end].iter_mut().zip(&src[..copied]) {
                *d += *s;
            }
        }
    }

    // The sources go now; the window's hold stays with it.
    drop(sources);
    drop(source_holds);
    Ok(TrackAudio {
        window,
        held,
        sample_rate,
        channels,
    })
}

/// [`destructive_edit`] for edits that change the channel layout.
///
/// The closure receives the source's channel count and returns the
/// count its buffer now has. That return value is what gets written
/// into the WAV header and used to recompute the clip length — the
/// plain `destructive_edit` always wrote the *source's* count, so a
/// tool that halved or doubled the buffer produced a file whose header
/// disagreed with its contents. Playback then reinterprets the frames:
/// half the samples under a stereo header plays twice as fast and an
/// octave high, and twice the samples under a mono header plays half
/// as fast and an octave low.
pub(crate) fn destructive_edit_rechannel<F>(
    ctx: &mut ToolContext,
    track_idx: usize,
    edit_fn: F,
    label: impl Into<String>,
) -> ToolResult
where
    F: FnOnce(&mut Vec<f32>, u32, u16) -> u16,
{
    // Almost every edit keeps the sample rate it was handed, so the
    // three-argument closure stays the common case and the rate is
    // simply passed back through. These edits cannot fail.
    destructive_edit_then(
        ctx,
        track_idx,
        |samples, sample_rate, channels| {
            let channels_out = edit_fn(samples, sample_rate, channels);
            Ok((sample_rate, channels_out))
        },
        |_, _| serde_json::Map::default(),
        label,
    )
}

/// One clip's curve, closed at both of its own ends: a clip with no curve
/// is held at 0 dB, and points beyond the clip's length (which `set_clip_envelope`
/// accepts, and the renderer never reaches) are dropped, with the gain the
/// curve has at the clip's end written there.
pub(crate) fn closed_curve(c: &Clip) -> Vec<EnvelopePoint> {
    if c.length == 0 {
        return Vec::new();
    }
    let mut points = slice_envelope(&c.volume_envelope, 0, c.length);
    if points.is_empty() {
        points.push(EnvelopePoint {
            time_samples: 0,
            gain_db: 0.0,
        });
    }
    if points.len() == 1 {
        // A flat curve is one point; it still has to be held to the end.
        points.push(EnvelopePoint {
            time_samples: c.length,
            gain_db: points[0].gain_db,
        });
    }
    points
}

/// Fold every clip's automation into one curve for the collapsed clip
/// (#240).
///
/// `destructive_edit_then` flattens a whole track into a single buffer
/// and replaces the track with one clip. It used to carry over
/// `first.volume_envelope` verbatim, which was wrong three ways at once:
///
/// * **Clips after the first lost their curves entirely.** Reachable
///   without anyone touching automation by hand — `duck_under_speech`
///   writes an envelope to *every* clip of a split track, so "duck the
///   music, then run `limiter` on it" silently dropped the ducking on
///   everything after the first clip.
/// * **No rebase.** Envelope times are clip-relative, so a clip starting
///   at 5 s kept points measured from its own start while the collapsed
///   clip starts at 0 — the curve landed on the wrong material.
/// * **No rescale.** An edit that changes the frame count (a speed
///   change, a resample) left the points where they were, so a fade drawn
///   across the whole clip afterwards covered half of it.
///
/// Offsetting by `start_in_track` converts each clip's points to the
/// track timeline, which is the collapsed clip's own frame domain — that
/// is the rebase and the merge in one step. Scaling by
/// `new_len / old_len` then follows the edit's change in length.
///
/// Points are not deduplicated: two clips that both carry a point at the
/// seam are two genuine automation points at the same instant, and the
/// renderer interpolates between consecutive points regardless.
pub(crate) fn merge_clip_envelopes(
    clips: &[session::Clip],
    old_len_frames: u64,
    new_len_frames: u64,
) -> Vec<EnvelopePoint> {
    let scale = if old_len_frames == 0 || new_len_frames == old_len_frames {
        1.0
    } else {
        new_len_frames as f64 / old_len_frames as f64
    };

    // The renderer holds a curve's first value before its first point and
    // its last after its last point, so one clip's points merged as they
    // stand spread its gain over the clips beside it that have none
    // (#1452: -12 dB on the second half of a split track reached the
    // first half too after any destructive effect). When any clip is
    // automated, each is closed at both its own ends first, a clip with
    // no curve at 0 dB.
    if clips.iter().all(|c| c.volume_envelope.is_empty()) {
        return Vec::new();
    }
    let mut points: Vec<EnvelopePoint> = clips
        .iter()
        .flat_map(|c| {
            closed_curve(c).into_iter().map(move |p| EnvelopePoint {
                time_samples: ((p.time_samples + c.start_in_track) as f64 * scale).round() as u64,
                gain_db: p.gain_db,
            })
        })
        .collect();

    // Merging two clips' curves interleaves their points, and the
    // renderer walks them in order.
    points.sort_by_key(|p| p.time_samples);
    points
}

/// [`destructive_edit_rechannel`] with a hook that sees the whole state
/// after the edited track has been rewritten and before the node is
/// appended.
///
/// Sync-lock is why this exists: an edit that changes one track's length
/// has to move the others *in the same node*, and the acceptance says so
/// explicitly — "one undoable node, not one per track". Only tools that
/// need it pass a hook; the rest go through the plain wrapper above and
/// are unchanged.
///
/// The edit closure returns a `Result` so a failing edit can stop the
/// whole operation (#277). `time_stretch` used to record its DSP error
/// in a cell and return normally, which left this function to hash the
/// unchanged buffer, write a CAS wav, rewrite the track's clips and
/// **append a node** — before the tool checked the cell and reported an
/// error. The user was told the stretch failed and got a node whose
/// audio matched its parent, so the next Ctrl+Z appeared to do nothing;
/// on a split track it was worse than a no-op, because the clips are
/// flattened into one regardless of whether the edit did anything.
///
/// `Err` here returns before any of that: no CAS write, no clip
/// rewrite, no node.
pub(crate) fn destructive_edit_then<F, A>(
    ctx: &mut ToolContext,
    track_idx: usize,
    edit_fn: F,
    after: A,
    label: impl Into<String>,
) -> ToolResult
where
    F: FnOnce(&mut Vec<f32>, u32, u16) -> Result<(u32, u16), String>,
    A: FnOnce(&mut SessionState, usize) -> serde_json::Map<String, Value>,
{
    let label = label.into();

    let mut state = match load_head_state(ctx) {
        Ok(s) => s,
        Err(msg) => return ToolResult::Error(msg),
    };

    if let Err(msg) = check_track_index(&state.tracks, track_idx) {
        return ToolResult::Error(msg);
    }

    let clips = state.tracks[track_idx].clips.clone();
    // Before the edit: the collapsed clip's envelope is rescaled by how
    // much the edit changed the track's length.
    let old_length_frames = timeline_end(&clips);
    let Some(first) = clips.first().cloned() else {
        return ToolResult::Error(format!("track {track_idx} has no clips; nothing to edit"));
    };

    let TrackAudio {
        mut window,
        sample_rate,
        channels,
        mut held,
    } = match flatten_track(&clips) {
        Ok(a) => a,
        Err(msg) => return ToolResult::Error(msg),
    };

    // Apply the user-provided edit. It reports the rate and channel count
    // its buffer now has, either of which may differ from the source's.
    //
    // A failure ends the operation here, with the session untouched. The
    // state loaded above is a local clone and `flatten_track` only read
    // the clips, so returning now leaves nothing behind.
    let (rate_out, channels_out) = match edit_fn(&mut window, sample_rate, channels) {
        Ok(out) => out,
        Err(msg) => return ToolResult::Error(msg),
    };
    let rate_out = rate_out.max(1);
    let channels_out = channels_out.max(1);
    let stride_out = channels_out as usize;
    // The backstop for edits whose growth is bounded per call but not per
    // chain (an echo's tail, again and again): nothing past the ceiling is
    // written, so the next edit never decodes it.
    if let Err(msg) =
        crate::output_size::check_frames((window.len() / stride_out) as u64, stride_out, rate_out)
    {
        return ToolResult::Error(msg);
    }
    // The result now stands where the input was: hold its size until it is
    // written below (the edit's own hold on it ended with the edit).
    if !held.grow_to(4 * window.len() as u64) {
        return ToolResult::Error(held.refusal(4 * window.len() as u64).to_string());
    }
    held.shrink_to(4 * window.len() as u64);

    // An edit that changed the sample rate has invalidated the session's.
    //
    // `resample_track` is the only edit that does this, and it wrote the
    // new rate into the WAV and into the clip's frame count while leaving
    // `SessionState::sample_rate` at the old value. Everything that
    // converts between seconds and samples reads that field — `cut_range`,
    // `select_region`, `duck_under_speech`, the annotation shifts,
    // `split_by_speaker` — so after resampling 48k to 44.1k every one of
    // them was off by 8.8%, silently, on a session that looked fine.
    //
    // Guarded on the rate actually *changing* rather than always
    // assigning `rate_out`: every other edit returns the rate it was
    // handed, which for a session whose tracks are not all at one rate is
    // that track's rate, not the session's. Assigning unconditionally
    // would let a gain change rewrite the session's declared rate.
    //
    // And only when every other track with audio is already at the new
    // rate (#1452): the session's rate is the rate the mix renders and
    // exports at, so resampling one voice track to 8 kHz in a music
    // session made every later export 8 kHz. Edits on the other tracks
    // read their own clips' rate, not this field, so leaving it is safe.
    if rate_out != sample_rate {
        let fallback = state.sample_rate;
        let all_at_new_rate = state
            .tracks
            .iter()
            .enumerate()
            .filter(|(i, t)| *i != track_idx && !t.clips.is_empty())
            .all(|(_, t)| track_clip_rate(t, fallback).is_ok_and(|r| r == f64::from(rate_out)));
        if all_at_new_rate {
            state.sample_rate = rate_out;
        }
    }

    // CAS-address the result under `<project>/.audiograph/derived/`; the
    // audio store makes the folder.
    // Name the file for the post-edit samples *and* the rate and channel
    // count they are written with (#620): a name made from the samples
    // alone is shared by two buffers of a different layout, and a file under
    // a name is reused, so the second edit was handed the first's.
    //
    // The clip's `content_hash` stays the blake3 of the samples alone, as it
    // always was and as the name used to be: a replay of a node written
    // under that name finds out from it that the file it has written stands
    // for the recorded one (`rederive`). Nothing is recomputed from a file,
    // which holds the samples as 16-bit PCM.
    let name = AudioName::of_samples(&window, rate_out, channels_out);
    let content_hash = crate::provenance::legacy_sample_hash(&window);
    let audio_store = AudioStore::new(ctx.store.project_dir());
    let cas_path = match write_cas_wav(
        &audio_store,
        AudioFolder::Derived,
        &name,
        &window,
        rate_out,
        channels_out,
    ) {
        Ok(path) => path,
        Err(e) => {
            return ToolResult::Error(format!(
                "failed to write CAS wav {}: {e}",
                audio_store.path_of(AudioFolder::Derived, &name)
            ))
        }
    };

    // The edited buffer is the whole track laid end to end, so the track
    // collapses to the single clip that buffer now represents. For the
    // common one-clip track this is the same rewrite as before —
    // `start_in_track` was already 0 and the other fields are carried
    // over — and for a split track it is the join.
    let new_length_frames = (window.len() / stride_out) as u64;
    // Every clip's automation, not just the first clip's — see
    // `merge_clip_envelopes`. `old_length_frames` is measured before the
    // edit so a length-changing edit rescales the curve with it.
    let volume_envelope = merge_clip_envelopes(&clips, old_length_frames, new_length_frames);
    let mut joined = session::Clip {
        source_path: cas_path,
        start_in_track: 0,
        source_offset: 0,
        length: new_length_frames,
        content_hash: Some(content_hash),
        time_stretch_factor: first.time_stretch_factor,
        pitch_shift_semitones: first.pitch_shift_semitones,
        beat_grid: first.beat_grid.clone(),
        volume_envelope: Vec::new(),
        volume_envelope_frames: session::EnvelopeFrames::default(),
    };
    joined.set_envelope(volume_envelope);
    state.tracks[track_idx].clips = vec![joined];

    // Anything that has to see the whole state — sync-lock moving the
    // other tracks — runs here, before the length is recomputed, so the
    // recompute covers what it did.
    let extras = after(&mut state, track_idx);

    // Recompute `length_samples` as the max of every track's max-clip
    // length. This matches the convention used elsewhere in the
    // dispatcher (cut_range tracks length deltas; gain leaves it alone;
    // here the clip itself changes length, so a fresh max is safest).
    set_session_length(&mut state);

    let new_id = match append_state(ctx, state, label.clone()) {
        Ok(id) => id,
        Err(msg) => return ToolResult::Error(msg),
    };

    // The hook's fields go alongside the standard two rather than
    // replacing them. `dropped_labels` is the reason this exists: a tool
    // that silently discards a user's chapter mark has no way to say so
    // otherwise, and the result JSON used to be fixed at these two keys.
    let mut out = serde_json::Map::new();
    out.insert("node_id".into(), Value::String(new_id.to_hex().to_string()));
    out.insert("summary".into(), Value::String(label));
    out.extend(extras);
    ToolResult::Ok(Value::Object(out))
}

// ─── Destructive effects ──────────────────────────────────────────────
//
// An effect such as `reverb` or `de_esser` is a function on interleaved
// samples, and a tool is that function plus its arguments. Everything around
// it is the same each time: find out how many channels the track's source
// has (the closure [`destructive_edit`] runs is handed only the rate), refuse
// a window that is reversed, optionally refuse a track that is not stereo,
// cut the window out of the buffer, run the function on it, and let
// [`destructive_edit`] write the derived WAV (named by
// `provenance::audio_hash`), swap the clip and append the node.
//
// [`EffectEdit`] owns the part in front of [`destructive_edit`]; the writing
// stays there, so a tool never names a file. A tool that changes the buffer's
// length, channel count or rate, or that remaps labels, calls
// [`source_channels`] for the stride and one of the other `destructive_edit_*`
// functions itself.

/// Interleave stride of the first clip on `track`, read from its source file.
///
/// A source that cannot be decoded here counts as mono: the edit that follows
/// decodes the track itself and reports that failure in its own words. Not
/// [`track_channels`], which is the strict
/// reading and answers a decode error with an error of its own.
pub(crate) fn source_channels(ctx: &ToolContext, track: usize) -> Result<usize, String> {
    let clip = first_clip(ctx, track)?;
    channels_of(&clip.source_path)
}

/// The channel count of the file at `path`: from its header where that
/// says, else from a decode. A decode the memory budget refused is
/// [`crate::audio_budget::BUSY`], never a guess: an edit that strides a
/// stereo file as mono changes the wrong samples. A file that does not
/// decode at all reads as mono, as before; the edit's own decode then
/// reports it.
pub(crate) fn channels_of(path: &Path) -> Result<usize, String> {
    if let Ok(audio_decoder::Layout {
        channels: Some(c), ..
    }) = audio_decoder::probe_layout(path)
    {
        return Ok(usize::from(c));
    }
    match crate::audio_budget::decode_file(path) {
        Ok((d, _)) => Ok(d.channels as usize),
        Err(e @ (audio_decoder::DecodeError::NoRoom | audio_decoder::DecodeError::TooLarge)) => {
            Err(crate::audio_budget::decode_refused(e))
        }
        Err(_) => Ok(1),
    }
}

/// The sample range `[start_sec, end_sec)` names in a buffer of `len`
/// interleaved samples, as indices into it. A missing end is the buffer's
/// edge and an end past it is clamped to it.
fn window(
    len: usize,
    sample_rate: u32,
    channels: usize,
    start_sec: Option<f64>,
    end_sec: Option<f64>,
) -> (usize, usize) {
    let stride = channels.max(1);
    let frames = len / stride;
    let to_frame = |sec: f64| ((sec * f64::from(sample_rate)) as usize).min(frames);
    let start = start_sec.map(to_frame).unwrap_or(0);
    let end = end_sec.map(to_frame).unwrap_or(frames);
    (start * stride, end * stride)
}

/// One effect applied to a track, set up by [`EffectEdit::on`].
pub(crate) struct EffectEdit {
    track: usize,
    stereo_only: Option<&'static str>,
}

impl EffectEdit {
    pub(crate) fn on(track: usize) -> Self {
        Self {
            track,
            stereo_only: None,
        }
    }

    /// Refuse a track whose source is not at least stereo, with
    /// "`tool` requires a stereo track".
    pub(crate) fn stereo_only(mut self, tool: &'static str) -> Self {
        self.stereo_only = Some(tool);
        self
    }

    /// Run `effect(samples, sample_rate, channels)` on the whole buffer.
    pub(crate) fn run<F>(
        self,
        ctx: &mut ToolContext,
        label: impl Into<String>,
        effect: F,
    ) -> ToolResult
    where
        F: FnOnce(&mut Vec<f32>, u32, usize),
    {
        let channels = match self.channels(ctx) {
            Ok(c) => c,
            Err(e) => return ToolResult::Error(e),
        };
        destructive_edit(
            ctx,
            self.track,
            move |samples, sample_rate| effect(samples, sample_rate, channels),
            label,
        )
    }

    /// [`EffectEdit::run`] for an effect that can refuse (one that checks its
    /// result's size first): an `Err` ends the edit with the session untouched.
    pub(crate) fn try_run<F>(
        self,
        ctx: &mut ToolContext,
        label: impl Into<String>,
        effect: F,
    ) -> ToolResult
    where
        F: FnOnce(&mut Vec<f32>, u32, usize) -> Result<(), String>,
    {
        let channels = match self.channels(ctx) {
            Ok(c) => c,
            Err(e) => return ToolResult::Error(e),
        };
        destructive_edit_then(
            ctx,
            self.track,
            move |samples, sample_rate, chans| {
                effect(samples, sample_rate, channels)?;
                Ok((sample_rate, chans))
            },
            |_, _| serde_json::Map::default(),
            label,
        )
    }

    /// Run `effect(window, sample_rate, channels)` on the part of the buffer
    /// `[start_sec, end_sec)` names (either end may be left out).
    ///
    /// A reversed window is refused first: clamping each end to the buffer on
    /// its own leaves `start > end` standing, and slicing with it panics.
    pub(crate) fn run_in_window<F>(
        self,
        ctx: &mut ToolContext,
        start_sec: Option<f64>,
        end_sec: Option<f64>,
        label: impl Into<String>,
        effect: F,
    ) -> ToolResult
    where
        F: FnOnce(&mut [f32], u32, usize),
    {
        if let Err(e) = check_optional_seconds_order(start_sec, end_sec) {
            return ToolResult::Error(e);
        }
        self.run(ctx, label, move |samples, sample_rate, channels| {
            let (start, end) = window(samples.len(), sample_rate, channels, start_sec, end_sec);
            effect(&mut samples[start..end], sample_rate, channels);
        })
    }

    fn channels(&self, ctx: &ToolContext) -> Result<usize, String> {
        let channels = source_channels(ctx, self.track)?;
        match self.stereo_only {
            Some(tool) if channels < 2 => Err(format!("{tool} requires a stereo track")),
            _ => Ok(channels),
        }
    }
}

/// A tool that is one effect applied to a track (#1331): its name,
/// description, argument schema and how its arguments become an
/// [`EffectEdit`]. [`crate::Tool`] is implemented once for every such tool,
/// below, so the parts each of them used to spell out (the schema wrapper,
/// the argument preamble and running off the lock) are written here once.
pub(crate) trait EffectTool: Send + Sync {
    /// The arguments the call's `Value` parses into.
    type Args: DeserializeOwned;
    /// The tool's name, as the model calls it.
    const NAME: &'static str;
    /// The description the model reads.
    const DESCRIPTION: &'static str;
    /// The JSON schema of [`EffectTool::Args`].
    fn input_schema(&self) -> Value;
    /// Apply the effect for parsed arguments, typically through
    /// [`EffectEdit::run`] or [`EffectEdit::try_run`].
    fn apply(&self, args: Self::Args, ctx: &mut ToolContext) -> ToolResult;
}

impl<T: EffectTool> crate::Tool for T {
    fn name(&self) -> &'static str {
        T::NAME
    }

    fn schema(&self) -> Value {
        crate::schema::anthropic_tool(T::NAME, T::DESCRIPTION, self.input_schema())
    }

    // A pure edit of the head's audio and one node on top of it: safe on a
    // staged store, and safe to run again on a newer head (#421).
    fn runs_off_the_lock(&self) -> bool {
        true
    }

    fn invoke(&self, args: Value, ctx: &mut ToolContext) -> crate::Result<ToolResult> {
        Ok(match parse_args(args) {
            Ok(args) => self.apply(args, ctx),
            Err(refused) => refused,
        })
    }
}

/// Interleave stride of the first clip on `track_idx`, read from the
/// decoded source.
///
/// `destructive_edit` hands its closure only `(samples, sample_rate)`,
/// so a tool that needs to convert seconds into an index has to learn
/// the channel count separately. Getting this wrong is not a subtle
/// error: indexing an interleaved stereo buffer as if it were mono
/// covers half the requested span and, when the length lands odd,
/// swaps left and right for everything after it.
pub(crate) fn track_channels(ctx: &mut ToolContext, track_idx: usize) -> Result<usize, String> {
    let clip = first_clip(ctx, track_idx)?;
    let (decoded, _held) = crate::audio_budget::decode_file(&clip.source_path)
        .map_err(|e| crate::audio_budget::decode_failed(&clip.source_path, e))?;
    Ok((decoded.channels as usize).max(1))
}

/// Reject a `[start_sec, end_sec)` window that is reversed or not a
/// finite number, before it reaches slice arithmetic.
///
/// Tools that take bare `start_sec` / `end_sec` were clamping each end
/// to the buffer length *independently*, which leaves `start > end`
/// intact for a reversed window — and `samples[start..end]` then
/// panics, taking the whole app down. Asking for `start_sec: 10,
/// end_sec: 5` is an easy slip for a model to make, so this is reported
/// the way every other bad argument is, rather than silently treated as
/// an empty selection that hides the mistake.
pub(crate) fn check_seconds_order(start_sec: f64, end_sec: f64) -> Result<(), String> {
    if !start_sec.is_finite() || !end_sec.is_finite() {
        return Err(format!(
            "invalid range: start_sec ({start_sec}) and end_sec ({end_sec}) must be finite numbers"
        ));
    }
    if start_sec < 0.0 || end_sec < 0.0 {
        return Err(format!(
            "invalid range: start_sec ({start_sec}) and end_sec ({end_sec}) must not be negative"
        ));
    }
    if start_sec >= end_sec {
        return Err(format!(
            "invalid range: start_sec ({start_sec}) must be < end_sec ({end_sec})"
        ));
    }
    Ok(())
}

/// [`check_seconds_order`] for tools whose bounds are optional. A
/// missing bound means "from the start" / "to the end", so only a pair
/// that is present on both sides can be out of order.
pub(crate) fn check_optional_seconds_order(
    start_sec: Option<f64>,
    end_sec: Option<f64>,
) -> Result<(), String> {
    match (start_sec, end_sec) {
        (Some(s), Some(e)) => check_seconds_order(s, e),
        (Some(s), None) | (None, Some(s)) if !s.is_finite() || s < 0.0 => Err(format!(
            "invalid range: {s} must be a finite, non-negative number of seconds"
        )),
        _ => Ok(()),
    }
}

/// Validate `[start, end)` against a track's total length. Returns the
/// pair as `(usize, usize)` to make downstream slice math less noisy.
pub(crate) fn check_sample_range(
    start: u64,
    end: u64,
    track_length: u64,
) -> Result<(u64, u64), String> {
    if start >= end {
        return Err(format!(
            "invalid range: start_sample ({start}) must be < end_sample ({end})"
        ));
    }
    if end > track_length {
        return Err(format!(
            "end_sample ({end}) exceeds track length ({track_length})"
        ));
    }
    Ok((start, end))
}

// ---------------------------------------------------------------------------
// The shape `high_pass_filter` and `low_pass_filter` share.
//
// The two tools take the same arguments, refuse the same bad cutoff, name the
// node the same way and differ only in their name, their description and the
// filter they run. A [`CutoffFilter`] is those three things; the schema, the
// argument check and the edit are written once, here, next to [`EffectEdit`].
// ---------------------------------------------------------------------------

/// A filter's `(samples, sample_rate, channels, cutoff_hz, start_sec, end_sec)`.
type ApplyFilter = fn(&mut [f32], u32, usize, f32, Option<f64>, Option<f64>);

#[derive(Debug, Deserialize)]
struct CutoffArgs {
    track: usize,
    cutoff_hz: f32,
    start_sec: Option<f64>,
    end_sec: Option<f64>,
}

/// One cutoff filter tool: what differs between `high_pass_filter` and
/// `low_pass_filter`.
pub(crate) struct CutoffFilter {
    /// The tool's name, also the first word of the node's label.
    pub name: &'static str,
    /// The description the model reads.
    pub description: &'static str,
    /// The filter to run over the track.
    pub apply: ApplyFilter,
}

impl CutoffFilter {
    /// The tool's schema: `track` and `cutoff_hz` are required, the window
    /// (`start_sec`, `end_sec`) is not.
    pub(crate) fn schema(&self) -> Value {
        crate::schema::anthropic_tool(
            self.name,
            self.description,
            serde_json::json!({
                "type": "object",
                "properties": {
                    "track": { "type": "integer" },
                    "cutoff_hz": { "type": "number" },
                    "start_sec": { "type": "number" },
                    "end_sec": { "type": "number" }
                },
                "required": ["track", "cutoff_hz"]
            }),
        )
    }

    /// Parse the call, refuse a cutoff that is not positive and filter the
    /// track.
    pub(crate) fn invoke(&self, args: Value, ctx: &mut ToolContext) -> crate::Result<ToolResult> {
        let args: CutoffArgs = match parse_args(args) {
            Ok(a) => a,
            Err(r) => return Ok(r),
        };
        if args.cutoff_hz <= 0.0 {
            return Ok(ToolResult::Error("cutoff_hz must be positive".into()));
        }
        let (cutoff, s, e, apply) = (args.cutoff_hz, args.start_sec, args.end_sec, self.apply);
        Ok(EffectEdit::on(args.track).run(
            ctx,
            format!("{} track {} cutoff={:.0}Hz", self.name, args.track, cutoff),
            move |samples, sr, channels| apply(samples, sr, channels, cutoff, s, e),
        ))
    }
}

/// The sample window a `cut_range` or `trim` call names on a track's
/// timeline, after the range check and the optional zero-crossing snap.
#[derive(Debug, PartialEq)]
pub(crate) struct SampleWindow {
    /// First frame of the window.
    pub start: u64,
    /// One past the last frame of the window.
    pub end: u64,
    /// The timeline's end: the furthest any clip on the track reaches.
    pub track_len: u64,
    /// What the snap did, when it moved or declined an edge.
    pub snap_note: Option<&'static str>,
}

/// The arguments `cut_range` and `trim` share: a track and the sample range
/// `[start_sample, end_sample)` on its timeline.
#[derive(Debug, Deserialize)]
pub(crate) struct SampleRangeArgs {
    /// Index of the track.
    pub track: usize,
    /// First frame of the range.
    pub start_sample: u64,
    /// One past the last frame of the range.
    pub end_sample: u64,
    /// Move both edges to the nearest zero crossing.
    #[serde(default)]
    pub snap_to_zero_crossing: bool,
}

impl SampleRangeArgs {
    /// Resolve the range against `track`'s timeline (`verb` is "cut" or
    /// "trim", for the refusal of a track with no clips).
    ///
    /// The timeline's end is measured over every clip, not the longest one,
    /// which differ on a track an earlier cut has split. The range is checked
    /// by [`check_sample_range`] and, when `snap_to_zero_crossing` is set,
    /// moved onto zero crossings by [`snap_range`]. A track with no clips has
    /// a timeline of length 0, so the range check refuses it first; a
    /// `debug_assert` holds that.
    pub(crate) fn window(&self, track: &Track, verb: &str) -> Result<SampleWindow, String> {
        let track_len = timeline_end(&track.clips);
        let (start, end) = check_sample_range(self.start_sample, self.end_sample, track_len)?;
        debug_assert!(
            !track.clips.is_empty(),
            "track has no clips; nothing to {verb}: the range check refuses it first"
        );
        let (start, end, snap_note) = if self.snap_to_zero_crossing {
            snap_range(&track.clips, start, end, track_len)
        } else {
            (start, end, None)
        };
        Ok(SampleWindow {
            start,
            end,
            track_len,
            snap_note,
        })
    }
}

// Biquad filtering lives in the `audio-dsp` crate.
//
// It used to be defined here and shared by four tools. Those tools'
// algorithms have since moved to `audio-dsp` too, so nothing in this
// crate references it any more — the re-export that briefly stood here
// was itself unused, which is the refactor having landed rather than
// something missing.

/// Report helper: the `dropped_labels` field, for a hook that has one to
/// report. Empty when nothing was dropped, so a tool that removed
/// nothing does not grow a noisy zero.
pub(crate) fn dropped_labels_field(dropped: usize) -> serde_json::Map<String, Value> {
    let mut m = serde_json::Map::new();
    if dropped > 0 {
        m.insert("dropped_labels".into(), Value::from(dropped));
    }
    m
}

/// The sample rate a clip's own frames are counted in (#234).
///
/// `Clip::start_in_track`, `source_offset` and `length` are in the
/// source's frame domain, so anything converting seconds to or from
/// them needs *this* rate, not `SessionState::sample_rate`. Reading the
/// session's rate instead places the clip wrong by exactly the ratio
/// between the two — on a 44.1 kHz bed in a 48 kHz project, "move to
/// 30 s" lands at 27.6 s.
///
/// Header-only, so it is cheap enough for `list_tracks` to call per
/// clip on every refresh.
pub fn clip_source_rate(clip: &Clip) -> Result<u32, String> {
    audio_decoder::probe_sample_rate(&clip.source_path)
        .map(|r| r.max(1))
        .map_err(|e| {
            format!(
                "could not read the sample rate of {}: {e}",
                clip.source_path.display()
            )
        })
}

/// The sample rate the clips of `track` are counted in, for turning a time in
/// seconds into the frames `time_edit::apply` counts (#234).
///
/// A track with no clips has nothing to cut and answers `fallback` (the
/// session's rate). A track whose clips come from files of different rates
/// has no single answer, so it is refused rather than cut at a guess.
pub(crate) fn track_clip_rate(track: &Track, fallback: u32) -> Result<f64, String> {
    let mut rate: Option<u32> = None;
    for clip in &track.clips {
        let r = clip_source_rate(clip)?;
        match rate {
            None => rate = Some(r),
            Some(first) if first != r => {
                return Err(format!(
                    "the clips of track \"{}\" are at different sample rates ({first} Hz and {r} \
                     Hz), so a time in seconds does not name one place in all of them",
                    track.name
                ))
            }
            Some(_) => {}
        }
    }
    Ok(rate.unwrap_or(fallback).max(1) as f64)
}

/// What a take for `track` has to be to go in by `punch_in`: the rate its
/// clips are counted in and its channel count (#203).
///
/// `punch_in` refuses a take of any other rate or interleaving, so a caller
/// that makes the take (the punch-in recording, which has a microphone's
/// format to convert) asks first. The channel count is read from the
/// track's first clip, the same place `punch_in` reads it.
pub fn track_take_format(state: &SessionState, track: usize) -> Result<(u32, u16), String> {
    check_track_index(&state.tracks, track)?;
    let t = &state.tracks[track];
    let clip = t
        .clips
        .first()
        .ok_or_else(|| format!("track {track} has no clips"))?;
    let rate = track_clip_rate(t, state.sample_rate)? as u32;
    Ok((rate, clip_channels(&clip.source_path)?))
}

/// A source's channel count: from the header of a WAV (every file an edit
/// writes, and most of what is loaded), which is a few bytes read under the
/// store's lock; by decoding for any other format, which has no header
/// reader here.
fn clip_channels(path: &Path) -> Result<u16, String> {
    let is_wav = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("wav"));
    if is_wav {
        if let Ok(r) = hound::WavReader::open(path) {
            return Ok(r.spec().channels.max(1));
        }
    }
    let (decoded, _held) = crate::audio_budget::decode_file(path)
        .map_err(|e| crate::audio_budget::decode_failed(path, e))?;
    Ok(decoded.channels.max(1))
}

/// Seconds → this clip's own frame domain.
pub fn seconds_to_clip_frames(clip: &Clip, seconds: f64) -> Result<u64, String> {
    let rate = clip_source_rate(clip)? as f64;
    Ok((seconds * rate).round().max(0.0) as u64)
}

/// This clip's own frames → seconds.
pub fn clip_frames_to_seconds(clip: &Clip, frames: u64) -> Result<f64, String> {
    let rate = clip_source_rate(clip)? as f64;
    Ok(frames as f64 / rate)
}

/// How far a cut point may move to reach a zero crossing, in milliseconds
/// (#771). A few ms: far enough to find one in voiced sound, near enough that
/// the cut stays where the caller meant it.
pub(crate) const ZERO_CROSSING_WINDOW_MS: f64 = 5.0;

/// The frame nearest `frame` (within `window_ms`) at which the signal crosses
/// zero, for the cut tools' `snap_to_zero_crossing` (#771).
///
/// `samples` is interleaved and `frame` counts frames of it; the crossing is
/// looked for in the mean of the channels, so one cut point serves them all.
/// A frame `f` is a crossing when the signal changes sign between `f - 1` and
/// `f` (or `f` is exactly zero), so cutting before frame `f` joins two
/// samples either side of zero. Ties go to the earlier frame. With no
/// crossing in reach, or `frame` outside the buffer, `frame` comes back
/// unchanged.
pub(crate) fn nearest_zero_crossing(
    samples: &[f32],
    channels: u16,
    rate: f64,
    frame: u64,
    window_ms: f64,
) -> u64 {
    let ch = channels.max(1) as usize;
    let frames = (samples.len() / ch) as u64;
    if frame == 0 || frame >= frames {
        return frame;
    }
    let at = |f: u64| -> f32 {
        let i = f as usize * ch;
        samples[i..i + ch].iter().sum::<f32>() / ch as f32
    };
    let reach = ((window_ms / 1000.0) * rate).round().max(0.0) as u64;
    let crossing = |f: u64| -> bool {
        let (a, b) = (at(f - 1), at(f));
        b == 0.0 || (a < 0.0) != (b < 0.0) && a != 0.0
    };
    for d in 0..=reach {
        if frame >= d && frame - d >= 1 && crossing(frame - d) {
            return frame - d;
        }
        let f = frame + d;
        if d > 0 && f < frames && crossing(f) {
            return f;
        }
    }
    frame
}

/// Why a cut point asked to snap was left where it was, for the tool's result.
pub(crate) const SNAP_SKIPPED_STRETCH: &str = "not snapped: a clip there is time-stretched or \
     pitch-shifted, so its file's zero crossings are not where it plays";
/// See [`SNAP_SKIPPED_STRETCH`].
pub(crate) const SNAP_SKIPPED_UNREADABLE: &str =
    "not snapped: the audio there could not be read as one format";
/// See [`SNAP_SKIPPED_STRETCH`]: the memory budget refused the decode.
pub(crate) const SNAP_SKIPPED_BUSY: &str =
    "not snapped: the server was short of memory for audio to read the cut point";
/// See [`SNAP_SKIPPED_STRETCH`]: the file there needs more memory than the
/// server's whole audio budget (#1309).
pub(crate) const SNAP_SKIPPED_TOO_LARGE: &str =
    "not snapped: the audio there is too large for this server to read";

/// Frames either side of a cut point within which a clip may matter: 5 ms at
/// 384 kHz, the highest rate a clip's file is expected to have. Only the
/// clips this near are decoded; the search window itself is cut to the
/// clip's own rate.
const SNAP_GUARD_FRAMES: u64 = 1_920;

/// A cut point after [`snap_frame`]: where it is now, and why it was left
/// unchanged when it was.
pub(crate) struct Snapped {
    pub frame: u64,
    pub note: Option<&'static str>,
}

/// Source files decoded for one snap, shared by both ends of a range so a
/// file is decoded once.
/// Each with its hold on the server's audio budget, kept as long as the file
/// is.
type DecodeCache = Vec<(
    PathBuf,
    std::rc::Rc<audio_decoder::DecodedAudio>,
    crate::audio_budget::Held,
)>;

fn decoded(
    cache: &mut DecodeCache,
    path: &Path,
) -> Result<std::rc::Rc<audio_decoder::DecodedAudio>, audio_decoder::DecodeError> {
    if let Some((_, d, _)) = cache.iter().find(|(p, _, _)| p == path) {
        return Ok(d.clone());
    }
    let (d, held) = crate::audio_budget::decode_file(path)?;
    let d = std::rc::Rc::new(d);
    cache.push((path.to_path_buf(), d.clone(), held));
    Ok(d)
}

/// [`nearest_zero_crossing`] for a cut point `frame` on the timeline of
/// `clips` (frames of the clips' files), searching only inside
/// `[lo, hi)`.
///
/// Only the clips within [`SNAP_GUARD_FRAMES`] of the point are decoded, and
/// only a window of [`ZERO_CROSSING_WINDOW_MS`] either side is laid out (the
/// clips summed, gaps silent, as the track plays), so an hour-long track
/// costs a decode of the one or two files at the point, not a buffer of the
/// whole track (#771 review). A point the search cannot be trusted on comes
/// back unchanged with a note: a clip there that is time-stretched or
/// pitch-shifted (its file's samples are not what plays), or clips there
/// that cannot be decoded or disagree on rate or channels.
fn snap_frame(
    clips: &[Clip],
    frame: u64,
    (lo, hi): (u64, u64),
    cache: &mut DecodeCache,
) -> Snapped {
    let unchanged = |note| Snapped { frame, note };
    let near: Vec<&Clip> = clips
        .iter()
        .filter(|c| {
            c.start_in_track <= frame.saturating_add(SNAP_GUARD_FRAMES)
                && c.start_in_track
                    .saturating_add(c.length)
                    .saturating_add(SNAP_GUARD_FRAMES)
                    >= frame
        })
        .collect();
    if near.is_empty() {
        return unchanged(None);
    }
    let as_recorded = |c: &&Clip| {
        c.time_stretch_factor.is_none_or(|f| f == 1.0)
            && c.pitch_shift_semitones.is_none_or(|p| p == 0.0)
    };
    if !near.iter().all(as_recorded) {
        return unchanged(Some(SNAP_SKIPPED_STRETCH));
    }
    let mut sources = Vec::with_capacity(near.len());
    for c in &near {
        match decoded(cache, &c.source_path) {
            Ok(d) if d.channels > 0 => sources.push((*c, d)),
            Err(audio_decoder::DecodeError::NoRoom) => return unchanged(Some(SNAP_SKIPPED_BUSY)),
            Err(audio_decoder::DecodeError::TooLarge) => {
                return unchanged(Some(SNAP_SKIPPED_TOO_LARGE))
            }
            _ => return unchanged(Some(SNAP_SKIPPED_UNREADABLE)),
        }
    }
    let (rate, ch) = (sources[0].1.sample_rate, sources[0].1.channels);
    if sources
        .iter()
        .any(|(_, d)| d.sample_rate != rate || d.channels != ch)
    {
        return unchanged(Some(SNAP_SKIPPED_UNREADABLE));
    }
    let reach = ((ZERO_CROSSING_WINDOW_MS / 1000.0) * rate as f64).round() as u64;
    let w_lo = lo.max(frame.saturating_sub(reach + 1));
    let w_hi = hi.min(frame.saturating_add(reach + 1));
    if frame < w_lo || frame >= w_hi {
        return unchanged(None);
    }
    let stride = ch as usize;
    let mut window = vec![0.0f32; (w_hi - w_lo) as usize * stride];
    for (c, d) in &sources {
        let src_frames = (d.samples.len() / stride) as u64;
        let from = c.start_in_track.max(w_lo);
        let to = c.start_in_track.saturating_add(c.length).min(w_hi);
        for t in from..to {
            let s = c.source_offset + (t - c.start_in_track);
            if s >= src_frames {
                break;
            }
            let (src, dst) = (s as usize * stride, (t - w_lo) as usize * stride);
            for k in 0..stride {
                // Overlapping clips sum, as the renderer mixes them.
                window[dst + k] += d.samples[src + k];
            }
        }
    }
    let local = nearest_zero_crossing(
        &window,
        ch,
        rate as f64,
        frame - w_lo,
        ZERO_CROSSING_WINDOW_MS,
    );
    Snapped {
        frame: w_lo + local,
        note: None,
    }
}

/// A split point inside `clip`, moved to its nearest zero crossing in the
/// clip's own audio (the silence before or after the clip is not searched),
/// and kept strictly inside the clip so neither half is empty.
pub(crate) fn snap_in_clip(clip: &Clip, frame: u64) -> Snapped {
    let end = clip.start_in_track.saturating_add(clip.length);
    let s = snap_frame(
        std::slice::from_ref(clip),
        frame,
        (clip.start_in_track, end),
        &mut Vec::new(),
    );
    if s.frame > clip.start_in_track && s.frame < end {
        s
    } else {
        Snapped {
            frame,
            note: s.note,
        }
    }
}

/// Both ends of `[start, end)` on `clips`, each moved to its nearest zero
/// crossing inside the track (`[0, track_len)`). If the move would leave no
/// range, the ends are returned as they came. The note says why an end was
/// left unchanged, when one was.
pub(crate) fn snap_range(
    clips: &[Clip],
    start: u64,
    end: u64,
    track_len: u64,
) -> (u64, u64, Option<&'static str>) {
    let mut cache = Vec::new();
    let s = snap_frame(clips, start, (0, track_len), &mut cache);
    let e = snap_frame(clips, end, (0, track_len), &mut cache);
    let note = s.note.or(e.note);
    let e_frame = e.frame.min(track_len);
    if s.frame < e_frame {
        (s.frame, e_frame, note)
    } else {
        (start, end, note)
    }
}

#[cfg(test)]
mod abort_tests {
    //! A failing edit must leave the session exactly as it found it
    //! (#277).
    //!
    //! `time_stretch` recorded its DSP error in a cell and returned
    //! normally, so `destructive_edit_then` went on to hash the
    //! unchanged buffer, write a CAS wav, rewrite the clips and append a
    //! node. Only then did the tool return `ToolResult::Error`. The
    //! result: the user is told the operation failed, the head has
    //! advanced past a node whose audio is identical to its parent, and
    //! the next Ctrl+Z appears to do nothing because it is undoing the
    //! no-op.
    //!
    //! On a split track it was worse than a no-op — the clips are
    //! flattened into one whether or not the edit changed anything, so
    //! a failed stretch silently joined a split track.
    //!
    //! The tests run on a split track for exactly that reason.

    use hound::{SampleFormat, WavSpec, WavWriter};
    use serde_json::json;

    use super::destructive_edit_then;
    use crate::dispatcher::ToolDispatcher;
    use crate::{ToolContext, ToolResult};

    const SAMPLE_RATE: u32 = 8_000;
    const FRAMES: usize = 8_000;

    /// A session with track 0 split into two clips by an interior cut.
    macro_rules! split_session {
        ($tmp:ident, $store:ident, $clipboard:ident, $ctx:ident) => {
            let $tmp = tempfile::TempDir::new().expect("tempdir");
            let src = $tmp.path().join("in.wav");
            let spec = WavSpec {
                channels: 1,
                sample_rate: SAMPLE_RATE,
                bits_per_sample: 16,
                sample_format: SampleFormat::Int,
            };
            let mut w = WavWriter::create(&src, spec).expect("wav writer");
            for n in 0..FRAMES {
                w.write_sample((0.5 * n as f32 / FRAMES as f32 * 32_768.0) as i16)
                    .unwrap();
            }
            w.finalize().unwrap();

            let mut $store = session::Store::open($tmp.path()).expect("open store");
            let mut $clipboard: Option<crate::Clipboard> = None;
            let dispatcher = ToolDispatcher::default_dispatcher();
            let mut $ctx = ToolContext {
                store: &mut $store,
                user_message: "",
                clipboard: &mut $clipboard,
                allowed_tools: None,
            };
            for (name, args) in [
                ("load", json!({ "path": src.to_string_lossy() })),
                (
                    "cut_range",
                    json!({ "track": 0, "start_sample": 2_000, "end_sample": 3_000 }),
                ),
            ] {
                match dispatcher.invoke(name, args, &mut $ctx).unwrap() {
                    ToolResult::Ok(_) => {}
                    ToolResult::Error(m) => panic!("setup `{name}` failed: {m}"),
                }
            }
        };
    }

    /// `(head, clip count on track 0)` — the two things a failed edit
    /// must not change.
    fn session_shape(ctx: &mut ToolContext) -> (String, usize) {
        let head = ctx.store.head().expect("a head");
        let node = ctx.store.get(head).expect("head node");
        (head.to_hex(), node.state.tracks[0].clips.len())
    }

    #[test]
    fn a_failing_edit_appends_no_node_and_leaves_the_clips_split() {
        split_session!(_tmp, store, clipboard, ctx);
        let before = session_shape(&mut ctx);
        assert_eq!(before.1, 2, "setup did not split the track");

        // `time_stretch`'s hook rescales every label and transcript
        // word, so running it for a stretch that did not happen moves
        // the labels off the audio.
        let hook_ran = std::cell::Cell::new(false);

        let result = destructive_edit_then(
            &mut ctx,
            0,
            |_samples, _rate, _channels| Err("vocoder said no".to_string()),
            |_, _| {
                hook_ran.set(true);
                serde_json::Map::default()
            },
            "should never be recorded",
        );

        match result {
            ToolResult::Error(msg) => assert_eq!(msg, "vocoder said no"),
            ToolResult::Ok(v) => panic!("a failed edit reported success: {v}"),
        }

        let after = session_shape(&mut ctx);
        assert_eq!(
            after.0, before.0,
            "the failed edit appended a node and advanced the head"
        );
        assert_eq!(
            after.1, before.1,
            "the failed edit flattened the split track's clips"
        );
        assert!(
            !hook_ran.get(),
            "the after-hook ran for an edit that failed"
        );
    }

    /// The positive control. Without it, a `destructive_edit_then` that
    /// did nothing at all would satisfy the test above.
    #[test]
    fn a_succeeding_edit_still_appends_its_node() {
        split_session!(_tmp, store, clipboard, ctx);
        let (head_before, clips_before) = session_shape(&mut ctx);
        assert_eq!(clips_before, 2);

        let result = destructive_edit_then(
            &mut ctx,
            0,
            |samples, rate, channels| {
                for s in samples.iter_mut() {
                    *s *= 0.5;
                }
                Ok((rate, channels))
            },
            |_, _| serde_json::Map::default(),
            "halve",
        );
        assert!(matches!(result, ToolResult::Ok(_)), "{result:?}");

        let (head_after, clips_after) = session_shape(&mut ctx);
        assert_ne!(head_before, head_after, "no node was appended");
        assert_eq!(clips_after, 1, "a successful edit flattens the track");
    }
}

#[cfg(test)]
mod timeline_stream_tests {
    //! The streamed timeline is the buffered one, sample for sample.
    //!
    //! `flatten_track` is what every read-only tool analyses and what the
    //! lane drew before the write streamed. Chunk sizes here are tiny and
    //! odd on purpose, so clips start, end and overlap across chunk
    //! boundaries, which is where a streaming writer goes wrong.

    use std::path::{Path, PathBuf};

    use hound::{SampleFormat, WavReader, WavSpec, WavWriter};
    use session::Clip;
    use tempfile::TempDir;

    use super::{flatten_track, write_track_timeline};

    const RATE: u32 = 8_000;

    /// A stereo source whose every sample is distinct, so a frame read
    /// from the wrong place cannot pass for the right one.
    fn source(dir: &Path, name: &str, frames: usize, seed: i16) -> PathBuf {
        let path = dir.join(name);
        let spec = WavSpec {
            channels: 2,
            sample_rate: RATE,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let mut w = WavWriter::create(&path, spec).unwrap();
        for n in 0..frames as i16 {
            w.write_sample(seed.wrapping_add(n.wrapping_mul(7)))
                .unwrap();
            w.write_sample(seed.wrapping_sub(n.wrapping_mul(5)))
                .unwrap();
        }
        w.finalize().unwrap();
        path
    }

    fn clip(source: &Path, start_in_track: u64, source_offset: u64, length: u64) -> Clip {
        Clip {
            source_path: source.to_path_buf(),
            start_in_track,
            source_offset,
            length,
            content_hash: None,
            time_stretch_factor: None,
            pitch_shift_semitones: None,
            beat_grid: None,
            volume_envelope: Vec::new(),
            volume_envelope_frames: session::EnvelopeFrames::default(),
        }
    }

    fn streamed(dir: &Path, clips: &[Clip], chunk: usize) -> Vec<i16> {
        let out = dir.join(format!("streamed-{chunk}.wav"));
        write_track_timeline(clips, std::fs::File::create(&out).unwrap(), chunk).unwrap();
        let mut r = WavReader::open(&out).unwrap();
        assert_eq!(r.spec().sample_rate, RATE);
        assert_eq!(r.spec().channels, 2);
        r.samples::<i16>().map(|s| s.unwrap()).collect()
    }

    fn buffered(dir: &Path, clips: &[Clip]) -> Vec<i16> {
        let audio = flatten_track(clips).unwrap();
        let out = dir.join("buffered.wav");
        audio_engine::write_wav(&audio.window, audio.sample_rate, audio.channels, &out).unwrap();
        WavReader::open(&out)
            .unwrap()
            .samples::<i16>()
            .map(|s| s.unwrap())
            .collect()
    }

    #[test]
    fn matches_the_buffered_timeline_at_any_chunk_size() {
        let tmp = TempDir::new().unwrap();
        let a = source(tmp.path(), "a.wav", 300, 11);
        let b = source(tmp.path(), "b.wav", 120, -900);
        let clips = vec![
            // A lead-in of silence, then a clip read from the middle.
            clip(&a, 17, 40, 90),
            // Overlaps the first: the two must sum, in this order.
            clip(&b, 60, 0, 120),
            // A gap, then a clip claiming more than its source holds —
            // it runs out into silence.
            clip(&b, 230, 100, 50),
            // Past the end of its source entirely.
            clip(&a, 290, 400, 10),
        ];
        let want = buffered(tmp.path(), &clips);
        assert_eq!(
            want.len(),
            300 * 2,
            "the timeline runs to the last clip's end"
        );
        for chunk in [1, 3, 7, 64, 1 << 16] {
            assert_eq!(
                streamed(tmp.path(), &clips, chunk),
                want,
                "chunk of {chunk} frames"
            );
        }
    }

    /// More clips stacked over one another than the open-file budget, and
    /// more than the process's open-file limit, which the child run lowers
    /// to 128: the timeline still comes out the same.
    #[cfg(unix)]
    #[test]
    fn stacked_clips_past_the_open_file_limit_match_the_buffered_timeline() {
        const CHILD: &str = "EDYTLAB_TIMELINE_OPEN_FILE_LIMIT_CHILD";
        const NAME: &str =
            "tool::util::timeline_stream_tests::stacked_clips_past_the_open_file_limit_match_the_buffered_timeline";
        if std::env::var_os(CHILD).is_none() {
            let status = std::process::Command::new("sh")
                .arg("-c")
                .arg("ulimit -Sn 128 && exec \"$0\" --exact \"$1\"")
                .arg(std::env::current_exe().unwrap())
                .arg(NAME)
                .env(CHILD, "1")
                .status()
                .unwrap();
            assert!(status.success(), "failed under an open-file limit of 128");
            return;
        }
        let tmp = TempDir::new().unwrap();
        let a = source(tmp.path(), "a.wav", 400, 3);
        let clips: Vec<Clip> = (0..300u64).map(|i| clip(&a, i % 50, i % 7, 300)).collect();
        let want = buffered(tmp.path(), &clips);
        for chunk in [1, 64, 1 << 16] {
            assert_eq!(
                streamed(tmp.path(), &clips, chunk),
                want,
                "chunk of {chunk} frames"
            );
        }
    }

    #[test]
    fn a_format_mismatch_is_reported_before_anything_is_written() {
        let tmp = TempDir::new().unwrap();
        let stereo = source(tmp.path(), "stereo.wav", 50, 1);
        let mono = tmp.path().join("mono.wav");
        let mut w = WavWriter::create(
            &mono,
            WavSpec {
                channels: 1,
                sample_rate: RATE,
                bits_per_sample: 16,
                sample_format: SampleFormat::Int,
            },
        )
        .unwrap();
        w.write_sample(0i16).unwrap();
        w.finalize().unwrap();

        let out = tmp.path().join("out.wav");
        let err = write_track_timeline(
            &[clip(&stereo, 0, 0, 50), clip(&mono, 50, 0, 1)],
            std::fs::File::create(&out).unwrap(),
            16,
        )
        .unwrap_err();
        assert!(err.contains("mixes formats"), "{err}");
        assert_eq!(std::fs::metadata(&out).unwrap().len(), 0, "nothing written");
    }
}

#[cfg(test)]
mod effect_edit_order_tests {
    //! The order `EffectEdit` checks things in, and what `window` clamps to.
    //! Each refusal is a different message, so a reordering shows up here.

    use hound::{SampleFormat, WavSpec, WavWriter};
    use serde_json::json;

    use super::{window, EffectEdit};
    use crate::dispatcher::ToolDispatcher;
    use crate::{ToolContext, ToolResult};

    const RATE: u32 = 8_000;

    fn wav(dir: &std::path::Path, name: &str, channels: u16) -> std::path::PathBuf {
        let path = dir.join(name);
        let spec = WavSpec {
            channels,
            sample_rate: RATE,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let mut w = WavWriter::create(&path, spec).unwrap();
        for _ in 0..RATE * u32::from(channels) {
            w.write_sample(1_000i16).unwrap();
        }
        w.finalize().unwrap();
        path
    }

    fn error(result: ToolResult) -> String {
        match result {
            ToolResult::Error(m) => m,
            ToolResult::Ok(v) => panic!("expected an error, got {v}"),
        }
    }

    /// Track 0 mono with a clip, track 1 stereo with a clip, track 2 empty.
    macro_rules! session {
        ($tmp:ident, $ctx:ident) => {
            let $tmp = tempfile::TempDir::new().unwrap();
            let mono = wav($tmp.path(), "mono.wav", 1);
            let stereo = wav($tmp.path(), "stereo.wav", 2);
            let mut store = session::Store::open($tmp.path()).unwrap();
            let mut clipboard: Option<crate::Clipboard> = None;
            let mut $ctx = ToolContext {
                store: &mut store,
                user_message: "",
                clipboard: &mut clipboard,
                allowed_tools: None,
            };
            let dispatcher = ToolDispatcher::default_dispatcher();
            for (name, args) in [
                ("load", json!({ "path": mono.to_string_lossy() })),
                ("load", json!({ "path": stereo.to_string_lossy() })),
                ("add_track", json!({})),
            ] {
                if let ToolResult::Error(m) = dispatcher.invoke(name, args, &mut $ctx).unwrap() {
                    panic!("setup `{name}` failed: {m}");
                }
            }
        };
    }

    #[test]
    fn a_reversed_window_is_refused_before_the_track_is_looked_up() {
        session!(_tmp, ctx);
        // Track 99 does not exist, but the window is checked first.
        let msg = error(EffectEdit::on(99).run_in_window(
            &mut ctx,
            Some(5.0),
            Some(1.0),
            "x",
            |_, _, _| panic!("effect ran"),
        ));
        assert!(msg.starts_with("invalid range"), "{msg}");
        assert!(!msg.contains("out of range"), "{msg}");

        // Control: a valid window on that track reaches the track error.
        let msg = error(EffectEdit::on(99).run_in_window(
            &mut ctx,
            Some(1.0),
            Some(5.0),
            "x",
            |_, _, _| panic!("effect ran"),
        ));
        assert!(msg.contains("track index 99 out of range"), "{msg}");
    }

    #[test]
    fn no_clips_is_reported_before_the_stereo_refusal() {
        session!(_tmp, ctx);
        let msg = error(
            EffectEdit::on(2)
                .stereo_only("widen")
                .run(&mut ctx, "x", |_, _, _| panic!("effect ran")),
        );
        assert_eq!(msg, "track 2 has no clips");
    }

    #[test]
    fn a_mono_track_with_clips_gets_the_stereo_refusal() {
        session!(_tmp, ctx);
        let msg = error(
            EffectEdit::on(0)
                .stereo_only("widen")
                .run(&mut ctx, "x", |_, _, _| panic!("effect ran")),
        );
        assert_eq!(msg, "widen requires a stereo track");
        // Control: the stereo track passes the same check and the effect runs.
        let mut channels = 0;
        let result = EffectEdit::on(1)
            .stereo_only("widen")
            .run(&mut ctx, "x", |_, _, c| channels = c);
        assert!(matches!(result, ToolResult::Ok(_)), "{result:?}");
        assert_eq!(channels, 2);
    }

    #[test]
    fn source_channels_reads_the_first_clip() {
        session!(_tmp, ctx);
        assert_eq!(super::source_channels(&ctx, 0), Ok(1));
        assert_eq!(super::source_channels(&ctx, 1), Ok(2));
        assert_eq!(
            super::source_channels(&ctx, 2),
            Err("track 2 has no clips".to_string())
        );
        assert!(super::source_channels(&ctx, 99)
            .unwrap_err()
            .contains("out of range"));
    }

    #[test]
    fn the_window_clamps_to_the_buffer() {
        // 4 stereo frames at 2 Hz: 8 samples.
        let len = 8;
        // Past the end clamps, in whole frames.
        assert_eq!(window(len, 2, 2, Some(1.0), Some(100.0)), (4, 8));
        assert_eq!(window(len, 2, 2, Some(100.0), Some(200.0)), (8, 8));
        // Missing ends are the buffer's edges.
        assert_eq!(window(len, 2, 2, None, None), (0, 8));
        // NaN and negative starts are frame 0.
        assert_eq!(window(len, 2, 2, Some(f64::NAN), Some(1.0)), (0, 4));
        assert_eq!(window(len, 2, 2, Some(-3.0), Some(1.0)), (0, 4));
        // A trailing partial frame is never cut into.
        assert_eq!(window(9, 2, 2, None, None), (0, 8));
        // Every result slices without panicking.
        let buf = vec![0f32; len];
        for (s, e) in [
            (Some(f64::NAN), None),
            (Some(-1.0), Some(1e9)),
            (Some(1e9), None),
        ] {
            let (a, b) = window(len, 2, 2, s, e);
            assert!(a <= b && b <= len);
            let _ = &buf[a..b];
        }
    }
}

#[cfg(test)]
mod sample_window_tests {
    //! `resolve_sample_window`: the range a `cut_range` or `trim` call names,
    //! checked and (optionally) snapped, with the refusals both tools share.

    use std::path::Path;

    use hound::{SampleFormat, WavSpec, WavWriter};
    use session::{Clip, Track, TrackId};

    use super::{SampleRangeArgs, SampleWindow};

    fn clip(source: &Path, start_in_track: u64, length: u64) -> Clip {
        Clip {
            source_path: source.to_path_buf(),
            start_in_track,
            source_offset: 0,
            length,
            content_hash: None,
            time_stretch_factor: None,
            pitch_shift_semitones: None,
            beat_grid: None,
            volume_envelope: Vec::new(),
            volume_envelope_frames: session::EnvelopeFrames::default(),
        }
    }

    fn track_of(clips: Vec<Clip>) -> Track {
        Track {
            id: TrackId::new(),
            name: "t".into(),
            clips,
            gain_db: 0.0,
            pan: 0.0,
            muted: false,
            soloed: false,
            sends: Vec::new(),
            effects: Vec::new(),
        }
    }

    fn resolve_sample_window(
        track: &Track,
        start_sample: u64,
        end_sample: u64,
        snap: bool,
        verb: &str,
    ) -> Result<SampleWindow, String> {
        SampleRangeArgs {
            track: 0,
            start_sample,
            end_sample,
            snap_to_zero_crossing: snap,
        }
        .window(track, verb)
    }

    #[test]
    fn parses_the_arguments_of_both_tools() {
        let a: SampleRangeArgs = serde_json::from_value(
            serde_json::json!({"track": 2, "start_sample": 5, "end_sample": 9}),
        )
        .unwrap();
        assert_eq!((a.track, a.start_sample, a.end_sample), (2, 5, 9));
        assert!(!a.snap_to_zero_crossing);
        let err = serde_json::from_value::<SampleRangeArgs>(serde_json::json!({"track": 2}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("start_sample"), "{err}");
    }

    fn sine_wav(dir: &Path) -> std::path::PathBuf {
        let path = dir.join("sine.wav");
        let spec = WavSpec {
            channels: 1,
            sample_rate: 8_000,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let mut w = WavWriter::create(&path, spec).unwrap();
        for n in 0..8_000u32 {
            let s = (n as f32 * 440.0 * std::f32::consts::TAU / 8_000.0).sin();
            w.write_sample((s * 10_000.0) as i16).unwrap();
        }
        w.finalize().unwrap();
        path
    }

    #[test]
    fn measures_the_timeline_over_every_clip_not_the_longest() {
        let src = Path::new("unused.wav");
        // Two clips with a gap: the timeline ends at 300, though no clip is
        // longer than 100.
        let track = track_of(vec![clip(src, 0, 100), clip(src, 200, 100)]);
        let w = resolve_sample_window(&track, 50, 250, false, "cut").unwrap();
        assert_eq!(
            w,
            SampleWindow {
                start: 50,
                end: 250,
                track_len: 300,
                snap_note: None,
            }
        );
    }

    #[test]
    fn refuses_a_reversed_or_overlong_range_in_the_range_checks_words() {
        let track = track_of(vec![clip(Path::new("unused.wav"), 0, 100)]);
        assert_eq!(
            resolve_sample_window(&track, 60, 60, false, "cut").unwrap_err(),
            "invalid range: start_sample (60) must be < end_sample (60)"
        );
        assert_eq!(
            resolve_sample_window(&track, 0, 101, false, "trim").unwrap_err(),
            "end_sample (101) exceeds track length (100)"
        );
    }

    #[test]
    fn a_track_with_no_clips_is_refused_by_the_range_check() {
        // Its timeline has length 0, so no range fits; the window's
        // debug_assert on clips is never reached.
        let track = track_of(Vec::new());
        assert_eq!(
            resolve_sample_window(&track, 0, 1, false, "trim").unwrap_err(),
            "end_sample (1) exceeds track length (0)"
        );
    }

    #[test]
    fn snapping_keeps_the_window_inside_the_timeline() {
        let tmp = tempfile::TempDir::new().unwrap();
        let src = sine_wav(tmp.path());
        let track = track_of(vec![clip(&src, 0, 8_000)]);
        let w = resolve_sample_window(&track, 1_001, 5_003, true, "cut").unwrap();
        assert!(w.start < w.end && w.end <= w.track_len, "{w:?}");
        assert_eq!(w.track_len, 8_000);
        // Without the snap the window is exactly what was asked for.
        let plain = resolve_sample_window(&track, 1_001, 5_003, false, "cut").unwrap();
        assert_eq!(
            (plain.start, plain.end, plain.snap_note),
            (1_001, 5_003, None)
        );
    }
}
