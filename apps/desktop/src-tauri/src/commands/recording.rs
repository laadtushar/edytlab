//! Microphone recording, latency calibration and punch-in.

use tauri::State;

use crate::state::Workspace;

use super::*;

// ---------------------------------------------------------------------------
// Microphone recording commands.
// ---------------------------------------------------------------------------

pub struct RecorderState(pub std::sync::Mutex<Option<ActiveTake>>);

/// Lock the recorder slot, whatever happened to it before.
///
/// `Recorder::start` runs with the slot locked (that is what keeps a latency
/// measurement from beginning between the gate's check and the store), so a
/// panic inside the audio backend while opening the device poisons the
/// mutex. Every later `lock().unwrap()` would then panic and recording would
/// stay broken until a restart. The slot holds an `Option` that is only ever
/// replaced whole after `start` has returned, so a poisoned slot is still a
/// whole one (empty if the panic was in `start`): take it and clear the
/// poison.
fn lock_recorder_slot(
    slot: &std::sync::Mutex<Option<ActiveTake>>,
) -> std::sync::MutexGuard<'_, Option<ActiveTake>> {
    slot.lock().unwrap_or_else(|poisoned| {
        slot.clear_poison();
        poisoned.into_inner()
    })
}

/// Refused in the open project while anything records into it (#1455).
pub(crate) const SWITCH_WHILE_RECORDING: &str =
    "Stop the recording before opening another project or saving a copy.";

/// Whether the open project may change now (#1455).
///
/// A take's file is placed in the project open when it starts, and the
/// take is loaded into whatever is open when it stops, a timed one too. So
/// while a take records or a timer is armed, the project stays put:
/// `open_project` and `save_project_as` ask this first, and the app's
/// buttons say the same before they are pressed. A punch-in is not asked
/// about: it notes the project it began in and refuses a take that ends in
/// another, keeping the file and saying where it is.
pub(crate) fn check_can_switch_project(
    gate: &recorder::gate::Gate,
    recording: &std::sync::Mutex<Option<ActiveTake>>,
) -> Result<(), String> {
    if gate.timer_armed() || lock_recorder_slot(recording).is_some() {
        return Err(SWITCH_WHILE_RECORDING.into());
    }
    Ok(())
}

#[tauri::command]
pub fn start_recording(
    state: State<'_, RecorderState>,
    workspace: State<'_, Workspace>,
) -> CmdResult<String> {
    start_recording_with(&recorder::gate::GATE, &state.0, || {
        ActiveTake::begin(&workspace, recorder::Recorder::start)
    })
}

/// `start_recording` with its collaborators passed in, so the refusal is
/// tested without a microphone.
///
/// A latency measurement plays test tones and listens for them: a take made
/// during one has the tones in it, and a take that starts mid-measurement
/// makes the measurement hear the person. The slot stays locked from the
/// check to the store, so a measurement that begins in between finds the
/// take and refuses itself (`recorder::gate`).
fn start_recording_with(
    gate: &recorder::gate::Gate,
    slot: &std::sync::Mutex<Option<ActiveTake>>,
    start: impl FnOnce() -> Result<ActiveTake, String>,
) -> CmdResult<String> {
    let mut slot = lock_recorder_slot(slot);
    gate.check_can_record().map_err(|e| e.to_string())?;
    // A second start must not replace the take that is running: the old one
    // would be dropped mid-take.
    if slot.is_some() {
        return Err("already recording".into());
    }
    *slot = Some(start()?);
    Ok("recording started".into())
}

/// Record unattended: begin after a delay, stop after a duration
/// (#203 §2).
///
/// The decision of *when* lives in `recorder::next_action`, which is a
/// pure function and tested there — an unattended take that stops a
/// second early has clipped the last word of something nobody was in
/// the room for, and that off-by-one is worth testing away from a sound
/// card. This is the shell that drives it.
///
/// Runs on a background task so the command returns immediately and the
/// UI can show a countdown; progress goes through the same sink the
/// batch runner uses. Its Cancel is `cancel_timer_record`, a flag of its
/// own (`recorder::gate`).
#[tauri::command]
pub async fn timer_record(
    state: State<'_, RecorderState>,
    workspace: State<'_, Workspace>,
    start_after_sec: Option<f64>,
    duration_sec: Option<f64>,
) -> CmdResult<serde_json::Value> {
    let schedule = recorder::Schedule {
        start_after_sec,
        duration_sec,
    };
    if !schedule.is_armed() {
        return Err(CommandError::InvalidPath(
            "a timer needs a start delay, a duration, or both — with neither, use start_recording"
                .into(),
        )
        .into());
    }
    // Armed until this function returns however it returns: a timer that
    // will start recording by the clock cannot share the microphone with a
    // latency measurement (`recorder::gate`).
    let _armed = recorder::gate::GATE
        .arm_timer()
        .map_err(|e| e.to_string())?;
    if lock_recorder_slot(&state.0).is_some() {
        return Err(CommandError::InvalidPath("already recording".into()).into());
    }

    let armed_at = std::time::Instant::now();
    let mut recording = false;

    loop {
        // Cancel is the user's, and it applies whether the timer is
        // still counting down or already capturing. Stopping during the
        // countdown simply never starts.
        if recorder::gate::GATE.timer_cancelled() {
            // A take already under way is kept, in the project like any
            // other, and its path is answered: Cancel ends the schedule, and
            // what a performer already played is not thrown away by it.
            let rec = lock_recorder_slot(&state.0).take();
            let kept = match rec {
                Some(rec) => finish_off_thread(rec).await.map(Some),
                None => Ok(None),
            };
            tools::progress::report(serde_json::json!({
                "kind": "timer_record", "done": true, "cancelled": true,
            }));
            let mut out = match kept {
                Ok(Some(saved)) => saved.to_json(),
                Ok(None) => serde_json::json!({ "path": null }),
                Err(e) => serde_json::json!({ "path": null, "error": e }),
            };
            out["cancelled"] = true.into();
            out["recorded"] = recording.into();
            return Ok(out);
        }

        let elapsed = armed_at.elapsed().as_secs_f64();
        match recorder::next_action(&schedule, elapsed, recording) {
            recorder::Action::Wait | recorder::Action::Continue => {}
            recorder::Action::Start => {
                let mut slot = lock_recorder_slot(&state.0);
                // A take started by hand during the countdown is the
                // person's; the timer does not replace it.
                if slot.is_some() {
                    return Err("a take was started by hand during the countdown, so the \
                                scheduled one did not start"
                        .into());
                }
                *slot = Some(ActiveTake::begin(&workspace, recorder::Recorder::start)?);
                drop(slot);
                recording = true;
            }
            recorder::Action::Stop => break,
        }

        tools::progress::report(serde_json::json!({
            "kind": "timer_record",
            "recording": recording,
            "remaining_sec": schedule.remaining(elapsed, recording),
        }));

        // A quarter second is well inside what anyone can hear as late
        // and cheap enough to leave running through a long countdown.
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }

    let rec = lock_recorder_slot(&state.0)
        .take()
        .ok_or_else(|| "the recording vanished before it could be saved".to_string())?;
    let saved = finish_off_thread(rec).await?;

    tools::progress::report(serde_json::json!({
        "kind": "timer_record", "done": true, "cancelled": false,
    }));

    let mut out = saved.to_json();
    out["cancelled"] = false.into();
    Ok(out)
}

/// End the armed timer, during its countdown or its take (a take under way
/// is kept). Its own command and flag, like `cancel_punch_record`; harmless
/// when no timer is armed.
#[tauri::command]
pub fn cancel_timer_record() -> CmdResult<()> {
    recorder::gate::GATE.cancel_timer();
    Ok(())
}

// ---------------------------------------------------------------------------
// Recording latency (#203): how late the microphone hears what the
// speakers play, measured once per device pair.
// ---------------------------------------------------------------------------

