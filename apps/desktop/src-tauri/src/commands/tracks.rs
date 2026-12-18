//! The mixer and the timeline: track and clip summaries, gain, pan, mute, solo, envelopes and clip placement.

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Runtime, State};

use crate::open_project::run_track_tool;
use crate::state::AppState;

use super::*;

/// One track at the current session head.
///
/// `audio_path` is the track's audio on the session's time axis, for the
/// timeline lane to draw: the clip's source when a single clip is its
/// whole source at zero, a flattened WAV otherwise, and `None` for a
/// track with no clips (see [`tools::lane_audio_path`]).
#[derive(Debug, Clone, Serialize)]
pub struct TrackSummary {
    pub id: String,
    pub name: String,
    pub muted: bool,
    pub gain_db: f32,
    /// -1.0 hard left, 0.0 centre, 1.0 hard right.
    pub pan: f32,
    pub soloed: bool,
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
pub struct ClipSummary {
    pub start_sec: f64,
    pub length_sec: f64,
    /// File this clip reads from. The lane labels chips with its stem,
    /// which is the only way to tell two clips apart once a track has
    /// been cut and both halves point at the same source.
    pub source_path: String,
    pub volume_envelope: Vec<EnvelopePointSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvelopePointSummary {
    pub time_sec: f64,
    pub gain_db: f32,
}

/// Return one entry per track at the current session head. Used by
/// the frontend Timeline to render per-lane waveforms — without this
/// every lane fell back to the same mix path.
// The store lock can be held by a running tool for its whole length, so
// the wait is on the blocking pool, off the main thread (#421) and off the
// runtime's workers (#498).
#[tauri::command]
pub async fn list_tracks<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
) -> CmdResult<Vec<TrackSummary>> {
    blocking(&state, move |state| list_tracks_inner(&app, state)).await
}

fn list_tracks_inner<R: Runtime>(
    app: &AppHandle<R>,
    state: &AppState,
) -> CmdResult<Vec<TrackSummary>> {
    // The folder is read with the node, under the store's lock: flattening a
    // multi-clip track writes its result into the project's own derived
    // directory (#156), after the lock is let go.
    let (node, project_dir_for_flatten) = crate::open_project::head_node_and_dir(state)?;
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
            audio_path: tools::lane_audio_path(&project_dir_for_flatten, &t.clips)
                .map(|p| p.to_string_lossy().into_owned()),
        })
        .collect();
    // The timeline loads each track's audio straight from these paths,
    // and a track's source can be anywhere on disk: grant each one as it
    // is handed over (#334).
    for path in tracks.iter().filter_map(|t| t.audio_path.as_deref()) {
        allow_asset_file(app, std::path::Path::new(path));
    }
    Ok(tracks)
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
// These four commands run the *tools* rather than mutating the session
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
// Through `run_track_tool` it takes the store, engine and dispatcher
// locks, which a running tool can hold for its whole length, so the wait is
// on the blocking pool, off the main thread (#421) and off the runtime's
// workers (#498).
#[tauri::command]
pub async fn set_track_gain(
    state: State<'_, AppState>,
    track: usize,
    gain_db: f32,
) -> CmdResult<String> {
    blocking(&state, move |state| {
        set_track_gain_inner(state, track, gain_db)
    })
    .await
}

