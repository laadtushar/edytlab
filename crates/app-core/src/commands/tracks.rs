//! The mixer and the timeline: track and clip summaries, gain, pan, mute, solo, envelopes and clip placement.

use serde::{Deserialize, Serialize};

use crate::error::{lock_std, CommandError};
use crate::host::Host;
use crate::open_project::{self, ApplyError};
use crate::state::Workspace;

/// One track at the current session head.
///
/// `audio_path` is the track's audio on the session's time axis, for the
/// timeline lane to draw: the clip's source when a single clip is its
/// whole source at zero, a flattened WAV otherwise, and `None` for a
/// track with no clips (see [`tools::lane_audio_path`]).
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct TrackSummary {
    /// The track's id, as text.
    pub id: String,
    /// The name on its head.
    pub name: String,
    /// Whether it is muted.
    pub muted: bool,
    /// Its fader, in dB.
    pub gain_db: f32,
    /// -1.0 hard left, 0.0 centre, 1.0 hard right.
    pub pan: f32,
    /// Whether it is soloed.
    pub soloed: bool,
    /// The file its lane draws, on the session's time axis.
    pub audio_path: Option<String>,
    /// Clips in track order, with whatever the automation lane needs to
    /// draw. Deliberately not the whole [`session::Clip`] — the clip
    /// timeline (#103) will want source paths, stretch factors and
    /// content hashes, and can widen this when it needs them.
    pub clips: Vec<ClipSummary>,
}

/// One clip's placement and its volume automation, in seconds.
///
/// Seconds rather than samples because the lane draws against the
/// waveform's time axis and `set_clip_envelope` already speaks seconds;
/// converting in two places invites the two from drifting apart.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ClipSummary {
    /// Where the clip starts on the timeline.
    pub start_sec: f64,
    /// How long it plays.
    pub length_sec: f64,
    /// File this clip reads from. The lane labels chips with its stem,
    /// which is the only way to tell two clips apart once a track has
    /// been cut and both halves point at the same source.
    pub source_path: String,
    /// Its volume automation, clip-relative.
    pub volume_envelope: Vec<EnvelopePointSummary>,
}

/// One point of a clip's volume automation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(rename = "EnvelopePoint"))]
pub struct EnvelopePointSummary {
    /// Seconds from the clip's own start.
    pub time_sec: f64,
    /// The gain at that point, in dB.
    pub gain_db: f32,
}

/// Invoke `tool` with `args` and return the new session head, failing with
/// the text the window shows: [`open_project::run_track_tool`] with its error
/// kept as a [`CommandError`].
pub(crate) fn edit(
    ws: &Workspace,
    tool: &str,
    args: serde_json::Value,
) -> Result<String, CommandError> {
    open_project::run_track_tool_at(ws, tool, args, None).map_err(|e| match e {
        ApplyError::Failed(message) => CommandError::EditFailed(message),
        // Only a caller that names a head can be told this; none here does.
        ApplyError::HeadMoved => {
            CommandError::EditFailed("the session changed before the edit was made".to_string())
        }
    })
}

/// Return one entry per track at the current session head. Used by
/// the frontend Timeline to render per-lane waveforms — without this
/// every lane fell back to the same mix path.
///
/// Each lane's file is granted to the window through `host` as it is
/// handed over.
pub fn list_tracks(ws: &Workspace, host: &dyn Host) -> Result<Vec<TrackSummary>, CommandError> {
    // The folder is read with the node, under the store's lock: flattening a
    // multi-clip track writes its result into the project's own derived
    // directory (#156), after the lock is let go.
    let (node, project_dir_for_flatten) = open_project::head_node_and_dir(ws)?;
    let web = tools::confine::current().is_some();
    let sr = node.state.sample_rate.max(1) as f64;
    let tracks: Vec<TrackSummary> = node
        .state
        .tracks
        .into_iter()
        .map(|t| TrackSummary {
            clips: t
                .clips
                .iter()
                .map(|c| {
                    // A clip's frames are counted in its own source's
                    // rate, not the session's (#234). Dividing by the
                    // session rate reported a 44.1 kHz bed in a 48 kHz
                    // project as 8.8% earlier and shorter than it
                    // renders — and because `move_clip` wrote the field
                    // through the same wrong conversion, the timeline
                    // agreed with the request while the render
                    // disagreed with both.
                    //
                    // Header-only, and it falls back to the session
                    // rate when the source cannot be read: a listing is
                    // not the place to fail, and an unreadable source
                    // is already visible as a lane that will not draw.
                    let rate = tools::clip_source_rate(c).map(|r| r as f64).unwrap_or(sr);
                    ClipSummary {
                        start_sec: c.start_in_track as f64 / rate,
                        length_sec: c.length as f64 / rate,
                        source_path: c.source_path.to_string_lossy().into_owned(),
                        volume_envelope: c
                            .volume_envelope
                            .iter()
                            .map(|p| EnvelopePointSummary {
                                // Envelope times are clip-relative, in the
                                // clip's own frames (#677) — or, for one
                                // stored before that, in project frames.
                                time_sec: match c.volume_envelope_frames {
                                    session::EnvelopeFrames::Source => p.time_samples as f64 / rate,
                                    session::EnvelopeFrames::Project => p.time_samples as f64 / sr,
                                },
                                gain_db: p.gain_db,
                            })
                            .collect(),
                    }
                })
                .collect(),
            id: t.id.0.to_string(),
            name: t.name,
            muted: t.muted,
            gain_db: t.gain_db,
            pan: t.pan,
            soloed: t.soloed,
            // Every lane draws on the session's time axis (#348), so the
            // file handed over has to start at session zero. A clip that
            // is its whole source, at zero, is handed over untouched —
            // the common case, and free. Anything else — a track split by
            // a cut, a clip moved along the timeline or trimmed at the
            // head — is flattened into one content-addressed WAV with
            // silence where no clip plays. Handing over the source for
            // those drew audio from some other time under the ruler.
            //
            // The CAS name is keyed on the clip list rather than the
            // audio, so this listing pays for a flatten once per distinct
            // arrangement and finds the file already written every time
            // after. A failure is not worth failing the listing over: the
            // lane falls back to blank.
            audio_path: listed_lane_path(&project_dir_for_flatten, &t.clips, web)
                .map(|p| p.to_string_lossy().into_owned()),
        })
        .collect();
    // The timeline loads each track's audio straight from these paths,
    // and a track's source can be anywhere on disk: grant each one as it
    // is handed over (#334).
    for path in tracks.iter().filter_map(|t| t.audio_path.as_deref()) {
        host.grant_read_file(std::path::Path::new(path));
    }
    Ok(tracks)
}

/// The file `list_tracks` names for a track's lane ([`tools::lane_audio_path`]).
///
/// On the hosted server (`web`: a path guard in scope) a listing writes
/// nothing (#1281): a track whose clip names a file outside the project's
/// store folders has no lane path, and one that would need a flattened copy
/// is given the copy's name, written or not. Its lane draws from
/// [`get_lane_peaks`], which checks the clips, meters the flatten and writes
/// the copy; the name is only the lane's media source, which a lane drawn
/// from peaks never fetches. A listing that flattened for free let every
/// edit cost the server a write no meter saw, also while the user was over
/// quota, and left `get_lane_peaks` finding the copy already there.
fn listed_lane_path(
    project_dir: &std::path::Path,
    clips: &[session::state::Clip],
    web: bool,
) -> Option<std::path::PathBuf> {
    if !web {
        return tools::lane_audio_path(project_dir, clips);
    }
    if clips
        .iter()
        .any(|c| !session::audio_store::in_store(project_dir, &c.source_path))
    {
        return None;
    }
    match clips {
        [] => None,
        [clip] if !tools::lane_needs_flatten(clips) => Some(clip.source_path.clone()),
        _ => Some(tools::flattened_track_path(project_dir, clips)),
    }
}