/// `~/.edytlab/audio-latency.json`, where [`recorder::store::LatencyStore`]
/// keeps one entry per device pair. Under [`edytlab_home`] like the other
/// files that belong to no project.
fn audio_latency_store() -> recorder::store::LatencyStore {
    recorder::store::LatencyStore::at(edytlab_home().join(".edytlab").join("audio-latency.json"))
}

/// The devices as the window shows them: names and rates, never a path.
fn devices_json(pair: &recorder::duplex::DevicePair) -> serde_json::Value {
    serde_json::json!({
        "host": pair.host,
        "output": pair.output,
        "input": pair.input,
        "out_sr": pair.out_sr,
        "in_sr": pair.in_sr,
    })
}

/// What `get_recording_latency` answers for the default devices: which they
/// are, and the latency kept for them if there is one.
///
/// A machine with no microphone or speakers is an answer, not an error:
/// Settings shows the reason where the value would be.
fn recording_latency_status(
    store: &recorder::store::LatencyStore,
    pair: Result<recorder::duplex::DevicePair, recorder::RecorderError>,
) -> CmdResult<serde_json::Value> {
    let pair = match pair {
        Ok(p) => p,
        Err(e) => {
            return Ok(serde_json::json!({
                "devices": null,
                "problem": e.to_string(),
                "latency": null,
            }))
        }
    };
    let latency = store.get(&pair).map_err(|e| e.to_string())?;
    Ok(serde_json::json!({
        "devices": devices_json(&pair),
        "problem": null,
        "latency": latency,
    }))
}

/// The latency kept for the current default speakers and microphone.
///
/// Reads the device list and one small file, and plays and records
/// nothing. Async only so the device query is off the window's thread.
#[tauri::command]
pub async fn get_recording_latency() -> CmdResult<serde_json::Value> {
    let store = audio_latency_store();
    tauri::async_runtime::spawn_blocking(move || {
        recording_latency_status(&store, recorder::duplex::default_pair())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Closes the calibration's progress strip however the run ended.
struct CalibrationStrip;

impl Drop for CalibrationStrip {
    fn drop(&mut self) {
        tools::progress::report(serde_json::json!({ "kind": "calibrate_latency", "done": true }));
    }
}

/// The right to measure, or the reason there is none: one measurement at a
/// time (two would play over each other, and each would hear the other's
/// sweeps), none while a timer is armed or a take is running.
fn begin_calibration_with<'g>(
    gate: &'g recorder::gate::Gate,
    recording: &std::sync::Mutex<Option<ActiveTake>>,
) -> Result<recorder::gate::CalibrationRun<'g>, String> {
    let run = gate.begin_calibration().map_err(|e| e.to_string())?;
    // Taken after the gate, so a take that starts meanwhile is refused by
    // `start_recording` and one that already started is seen here.
    if lock_recorder_slot(recording).is_some() {
        return Err("Stop the recording before measuring the latency.".into());
    }
    Ok(run)
}

/// Run a measurement's (or a punch-in's) `work` on a blocking thread (the
/// audio streams are not `Send`), with the run's right to the gate (any
/// guard) moved onto that thread.
///
/// The gate has to stay closed exactly as long as the sweeps can be playing.
/// A command's future is dropped when its caller goes away, but a blocking
/// task cannot be stopped from outside and plays on to its next checkpoint,
/// so a guard held by the future would free the gate under it and let a take
/// start that hears the test tones. Held by the closure, the guard is freed
/// when the work returns (or panics), whatever became of the future.
async fn measure_exclusively<G: Send + 'static, T: Send + 'static>(
    run: G,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _run = run;
        work()
    })
    .await
    .map_err(|e| e.to_string())
}

/// Measure the round trip of the default speakers and microphone and keep
/// it (#203).
///
/// Plays five test sweeps, three times, and listens: the speaker has to be
/// heard by the microphone, which is why Settings tells the person to put
/// them close together. Refuses, with a reason they can act on, when the
/// sweeps are not all heard or do not agree to within a millisecond; a
/// number that is not steady cannot be compensated, and is not stored. It
/// also refuses when the default devices cannot be named (on Linux the
/// sound server has to say which sink `default` is), because a number kept
/// for the wrong pair is applied silently to another.
///
/// Runs on a blocking thread (the audio streams are not `Send`) and reports
/// `{kind: "calibrate_latency", run, runs}` on the tool-progress channel.
/// Its Cancel is `cancel_recording_latency`, a flag of its own
/// (`recorder::gate`): the agent's batch and the timer keep
/// `tools::progress`'s, and neither is begun or cancelled from here.
#[tauri::command]
pub async fn calibrate_recording_latency(
    recording: State<'_, RecorderState>,
) -> CmdResult<serde_json::Value> {
    let run = begin_calibration_with(&recorder::gate::GATE, &recording.0)?;
    let store = audio_latency_store();
    let strip = CalibrationStrip;

    measure_exclusively(run, move || {
        // Closed when the work ends, with the gate freed just after.
        let _strip = strip;
        let pair = recorder::duplex::default_pair().map_err(|e| e.to_string())?;
        let result = recorder::calibration::calibrate(
            &pair,
            &|| recorder::gate::GATE.calibration_cancelled(),
            &mut |run, runs| {
                tools::progress::report(serde_json::json!({
                    "kind": "calibrate_latency", "run": run, "runs": runs,
                }));
            },
        );
        match result {
            Err(recorder::calibration::CalibrateError::Cancelled) => {
                Ok(serde_json::json!({ "cancelled": true }))
            }
            Err(e) => Err(e.to_string()),
            Ok(cal) => {
                let entry = recorder::store::Stored {
                    latency_ms: cal.latency_ms,
                    spread_ms: Some(cal.spread_ms),
                    measured_at: recorder::store::unix_now(),
                    source: recorder::store::Source::Measured,
                };
                store.put(&pair, entry.clone()).map_err(|e| e.to_string())?;
                Ok(serde_json::json!({
                    "cancelled": false,
                    "devices": devices_json(&pair),
                    "latency": entry,
                    "sweeps_heard": cal.sweeps_heard,
                    "runs": cal.runs,
                }))
            }
        }
    })
    .await?
}

/// Stop the running latency measurement at its next checkpoint.
///
/// Its own command and its own flag: `cancel_long_running_tool` is the
/// agent's batch's Cancel, and pressing one must not stop the other.
/// Harmless when no measurement is running.
#[tauri::command]
pub fn cancel_recording_latency() -> CmdResult<()> {
    recorder::gate::GATE.cancel_calibration();
    Ok(())
}

/// Keep a delay the person typed for the current default speakers and
/// microphone (#203). It is as good as a measured one: `punch_record` goes
/// ahead with either, and the newest write wins, because it is the person's
/// last word on it.
///
/// Refuses a value outside 0 to 2000 ms (and anything that is not a number),
/// and refuses when the default devices cannot be named, as a measurement
/// does: a number kept for the wrong pair is applied silently to another.
/// Answers `{ devices, latency }`, the same shapes `get_recording_latency`
/// and `calibrate_recording_latency` use.
#[tauri::command]
pub async fn set_recording_latency(latency_ms: f64) -> CmdResult<serde_json::Value> {
    let store = audio_latency_store();
    tauri::async_runtime::spawn_blocking(move || {
        set_recording_latency_with(&store, recorder::duplex::default_pair(), latency_ms)
    })
    .await
    .map_err(|e| e.to_string())?
}

fn set_recording_latency_with(
    store: &recorder::store::LatencyStore,
    pair: Result<recorder::duplex::DevicePair, recorder::RecorderError>,
    latency_ms: f64,
) -> CmdResult<serde_json::Value> {
    // The value first: a typo is the same answer on a machine with no
    // microphone.
    if !latency_ms.is_finite() || !recorder::store::MANUAL_RANGE_MS.contains(&latency_ms) {
        return Err(recorder::store::StoreError::ManualOutOfRange(latency_ms).to_string());
    }
    let pair = pair.map_err(|e| e.to_string())?;
    let latency = store
        .put_manual(&pair, latency_ms)
        .map_err(|e| e.to_string())?;
    Ok(serde_json::json!({ "devices": devices_json(&pair), "latency": latency }))
}