pub(crate) fn set_track_gain_inner(
    state: &AppState,
    track: usize,
    gain_db: f32,
) -> CmdResult<String> {
    if !gain_db.is_finite() || !(GAIN_FLOOR_DB..=GAIN_LIMIT_DB).contains(&gain_db) {
        return Err(CommandError::InvalidTrackControl(format!(
            "gain must be finite and between {GAIN_FLOOR_DB} and {GAIN_LIMIT_DB} dB; got {gain_db}"
        ))
        .into());
    }
    run_track_tool(
        state,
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
// Through `run_track_tool` it takes the store, engine and dispatcher
// locks, which a running tool can hold for its whole length, so the wait is
// on the blocking pool, off the main thread (#421) and off the runtime's
// workers (#498).
#[tauri::command]
pub async fn set_track_pan(
    state: State<'_, AppState>,
    track: usize,
    pan: f32,
) -> CmdResult<String> {
    blocking(&state, move |state| set_track_pan_inner(state, track, pan)).await
}

pub(crate) fn set_track_pan_inner(state: &AppState, track: usize, pan: f32) -> CmdResult<String> {
    if !pan.is_finite() || !(-1.0..=1.0).contains(&pan) {
        return Err(CommandError::InvalidTrackControl(format!(
            "pan must be finite and between -1.0 and 1.0; got {pan}"
        ))
        .into());
    }
    run_track_tool(
        state,
        "set_pan",
        serde_json::json!({ "track": track, "pan": pan }),
    )
}

/// Rename a track. Returns the new session head.
///
/// The name is the one thing on a track head that a user expects to be
/// able to change directly; until now it could only be changed by
/// asking the agent in a sentence.
// Through `run_track_tool` it takes the store, engine and dispatcher
// locks, which a running tool can hold for its whole length, so the wait is
// on the blocking pool, off the main thread (#421) and off the runtime's
// workers (#498).
#[tauri::command]
pub async fn rename_track(
    state: State<'_, AppState>,
    track: usize,
    name: String,
) -> CmdResult<String> {
    blocking(&state, move |state| rename_track_inner(state, track, name)).await
}

pub(crate) fn rename_track_inner(
    state: &AppState,
    track: usize,
    name: String,
) -> CmdResult<String> {
    // Rejected here rather than clamped or defaulted: an empty name on
    // a track head is indistinguishable from a rendering bug, and the
    // tool's schema requires one character anyway — catching it here
    // gives the UI a message instead of a schema-validation string.
    if name.trim().is_empty() {
        return Err(
            CommandError::InvalidTrackControl("a track name cannot be empty".into()).into(),
        );
    }
    run_track_tool(
        state,
        "rename_track",
        serde_json::json!({ "track": track, "name": name }),
    )
}

/// Remove a track from the session. Returns the new session head.
///
/// Destructive in the ordinary sense — the node it appends can be
/// undone like any other, which is why this does not ask for
/// confirmation down here. Whether to ask is the UI's decision.
// Through `run_track_tool` it takes the store, engine and dispatcher
// locks, which a running tool can hold for its whole length, so the wait is
// on the blocking pool, off the main thread (#421) and off the runtime's
// workers (#498).
#[tauri::command]
pub async fn remove_track(state: State<'_, AppState>, track: usize) -> CmdResult<String> {
    blocking(&state, move |state| remove_track_inner(state, track)).await
}

pub(crate) fn remove_track_inner(state: &AppState, track: usize) -> CmdResult<String> {
    run_track_tool(state, "remove_track", serde_json::json!({ "track": track }))
}

/// Duplicate a track, clips and mixer settings included. Returns the
/// new session head.
// Through `run_track_tool` it takes the store, engine and dispatcher
// locks, which a running tool can hold for its whole length, so the wait is
// on the blocking pool, off the main thread (#421) and off the runtime's
// workers (#498).
#[tauri::command]
pub async fn duplicate_track(state: State<'_, AppState>, track: usize) -> CmdResult<String> {
    blocking(&state, move |state| duplicate_track_inner(state, track)).await
}

pub(crate) fn duplicate_track_inner(state: &AppState, track: usize) -> CmdResult<String> {
    run_track_tool(
        state,
        "duplicate_track",
        serde_json::json!({ "track": track }),
    )
}

/// Mute or unmute a track. Returns the new session head.
// Through `run_track_tool` it takes the store, engine and dispatcher
// locks, which a running tool can hold for its whole length, so the wait is
// on the blocking pool, off the main thread (#421) and off the runtime's
// workers (#498).
#[tauri::command]
pub async fn set_track_muted(
    state: State<'_, AppState>,
    track: usize,
    muted: bool,
) -> CmdResult<String> {
    blocking(&state, move |state| {
        set_track_muted_inner(state, track, muted)
    })
    .await
}

pub(crate) fn set_track_muted_inner(
    state: &AppState,
    track: usize,
    muted: bool,
) -> CmdResult<String> {
    run_track_tool(
        state,
        "mute_track",
        serde_json::json!({ "track": track, "muted": muted }),
    )
}

/// Whether sync-lock is on for the open session.
///
/// Read separately from `list_tracks` because it is a property of the
/// session rather than of any track — and the toggle has to show the
/// right state the moment a project opens, not after the first edit.
// The store lock can be held by a running tool for its whole length, so
// the wait is on the blocking pool, off the main thread (#421) and off the
// runtime's workers (#498).
#[tauri::command]
pub async fn get_sync_lock(state: State<'_, AppState>) -> CmdResult<bool> {
    blocking(&state, get_sync_lock_inner).await
}

fn get_sync_lock_inner(state: &AppState) -> CmdResult<bool> {
    let store_arc = state.store_handle().ok_or(CommandError::NoSession)?;
    let store = lock_std(&store_arc, "store")?;
    let Some(head) = store.head() else {
        // No session yet is not an error here: the toggle just shows
        // its default rather than the window refusing to draw.
        return Ok(false);
    };
    let node = store.get(head).map_err(CommandError::from)?;
    Ok(node.state.sync_lock)
}

/// Turn sync-lock on or off. Returns the new session head.
///
/// The mode lives in the session state rather than in the view, so it
/// travels with the project and the agent can read it before deciding
/// whether a cut is safe (#170 §3). Setting it to what it already is
/// appends no node, and the head comes back unchanged.
// Through `run_track_tool` it takes the store, engine and dispatcher
// locks, which a running tool can hold for its whole length, so the wait is
// on the blocking pool, off the main thread (#421) and off the runtime's
// workers (#498).
#[tauri::command]
pub async fn set_sync_lock(state: State<'_, AppState>, enabled: bool) -> CmdResult<String> {
    blocking(&state, move |state| set_sync_lock_inner(state, enabled)).await
}

pub(crate) fn set_sync_lock_inner(state: &AppState, enabled: bool) -> CmdResult<String> {
    run_track_tool(
        state,
        "set_sync_lock",
        serde_json::json!({ "enabled": enabled }),
    )
}

/// Solo or un-solo a track. Returns the new session head.
// Through `run_track_tool` it takes the store, engine and dispatcher
// locks, which a running tool can hold for its whole length, so the wait is
// on the blocking pool, off the main thread (#421) and off the runtime's
// workers (#498).
#[tauri::command]
pub async fn set_track_soloed(
    state: State<'_, AppState>,
    track: usize,
    soloed: bool,
) -> CmdResult<String> {
    blocking(&state, move |state| {
        set_track_soloed_inner(state, track, soloed)
    })
    .await
}

pub(crate) fn set_track_soloed_inner(
    state: &AppState,
    track: usize,
    soloed: bool,
) -> CmdResult<String> {
    run_track_tool(
        state,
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
// Through `run_track_tool` it takes the store, engine and dispatcher
// locks, which a running tool can hold for its whole length, so the wait is
// on the blocking pool, off the main thread (#421) and off the runtime's
// workers (#498).
#[tauri::command]
pub async fn set_clip_envelope(
    state: State<'_, AppState>,
    track: usize,
    clip: usize,
    points: Vec<EnvelopePointSummary>,
) -> CmdResult<String> {
    blocking(&state, move |state| {
        set_clip_envelope_inner(state, track, clip, points)
    })
    .await
}

pub(crate) fn set_clip_envelope_inner(
    state: &AppState,
    track: usize,
    clip: usize,
    points: Vec<EnvelopePointSummary>,
) -> CmdResult<String> {
    for p in &points {
        if !p.time_sec.is_finite() || p.time_sec < 0.0 {
            return Err(CommandError::InvalidTrackControl(format!(
                "envelope times must be finite and >= 0; got {}",
                p.time_sec
            ))
            .into());
        }
        if !p.gain_db.is_finite() || !(ENVELOPE_MIN_DB..=ENVELOPE_MAX_DB).contains(&p.gain_db) {
            return Err(CommandError::InvalidTrackControl(format!(
                "envelope gain must be finite and between {ENVELOPE_MIN_DB} and \
                 {ENVELOPE_MAX_DB} dB; got {}",
                p.gain_db
            ))
            .into());
        }
    }
    let points: Vec<serde_json::Value> = points
        .iter()
        .map(|p| serde_json::json!({ "time_sec": p.time_sec, "gain_db": p.gain_db }))
        .collect();
    run_track_tool(
        state,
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
// Through `run_track_tool` it takes the store, engine and dispatcher
// locks, which a running tool can hold for its whole length, so the wait is
// on the blocking pool, off the main thread (#421) and off the runtime's
// workers (#498).
#[tauri::command]
pub async fn move_clip(
    state: State<'_, AppState>,
    track: usize,
    clip: usize,
    start_sec: f64,
) -> CmdResult<String> {
    blocking(&state, move |state| {
        move_clip_inner(state, track, clip, start_sec)
    })
    .await
}

pub(crate) fn move_clip_inner(
    state: &AppState,
    track: usize,
    clip: usize,
    start_sec: f64,
) -> CmdResult<String> {
    if !start_sec.is_finite() || start_sec < 0.0 {
        return Err(CommandError::InvalidTrackControl(format!(
            "clip start must be finite and >= 0; got {start_sec}"
        ))
        .into());
    }
    run_track_tool(
        state,
        "move_clip",
        serde_json::json!({ "track": track, "clip_index": clip, "start_sec": start_sec }),
    )
}

/// Remove one clip from a track. Returns the new head.
// Through `run_track_tool` it takes the store, engine and dispatcher
// locks, which a running tool can hold for its whole length, so the wait is
// on the blocking pool, off the main thread (#421) and off the runtime's
// workers (#498).
#[tauri::command]
pub async fn remove_clip(
    state: State<'_, AppState>,
    track: usize,
    clip: usize,
) -> CmdResult<String> {
    blocking(&state, move |state| remove_clip_inner(state, track, clip)).await
}

pub(crate) fn remove_clip_inner(state: &AppState, track: usize, clip: usize) -> CmdResult<String> {
    run_track_tool(
        state,
        "remove_clip",
        serde_json::json!({ "track": track, "clip_index": clip }),
    )
}

#[cfg(test)]
mod tests {
    use super::test_support::empty_session_state;
    use super::*;
    use tempfile::tempdir;

    // -----------------------------------------------------------------
    // Mixer controls (#94)
    // -----------------------------------------------------------------

    /// A project with `n` tracks at the head, ready for the mixer
    /// commands. The tracks carry no clips — gain, pan, mute and solo
    /// are all track metadata, and none of them needs audio to be set.
    fn state_with_tracks(tmp: &std::path::Path, n: usize) -> AppState {
        let state = AppState::new();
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

    fn head_tracks(state: &AppState) -> Vec<session::Track> {
        let handle = state.store_handle().unwrap();
        let store = handle.lock().unwrap();
        let head = store.head().unwrap();
        store.get(head).unwrap().state.tracks
    }

    fn node_count(state: &AppState) -> usize {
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

        set_track_gain_inner(&state, 1, -6.5).unwrap();
        assert_eq!(head_tracks(&state)[1].gain_db, -6.5);
        assert_eq!(node_count(&state), before + 1);

        set_track_pan_inner(&state, 1, -1.0).unwrap();
        assert_eq!(head_tracks(&state)[1].pan, -1.0);
        assert_eq!(node_count(&state), before + 2);

        set_track_muted_inner(&state, 0, true).unwrap();
        assert!(head_tracks(&state)[0].muted);
        assert_eq!(node_count(&state), before + 3);

        set_track_soloed_inner(&state, 0, true).unwrap();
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
            let err = set_track_pan_inner(&state, 0, bad).expect_err("pan {bad} should be refused");
            assert!(err.contains("pan must be"), "got: {err}");
        }
        for bad in [100.0f32, -1000.0, f32::NAN] {
            let err =
                set_track_gain_inner(&state, 0, bad).expect_err("gain {bad} should be refused");
            assert!(err.contains("gain must be"), "got: {err}");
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

        let err = set_track_muted_inner(&state, 7, true).expect_err("track 7 does not exist");
        assert!(err.contains("out of range"), "got: {err}");
        assert_eq!(node_count(&state), before);
    }

    #[test]
    fn list_tracks_reports_pan_and_solo() {
        let tmp = tempdir().unwrap();
        let state = state_with_tracks(tmp.path(), 1);
        set_track_pan_inner(&state, 0, 0.75).unwrap();
        set_track_soloed_inner(&state, 0, true).unwrap();

        // `list_tracks` takes `State`, which needs a running app; its
        // body is a projection of the head node, so assert on the same
        // source the projection reads.
        let t = &head_tracks(&state)[0];
        assert_eq!(t.pan, 0.75);
        assert!(t.soloed);
    }

    // -----------------------------------------------------------------
    // Volume automation (#95)
    // -----------------------------------------------------------------

    /// A track with one clip, so `set_clip_envelope` has something to
    /// write to. The clip is a one-second 48 kHz WAV: nothing here decodes
    /// its audio, but the envelope is counted in the clip's own frames
    /// (#677), so the tool reads its header for the rate.
    fn state_with_one_clip(tmp: &std::path::Path) -> AppState {
        let frames: u32 = 48_000;
        let data_len = frames * 2;
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_len).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&1u16.to_le_bytes()); // mono
        wav.extend_from_slice(&48_000u32.to_le_bytes());
        wav.extend_from_slice(&96_000u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        wav.resize(wav.len() + data_len as usize, 0);
        std::fs::write(tmp.join("clip.wav"), wav).unwrap();

        let state = state_with_tracks(tmp, 1);
        let handle = state.store_handle().unwrap();
        let mut store = handle.lock().unwrap();
        let head = store.head().unwrap();
        let mut session_state = store.get(head).unwrap().state;
        session_state.tracks[0].clips.push(session::Clip {
            source_path: tmp.join("clip.wav"),
            start_in_track: 0,
            source_offset: 0,
            length: 48_000,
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

    fn head_envelope(state: &AppState) -> Vec<session::EnvelopePoint> {
        head_tracks(state)[0].clips[0].volume_envelope.clone()
    }

    /// Points go in as seconds and come back as samples on the clip's
    /// own rate (#677) — the conversion the tool does. The fixture is 48 kHz.
    #[test]
    fn setting_an_envelope_appends_one_node_and_round_trips() {
        let tmp = tempdir().unwrap();
        let state = state_with_one_clip(tmp.path());
        let before = node_count(&state);

        set_clip_envelope_inner(
            &state,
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
        set_clip_envelope_inner(
            &state,
            0,
            0,
            vec![EnvelopePointSummary {
                time_sec: 0.1,
                gain_db: -3.0,
            }],
        )
        .unwrap();
        assert_eq!(head_envelope(&state).len(), 1);

        set_clip_envelope_inner(&state, 0, 0, Vec::new()).unwrap();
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
            let err = set_clip_envelope_inner(
                &state,
                0,
                0,
                vec![EnvelopePointSummary {
                    time_sec: 0.0,
                    gain_db: bad,
                }],
            )
            .expect_err("gain out of range should be refused");
            assert!(err.contains("envelope gain"), "got: {err}");
        }

        let err = set_clip_envelope_inner(
            &state,
            0,
            0,
            vec![EnvelopePointSummary {
                time_sec: -1.0,
                gain_db: 0.0,
            }],
        )
        .expect_err("negative time should be refused");
        assert!(err.contains("envelope times"), "got: {err}");

        assert_eq!(node_count(&state), before, "a refused call wrote a node");
        assert!(head_envelope(&state).is_empty());
    }

    /// The tool's own range check has to reach the user rather than
    /// returning the unchanged head as if it had worked.
    #[test]
    fn a_bad_clip_index_is_an_error() {
        let tmp = tempdir().unwrap();
        let state = state_with_one_clip(tmp.path());
        let err =
            set_clip_envelope_inner(&state, 0, 9, Vec::new()).expect_err("clip 9 does not exist");
        assert!(err.contains("clip_index"), "got: {err}");
    }
}