/// The resolutions the page asks a lane's outline at (`PEAKS_STEPS` in
/// `apps/desktop/src/lib/lanePeaks.ts`). On the web only these are
/// answered, so the peaks cache holds every answer a user can ask for.
pub const WEB_PEAKS_STEPS: [u32; 6] = [25, 50, 100, 200, 400, 800];

/// Most buckets a channel a whole lane's outline may have on the web: the
/// page's own `MAX_BUCKETS`, under which it steps down for a long lane. At
/// 8 channels that is 32 MB, inside the peaks cache's budget, so every
/// answer is kept and a repeat ask reads nothing (#1340).
pub const WEB_MAX_LANE_BUCKETS: u64 = 1_000_000;

/// Refuses a resolution off the page's steps. Checked before anything is
/// read or written, so a bad ask costs nothing.
fn check_web_lane_step(per_sec: u32) -> Result<(), CommandError> {
    if WEB_PEAKS_STEPS.contains(&per_sec) {
        Ok(())
    } else {
        Err(CommandError::InvalidTrackControl(format!(
            "per_sec must be one of {WEB_PEAKS_STEPS:?}; got {per_sec}"
        )))
    }
}

/// Refuses more buckets than a long lane is held to. Reads only the WAV
/// header of the file the lane draws (a flattened copy is the copy the
/// lane needs at any step, so writing it first wastes nothing).
fn check_web_lane_length(
    path: &std::path::Path,
    track: usize,
    per_sec: u32,
) -> Result<(), CommandError> {
    let Some((frames, rate)) = tools::wav_length(path) else {
        // Not a WAV: the read below answers that.
        return Ok(());
    };
    let buckets_at = |step: u32| {
        frames
            .saturating_mul(u64::from(step))
            .div_ceil(u64::from(rate.max(1)))
    };
    if buckets_at(per_sec) > WEB_MAX_LANE_BUCKETS {
        let fits = WEB_PEAKS_STEPS
            .iter()
            .rev()
            .find(|s| buckets_at(**s) <= WEB_MAX_LANE_BUCKETS);
        return Err(CommandError::InvalidTrackControl(match fits {
            Some(s) => {
                format!(
                    "track {} is too long to draw at {per_sec} a second; ask at most {s}",
                    track + 1
                )
            }
            None => format!("track {} is too long to draw", track + 1),
        }));
    }
    Ok(())
}

/// Most buckets a second [`get_lane_peaks`] answers: one per two pixels at
/// the timeline's closest zoom (2000 px/s).
pub const MAX_PEAKS_PER_SEC: u32 = 1000;

/// Most buckets a channel one [`get_lane_peaks`] reply holds (#1245).
///
/// Two channels of this many are about 4 MB of JSON. The whole outline of
/// an hour of stereo at the top rate is about 70 MB, which the hosted
/// server must not send in one reply. The lane asks for the seconds it
/// shows instead (`lib/lanePeaks.ts`).
pub const MAX_WINDOW_BUCKETS: usize = 200_000;

/// The outline track `track`'s lane draws, `per_sec` buckets a second,
/// over `start_sec..end_sec` of its audio (#1207, #1245).
///
/// The lane used to fetch its whole file into the webview and decode it
/// there, which took four one-hour tracks past 11 GB in Chromium. This reads
/// the same file `list_tracks` hands the lane (`tools::lane_audio_path`),
/// named by the track's index rather than by a path the caller sends, so it
/// reads nothing the project does not hold. A track with no clips is an
/// error, as its lane draws nothing.
///
/// The whole outline is computed once and cached; a reply is a window of
/// it, at most [`MAX_WINDOW_BUCKETS`] a channel from `start_sec`. Errors
/// name the track, never the file's path: on the hosted server they reach
/// the browser.
///
/// On the hosted server (a workspace with a path guard,
/// [`Workspace::confine_tools`]) it also holds to what the security review
/// asked of it (#1245): every clip of the track must name a file in the
/// project's store folders ([`session::audio_store::in_store`]), checked here
/// on every call, as any edit after the open could have recorded a clip; a
/// flattened copy not yet written is charged to the workspace's render meter
/// for the track's length before it is written, and refunded if the write
/// fails ([`tools::flatten_track_file`], #1284); and only a WAV is read, never the
/// whole-file decode.
pub fn get_lane_peaks(
    ws: &Workspace,
    _host: &dyn Host,
    track: usize,
    per_sec: u32,
    start_sec: f64,
    end_sec: f64,
) -> Result<tools::LaneWindow, CommandError> {
    if !(1..=MAX_PEAKS_PER_SEC).contains(&per_sec) {
        return Err(CommandError::InvalidTrackControl(format!(
            "per_sec must be between 1 and {MAX_PEAKS_PER_SEC}; got {per_sec}"
        )));
    }
    if !(start_sec.is_finite() && end_sec.is_finite() && 0.0 <= start_sec && start_sec < end_sec) {
        return Err(CommandError::InvalidTrackControl(format!(
            "the window must be 0 <= start_sec < end_sec; got {start_sec}..{end_sec}"
        )));
    }
    let (node, project_dir) = open_project::head_node_and_dir(ws)?;
    let t = node.state.tracks.get(track).ok_or_else(|| {
        CommandError::InvalidTrackControl(format!(
            "track {} does not exist; the session has {}",
            track + 1,
            node.state.tracks.len()
        ))
    })?;
    let web = tools::confine::current().is_some();
    if web {
        check_web_lane_step(per_sec)?;
    }
    if web
        && t.clips
            .iter()
            .any(|c| !session::audio_store::in_store(&project_dir, &c.source_path))
    {
        return Err(CommandError::MissingAudio(format!(
            "track {} names audio outside this project, so it cannot be drawn",
            track + 1
        )));
    }
    // A copy not yet written, or peaks not yet read, is work on audio: on a
    // server it waits its turn for an edit slot like the agent's tools do
    // (#1340), so moving clips cannot set off decodes that skip the line,
    // and its seconds are charged to the user's editing minutes, refused
    // only well past them (#1356). `tools::flatten_track_file` charges a
    // copy written under that slot no render time as well (#1369); with
    // no charged slot (the desktop) it charges the render meter in scope, if
    // any (#1284), and a refusal answers as a render over the budget does.
    // Its failure names no path.
    // A drawing already made takes none.
    let mut slot = None;
    let mut take_slot = || -> Result<(), CommandError> {
        if slot.is_none() {
            let what = format!("track {} could not be drawn", track + 1);
            slot = Some(
                tools::edit_slot::EditSlot::for_command(&what)
                    .map_err(CommandError::MissingAudio)?,
            );
        }
        Ok(())
    };
    let path = if tools::lane_needs_flatten(&t.clips) {
        if !tools::flattened_track_path(&project_dir, &t.clips).exists() {
            take_slot()?;
        }
        tools::flatten_track_file(&project_dir, &t.clips).map_err(|e| match e {
            tools::FlattenError::OverBudget(sentence) => {
                CommandError::Engine(audio_engine::Error::OverBudget(sentence))
            }
            tools::FlattenError::Failed(_) => CommandError::MissingAudio(format!(
                "track {}'s clips could not be laid out to draw",
                track + 1
            )),
        })?
    } else {
        tools::lane_audio_path(&project_dir, &t.clips).ok_or_else(|| {
            CommandError::MissingAudio(format!("track {} has no audio to draw", track + 1))
        })?
    };
    if web {
        check_web_lane_length(&path, track, per_sec)?;
    }
    // `io::Error`'s text names no path; the file's own is left out.
    let meta = std::fs::metadata(&path).map_err(|e| {
        CommandError::MissingAudio(format!("could not read track {}'s audio: {e}", track + 1))
    })?;
    let key = crate::lane_peaks::Key {
        path: path.clone(),
        len: meta.len(),
        modified: meta.modified().ok(),
        per_sec,
    };
    let peaks = match ws.lane_peaks.get(&key) {
        Some(hit) => hit,
        None => {
            take_slot()?;
            let read = if web {
                tools::lane_peaks_wav_only
            } else {
                tools::lane_peaks
            };
            let peaks =
                std::sync::Arc::new(read(&path, per_sec).map_err(|e| {
                    CommandError::MissingAudio(format!("track {}: {e}", track + 1))
                })?);
            ws.lane_peaks.put(key, peaks.clone());
            peaks
        }
    };
    Ok(peaks.window(per_sec, start_sec, end_sec, MAX_WINDOW_BUCKETS))
}