/// Closes the punch-in's progress strip however the run ended, if it ever
/// opened one.
///
/// The strip is a job's own: a `done` for `punch_record` closes the strip of
/// the punch-in and no other. A punch-in refused before it reported anything
/// (no latency kept, something else recording) has opened none, and says
/// nothing.
struct PunchStrip {
    reported: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for PunchStrip {
    fn drop(&mut self) {
        if self.reported.load(std::sync::atomic::Ordering::SeqCst) {
            tools::progress::report(
                serde_json::json!({ "kind": crate::punch::KIND, "done": true }),
            );
        }
    }
}

/// The right to punch in, or the reason there is none: the same conditions
/// as a measurement (both play to the speakers and listen to the
/// microphone), and none while a take is running.
fn begin_punch_with<'g>(
    gate: &'g recorder::gate::Gate,
    recording: &std::sync::Mutex<Option<ActiveTake>>,
) -> Result<recorder::gate::PunchRun<'g>, String> {
    let run = gate.begin_punch().map_err(|e| e.to_string())?;
    // Taken after the gate, as the measurement does: a take that starts
    // meanwhile is refused by `start_recording`, one that already started
    // is seen here.
    if lock_recorder_slot(recording).is_some() {
        return Err("Stop the recording before punching in.".into());
    }
    Ok(run)
}

/// Replace a region of a track with a take recorded while the rest of the
/// mix plays (#203).
///
/// The performer hears the mix through the speakers from `preroll_sec`
/// (default 2) before the region to `postroll_sec` (default 1) after it,
/// with the target track muted inside the region and heard before and
/// after; the microphone is recorded on the same clock
/// (`recorder::duplex`), the take is placed with the latency kept for the
/// current devices, converted to the track's rate and channels and applied
/// with `punch_in`. Refuses, with where to get one, when no latency is kept
/// for the devices (measured or typed, either counts): a take placed with a
/// guess lands late, and that is the failure this exists to prevent.
///
/// Answers `{ cancelled: true }` when `cancel_punch_record` stopped it (no
/// node), else `{ cancelled: false, head, latency_ms, latency_source, .. }`.
/// A take that was recorded and could not be applied is kept in a folder
/// the error names. Progress is `{ kind: "punch_record", phase,
/// remaining_sec }` on the tool-progress channel.
///
/// Its Cancel is `cancel_punch_record`, a flag of its own
/// (`recorder::gate`): it is a take with a performer in the room, so the
/// agent's batch keeps `tools::progress`'s, which is neither begun nor
/// cancelled from here. It excludes a measurement, `start_recording`
/// and `timer_record` through the same gate.
///
/// The store lock and the render permit are taken apart, and for the two
/// renders and the final `punch_in` only (`punch::run`): the take itself is recorded
/// with none held.
#[tauri::command]
pub async fn punch_record(
    state: State<'_, Workspace>,
    recording: State<'_, RecorderState>,
    track: usize,
    start_sec: f64,
    end_sec: f64,
    preroll_sec: Option<f64>,
    postroll_sec: Option<f64>,
) -> CmdResult<serde_json::Value> {
    let request = crate::punch::Request::new(track, start_sec, end_sec, preroll_sec, postroll_sec)?;
    let run = begin_punch_with(&recorder::gate::GATE, &recording.0)?;
    let reported = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let strip = PunchStrip {
        reported: std::sync::Arc::clone(&reported),
    };
    blocking(&state, move |state| {
        // Locals drop in the reverse of the order they are made: the strip
        // is closed when the work ends, and the gate is freed just after,
        // so a new punch can never open its strip before this one closed.
        let _run = run;
        let _strip = strip;
        crate::punch::run(
            state,
            &crate::punch::Devices,
            &audio_latency_store(),
            &request,
            &|| recorder::gate::GATE.punch_cancelled(),
            &|v| {
                reported.store(true, std::sync::atomic::Ordering::SeqCst);
                tools::progress::report(v);
            },
        )
    })
    .await
}

/// Stop the running punch-in at its next checkpoint; its take is thrown
/// away and no node is made. Its own command and flag, like
/// `cancel_recording_latency`; harmless when none is running.
#[tauri::command]
pub fn cancel_punch_record() -> CmdResult<()> {
    recorder::gate::GATE.cancel_punch();
    Ok(())
}

/// Stop the take and put it in the open project (#1201).
///
/// The backend chooses where, when the take starts ([`TakeDest`]): the
/// caller used to name the file, and the window named a bare
/// `recording_<ms>.wav`, which landed in the process's working directory
/// (`/`, read-only, for an app opened from the Finder; the install folder on
/// Windows), so the take was lost or left outside the project.
///
/// The take has been streaming to disk while it ran (#1203); stopping waits
/// for the writer to drain what is left and finalize the file, which is file
/// work, so it runs on the blocking pool and the window's thread is free.
#[tauri::command]
pub async fn stop_recording(state: State<'_, RecorderState>) -> CmdResult<serde_json::Value> {
    let rec = lock_recorder_slot(&state.0)
        .take()
        .ok_or_else(|| "no active recording".to_string())?;
    Ok(finish_off_thread(rec).await?.to_json())
}

/// [`ActiveTake::finish`] on the blocking pool.
///
/// The take is out of the recorder slot by now, but its staging file is
/// still being finalized, hashed and renamed, which on a long take and a
/// slow disk can go quiet for longer than [`QUIET_TAKE_AGE`]. Its name is
/// held in [`FINISHING`] until then, so it is never offered as interrupted
/// (and discarded) while it is being put in place.
///
/// [`QUIET_TAKE_AGE`]: session::audio_store::QUIET_TAKE_AGE
async fn finish_off_thread(take: ActiveTake) -> Result<SavedTake, String> {
    let _finishing = take.staging_file_name().map(Finishing::hold);
    tauri::async_runtime::spawn_blocking(move || take.finish())
        .await
        .map_err(|e| format!("the take could not be finished: {e}"))?
}

/// The staging files of the takes being finished now (#1240).
static FINISHING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// A name held in [`FINISHING`] while it lives.
struct Finishing(String);

impl Finishing {
    fn hold(name: String) -> Self {
        FINISHING
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(name.clone());
        Self(name)
    }
}

impl Drop for Finishing {
    fn drop(&mut self) {
        let mut held = FINISHING.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(at) = held.iter().position(|n| *n == self.0) {
            held.swap_remove(at);
        }
    }
}

/// A take being recorded, and where it is going.
///
/// Both halves are `Option`s only so [`finish`](Self::finish) and `Drop` can
/// take them in order: the recorder first (its file finalized and closed),
/// then the destination.
pub struct ActiveTake {
    recorder: Option<recorder::Recorder>,
    dest: Option<TakeDest>,
}

impl ActiveTake {
    /// Choose where the take goes ([`TakeDest`]) and start `start` writing to
    /// it. A start that fails leaves nothing behind.
    fn begin(
        workspace: &Workspace,
        start: impl FnOnce(&std::path::Path) -> Result<recorder::Recorder, recorder::RecorderError>,
    ) -> Result<Self, String> {
        let dest = TakeDest::for_workspace(workspace)?;
        let recorder = start(dest.path()).map_err(|e| e.to_string())?;
        Ok(Self {
            recorder: Some(recorder),
            dest: Some(dest),
        })
    }

    /// The name of the take's staging file in the project, while it is
    /// being written there: the interrupted take that must not be offered.
    fn staging_file_name(&self) -> Option<String> {
        match self.dest.as_ref()? {
            TakeDest::Project(staged) => staged
                .path()
                .file_name()
                .map(|n| n.to_string_lossy().into_owned()),
            TakeDest::Temp(_) => None,
        }
    }

    /// Stop the recorder, let it finalize the file, and put the file in
    /// place. Blocks on the writer; call it off the window's thread.
    fn finish(mut self) -> Result<SavedTake, String> {
        self.finish_mut()
    }

