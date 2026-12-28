//! The mixer and the timeline: track and clip summaries, gain, pan, mute, solo, envelopes and clip placement.

use tauri::{AppHandle, Runtime, State};

use app_core::commands::tracks;
pub use app_core::commands::tracks::{ClipSummary, EnvelopePointSummary, TrackSummary};

use crate::host::TauriHost;
use crate::state::Workspace;

use super::*;

// The bodies are in `app_core::commands::tracks` (ADR 0013, §9 row 1); each
// command here hands the workspace and a host to its body. The store lock, and
// for an edit the dispatcher lock, can be held by a running tool for its whole
// length, so the wait is on the blocking pool, off the main thread (#421) and
// off the runtime's workers (#498).

/// Return one entry per track at the current session head, granting each lane's file to the window. See [`app_core::commands::tracks::list_tracks`].
#[tauri::command]
pub async fn list_tracks<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
) -> CmdResult<Vec<TrackSummary>> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| Ok(tracks::list_tracks(state, &host)?)).await
}

/// The outline of track `track`'s lane, `per_sec` buckets a second, over `start_sec..end_sec` (#1207, #1245). Decoding is blocking work, so it runs on the blocking pool. See [`app_core::commands::tracks::get_lane_peaks`].
#[tauri::command]
pub async fn get_lane_peaks<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    track: usize,
    per_sec: u32,
    start_sec: f64,
    end_sec: f64,
) -> CmdResult<tools::LaneWindow> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(tracks::get_lane_peaks(
            state, &host, track, per_sec, start_sec, end_sec,
        )?)
    })
    .await
}

/// Set a track's gain in dB; the new head. See [`app_core::commands::tracks::set_track_gain`].
#[tauri::command]
pub async fn set_track_gain<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    track: usize,
    gain_db: f32,
) -> CmdResult<String> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(tracks::set_track_gain(state, &host, track, gain_db)?)
    })
    .await
}

/// Set a track's stereo position, -1.0 to 1.0; the new head. See [`app_core::commands::tracks::set_track_pan`].
#[tauri::command]
pub async fn set_track_pan<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    track: usize,
    pan: f32,
) -> CmdResult<String> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(tracks::set_track_pan(state, &host, track, pan)?)
    })
    .await
}

/// Rename a track; the new head. See [`app_core::commands::tracks::rename_track`].
#[tauri::command]
pub async fn rename_track<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    track: usize,
    name: String,
) -> CmdResult<String> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(tracks::rename_track(state, &host, track, name)?)
    })
    .await
}

/// Remove a track; the new head. See [`app_core::commands::tracks::remove_track`].
#[tauri::command]
pub async fn remove_track<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    track: usize,
) -> CmdResult<String> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(tracks::remove_track(state, &host, track)?)
    })
    .await
}

/// Duplicate a track, clips and mixer settings included; the new head. See [`app_core::commands::tracks::duplicate_track`].
#[tauri::command]
pub async fn duplicate_track<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    track: usize,
) -> CmdResult<String> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(tracks::duplicate_track(state, &host, track)?)
    })
    .await
}

/// Mute or unmute a track; the new head. See [`app_core::commands::tracks::set_track_muted`].
#[tauri::command]
pub async fn set_track_muted<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    track: usize,
    muted: bool,
) -> CmdResult<String> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(tracks::set_track_muted(state, &host, track, muted)?)
    })
    .await
}

/// Whether sync-lock is on for the open session. See [`app_core::commands::tracks::get_sync_lock`].
#[tauri::command]
pub async fn get_sync_lock<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
) -> CmdResult<bool> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(tracks::get_sync_lock(state, &host)?)
    })
    .await
}

/// Turn sync-lock on or off; the new head. See [`app_core::commands::tracks::set_sync_lock`].
#[tauri::command]
pub async fn set_sync_lock<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    enabled: bool,
) -> CmdResult<String> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(tracks::set_sync_lock(state, &host, enabled)?)
    })
    .await
}

/// Solo or un-solo a track; the new head. See [`app_core::commands::tracks::set_track_soloed`].
#[tauri::command]
pub async fn set_track_soloed<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    track: usize,
    soloed: bool,
) -> CmdResult<String> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(tracks::set_track_soloed(state, &host, track, soloed)?)
    })
    .await
}

/// Replace a clip's volume automation curve; the new head. See [`app_core::commands::tracks::set_clip_envelope`].
#[tauri::command]
pub async fn set_clip_envelope<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    track: usize,
    clip: usize,
    points: Vec<EnvelopePointSummary>,
) -> CmdResult<String> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(tracks::set_clip_envelope(
            state, &host, track, clip, points,
        )?)
    })
    .await
}

/// Move one clip to a new start, in seconds; the new head. See [`app_core::commands::tracks::move_clip`].
#[tauri::command]
pub async fn move_clip<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    track: usize,
    clip: usize,
    start_sec: f64,
) -> CmdResult<String> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(tracks::move_clip(state, &host, track, clip, start_sec)?)
    })
    .await
}

/// Remove one clip from a track; the new head. See [`app_core::commands::tracks::remove_clip`].
#[tauri::command]
pub async fn remove_clip<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    track: usize,
    clip: usize,
) -> CmdResult<String> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(tracks::remove_clip(state, &host, track, clip)?)
    })
    .await
}