// ---------------------------------------------------------------------------
// Mixer controls (#94)
// ---------------------------------------------------------------------------
//
// Gain, pan, mute and solo were reachable only by asking the agent in
// English. The engine has had a pan law since #84 with nothing in the
// product able to reach it, and the timeline's `mute` button only ever
// set the local WaveSurfer volume — it looked like a mixer control and
// persisted nothing.
//
// These commands run the *tools* rather than mutating the session
// themselves. The tools already validate the track index, append
// exactly one node and produce the label that shows up in history, and
// duplicating that is the trap #80 was: three copies of one edit path,
// two of which kept a bug after the third was fixed.
//
// Range checks stay here as well as in the tool, because this is the
// layer that accepts input from outside the process — the same reason
// `add_marker` validates its own time rather than trusting the ruler.

/// Widest gain a fader may set, in dB.
///
/// Not a limit of the mixer — `set_track_gain` the *tool* accepts any
/// finite value, and a session written by the agent can hold more. It
/// is a bound on what a slider is allowed to send, so a UI bug or a
/// hand-rolled `invoke` cannot put +200 dB into the session where it
/// would render as a wall of clipping.
const GAIN_LIMIT_DB: f32 = 24.0;
const GAIN_FLOOR_DB: f32 = -60.0;

/// Set a track's gain in dB. Returns the new session head.
pub fn set_track_gain(
    ws: &Workspace,
    _host: &dyn Host,
    track: usize,
    gain_db: f32,
) -> Result<String, CommandError> {
    if !gain_db.is_finite() || !(GAIN_FLOOR_DB..=GAIN_LIMIT_DB).contains(&gain_db) {
        return Err(CommandError::InvalidTrackControl(format!(
            "gain must be finite and between {GAIN_FLOOR_DB} and {GAIN_LIMIT_DB} dB; got {gain_db}"
        )));
    }
    edit(
        ws,
        "set_track_gain",
        serde_json::json!({ "track": track, "db": gain_db }),
    )
}

/// Set a track's stereo position: -1.0 hard left, 0.0 centre, 1.0 hard
/// right. Returns the new session head.
///
/// Out-of-range values are rejected rather than silently clamped. The
/// tool clamps because a model can reasonably say "pan it to 1.5" and
/// mean "hard right"; a slider that sends 1.5 is broken, and quietly
/// accepting it hides that.
pub fn set_track_pan(
    ws: &Workspace,
    _host: &dyn Host,
    track: usize,
    pan: f32,
) -> Result<String, CommandError> {
    if !pan.is_finite() || !(-1.0..=1.0).contains(&pan) {
        return Err(CommandError::InvalidTrackControl(format!(
            "pan must be finite and between -1.0 and 1.0; got {pan}"
        )));
    }
    edit(
        ws,
        "set_pan",
        serde_json::json!({ "track": track, "pan": pan }),
    )
}

/// Rename a track. Returns the new session head.
///
/// The name is the one thing on a track head that a user expects to be
/// able to change directly; until now it could only be changed by
/// asking the agent in a sentence.
pub fn rename_track(
    ws: &Workspace,
    _host: &dyn Host,
    track: usize,
    name: String,
) -> Result<String, CommandError> {
    // Rejected here rather than clamped or defaulted: an empty name on
    // a track head is indistinguishable from a rendering bug, and a long
    // or multi-line one rides every later answer back to the window
    // (#1264). The tool holds the same rule; checking here gives the UI
    // this message instead of the tool's.
    let name = tools::names::checked_name("the track name", &name)
        .map_err(CommandError::InvalidTrackControl)?;
    edit(
        ws,
        "rename_track",
        serde_json::json!({ "track": track, "name": name }),
    )
}

/// Remove a track from the session. Returns the new session head.
///
/// Destructive in the ordinary sense — the node it appends can be
/// undone like any other, which is why this does not ask for
/// confirmation down here. Whether to ask is the UI's decision.
pub fn remove_track(
    ws: &Workspace,
    _host: &dyn Host,
    track: usize,
) -> Result<String, CommandError> {
    edit(ws, "remove_track", serde_json::json!({ "track": track }))
}

/// Duplicate a track, clips and mixer settings included. Returns the
/// new session head.
pub fn duplicate_track(
    ws: &Workspace,
    _host: &dyn Host,
    track: usize,
) -> Result<String, CommandError> {
    edit(ws, "duplicate_track", serde_json::json!({ "track": track }))
}

/// Mute or unmute a track. Returns the new session head.
pub fn set_track_muted(
    ws: &Workspace,
    _host: &dyn Host,
    track: usize,
    muted: bool,
) -> Result<String, CommandError> {
    edit(
        ws,
        "mute_track",
        serde_json::json!({ "track": track, "muted": muted }),
    )
}

/// Whether sync-lock is on for the open session.
///
/// Read separately from `list_tracks` because it is a property of the
/// session rather than of any track — and the toggle has to show the
/// right state the moment a project opens, not after the first edit.
pub fn get_sync_lock(ws: &Workspace, _host: &dyn Host) -> Result<bool, CommandError> {
    let store_arc = ws.store_handle().ok_or(CommandError::NoSession)?;
    let store = lock_std(&*store_arc, "store")?;
    let Some(head) = store.head() else {
        // No session yet is not an error here: the toggle just shows
        // its default rather than the window refusing to draw.
        return Ok(false);
    };
    let node = store.get(head)?;
    Ok(node.state.sync_lock)
}

/// Turn sync-lock on or off. Returns the new session head.
///
/// The mode lives in the session state rather than in the view, so it
/// travels with the project and the agent can read it before deciding
/// whether a cut is safe (#170 §3). Setting it to what it already is
/// appends no node, and the head comes back unchanged.
pub fn set_sync_lock(
    ws: &Workspace,
    _host: &dyn Host,
    enabled: bool,
) -> Result<String, CommandError> {
    edit(
        ws,
        "set_sync_lock",
        serde_json::json!({ "enabled": enabled }),
    )
}

/// Solo or un-solo a track. Returns the new session head.
pub fn set_track_soloed(
    ws: &Workspace,
    _host: &dyn Host,
    track: usize,
    soloed: bool,
) -> Result<String, CommandError> {
    edit(
        ws,
        "solo_track",
        serde_json::json!({ "track": track, "solo": soloed }),
    )
}