    fn finish_mut(&mut self) -> Result<SavedTake, String> {
        let stopped = match self.recorder.take() {
            Some(recorder) => recorder.stop(),
            None => return Err("the take was already finished".into()),
        };
        match self.dest.take() {
            Some(dest) => dest.finish(stopped),
            None => Err("the take had nowhere to go".into()),
        }
    }
}

impl Drop for ActiveTake {
    /// A take dropped without being finished (the app closing mid-take, a
    /// slot cleared some other way) is still finalized and put in the
    /// project, never removed with its staging file: nobody can play it
    /// again.
    fn drop(&mut self) {
        if self.recorder.is_some() {
            if let Err(e) = self.finish_mut() {
                tracing::error!("a take dropped mid-way could not be kept: {e}");
            }
        }
    }
}

/// Where a take is written, chosen before it starts so it can stream there
/// (#1203), and never where the process happens to run (#1201).
///
/// With a project open the take goes into its audio store's `clipboard/`
/// folder, as a punch-in's take does (`store_clipboard_blob`): it is written
/// into a take's staging file there ([`AudioStore::stage_take`]) and,
/// once whole, renamed into place under the name of its bytes, so a
/// half-written take is never under a trusted name. `load` then uses it where
/// it is (a file the store owns is not copied), Save As carries it to the
/// copy, and no sweep deletes it. If the app stops mid-take (a crash, a
/// kill), the staging file stays and is offered back when the project next
/// opens ([`interrupted_takes`], #1240). With no project open
/// (the default project could not be made) it goes to an absolute path in the
/// system's temporary folder, so the write still works and the error from the
/// import names a real file.
///
/// [`AudioStore::stage_take`]: session::audio_store::AudioStore::stage_take
enum TakeDest {
    Project(session::audio_store::StagedPut),
    Temp(std::path::PathBuf),
}

impl TakeDest {
    /// The destination for a take in `workspace`'s open project.
    fn for_workspace(workspace: &Workspace) -> Result<Self, String> {
        let project = match crate::open_project::project_dir(workspace) {
            Ok(dir) => Some(dir),
            Err(CommandError::NoSession) => None,
            Err(e) => return Err(e.to_string()),
        };
        Self::open_in(project.as_deref(), &std::env::temp_dir())
    }

    /// [`for_workspace`](Self::for_workspace) with the project and the
    /// temporary folder passed in.
    fn open_in(
        project: Option<&std::path::Path>,
        temp_dir: &std::path::Path,
    ) -> Result<Self, String> {
        use session::audio_store::AudioStore;
        match project {
            Some(dir) => AudioStore::new(dir)
                .stage_take()
                .map(Self::Project)
                .map_err(|e| format!("could not start the take in the project: {e}")),
            None => {
                let millis = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis());
                Ok(Self::Temp(
                    temp_dir.join(format!("edytlab-take-{millis}.wav")),
                ))
            }
        }
    }

    /// Where the recorder writes.
    fn path(&self) -> &std::path::Path {
        match self {
            Self::Project(staged) => staged.path(),
            Self::Temp(path) => path,
        }
    }

    /// Put the take in place once the recorder has stopped, `stopped` being
    /// what it said.
    ///
    /// A recorder that failed mid-take (the disk filled, the writer died)
    /// still left a file that reads back to its last checkpoint, a second or
    /// so before the failure, so that file is kept and named in the error
    /// rather than thrown away with the rest of a long take.
    fn finish(
        self,
        stopped: Result<recorder::Take, recorder::RecorderError>,
    ) -> Result<SavedTake, String> {
        let kept = match self {
            // A take cannot be recorded again: if it cannot be put in place,
            // its staging file is kept and named rather than removed.
            Self::Project(staged) => {
                staged
                    .commit_or_keep()
                    .map(|(_, path)| path)
                    .map_err(|(e, kept)| match kept {
                        Some(at) => format!(
                            "could not save the take in the project ({e}); it is kept at {}",
                            at.display()
                        ),
                        None => format!("could not save the take in the project: {e}"),
                    })
            }
            Self::Temp(path) => Ok(path),
        };
        match (stopped, kept) {
            (Ok(take), Ok(path)) => Ok(SavedTake { path, take }),
            (Ok(_), Err(e)) => Err(e),
            (Err(e), Ok(path)) => Err(format!(
                "the take could not be written in full ({e}); what was recorded up to about a \
                 second before that is in {}",
                path.display()
            )),
            (Err(e), Err(put)) => Err(format!("the take could not be written ({e}), and {put}")),
        }
    }
}

// ---------------------------------------------------------------------------
// Takes a crash interrupted (#1240).
// ---------------------------------------------------------------------------

/// The takes the open project holds that a recording left behind when the
/// app stopped mid-take (a crash, a kill, a power cut), oldest first: each
/// one's `file` (what [`resolve_interrupted_take`] takes), `duration_sec`,
/// `sample_rate`, `channels` and `stopped_at_ms` (when it was last written,
/// milliseconds since the Unix epoch). Empty with no project open. The take
/// being recorded now is never one of them.
///
/// Asked as a project opens; nothing removes such a take until the person
/// has been offered it and chosen to discard it.
#[tauri::command]
pub fn interrupted_takes(
    state: State<'_, RecorderState>,
    workspace: State<'_, Workspace>,
) -> CmdResult<serde_json::Value> {
    let project = match crate::open_project::project_dir(&workspace) {
        Ok(dir) => dir,
        Err(CommandError::NoSession) => return Ok(serde_json::json!([])),
        Err(e) => return Err(e.to_string()),
    };
    let recording = recording_files(&state.0);
    Ok(interrupted_takes_in(
        &project,
        &recording,
        std::time::SystemTime::now(),
    ))
}

/// The staging files of the takes being recorded or finished now.
fn recording_files(slot: &std::sync::Mutex<Option<ActiveTake>>) -> Vec<String> {
    let mut names: Vec<String> = lock_recorder_slot(slot)
        .as_ref()
        .and_then(ActiveTake::staging_file_name)
        .into_iter()
        .collect();
    names.extend(
        FINISHING
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .cloned(),
    );
    names
}

/// [`interrupted_takes`]' answer for the project at `project`, leaving out
/// `recording`.
fn interrupted_takes_in(
    project: &std::path::Path,
    recording: &[String],
    now: std::time::SystemTime,
) -> serde_json::Value {
    let takes: Vec<serde_json::Value> = session::audio_store::AudioStore::new(project)
        .interrupted_takes(now)
        .into_iter()
        .filter(|t| !recording.contains(&t.file))
        .map(|t| {
            let stopped_at_ms = t
                .modified
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64);
            serde_json::json!({
                "file": t.file,
                "duration_sec": t.duration_sec(),
                "sample_rate": t.sample_rate,
                "channels": t.channels,
                "stopped_at_ms": stopped_at_ms,
            })
        })
        .collect();
    serde_json::Value::Array(takes)
}

/// What the person chose for an interrupted take `file` (a name
/// [`interrupted_takes`] gave): `action` `"add"` puts it in place in the
/// project, as a finished take is put, and answers its `path` for the
/// window to load; `"discard"` deletes it and answers `discarded: true`.
///
/// Refused for the take being recorded now, for a name that is not an
/// interrupted take of the open project, and, for a discard, while an edit
/// or a copy holds the project's audio (the store hands out no deleter
/// then): the take stays and is offered again.
#[tauri::command]
pub async fn resolve_interrupted_take(
    file: String,
    action: String,
    state: State<'_, RecorderState>,
    workspace: State<'_, Workspace>,
) -> CmdResult<serde_json::Value> {
    if recording_files(&state.0).contains(&file) {
        return Err("that take is still being recorded".into());
    }
    blocking(&workspace, move |ws| {
        let project = crate::open_project::project_dir(ws).map_err(|e| e.to_string())?;
        let store = ws.store_handle();
        resolve_interrupted_take_in(&project, store.as_deref(), &file, &action)
    })
    .await
}

/// [`resolve_interrupted_take`] for the project at `project`, whose store
/// (for a discard) is `store`.
fn resolve_interrupted_take_in(
    project: &std::path::Path,
    store: Option<&std::sync::Mutex<session::Store>>,
    file: &str,
    action: &str,
) -> Result<serde_json::Value, String> {
    match action {
        "add" => {
            let (_, path) = session::audio_store::AudioStore::new(project).recover_take(file)?;
            Ok(serde_json::json!({ "path": path.to_string_lossy() }))
        }
        "discard" => {
            let store = store.ok_or("no project is open")?;
            let store = store
                .lock()
                .map_err(|_| "the project's store is unusable".to_string())?;
            let Some(deleter) = store.audio_deleter() else {
                return Err("the project is busy; the take is kept, try again in a moment".into());
            };
            if deleter.discard_take(file) {
                Ok(serde_json::json!({ "discarded": true }))
            } else {
                Err(format!("could not discard the interrupted take {file:?}"))
            }
        }
        other => Err(format!(
            "unknown action {other:?}: expected \"add\" or \"discard\""
        )),
    }
}

/// A take on disk: where, and what the recorder said about it.
#[derive(Debug)]
struct SavedTake {
    path: std::path::PathBuf,
    take: recorder::Take,
}

impl SavedTake {
    /// What `stop_recording` and `timer_record` answer: where the take is,
    /// its format, how much of it was lost (`lost_sec`, 0 in a good take:
    /// audio the writer fell too far behind to keep), how much the system
    /// dropped before the take saw it (`dropped_sec`, #1422) and how many
    /// dropouts it reported (`dropouts`), where the first of those is
    /// (`trouble_at_sec`, seconds into the file, `null` in a good take), and
    /// whether the device reported an error during it.
    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "path": self.path.to_string_lossy(),
            "sample_rate": self.take.sample_rate,
            "channels": self.take.channels,
            "lost_sec": self.take.lost_sec(),
            "dropped_sec": self.take.dropped_sec(),
            "dropouts": self.take.xruns,
            "trouble_at_sec": self.take.first_trouble_sec(),
            "device_error": self.take.stream_failed,
            "too_long": self.take.too_long,
        })
    }
}

#[cfg(test)]
mod save_take_tests {
    //! Where a take is written (#1201, #1203). The recorder's own write
    //! needs a microphone; these write a short WAV at the destination's path
    //! and finish it with what a recorder would answer, which is all a
    //! destination sees of the recorder.

    use super::*;
    use crate::commands::open_project_for_test;
    use std::path::Path;

    /// What a recorder answers for the take `record` writes.
    fn take() -> recorder::Take {
        recorder::Take {
            sample_rate: 48_000,
            channels: 1,
            frames: 4_800,
            lost_frames: 0,
            stream_failed: false,
            dropped_frames: 0,
            first_drop_frame: None,
            xruns: 0,
            first_xrun_frame: None,
            too_long: false,
        }
    }

    /// Writes 4,800 frames of mono 48 kHz 16-bit silence at the
    /// destination, by hand so the test needs no audio dependency, as a
    /// recorder streaming to it would.
    fn record(dest: &TakeDest) {
        std::fs::write(dest.path(), wav_bytes(4_800)).unwrap();
    }

    fn save_take_in(project: Option<&Path>, temp: &Path) -> Result<SavedTake, String> {
        let dest = TakeDest::open_in(project, temp)?;
        record(&dest);
        dest.finish(Ok(take()))
    }

    fn save_take(state: &Workspace) -> Result<SavedTake, String> {
        let dest = TakeDest::for_workspace(state)?;
        record(&dest);
        dest.finish(Ok(take()))
    }