// ---------------------------------------------------------------------------
// Volume automation (#95)
// ---------------------------------------------------------------------------

/// Range a drawn automation point may occupy, in dB.
///
/// Same reasoning as `GAIN_LIMIT_DB`: not a limit of the engine, a limit
/// on what a drag is allowed to write. The floor is lower than the
/// fader's because an automation curve's job includes ducking to
/// silence, and -60 dB is not silence.
const ENVELOPE_MIN_DB: f32 = -96.0;
const ENVELOPE_MAX_DB: f32 = 12.0;

/// Replace a clip's volume automation curve. Returns the new head.
///
/// Points are `(time_sec, gain_db)` measured from the clip's own start,
/// which is the coordinate system `set_clip_envelope` the tool already
/// uses. An empty list clears the curve.
///
/// Sorting is the tool's job and it already does it, so a caller that
/// drags a point past its neighbour does not have to reorder first.
pub fn set_clip_envelope(
    ws: &Workspace,
    _host: &dyn Host,
    track: usize,
    clip: usize,
    points: Vec<EnvelopePointSummary>,
) -> Result<String, CommandError> {
    for p in &points {
        if !p.time_sec.is_finite() || p.time_sec < 0.0 {
            return Err(CommandError::InvalidTrackControl(format!(
                "envelope times must be finite and >= 0; got {}",
                p.time_sec
            )));
        }
        if !p.gain_db.is_finite() || !(ENVELOPE_MIN_DB..=ENVELOPE_MAX_DB).contains(&p.gain_db) {
            return Err(CommandError::InvalidTrackControl(format!(
                "envelope gain must be finite and between {ENVELOPE_MIN_DB} and \
                 {ENVELOPE_MAX_DB} dB; got {}",
                p.gain_db
            )));
        }
    }
    let points: Vec<serde_json::Value> = points
        .iter()
        .map(|p| serde_json::json!({ "time_sec": p.time_sec, "gain_db": p.gain_db }))
        .collect();
    edit(
        ws,
        "set_clip_envelope",
        serde_json::json!({
            "track_index": track,
            "clip_index": clip,
            "points": points,
        }),
    )
}

// ---------------------------------------------------------------------------
// Clip placement (#103)
// ---------------------------------------------------------------------------

/// Move one clip to a new start, in seconds from the top of the
/// timeline. Returns the new head.
///
/// The tool sorts the track's clips afterwards, so a clip dragged past
/// its neighbour comes back at a different index than it went in with.
/// Callers re-read `list_tracks` rather than assuming their index
/// survived — which the UI does anyway to reconcile.
pub fn move_clip(
    ws: &Workspace,
    _host: &dyn Host,
    track: usize,
    clip: usize,
    start_sec: f64,
) -> Result<String, CommandError> {
    if !start_sec.is_finite() || start_sec < 0.0 {
        return Err(CommandError::InvalidTrackControl(format!(
            "clip start must be finite and >= 0; got {start_sec}"
        )));
    }
    edit(
        ws,
        "move_clip",
        serde_json::json!({ "track": track, "clip_index": clip, "start_sec": start_sec }),
    )
}