    fn wav_bytes(frames: u32) -> Vec<u8> {
        let data_len = frames * 2;
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data_len).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes()); // PCM
        b.extend_from_slice(&1u16.to_le_bytes()); // mono
        b.extend_from_slice(&48_000u32.to_le_bytes());
        b.extend_from_slice(&96_000u32.to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data_len.to_le_bytes());
        b.resize(b.len() + data_len as usize, 0);
        b
    }

    fn files_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .map(|d| {
                d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    fn clipboard_of(project: &Path) -> std::path::PathBuf {
        project.join(".audiograph").join("clipboard")
    }

    /// The bug: a bare name was written wherever the process ran. With a
    /// project open the take is in the project's store, at an absolute path,
    /// whole, with no staging file left beside it.
    #[test]
    fn a_take_is_written_into_the_open_projects_store() {
        let project = tempfile::tempdir().unwrap();
        let temp = tempfile::tempdir().unwrap();

        let saved = save_take_in(Some(project.path()), temp.path()).unwrap();

        assert!(saved.path.is_absolute(), "{:?}", saved.path);
        assert_eq!(saved.path.parent().unwrap(), clipboard_of(project.path()));
        assert_eq!((saved.take.sample_rate, saved.take.channels), (48_000, 1));
        assert_eq!(
            std::fs::read(&saved.path).unwrap(),
            wav_bytes(4_800),
            "the whole take is there"
        );
        assert_eq!(
            files_in(&clipboard_of(project.path())),
            vec![saved
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()],
            "nothing else is left in the folder (no staging file)"
        );
        assert!(
            files_in(temp.path()).is_empty(),
            "nothing went to the temp folder"
        );
    }

    /// A take the app was killed in the middle of (#1240): its staging file
    /// is written and never finished nor removed.
    fn crashed_take(state: &Workspace) -> String {
        let dest = TakeDest::for_workspace(state).unwrap();
        record(&dest);
        let file = dest
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        // Quiet for a minute: no recorder is writing it.
        std::fs::File::options()
            .write(true)
            .open(dest.path())
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(60))
            .unwrap();
        std::mem::forget(dest);
        file
    }

    fn later() -> std::time::SystemTime {
        std::time::SystemTime::now() + std::time::Duration::from_secs(60)
    }

    /// A take a crash cut off is offered when asked (not while it is the take
    /// being recorded), and adding it puts it in the project under the name
    /// of its bytes, where `load` uses it in place (#1240).
    #[test]
    fn a_take_a_crash_cut_off_is_offered_and_added() {
        let project = tempfile::tempdir().unwrap();
        let state = Workspace::new();
        open_project_for_test(&state, project.path()).unwrap();
        let dir = crate::open_project::project_dir(&state).unwrap();
        let file = crashed_take(&state);
        assert!(file.starts_with(".take-"), "{file}");

        let offered = interrupted_takes_in(&dir, &[], later());
        assert_eq!(offered.as_array().unwrap().len(), 1, "{offered}");
        assert_eq!(offered[0]["file"], file.as_str());
        assert_eq!(offered[0]["duration_sec"], 0.1);
        assert_eq!(offered[0]["sample_rate"], 48_000);
        assert_eq!(offered[0]["channels"], 1);
        assert!(offered[0]["stopped_at_ms"].as_u64().unwrap() > 0);
        assert_eq!(
            interrupted_takes_in(&dir, std::slice::from_ref(&file), later()),
            serde_json::json!([]),
            "the take being recorded is not offered"
        );

        let added = resolve_interrupted_take_in(&dir, None, &file, "add").unwrap();
        let path = std::path::PathBuf::from(added["path"].as_str().unwrap());
        assert_eq!(
            path.parent().unwrap().canonicalize().unwrap(),
            clipboard_of(&dir).canonicalize().unwrap()
        );
        assert_eq!(std::fs::read(&path).unwrap(), wav_bytes(4_800));
        assert_eq!(
            interrupted_takes_in(&dir, &[], later()),
            serde_json::json!([])
        );
    }

    /// Discarding deletes the take; an unknown action, or a discard with no
    /// project's store, leaves it to be offered again.
    #[test]
    fn a_discarded_take_is_deleted_and_anything_else_keeps_it() {
        let project = tempfile::tempdir().unwrap();
        let state = Workspace::new();
        open_project_for_test(&state, project.path()).unwrap();
        let dir = crate::open_project::project_dir(&state).unwrap();
        let file = crashed_take(&state);
        let store = state.store_handle();

        let why = resolve_interrupted_take_in(&dir, store.as_deref(), &file, "keep").unwrap_err();
        assert!(why.contains("unknown action"), "{why}");
        assert!(resolve_interrupted_take_in(&dir, None, &file, "discard").is_err());
        assert_eq!(
            interrupted_takes_in(&dir, &[], later())
                .as_array()
                .unwrap()
                .len(),
            1
        );

        let answer = resolve_interrupted_take_in(&dir, store.as_deref(), &file, "discard").unwrap();
        assert_eq!(answer, serde_json::json!({ "discarded": true }));
        assert!(!clipboard_of(&dir).join(&file).exists());
        assert!(resolve_interrupted_take_in(&dir, store.as_deref(), &file, "discard").is_err());
    }

    /// Through the command's own entry: the workspace's open project.
    #[test]
    fn save_take_uses_the_workspace_project() {
        let project = tempfile::tempdir().unwrap();
        let state = Workspace::new();
        open_project_for_test(&state, project.path()).unwrap();

        let saved = save_take(&state).unwrap();

        let clipboard = clipboard_of(project.path()).canonicalize().unwrap();
        assert_eq!(
            saved.path.parent().unwrap().canonicalize().unwrap(),
            clipboard
        );
    }

    /// With no project open the take still lands at an absolute path, in the
    /// system's temporary folder, never in the working directory.
    #[test]
    fn with_no_project_the_take_goes_to_the_temp_folder() {
        let temp = tempfile::tempdir().unwrap();

        let saved = save_take_in(None, temp.path()).unwrap();

        assert!(saved.path.is_absolute());
        assert_eq!(saved.path.parent().unwrap(), temp.path());
        assert!(saved.path.is_file());
    }

    /// The window loads what this answers. The take is used where it is,
    /// in the project, and not copied anywhere else: the clip names it.
    #[test]
    fn the_loaded_take_is_the_file_in_the_project() {
        let project = tempfile::tempdir().unwrap();
        let state = Workspace::new();
        open_project_for_test(&state, project.path()).unwrap();

        let saved = save_take(&state).unwrap();
        let out =
            crate::open_project::load_files(&state, &[saved.path.to_string_lossy().into_owned()])
                .unwrap();
        assert_eq!(out.tracks_loaded, 1, "{:?}", out.failures);

        let handle = state.store_handle().unwrap();
        let nodes = handle.lock().unwrap().list_nodes().unwrap();
        let sources: Vec<_> = nodes
            .iter()
            .flat_map(|n| n.state.tracks.iter())
            .flat_map(|t| t.clips.iter())
            .map(|c| c.source_path.canonicalize().unwrap())
            .collect();
        assert_eq!(sources, vec![saved.path.canonicalize().unwrap()]);
    }

    /// A take that never started leaves nothing under a name in the
    /// project: the staging file goes with the destination.
    #[test]
    fn a_take_that_never_starts_leaves_nothing() {
        let project = tempfile::tempdir().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let dest = TakeDest::open_in(Some(project.path()), temp.path()).unwrap();
        assert!(
            dest.path().is_file(),
            "staged in the project from the start"
        );
        drop(dest);
        assert!(
            files_in(&clipboard_of(project.path())).is_empty(),
            "nothing left: {:?}",
            files_in(&clipboard_of(project.path()))
        );
    }

    /// A recorder that failed mid-take still left a file that reads back to
    /// its last checkpoint: it is kept, and the error says where, rather
    /// than a long take being thrown away for its last second.
    #[test]
    fn a_take_that_fails_mid_way_is_kept_and_named_in_the_error() {
        let project = tempfile::tempdir().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let dest = TakeDest::open_in(Some(project.path()), temp.path()).unwrap();
        record(&dest);

        let err = dest
            .finish(Err(recorder::RecorderError::Stream("disk full".into())))
            .unwrap_err();

        assert!(err.contains("disk full"), "{err}");
        let kept: Vec<String> = files_in(&clipboard_of(project.path()))
            .into_iter()
            .filter(|n| !n.starts_with('.'))
            .collect();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert!(err.contains(&kept[0]), "the error names the file: {err}");
    }

    /// What the window is told, lost audio included (#1203).
    #[test]
    fn the_answer_says_how_much_was_lost() {
        let saved = SavedTake {
            path: "/p/.audiograph/clipboard/x.wav".into(),
            take: recorder::Take {
                lost_frames: 24_000,
                stream_failed: true,
                ..take()
            },
        };
        let v = saved.to_json();
        assert_eq!(v["lost_sec"], 0.5);
        assert_eq!(v["dropped_sec"], 0.0);
        assert_eq!(v["dropouts"], 0);
        assert!(v["trouble_at_sec"].is_null());
        assert_eq!(v["device_error"], true);
        assert_eq!(v["too_long"], false);
        assert_eq!(v["sample_rate"], 48_000);
        assert_eq!(v["channels"], 1);
        assert_eq!(v["path"], "/p/.audiograph/clipboard/x.wav");

        // What the system dropped before the take saw it (#1422): 652
        // frames at 15.6 s, as on the test rig, and one reported dropout
        // later.
        let saved = SavedTake {
            path: "/p/x.wav".into(),
            take: recorder::Take {
                dropped_frames: 652,
                first_drop_frame: Some(749_056),
                xruns: 1,
                first_xrun_frame: Some(800_000),
                ..take()
            },
        };
        let v = saved.to_json();
        assert!((v["dropped_sec"].as_f64().unwrap() - 0.013_583).abs() < 1e-5);
        assert_eq!(v["dropouts"], 1);
        assert!((v["trouble_at_sec"].as_f64().unwrap() - 15.605_33).abs() < 1e-4);
        assert_eq!(v["device_error"], false);
    }
}

#[cfg(test)]
mod recording_latency_tests {
    use super::*;
    use recorder::duplex::DevicePair;
    use recorder::store::{LatencyStore, Source, Stored};

    fn pair() -> DevicePair {
        DevicePair {
            host: "ALSA".into(),
            output: "Speakers".into(),
            input: "Mic".into(),
            out_sr: 48_000,
            out_ch: 2,
            in_sr: 44_100,
            in_ch: 1,
        }
    }

    fn store() -> (tempfile::TempDir, LatencyStore) {
        let dir = tempfile::tempdir().unwrap();
        let s = LatencyStore::at(dir.path().join("audio-latency.json"));
        (dir, s)
    }

    #[test]
    fn an_uncalibrated_pair_reports_its_devices_and_no_latency() {
        let (_d, s) = store();
        let v = recording_latency_status(&s, Ok(pair())).unwrap();
        assert_eq!(v["devices"]["output"], "Speakers");
        assert_eq!(v["devices"]["out_sr"], 48_000);
        assert_eq!(v["devices"]["in_sr"], 44_100);
        assert!(v["latency"].is_null());
        assert!(v["problem"].is_null());
    }

    #[test]
    fn a_stored_latency_is_reported_with_where_it_came_from() {
        let (_d, s) = store();
        s.put(
            &pair(),
            Stored {
                latency_ms: 42.5,
                spread_ms: Some(0.3),
                measured_at: 1_700_000_000,
                source: Source::Measured,
            },
        )
        .unwrap();
        let v = recording_latency_status(&s, Ok(pair())).unwrap();
        assert_eq!(v["latency"]["latency_ms"], 42.5);
        assert_eq!(v["latency"]["spread_ms"], 0.3);
        assert_eq!(v["latency"]["source"], "measured");
        assert_eq!(v["latency"]["measured_at"], 1_700_000_000u64);
    }

    #[test]
    fn the_window_is_told_names_and_rates_and_nothing_else_about_the_devices() {
        let (_d, s) = store();
        let v = recording_latency_status(&s, Ok(pair())).unwrap();
        let mut keys: Vec<&String> = v["devices"].as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["host", "in_sr", "input", "out_sr", "output"]);
    }

    #[test]
    fn a_machine_with_no_microphone_answers_with_the_reason_not_an_error() {
        let (_d, s) = store();
        let v = recording_latency_status(&s, Err(recorder::RecorderError::NoDevice)).unwrap();
        assert!(v["devices"].is_null());
        assert_eq!(v["problem"], "no input device available");
        assert!(v["latency"].is_null());
    }

    #[test]
    fn a_file_from_a_newer_app_is_an_error_not_an_empty_answer() {
        let (d, s) = store();
        std::fs::write(
            d.path().join("audio-latency.json"),
            r#"{"version":9,"entries":{}}"#,
        )
        .unwrap();
        let e = recording_latency_status(&s, Ok(pair())).unwrap_err();
        assert!(e.contains("newer version"), "{e}");
    }

    fn free_slot() -> std::sync::Mutex<Option<ActiveTake>> {
        std::sync::Mutex::new(None)
    }

    #[test]
    fn recording_is_refused_while_a_measurement_runs() {
        let gate = recorder::gate::Gate::new();
        let slot = free_slot();
        let run = gate.begin_calibration().unwrap();
        let e = start_recording_with(&gate, &slot, || panic!("must not open the microphone"))
            .unwrap_err();
        assert!(e.contains("latency measurement"), "{e}");
        assert!(slot.lock().unwrap().is_none());
        drop(run);
        // Once it ends, the start is attempted again (and here the
        // microphone is the test's, so it is what answers).
        let e = start_recording_with(&gate, &slot, || {
            Err(recorder::RecorderError::NoDevice.to_string())
        })
        .unwrap_err();
        assert_eq!(e, "no input device available");
    }

    /// A second start must not replace a running take, which would drop it
    /// mid-way (#1203 review).
    #[test]
    fn a_second_start_is_refused_while_a_take_runs() {
        let gate = recorder::gate::Gate::new();
        let slot = std::sync::Mutex::new(Some(ActiveTake {
            recorder: None,
            dest: None,
        }));
        let e = start_recording_with(&gate, &slot, || panic!("must not open the microphone"))
            .unwrap_err();
        assert_eq!(e, "already recording");
        assert!(slot.lock().unwrap().is_some(), "the running take is kept");
    }

    /// Nothing records into a project the person has left (#1455): while a
    /// take runs or a timer is armed, the project stays. A punch-in handles
    /// a switch itself, so it is not a reason to refuse one.
    #[test]
    fn the_project_stays_while_anything_records_into_it() {
        let gate = recorder::gate::Gate::new();
        let free = free_slot();
        assert!(check_can_switch_project(&gate, &free).is_ok());

        let taking = std::sync::Mutex::new(Some(ActiveTake {
            recorder: None,
            dest: None,
        }));
        assert_eq!(
            check_can_switch_project(&gate, &taking).unwrap_err(),
            SWITCH_WHILE_RECORDING
        );

        let punch = gate.begin_punch().unwrap();
        assert!(check_can_switch_project(&gate, &free).is_ok());
        drop(punch);

        let timer = gate.arm_timer().unwrap();
        assert!(check_can_switch_project(&gate, &free).is_err());
        drop(timer);

        assert!(check_can_switch_project(&gate, &free).is_ok());
    }

    /// `Recorder::start` runs with the slot locked (that is what closes the
    /// race with a measurement), so a panic inside the audio backend poisons
    /// the mutex. Recording has to come back without a restart.
    #[test]
    fn a_panic_while_the_microphone_opens_leaves_recording_usable() {
        let gate = recorder::gate::Gate::new();
        let slot = free_slot();
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            start_recording_with(&gate, &slot, || panic!("the audio backend panicked"))
        }));
        assert!(panicked.is_err(), "the test's starter did not panic");

        // The next start is attempted, not refused by a poisoned lock.
        let e = start_recording_with(&gate, &slot, || {
            Err(recorder::RecorderError::NoDevice.to_string())
        })
        .unwrap_err();
        assert_eq!(e, "no input device available");
        // A measurement can still check the slot.
        assert!(begin_calibration_with(&gate, &slot).is_ok());
        // And the slot is whole again: empty, lockable, no longer poisoned.
        assert!(lock_recorder_slot(&slot).is_none());
        assert!(!slot.is_poisoned());
    }

    /// The gate is held by the blocking thread that plays the sweeps, not by
    /// the command's future: if the webview goes away and the future is
    /// dropped, the sweeps keep playing until the next checkpoint, and a
    /// take started meanwhile would hear them.
    #[test]
    fn the_gate_stays_closed_until_the_blocking_measurement_ends_even_if_the_command_is_dropped() {
        static GATE: recorder::gate::Gate = recorder::gate::Gate::new();
        let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let run = GATE.begin_calibration().unwrap();

        tauri::async_runtime::block_on(async {
            let command = measure_exclusively(run, move || {
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                "done"
            });
            // Poll it until the blocking work is under way, then drop it,
            // as a cancelled command's future is.
            let timed_out = tokio::time::timeout(std::time::Duration::from_millis(300), command)
                .await
                .is_err();
            assert!(timed_out, "the measurement ended on its own");
            started_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .expect("the blocking work never started");

            assert!(
                GATE.calibrating(),
                "dropping the future freed the gate while the sweeps still play"
            );
            assert_eq!(
                GATE.check_can_record(),
                Err(recorder::gate::Busy::Calibrating)
            );

            // The work ends: the gate frees, and only then.
            release_tx.send(()).unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while GATE.calibrating() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "the gate was never freed"
                );
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            assert_eq!(GATE.check_can_record(), Ok(()));
        });
    }

    #[test]
    fn the_gate_is_freed_when_the_measurement_ends_normally() {
        static GATE: recorder::gate::Gate = recorder::gate::Gate::new();
        let run = GATE.begin_calibration().unwrap();
        let out = tauri::async_runtime::block_on(measure_exclusively(run, || 7)).unwrap();
        assert_eq!(out, 7);
        assert!(!GATE.calibrating());
    }

    #[test]
    fn a_measurement_is_refused_while_a_timer_is_armed() {
        let gate = recorder::gate::Gate::new();
        let slot = free_slot();
        let timer = gate.arm_timer().unwrap();
        let e = begin_calibration_with(&gate, &slot).err().unwrap();
        assert!(e.contains("timed recording"), "{e}");
        drop(timer);
        assert!(begin_calibration_with(&gate, &slot).is_ok());
    }

    #[test]
    fn a_timer_is_refused_while_a_measurement_runs() {
        let gate = recorder::gate::Gate::new();
        let slot = free_slot();
        let run = begin_calibration_with(&gate, &slot).unwrap();
        assert!(gate.arm_timer().is_err());
        drop(run);
        assert!(gate.arm_timer().is_ok());
    }

    #[test]
    fn only_one_measurement_runs_at_a_time() {
        let gate = recorder::gate::Gate::new();
        let slot = free_slot();
        let first = begin_calibration_with(&gate, &slot).unwrap();
        let e = begin_calibration_with(&gate, &slot).err().unwrap();
        assert!(e.contains("already running"), "{e}");
        drop(first);
        assert!(begin_calibration_with(&gate, &slot).is_ok());
    }

    /// The measurement's Cancel and `tools::progress`'s (the agent's
    /// `batch_apply` and the timer's) are different flags. This is the
    /// only test in this crate that uses the process's gate or that flag.
    #[test]
    fn cancelling_a_measurement_leaves_the_agents_cancel_alone_and_the_reverse() {
        use recorder::gate::GATE;
        tools::progress::begin();
        let run = GATE.begin_calibration().unwrap();

        cancel_recording_latency().unwrap();
        assert!(GATE.calibration_cancelled());
        assert!(!tools::progress::cancelled(), "the batch's flag was set");

        // And a Cancel meant for a batch does not stop the measurement,
        // nor does a measurement beginning clear the batch's request.
        drop(run);
        tools::progress::request_cancel();
        let run = GATE.begin_calibration().unwrap();
        assert!(!GATE.calibration_cancelled(), "a batch's cancel stopped it");
        assert!(
            tools::progress::cancelled(),
            "beginning cleared the batch's cancel"
        );
        drop(run);
        tools::progress::begin();
    }

    /// The commands' own text: neither may begin, read or set the shared
    /// flag. (The test above pins behaviour; this keeps a later edit that
    /// reaches for `tools::progress` out of them.)
    #[test]
    fn the_measurement_commands_never_touch_the_shared_progress_flag() {
        for name in ["calibrate_recording_latency", "cancel_recording_latency"] {
            let body = command_body(include_str!("recording.rs"), name);
            for banned in [
                "progress::begin",
                "progress::cancelled",
                "progress::request_cancel",
                "progress.begin",
                "progress.cancelled",
                "progress.request_cancel",
            ] {
                assert!(!body.contains(banned), "{name} calls {banned}");
            }
        }
    }

    /// The text of `fn name(` up to its closing brace at column 0. A Windows
    /// checkout has CRLF line endings, which have no `"\n}\n"` in them, so
    /// every carriage return is dropped first.
    fn command_body(src: &str, name: &str) -> String {
        let src = src.replace('\r', "");
        let at = src
            .find(&format!("fn {name}("))
            .unwrap_or_else(|| panic!("{name} not found"));
        let body = &src[at..];
        body[..body
            .find("\n}\n")
            .unwrap_or_else(|| panic!("{name} has no end"))]
            .to_string()
    }

    #[test]
    fn a_command_is_found_in_a_source_with_windows_line_endings() {
        // `include_str!` is already CRLF on a Windows checkout, so start from LF.
        let lf = include_str!("recording.rs").replace('\r', "");
        let crlf = lf.replace('\n', "\r\n");
        for name in ["calibrate_recording_latency", "cancel_recording_latency"] {
            let body = command_body(&crlf, name);
            assert_eq!(body, command_body(&lf, name), "{name} differs under CRLF");
            assert!(!body.contains('\r'));
            assert!(body.len() > 40, "{name}: {body}");
            // What the test above sees on a Windows checkout: CRLF made CRLF again.
            let doubled = crlf.replace('\n', "\r\n");
            assert_eq!(command_body(&doubled, name), body, "{name} under \\r\\r\\n");
        }
    }
}