/// Remove one clip from a track. Returns the new head.
pub fn remove_clip(
    ws: &Workspace,
    _host: &dyn Host,
    track: usize,
    clip: usize,
) -> Result<String, CommandError> {
    edit(
        ws,
        "remove_clip",
        serde_json::json!({ "track": track, "clip_index": clip }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::test_support::{Call, CollectingHost};
    use tempfile::tempdir;

    fn empty_session_state() -> session::SessionState {
        session::SessionState {
            tracks: Vec::new(),
            bus_routing: session::BusGraph::default(),
            master_chain: Vec::new(),
            tempo_map: session::TempoMap::default(),
            key_map: None,
            transcript: None,
            sample_rate: 48_000,
            length_samples: 0,
            annotations: Vec::new(),
            sync_lock: false,
        }
    }

    fn open_project_for_test(
        state: &Workspace,
        path: &std::path::Path,
    ) -> Result<(), CommandError> {
        open_project::open_project_with(state, path.to_path_buf(), |_, _| {}).map(|_| ())
    }

    // -----------------------------------------------------------------
    // Mixer controls (#94)
    // -----------------------------------------------------------------

    /// A project with `n` tracks at the head, ready for the mixer
    /// commands. The tracks carry no clips — gain, pan, mute and solo
    /// are all track metadata, and none of them needs audio to be set.
    fn state_with_tracks(tmp: &std::path::Path, n: usize) -> Workspace {
        let state = Workspace::new();
        open_project_for_test(&state, tmp).unwrap();
        let mut session_state = empty_session_state();
        for i in 0..n {
            session_state.tracks.push(session::Track {
                id: session::TrackId::new(),
                name: format!("track {i}"),
                clips: Vec::new(),
                gain_db: 0.0,
                pan: 0.0,
                muted: false,
                soloed: false,
                sends: Vec::new(),
                effects: Vec::new(),
            });
        }
        let handle = state.store_handle().unwrap();
        let mut store = handle.lock().unwrap();
        store
            .append(session::SessionNode {
                id: session::NodeId([0u8; 32]),
                parent: None,
                created_at: chrono::Utc::now(),
                label: Some("fixture".into()),
                reasoning: None,
                state: session_state,
                op: None,
            })
            .unwrap();
        drop(store);
        state
    }

    fn head_tracks(state: &Workspace) -> Vec<session::Track> {
        let handle = state.store_handle().unwrap();
        let store = handle.lock().unwrap();
        let head = store.head().unwrap();
        store.get(head).unwrap().state.tracks
    }

    fn node_count(state: &Workspace) -> usize {
        let handle = state.store_handle().unwrap();
        let store = handle.lock().unwrap();
        let mut n = 0usize;
        let mut cursor = store.head();
        while let Some(id) = cursor {
            n += 1;
            cursor = store.get(id).unwrap().parent;
        }
        n
    }

    /// The acceptance criterion: each control writes the value through
    /// to the session, and does it in exactly one node so a single undo
    /// takes it back.
    #[test]
    fn each_mixer_command_appends_one_node_and_round_trips() {
        let tmp = tempdir().unwrap();
        let state = state_with_tracks(tmp.path(), 2);
        let before = node_count(&state);

        set_track_gain(&state, &CollectingHost::default(), 1, -6.5).unwrap();
        assert_eq!(head_tracks(&state)[1].gain_db, -6.5);
        assert_eq!(node_count(&state), before + 1);

        set_track_pan(&state, &CollectingHost::default(), 1, -1.0).unwrap();
        assert_eq!(head_tracks(&state)[1].pan, -1.0);
        assert_eq!(node_count(&state), before + 2);

        set_track_muted(&state, &CollectingHost::default(), 0, true).unwrap();
        assert!(head_tracks(&state)[0].muted);
        assert_eq!(node_count(&state), before + 3);

        set_track_soloed(&state, &CollectingHost::default(), 0, true).unwrap();
        assert!(head_tracks(&state)[0].soloed);
        assert_eq!(node_count(&state), before + 4);

        // Track 1's earlier edits survived every later append — the
        // commands build on the head rather than on the fixture.
        let tracks = head_tracks(&state);
        assert_eq!(tracks[1].gain_db, -6.5);
        assert_eq!(tracks[1].pan, -1.0);
    }

    /// Out-of-range input is refused at the command, not left to the
    /// slider's `min`/`max`. A rejected call must also leave the
    /// session alone — a half-applied mixer move is worse than none.
    #[test]
    fn mixer_commands_reject_out_of_range_values() {
        let tmp = tempdir().unwrap();
        let state = state_with_tracks(tmp.path(), 1);
        let before = node_count(&state);

        for bad in [1.5f32, -1.5, f32::NAN, f32::INFINITY] {
            let err = set_track_pan(&state, &CollectingHost::default(), 0, bad)
                .err()
                .unwrap_or_else(|| panic!("pan {bad} should be refused"));
            assert!(err.to_string().contains("pan must be"), "got: {err}");
        }
        for bad in [100.0f32, -1000.0, f32::NAN] {
            let err = set_track_gain(&state, &CollectingHost::default(), 0, bad)
                .err()
                .unwrap_or_else(|| panic!("gain {bad} should be refused"));
            assert!(err.to_string().contains("gain must be"), "got: {err}");
        }
        assert_eq!(node_count(&state), before, "a refused call wrote a node");
        assert_eq!(head_tracks(&state)[0].pan, 0.0);
    }

    /// The tool's own validation has to reach the user. Without the
    /// `ToolResult::Error` arm this returned the unchanged head and the
    /// UI would have shown success.
    #[test]
    fn an_out_of_range_track_index_is_an_error_not_a_silent_no_op() {
        let tmp = tempdir().unwrap();
        let state = state_with_tracks(tmp.path(), 1);
        let before = node_count(&state);

        let err = set_track_muted(&state, &CollectingHost::default(), 7, true)
            .expect_err("track 7 does not exist");
        assert!(err.to_string().contains("out of range"), "got: {err}");
        assert_eq!(node_count(&state), before);
        // The tool's own sentence, with no error-kind prefix in front
        // (#1365), answered as a refused edit.
        assert!(matches!(err, CommandError::EditFailed(_)), "{err:?}");
        assert!(
            !err.to_string().starts_with("invalid track control"),
            "got: {err}"
        );
    }

    #[test]
    fn list_tracks_reports_pan_and_solo() {
        let tmp = tempdir().unwrap();
        let state = state_with_tracks(tmp.path(), 1);
        set_track_pan(&state, &CollectingHost::default(), 0, 0.75).unwrap();
        set_track_soloed(&state, &CollectingHost::default(), 0, true).unwrap();

        let host = CollectingHost::default();
        let tracks = list_tracks(&state, &host).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].pan, 0.75);
        assert!(tracks[0].soloed);
        // No clips, so no lane file to hand over and nothing granted.
        assert_eq!(tracks[0].audio_path, None);
        assert!(host.calls().is_empty(), "{:?}", host.calls());
    }

    /// A lane's file is granted through the host as it is handed over, so
    /// the window can load it (#334).
    #[test]
    fn list_tracks_grants_each_lane_file() {
        let tmp = tempdir().unwrap();
        let state = state_with_one_clip(tmp.path());
        let host = CollectingHost::default();
        let tracks = list_tracks(&state, &host).unwrap();
        let path = tracks[0]
            .audio_path
            .clone()
            .expect("a clip's lane has a file");
        assert_eq!(host.calls(), vec![Call::GrantFile(path.into())]);
        assert_eq!(tracks[0].clips[0].length_sec, 1.0);
    }

    // -----------------------------------------------------------------
    // Lane outlines (#1207)
    // -----------------------------------------------------------------

    #[test]
    fn a_lane_outline_covers_the_clip_and_is_kept_for_the_next_ask() {
        let tmp = tempdir().unwrap();
        let state = state_with_one_clip(tmp.path());
        let host = CollectingHost::default();
        let peaks = get_lane_peaks(&state, &host, 0, 100, 0.0, 1e9).unwrap();
        // One second of silence at 100 buckets a second, one channel.
        assert_eq!(peaks.duration_sec, 1.0);
        assert_eq!((peaks.total_buckets, peaks.start_bucket), (100, 0));
        assert_eq!(peaks.peaks.len(), 1);
        assert_eq!(peaks.peaks[0].len(), 100);
        assert!(peaks.peaks[0].iter().all(|v| *v == 0.0));
        // Reading it grants nothing: the lane loads no file.
        assert!(host.calls().is_empty(), "{:?}", host.calls());

        // The second ask is answered from the cache, keyed by the same
        // file, and the cache is emptied when a project opens.
        let path = list_tracks(&state, &host).unwrap()[0]
            .audio_path
            .clone()
            .unwrap();
        let meta = std::fs::metadata(&path).unwrap();
        let key = crate::lane_peaks::Key {
            path: path.into(),
            len: meta.len(),
            modified: meta.modified().ok(),
            per_sec: 100,
        };
        assert!(state.lane_peaks.get(&key).is_some());
        assert_eq!(
            get_lane_peaks(&state, &host, 0, 100, 0.0, 1e9).unwrap(),
            peaks
        );
        open_project_for_test(&state, tmp.path()).unwrap();
        assert!(state.lane_peaks.get(&key).is_none());
    }

    /// #1264: a rename keeps the name to one short line. A long name or one
    /// with a control character is refused with the window's message and
    /// writes no node; a Unicode name at the cap is kept, trimmed.
    #[test]
    fn a_rename_refuses_a_long_or_multi_line_name_and_keeps_a_good_one() {
        let tmp = tempdir().unwrap();
        let state = state_with_tracks(tmp.path(), 1);
        let host = CollectingHost::default();
        let before = node_count(&state);
        for bad in [
            "x".repeat(tools::names::MAX_NAME_CHARS + 1),
            "a\u{0}b".to_string(),
            "two\nlines".to_string(),
            "  ".to_string(),
        ] {
            let err = rename_track(&state, &host, 0, bad.clone()).unwrap_err();
            assert!(
                matches!(&err, CommandError::InvalidTrackControl(m) if m.starts_with("the track name ")),
                "{bad:?}: {err:?}"
            );
        }
        assert_eq!(node_count(&state), before, "a refusal writes no node");

        let name = "é".repeat(tools::names::MAX_NAME_CHARS);
        rename_track(&state, &host, 0, format!(" {name} ")).unwrap();
        assert_eq!(head_tracks(&state)[0].name, name);
    }

    #[test]
    fn a_lane_outline_refuses_a_rate_outside_its_bounds() {
        let tmp = tempdir().unwrap();
        let state = state_with_one_clip(tmp.path());
        for per_sec in [0, MAX_PEAKS_PER_SEC + 1] {
            let err = get_lane_peaks(&state, &CollectingHost::default(), 0, per_sec, 0.0, 1.0)
                .expect_err("out of bounds");
            assert!(
                matches!(err, CommandError::InvalidTrackControl(_)),
                "got: {err:?}"
            );
        }
        assert!(get_lane_peaks(
            &state,
            &CollectingHost::default(),
            0,
            MAX_PEAKS_PER_SEC,
            0.0,
            1.0
        )
        .is_ok());
    }

    #[test]
    fn a_lane_outline_answers_the_window_asked_for_and_refuses_a_bad_one() {
        let tmp = tempdir().unwrap();
        let state = state_with_one_clip(tmp.path());
        let host = CollectingHost::default();
        let w = get_lane_peaks(&state, &host, 0, 100, 0.25, 0.5).unwrap();
        assert_eq!((w.total_buckets, w.start_bucket), (100, 25));
        assert_eq!(w.peaks[0].len(), 25);
        for (start, end) in [
            (-1.0, 1.0),
            (0.5, 0.5),
            (0.6, 0.5),
            (f64::NAN, 1.0),
            (0.0, f64::INFINITY),
        ] {
            let err = get_lane_peaks(&state, &host, 0, 100, start, end).unwrap_err();
            assert!(
                matches!(err, CommandError::InvalidTrackControl(_)),
                "{start}..{end}: {err:?}"
            );
        }
    }

    #[test]
    fn a_lane_outline_reply_is_capped_however_long_the_audio() {
        // A track whose outline at 1,000 a second is longer than one reply
        // may hold: 300 s of stereo at 1 kHz is 300,000 buckets a channel.
        let tmp = tempdir().unwrap();
        let state = state_with_clip(tmp.path(), 1_000, 2, 300_000);
        let reply = get_lane_peaks(&state, &CollectingHost::default(), 0, 1000, 0.0, 1e9).unwrap();
        assert_eq!(reply.total_buckets, 300_000);
        assert_eq!(reply.peaks.len(), 2);
        assert!(reply.peaks.iter().all(|c| c.len() == MAX_WINDOW_BUCKETS));
        let tail = get_lane_peaks(&state, &CollectingHost::default(), 0, 1000, 250.0, 1e9).unwrap();
        assert_eq!((tail.start_bucket, tail.peaks[0].len()), (250_000, 50_000));
    }

    #[test]
    fn a_lane_outline_of_a_missing_track_or_audio_is_an_error() {
        let tmp = tempdir().unwrap();
        let state = state_with_one_clip(tmp.path());
        let err = get_lane_peaks(&state, &CollectingHost::default(), 3, 100, 0.0, 1.0).unwrap_err();
        assert!(
            matches!(err, CommandError::InvalidTrackControl(_)),
            "got: {err:?}"
        );

        std::fs::remove_file(tmp.path().join("clip.wav")).unwrap();
        let err = get_lane_peaks(&state, &CollectingHost::default(), 0, 100, 0.0, 1.0).unwrap_err();
        assert!(matches!(err, CommandError::MissingAudio(_)), "got: {err:?}");
        // On the hosted server this text reaches the browser: no path.
        let dir = tmp.path().to_string_lossy().into_owned();
        assert!(!err.to_string().contains(&dir), "{err}");

        // Nor when the file is there but is not audio.
        std::fs::write(tmp.path().join("clip.wav"), b"not audio").unwrap();
        let err = get_lane_peaks(&state, &CollectingHost::default(), 0, 100, 0.0, 1.0).unwrap_err();
        assert!(matches!(err, CommandError::MissingAudio(_)), "got: {err:?}");
        assert!(!err.to_string().contains(&dir), "{err}");

        let empty = tempdir().unwrap();
        let state = state_with_tracks(empty.path(), 1);
        let err = get_lane_peaks(&state, &CollectingHost::default(), 0, 100, 0.0, 1.0).unwrap_err();
        assert!(matches!(err, CommandError::MissingAudio(_)), "got: {err:?}");
    }

    // -----------------------------------------------------------------
    // Volume automation (#95)
    // -----------------------------------------------------------------

    /// A track with one clip, so `set_clip_envelope` has something to
    /// write to. The clip is a one-second 48 kHz WAV: nothing here decodes
    /// its audio, but the envelope is counted in the clip's own frames
    /// (#677), so the tool reads its header for the rate.
    fn state_with_one_clip(tmp: &std::path::Path) -> Workspace {
        state_with_clip(tmp, 48_000, 1, 48_000)
    }

    /// One track holding one clip: a silent 16-bit WAV of `frames` frames,
    /// whole.
    fn state_with_clip(tmp: &std::path::Path, rate: u32, channels: u16, frames: u32) -> Workspace {
        write_wav(&tmp.join("clip.wav"), rate, channels, frames);
        state_with_clip_at(tmp, tmp.join("clip.wav"), 0, u64::from(frames))
    }

    /// A 16-bit PCM WAV of silence, written by hand (no `hound` here).
    fn write_wav(path: &std::path::Path, rate: u32, channels: u16, frames: u32) {
        let data_len = frames * channels as u32 * 2;
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_len).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&channels.to_le_bytes());
        wav.extend_from_slice(&rate.to_le_bytes());
        wav.extend_from_slice(&(rate * channels as u32 * 2).to_le_bytes());
        wav.extend_from_slice(&(channels * 2).to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        wav.resize(wav.len() + data_len as usize, 0);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(path, wav).unwrap();
    }

    /// One track holding one clip of `source`, `length` frames from its
    /// start, placed at `start_in_track`.
    fn state_with_clip_at(
        tmp: &std::path::Path,
        source: std::path::PathBuf,
        start_in_track: u64,
        length: u64,
    ) -> Workspace {
        let state = state_with_tracks(tmp, 1);
        let handle = state.store_handle().unwrap();
        let mut store = handle.lock().unwrap();
        let head = store.head().unwrap();
        let mut session_state = store.get(head).unwrap().state;
        session_state.tracks[0].clips.push(session::Clip {
            source_path: source,
            start_in_track,
            source_offset: 0,
            length,
            content_hash: None,
            time_stretch_factor: None,
            pitch_shift_semitones: None,
            beat_grid: None,
            volume_envelope: Vec::new(),
            volume_envelope_frames: session::EnvelopeFrames::default(),
        });
        store
            .append(session::SessionNode {
                id: session::NodeId([0u8; 32]),
                parent: None,
                created_at: chrono::Utc::now(),
                label: Some("clip fixture".into()),
                reasoning: None,
                state: session_state,
                op: None,
            })
            .unwrap();
        drop(store);
        state
    }

    fn head_envelope(state: &Workspace) -> Vec<session::EnvelopePoint> {
        head_tracks(state)[0].clips[0].volume_envelope.clone()
    }

    /// Points go in as seconds and come back as samples on the clip's
    /// own rate (#677) — the conversion the tool does. The fixture is 48 kHz.
    #[test]
    fn setting_an_envelope_appends_one_node_and_round_trips() {
        let tmp = tempdir().unwrap();
        let state = state_with_one_clip(tmp.path());
        let before = node_count(&state);

        set_clip_envelope(
            &state,
            &CollectingHost::default(),
            0,
            0,
            vec![
                EnvelopePointSummary {
                    time_sec: 0.5,
                    gain_db: -6.0,
                },
                EnvelopePointSummary {
                    time_sec: 0.0,
                    gain_db: 0.0,
                },
            ],
        )
        .unwrap();

        assert_eq!(node_count(&state), before + 1, "one gesture, one node");
        let env = head_envelope(&state);
        assert_eq!(env.len(), 2);
        // Sorted on the way in, so a point dragged past its neighbour
        // does not need the caller to reorder first.
        assert_eq!(env[0].time_samples, 0);
        assert_eq!(env[0].gain_db, 0.0);
        assert_eq!(env[1].time_samples, 24_000);
        assert_eq!(env[1].gain_db, -6.0);
    }

    #[test]
    fn an_empty_point_list_clears_the_curve() {
        let tmp = tempdir().unwrap();
        let state = state_with_one_clip(tmp.path());
        set_clip_envelope(
            &state,
            &CollectingHost::default(),
            0,
            0,
            vec![EnvelopePointSummary {
                time_sec: 0.1,
                gain_db: -3.0,
            }],
        )
        .unwrap();
        assert_eq!(head_envelope(&state).len(), 1);

        set_clip_envelope(&state, &CollectingHost::default(), 0, 0, Vec::new()).unwrap();
        assert!(head_envelope(&state).is_empty());
    }

    /// Out-of-range input is refused at the command, and a refused call
    /// leaves the curve alone.
    #[test]
    fn envelope_values_are_validated_before_anything_is_written() {
        let tmp = tempdir().unwrap();
        let state = state_with_one_clip(tmp.path());
        let before = node_count(&state);

        for bad in [200.0f32, -300.0, f32::NAN] {
            let err = set_clip_envelope(
                &state,
                &CollectingHost::default(),
                0,
                0,
                vec![EnvelopePointSummary {
                    time_sec: 0.0,
                    gain_db: bad,
                }],
            )
            .expect_err("gain out of range should be refused");
            assert!(err.to_string().contains("envelope gain"), "got: {err}");
        }

        let err = set_clip_envelope(
            &state,
            &CollectingHost::default(),
            0,
            0,
            vec![EnvelopePointSummary {
                time_sec: -1.0,
                gain_db: 0.0,
            }],
        )
        .expect_err("negative time should be refused");
        assert!(err.to_string().contains("envelope times"), "got: {err}");

        assert_eq!(node_count(&state), before, "a refused call wrote a node");
        assert!(head_envelope(&state).is_empty());
    }

    /// The tool's own range check has to reach the user rather than
    /// returning the unchanged head as if it had worked.
    #[test]
    fn a_bad_clip_index_is_an_error() {
        let tmp = tempdir().unwrap();
        let state = state_with_one_clip(tmp.path());
        let err = set_clip_envelope(&state, &CollectingHost::default(), 0, 9, Vec::new())
            .expect_err("clip 9 does not exist");
        assert!(err.to_string().contains("clip_index"), "got: {err}");
    }

    /// Through the registry, camel-cased keys reach the bodies (`gainDb`,
    /// `startSec`), a nested point keeps its own snake-case fields, and a
    /// refusal answers the desktop's text.
    #[tokio::test]
    async fn the_registry_reaches_the_tracks_bodies_as_tauri_does() {
        use crate::registry::{call, CallError};
        use serde_json::json;
        use std::sync::Arc;

        let tmp = tempdir().unwrap();
        let state = state_with_one_clip(tmp.path());
        let host: Arc<dyn Host> = Arc::new(CollectingHost::default());
        let run = |name: &'static str, args: serde_json::Value| {
            call(name, state.clone(), Arc::clone(&host), args)
        };

        run("set_track_gain", json!({"track": 0, "gainDb": -3.0}))
            .await
            .expect("set_track_gain");
        run(
            "set_clip_envelope",
            json!({"track": 0, "clip": 0, "points": [{"time_sec": 0.5, "gain_db": -6.0}]}),
        )
        .await
        .expect("set_clip_envelope");
        run("move_clip", json!({"track": 0, "clip": 0, "startSec": 2.0}))
            .await
            .expect("move_clip");
        assert_eq!(
            run("get_sync_lock", serde_json::Value::Null).await.unwrap(),
            json!(false)
        );

        let listed = run("list_tracks", serde_json::Value::Null).await.unwrap();
        assert_eq!(listed[0]["gain_db"], json!(-3.0));
        assert_eq!(listed[0]["clips"][0]["start_sec"], json!(2.0));
        assert_eq!(
            listed[0]["clips"][0]["volume_envelope"],
            json!([{"time_sec": 0.5, "gain_db": -6.0}])
        );

        let err = run("set_track_muted", json!({"track": 7, "muted": true}))
            .await
            .unwrap_err();
        assert!(
            matches!(err, CallError::Failed(CommandError::EditFailed(_))),
            "{err:?}"
        );
        assert!(err.to_string().contains("out of range"), "{err}");
    }

    /// A render meter for the web tests: a budget in seconds and what it
    /// was charged.
    #[derive(Default)]
    struct TestMeter {
        left: std::sync::Mutex<f64>,
        charged: std::sync::Mutex<Vec<f64>>,
    }

    impl audio_engine::meter::RenderMeter for TestMeter {
        fn check(&self) -> Result<(), String> {
            if *self.left.lock().unwrap() <= 0.0 {
                return Err("render limit reached for today".into());
            }
            Ok(())
        }
        fn left(&self) -> Option<f64> {
            Some(self.left.lock().unwrap().max(0.0))
        }
        fn record(&self, secs: f64) {
            *self.left.lock().unwrap() -= secs;
            self.charged.lock().unwrap().push(secs);
        }
        fn stopped(&self, _left: f64) -> String {
            "render limit reached for today: stopped partway".into()
        }
    }

    impl TestMeter {
        /// One charge, of the time the copy took: under the two seconds of
        /// audio a length charge would have been.
        fn charged_once(&self) {
            let charged = self.charged.lock().unwrap().clone();
            assert_eq!(charged.len(), 1, "{charged:?}");
            assert!(charged[0] > 0.0 && charged[0] < 2.0, "{charged:?}");
        }
    }

    /// `state` made a web user's workspace (a path guard, as the server's
    /// registry gives it) with `meter` counting its renders.
    fn on_the_web(state: &Workspace, jail: &std::path::Path, meter: &std::sync::Arc<TestMeter>) {
        state.confine_tools(jail, &[]).expect("confine");
        state.set_render_meter(meter.clone());
    }

    fn web_peaks(state: &Workspace) -> Result<tools::LaneWindow, CommandError> {
        state.in_command_scope(|| {
            get_lane_peaks(state, &CollectingHost::default(), 0, 25, 0.0, 60.0)
        })
    }

    /// On the web a clip naming a file outside the project's store folders
    /// is refused on every call, without its path, whatever recorded it
    /// after the open (#1245, condition 1); the desktop draws it.
    #[test]
    fn on_the_web_a_clip_outside_the_store_is_refused_without_its_path() {
        let tmp = tempdir().unwrap();
        let outside = tmp.path().join("elsewhere").join("theirs.wav");
        write_wav(&outside, 8_000, 1, 8_000);
        let state = state_with_clip_at(tmp.path(), outside.clone(), 0, 8_000);
        assert!(
            get_lane_peaks(&state, &CollectingHost::default(), 0, 25, 0.0, 60.0).is_ok(),
            "the desktop draws a clip from anywhere"
        );
        let meter = std::sync::Arc::new(TestMeter::default());
        on_the_web(&state, tmp.path(), &meter);
        let err = web_peaks(&state).expect_err("refused on the web");
        let text = err.to_string();
        assert!(text.contains("outside this project"), "{text}");
        assert!(!text.contains("elsewhere"), "no path in {text}");
    }

    /// A clip that is its whole source in `derived/`, at zero, is drawn on
    /// the web as it is and charged nothing: no copy is written.
    #[test]
    fn on_the_web_a_whole_source_in_the_store_is_drawn_and_not_charged() {
        let tmp = tempdir().unwrap();
        let src = session::audio_store::derived_dir(tmp.path()).join("a.wav");
        write_wav(&src, 8_000, 1, 8_000);
        let state = state_with_clip_at(tmp.path(), src, 0, 8_000);
        let meter = std::sync::Arc::new(TestMeter::default());
        on_the_web(&state, tmp.path(), &meter);
        let w = web_peaks(&state).expect("drawn");
        assert_eq!(w.total_buckets, 25);
        assert!(meter.charged.lock().unwrap().is_empty());
    }

    /// On the web only the page's resolutions are drawn, and a whole lane
    /// is held to the page's bucket cap, so every answer fits the peaks
    /// cache and a repeat reads nothing (#1340).
    #[test]
    fn on_the_web_only_the_pages_resolutions_are_drawn() {
        let tmp = tempdir().unwrap();
        let src = session::audio_store::derived_dir(tmp.path()).join("a.wav");
        // 1,300 s at 1 kHz: 800 a second would be 1,040,000 buckets.
        write_wav(&src, 1_000, 1, 1_300_000);
        let state = state_with_clip_at(tmp.path(), src, 0, 1_300_000);
        let meter = std::sync::Arc::new(TestMeter::default());
        on_the_web(&state, tmp.path(), &meter);
        let ask = |per_sec| {
            state.in_command_scope(|| {
                get_lane_peaks(&state, &CollectingHost::default(), 0, per_sec, 0.0, 60.0)
            })
        };
        for off in [1, 10, 33, 1000] {
            let err = ask(off).unwrap_err().to_string();
            assert!(err.contains("per_sec must be one of"), "{err}");
        }
        let err = ask(800).unwrap_err().to_string();
        assert!(err.contains("ask at most 400"), "{err}");
        assert!(ask(400).is_ok());
    }

    /// On the web a resolution off the page's steps is refused before a
    /// flattened copy is written or charged (#1340).
    #[test]
    fn on_the_web_a_bad_resolution_writes_and_charges_nothing() {
        let tmp = tempdir().unwrap();
        let src = session::audio_store::derived_dir(tmp.path()).join("a.wav");
        write_wav(&src, 8_000, 1, 8_000);
        let state = state_with_clip_at(tmp.path(), src, 8_000, 8_000);
        let meter = std::sync::Arc::new(TestMeter::default());
        *meter.left.lock().unwrap() = 60.0;
        on_the_web(&state, tmp.path(), &meter);
        let clips = {
            let (node, _) = open_project::head_node_and_dir(&state).unwrap();
            node.state.tracks[0].clips.clone()
        };
        let copy = tools::flattened_track_path(tmp.path(), &clips);
        let err = state
            .in_command_scope(|| {
                get_lane_peaks(&state, &CollectingHost::default(), 0, 33, 0.0, 60.0)
            })
            .unwrap_err()
            .to_string();
        assert!(err.contains("per_sec must be one of"), "{err}");
        assert!(!copy.exists(), "no copy is written for a refused ask");
        assert!(meter.charged.lock().unwrap().is_empty(), "nothing charged");
    }

    /// A clip moved to 1 s is flattened into a copy; on the web the copy is
    /// charged the time it took to write, once: the next call finds it
    /// written (#1245, condition 2).
    #[test]
    fn on_the_web_a_new_flattened_copy_is_charged_once() {
        let tmp = tempdir().unwrap();
        let src = session::audio_store::derived_dir(tmp.path()).join("a.wav");
        write_wav(&src, 8_000, 1, 8_000);
        let state = state_with_clip_at(tmp.path(), src, 8_000, 8_000);
        let meter = std::sync::Arc::new(TestMeter::default());
        *meter.left.lock().unwrap() = 60.0;
        on_the_web(&state, tmp.path(), &meter);
        let w = web_peaks(&state).expect("drawn");
        assert_eq!(w.total_buckets, 50, "two seconds on the session's axis");
        meter.charged_once();
        web_peaks(&state).expect("drawn again");
        assert_eq!(meter.charged.lock().unwrap().len(), 1, "charged once");
    }

    /// With no render time left the copy is refused with the meter's
    /// sentence (the server answers it 429) and nothing is written.
    #[test]
    fn on_the_web_a_flatten_over_the_budget_is_refused_and_not_written() {
        let tmp = tempdir().unwrap();
        let src = session::audio_store::derived_dir(tmp.path()).join("a.wav");
        write_wav(&src, 8_000, 1, 8_000);
        let state = state_with_clip_at(tmp.path(), src.clone(), 8_000, 8_000);
        let meter = std::sync::Arc::new(TestMeter::default());
        on_the_web(&state, tmp.path(), &meter);
        let err = web_peaks(&state).expect_err("no render time left");
        assert!(err.to_string().contains("limit reached for today"), "{err}");
        let clips = head_tracks(&state)[0].clips.clone();
        assert!(!tools::flattened_track_path(tmp.path(), &clips).exists());
    }

    /// On the web only a WAV is read: anything else is refused rather than
    /// decoded whole (#1245, condition 3).
    #[test]
    fn on_the_web_only_a_wav_is_read() {
        let tmp = tempdir().unwrap();
        let src = session::audio_store::derived_dir(tmp.path()).join("a.mp3");
        std::fs::create_dir_all(src.parent().unwrap()).unwrap();
        std::fs::write(&src, b"ID3 not really audio").unwrap();
        let state = state_with_clip_at(tmp.path(), src, 0, 8_000);
        let meter = std::sync::Arc::new(TestMeter::default());
        on_the_web(&state, tmp.path(), &meter);
        let err = web_peaks(&state).expect_err("not a WAV");
        assert!(err.to_string().contains("only WAV"), "{err}");
    }

    fn web_listing(state: &Workspace) -> Vec<TrackSummary> {
        state.in_command_scope(|| list_tracks(state, &CollectingHost::default()).expect("listed"))
    }

    /// On the web a listing writes nothing (#1281): a moved clip's lane is
    /// named by the flattened copy's path, which is not written, so the
    /// first `get_lane_peaks` writes it and is charged for it. The desktop
    /// listing still writes the copy.
    #[test]
    fn on_the_web_a_listing_names_the_flattened_copy_without_writing_it() {
        let tmp = tempdir().unwrap();
        let src = session::audio_store::derived_dir(tmp.path()).join("a.wav");
        write_wav(&src, 8_000, 1, 8_000);
        let state = state_with_clip_at(tmp.path(), src, 8_000, 8_000);
        let clips = head_tracks(&state)[0].clips.clone();
        let copy = tools::flattened_track_path(tmp.path(), &clips);
        let meter = std::sync::Arc::new(TestMeter::default());
        *meter.left.lock().unwrap() = 60.0;
        on_the_web(&state, tmp.path(), &meter);

        let listed = web_listing(&state);
        assert_eq!(
            listed[0].audio_path.as_deref(),
            Some(copy.to_string_lossy().as_ref())
        );
        assert!(!copy.exists(), "the listing wrote the copy");

        web_peaks(&state).expect("drawn");
        assert!(copy.exists());
        meter.charged_once();
    }

    #[test]
    fn on_the_desktop_a_listing_still_writes_the_flattened_copy() {
        let tmp = tempdir().unwrap();
        let src = tmp.path().join("a.wav");
        write_wav(&src, 8_000, 1, 8_000);
        let state = state_with_clip_at(tmp.path(), src, 8_000, 8_000);
        let clips = head_tracks(&state)[0].clips.clone();
        list_tracks(&state, &CollectingHost::default()).expect("listed");
        assert!(tools::flattened_track_path(tmp.path(), &clips).exists());
    }

    /// On the web a track whose clip names a file outside the store has no
    /// lane path: the listing hands the browser nothing it may not read.
    #[test]
    fn on_the_web_a_listing_gives_no_lane_path_for_a_clip_outside_the_store() {
        let tmp = tempdir().unwrap();
        let outside = tmp.path().join("elsewhere").join("theirs.wav");
        write_wav(&outside, 8_000, 1, 8_000);
        let state = state_with_clip_at(tmp.path(), outside, 0, 8_000);
        let meter = std::sync::Arc::new(TestMeter::default());
        on_the_web(&state, tmp.path(), &meter);
        assert_eq!(web_listing(&state)[0].audio_path, None);
    }
}