#[cfg(test)]
mod punch_command_tests {
    use super::*;
    use recorder::duplex::DevicePair;
    use recorder::gate::Gate;
    use recorder::store::{LatencyStore, Source};

    fn pair() -> DevicePair {
        DevicePair {
            host: "ALSA".into(),
            output: "Speakers".into(),
            input: "Mic".into(),
            out_sr: 48_000,
            out_ch: 2,
            in_sr: 44_100,
            in_ch: 1,
        }
    }

    fn store() -> (tempfile::TempDir, LatencyStore) {
        let dir = tempfile::tempdir().unwrap();
        let s = LatencyStore::at(dir.path().join("audio-latency.json"));
        (dir, s)
    }

    #[test]
    fn a_typed_latency_is_kept_as_manual_and_reported_like_a_measured_one() {
        let (_d, s) = store();
        let v = set_recording_latency_with(&s, Ok(pair()), 62.5).unwrap();
        assert_eq!(v["latency"]["latency_ms"], 62.5);
        assert_eq!(v["latency"]["source"], "manual");
        assert!(v["latency"].get("spread_ms").is_none());
        assert_eq!(v["devices"]["output"], "Speakers");
        // `get_recording_latency` now answers with it, for punch_record.
        let status = recording_latency_status(&s, Ok(pair())).unwrap();
        assert_eq!(status["latency"]["latency_ms"], 62.5);
        assert_eq!(status["latency"]["source"], "manual");
        assert_eq!(
            s.get(&pair()).unwrap().map(|e| e.source),
            Some(Source::Manual)
        );
    }

    #[test]
    fn a_typed_latency_outside_zero_to_two_thousand_is_refused_and_keeps_the_old_one() {
        let (_d, s) = store();
        set_recording_latency_with(&s, Ok(pair()), 40.0).unwrap();
        for bad in [-1.0, 2_000.5, f64::NAN, f64::INFINITY] {
            let e = set_recording_latency_with(&s, Ok(pair()), bad).unwrap_err();
            assert!(e.contains("0 to 2000"), "{bad}: {e}");
        }
        assert_eq!(s.get(&pair()).unwrap().unwrap().latency_ms, 40.0);
        set_recording_latency_with(&s, Ok(pair()), 0.0).unwrap();
        set_recording_latency_with(&s, Ok(pair()), 2_000.0).unwrap();
    }

    #[test]
    fn a_typed_latency_is_not_kept_for_devices_that_cannot_be_named() {
        let (d, s) = store();
        let e = set_recording_latency_with(&s, Err(recorder::RecorderError::NoDevice), 40.0)
            .unwrap_err();
        assert!(e.contains("no input device"), "{e}");
        assert!(!d.path().join("audio-latency.json").exists());
        let e = set_recording_latency_with(
            &s,
            Err(recorder::RecorderError::DeviceUnidentified {
                role: "output",
                name: "default".into(),
                why: "pactl is not installed".into(),
            }),
            40.0,
        )
        .unwrap_err();
        assert!(e.contains("pactl is not installed"), "{e}");
    }

    #[test]
    fn a_punch_is_refused_over_a_measurement_a_timer_and_another_punch() {
        let gate = Gate::new();
        let slot = std::sync::Mutex::new(None);

        let punch = begin_punch_with(&gate, &slot).expect("free at first");
        assert!(begin_punch_with(&gate, &slot)
            .err()
            .unwrap()
            .contains("already recording"));
        assert!(
            gate.begin_calibration().is_err(),
            "a measurement over a punch"
        );
        assert!(gate.arm_timer().is_err(), "a timer over a punch");
        assert!(gate.check_can_record().is_err(), "a take over a punch");
        drop(punch);

        let cal = gate.begin_calibration().unwrap();
        assert!(begin_punch_with(&gate, &slot)
            .err()
            .unwrap()
            .contains("latency measurement"));
        drop(cal);
        let timer = gate.arm_timer().unwrap();
        assert!(begin_punch_with(&gate, &slot)
            .err()
            .unwrap()
            .contains("timed recording"));
        drop(timer);
        assert!(begin_punch_with(&gate, &slot).is_ok(), "free once they end");
    }

    #[test]
    fn the_gate_is_freed_when_the_punch_ends_however_it_ends() {
        let gate: &'static Gate = Box::leak(Box::new(Gate::new()));
        let slot = std::sync::Mutex::new(None);
        let run = begin_punch_with(gate, &slot).unwrap();
        let ended = std::thread::spawn(move || {
            let _run = run;
            // A panic in the work must free it too.
            let _ = std::panic::catch_unwind(|| panic!("the device went away"));
        })
        .join();
        assert!(ended.is_ok());
        assert!(!gate.punching());
        assert!(begin_punch_with(gate, &slot).is_ok());
    }

    #[test]
    fn the_punch_commands_never_touch_the_shared_progress_flag() {
        // The batch's Cancel is `tools::progress`'s; a punch-in has its
        // own, so neither can stop the other.
        let src = include_str!("recording.rs").replace('\r', "");
        for name in ["punch_record", "cancel_punch_record"] {
            let at = src.find(&format!("fn {name}(")).unwrap();
            let body = &src[at..];
            let body = &body[..body.find("\n}\n").unwrap()];
            for banned in [
                "progress::begin",
                "progress::cancelled",
                "progress::request_cancel",
                "progress.begin",
                "progress.cancelled",
                "progress.request_cancel",
            ] {
                assert!(!body.contains(banned), "{name} calls {banned}");
            }
        }
        let punch = include_str!("../../../../../crates/app-core/src/punch.rs");
        let code = &punch[..punch.find("#[cfg(test)]").unwrap()];
        for banned in [
            "progress::begin",
            "progress::cancelled",
            "progress::request_cancel",
            "progress.begin",
            "progress.cancelled",
            "progress.request_cancel",
        ] {
            assert!(!code.contains(banned), "punch.rs calls {banned}");
        }
    }
}
