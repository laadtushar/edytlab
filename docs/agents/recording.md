# Playback, recording latency and punch-in

Read before touching playback, microphone capture, latency calibration or punch-in.

## Playback

- Playback runs in the webview: WaveSurfer plays the rendered preview mix through an HTML media element (WebKitGTK's GStreamer on Linux). Route all playback through it: there is no native playback path (#388 removed the unused `audio-io` crate and `play_state`).
- The only native audio I/O is `crates/recorder` (cpal): microphone capture and, since #203, one cpal output that plays a single in-memory buffer while the microphone is recorded on the same process clock (`duplex::play_and_capture`).
  - That output plays only the latency calibration's test sweeps and, while punching in (`punch_record`, #203), the monitor. It is not a player, so nothing else may route playback through it.
  - The monitor is native so that it and the capture share one process clock, which the webview player cannot give (it is another process, with a start delay that changes from run to run).
  - The window pauses WaveSurfer before it asks for a punch.

## Plain and timed recording

### Where a take is written (#1201)

- `stop_recording` and `timer_record` take no path: the backend chooses (`commands/recording.rs`, `TakeDest`, chosen when the take starts).
  - With a project open, the take goes into its store's `clipboard/` through `AudioStore::stage_take` (a `.take-*.wav.part` staging file there, written as the take runs, renamed into place under the blake3 of its bytes, as the punch-in's take goes into `clipboard/`), so `load` uses it in place, Save As carries it and no sweep deletes it.
  - With none open, the take goes to an absolute path in the system's temporary folder.
- Never use a caller's path or the working directory, which is `/` (read-only) for an app opened from the Finder, the install folder on Windows and `src-tauri/` in dev: the window passed a bare `recording_<ms>.wav` and the take was lost or left outside the project.
- A timer cancelled mid-take still writes what was recorded and answers its `path`, and the window loads it like any take.
- The timer's Cancel is `cancel_timer_record`, its own flag in `recorder::gate::GATE` (#1455): `timer_record` may not call `progress::begin`, `cancelled` or `request_cancel`, which belong to the agent's long tools (`tests/timer_cancel.rs`).
- The project stays open while a take records or a timer is armed (#1455): `open_project` and `save_project_as` ask `check_can_switch_project` (recorder slot, `Gate::timer_armed`) first, and the window turns New, Open and Save As off. A take is placed in the project open when it starts and loaded into whatever is open when it stops, so a switch in between put B's track on A's file. A punch-in is left out on purpose: it keeps the project generation it began in and refuses a take that ends elsewhere, keeping the file (`e2e/punch.spec.ts`).
- The file's name is its hash, so the window names the track "Recording N" (`nextRecordingName`, one past the highest in the session) through `batch_load`'s `names`, which the `load` tool takes as `name`.

### A take streams to disk (#1203; `crates/recorder`: `ring.rs`, `take.rs`)

- **The callbacks never wait.** The input callback only copies whole frames into a single-producer single-consumer ring on `std` atomics (`AtomicU32` slots, as `duplex.rs` does; allocated once, `RING_SECONDS` = 10 s; a full ring drops whole frames and counts them, never waits). Its error callback only sets a flag.
- **The writer.** A writer thread (Ardour's butler-thread pattern) drains the ring into a hound WAV every 10 ms and calls `WavWriter::flush` every second. The flush rewrites the header, so the file reads back to the last checkpoint if the app dies, and keeps the staging file's modification time fresh, which is how a take being recorded is told from one a crash left (`QUIET_TAKE_AGE`, 10 s).
- **Stopping.** `Recorder::stop` drops the stream, lets the writer drain and finalize, and answers `Take { frames, lost_frames, stream_failed, dropped_frames, xruns, .. }`; `stop_recording` is async and runs it on the blocking pool. The window gets `lost_sec`, `dropped_sec`, `dropouts`, `trouble_at_sec` and `device_error` and loads the take with a warning (`takeWarning`).
- **What the system drops (#1422; `gaps.rs`).** The ring only sees what edytlab failed to write. When CoreAudio's I/O cycle for the process runs late, the HAL skips that input and the next callback starts later; the samples do not show it.
  - On macOS each callback's `callback` timestamp (cpal 0.18.2: the cycle's `mHostTime`) is compared with the one before plus its frames; more than `gaps::TOLERANCE` (2 ms) late is counted as dropped frames, with where in the file the first gap is. Consecutive callbacks only, so clock drift never adds up; a timestamp going back, or a `DeviceChanged` (the default input moved), starts the check over.
  - Not on Windows (cpal's WASAPI timestamps jitter about 1 ms, the #1415 probe) or Linux (sound-server periods): those report their gaps themselves as cpal `ErrorKind::Xrun`.
  - The error callback counts `Xrun` as a dropout with its position (the stream carries on), ignores `RealtimeDenied`, and marks anything else, `DeviceChanged` included, as `stream_failed`.
  - Lost, dropped or not, missing audio is not in the file: what follows a gap sits that much early. The window says how much and from where (`takeWarning`).
  - Found on the simulated-microphone rig: an independent `sox` recorder on the same BlackHole loop showed the rig's own zero gaps and skipped frames, so those were the runner, not edytlab (evidence on #1422).
- **Failures keep the audio.** A writer that fails mid-take keeps the file (committed into `clipboard/`) and names it in the error. A `Recorder` dropped without `stop` still finalizes its file, and an `ActiveTake` dropped unfinished commits it into `clipboard/` (`StagedPut::commit_or_keep`, which keeps the staging file rather than removing it when the rename fails).
- **One take at a time.** `start_recording` refuses while a take runs and a timer does not start over a take begun by hand, so no take is replaced mid-way.
- **Length limit.** A take stops at `take::MAX_DATA_BYTES` (a WAV's 32-bit length; hound's byte count wraps past 4 GiB, about 3 h 6 min of 48 kHz stereo) and answers `too_long`.
- **Known gap:** between `stop_recording` emptying the slot and the stream closing (milliseconds), a measurement or punch-in could open the microphone.
- **Tests:** the ring and writer are tested with a fake source (60 s through a 1 s ring, an overflow, a checkpoint read mid-take); a real device is #866.

### A take a crash left is offered back (#1240)

- **Kept from the sweep.** A take's staging file has its own prefix, `.take-` (`AudioStore::stage_take`), so `remove_stale_put_leftovers` never takes one with audio in it (only a day-old one with no frames: the app stopped before any reached the disk).
- **What is listed.** `interrupted_takes` lists the open project's take staging files that hold audio and went unwritten for `QUIET_TAKE_AGE` (10 s), leaving out the take being recorded now (`ActiveTake::staging_file_name`). Their length is read from the file's size (`TakeShape`, a chunk walk to `data`), not the header, which is a second stale.
- **What the person sees.** The window asks at launch and after every project open (`useInterruptedTakes`, `projectOpens`) and shows the oldest in a notice (`InterruptedTakeNotice`):
  - **Add to project** is `resolve_interrupted_take { action: "add" }` (`AudioStore::recover_take`: the RIFF and `data` sizes rewritten from the file's size, a frame cut short dropped, then the take's `StagedPut::commit_or_keep`) and `batch_load` as "Recording N".
  - **Discard** asks (`confirmAction`) and is `action: "discard"` (`AudioDeleter::discard_take`, refused while a handle is staged).
  - Closing the notice leaves every take for the next open.
- Nothing deletes a take with audio before the person was offered it.
- Both commands are off on the web (`policy::OFF`, `RECORDING`).
- A take recorded with no project open goes to the system's temporary folder and is not offered (no project to offer it in).
- **Tests:** tested on hound files cut short by hand (header two thirds stale, stray bytes of a half frame); a real crash mid-take is on #866.

## Recording latency

How late the microphone hears what the computer plays is measured, never guessed, and kept per device pair (#203; `crates/recorder`, decisions on the issue's 2026-10-26 comment).

### The clock model (`latency.rs` docs)

- cpal's `StreamInstant` counts from an origin of each stream's own (ALSA: the stream's trigger or creation), so two streams cannot be related by their timestamps.
- So each callback reads `Instant::now()` instead, and `Envelope` keeps the lower envelope of `t_callback - frame/sr` (scheduling only makes a callback late), warm-up skipped, with `AtomicI64::fetch_min`.
- Monitor frame `k` is captured at input frame `(k/sr + (P0 - C0) + L) * sr_in` (`input_frame_for`). `L` is the one constant per pair (buffers, converters, USB or Bluetooth, the air).

### Streams and callbacks (`duplex.rs`)

- The callbacks never lock, allocate or log: the capture is a preallocated `Vec<AtomicU32>`.
- A stream error sets `xrun` and the caller refuses the take.
- So does `Envelope::lost_frames`, because a sound server behind ALSA's `default` hides its xruns and WASAPI playback reports none (ALSA, CoreAudio and WASAPI capture do report theirs since cpal 0.17 / 0.18.2, and any error the callback is handed refuses the take): after the warm-up it keeps the upper envelope of `t_callback - frame/sr` as well as the lower, and a spread of more than one buffer period (read from the callbacks) plus 20 ms means audio was lost; a shorter loss is not seen.
- Every stream is opened through `recorder::stream_config`, which on ALSA asks for 50 ms periods (cpal keeps two: a 100 ms buffer), because cpal 0.18's own two device periods (about 5 ms each behind PulseAudio) underran 1 to 3 of the loopback's 5 tests on a busy machine and 50 ms passed 15 of 15. CoreAudio and WASAPI keep their defaults. Changing the buffering means a new `STREAM_SETUP`.
- The streams are built and dropped on the calling thread, which waits for the whole take, so call it from a blocking task.

### Calibration (`calibration.rs`)

- It plays five sweeps at irregular gaps (so a missing sweep cannot be mistaken for a late one), three runs, and finds them by FFT cross-correlation (`locate_all`, confidence = peak over the correlation's RMS away from it, noise alone peaks near 5, the threshold is 12).
- It refuses unless all five are heard in each run and every estimate is within 1 ms (`CalibrationError`, whose text is shown to the person). The runs are separate because a run's sweeps share its clock estimate, so only separate runs show it moving.
- The refusal is by what the microphone heard, not by whether headphones are plugged in (cpal cannot tell).

### Device names (`identify.rs`)

- The pair's names come from `identify.rs`. cpal's ALSA host calls both default devices `default` (and lists `pulse` and `pipewire`) whatever they route to, so on ALSA those names become `default (<sink>)` and `default (<source>)` from `pactl get-default-sink` / `get-default-source` (run with a 2 s timeout; no libpulse dependency).
- When the sound server cannot say, `default_pair` is `RecorderError::DeviceUnidentified` and nothing is measured or stored, with the reason in the Settings row.

### Storage (`store.rs`)

- `store.rs` keeps `{latency_ms, spread_ms, measured_at, source: measured|manual}` per `host|output|input|out_sr|in_sr|cpal18` in `~/.edytlab/audio-latency.json`.
- The last field is `duplex::STREAM_SETUP`: a cpal change to the buffers moves the latency, so it gets a new value and entries under an older one, measured or typed, read as not measured.
- Writes go to a temp file that is renamed. Entries are kept as raw JSON and read one at a time, so one unreadable entry reads as not measured and a save writes every other entry back unchanged. A file that is not JSON at all reads as empty; a newer `version` is refused and left alone.

### Commands, cancel and the gate

- Commands: `get_recording_latency`, `calibrate_recording_latency` (progress `{kind: "calibrate_latency", run, runs}` on the tool-progress channel, not on `ToolProgressBar`'s allow-list: the Audio tab's row reads it) and `cancel_recording_latency`.
- The measurement's Cancel is its own flag (`recorder::gate::GATE`), never `tools::progress`'s, which is the agent's `batch_apply`: neither command may call `progress::begin`, `cancelled` or `request_cancel` (a test reads their text).
- The same gate makes a measurement, `start_recording` and an armed `timer_record` exclude one another (`start_recording` checks with its recorder slot locked; a measurement takes the gate and then looks at the slot).
- The Audio tab's row cancels a measurement when it unmounts.

## Punch-in

The punch-in is #203 PR B: `crates/recorder/src/punch.rs`, `crates/app-core/src/punch.rs`, decisions on the issue's 2026-10-26 comment.

### What `punch_record` accepts

- `punch_record { track, start_sec, end_sec, preroll_sec = 2, postroll_sec = 1 }`: pre- and post-roll at most 30 s, a region at most 300 s.
- It refuses unless the default pair has a stored latency of **either** kind, `measured` or `manual`, with `PunchError::NotCalibrated`'s text naming both ways out in Settings → Audio. There is no default number: a guess is the silent lateness this exists to prevent.
- `set_recording_latency { latency_ms }` keeps a typed delay (0 to 2000 ms, `LatencyStore::put_manual`, `source: manual`, no spread, the newest write wins), and the Audio row has the field.

### Rendering the monitor

- `punch::run` runs off the locks but for the steps below, on a blocking thread, behind an `Audio` trait so tests fake the devices.
- It reads the head under the store lock (state, `materialize` first, then the track's `tools::track_take_format`: the rate of its clips and the channel count from a WAV's header).
- It then renders over `[start - pre, end + post)` **twice** under one render permit (`audio_engine::render_state_range_to_wav_cancellable` inside `tools::render::RenderPermit`, ADR 0011: Cancel is read at every block, and the permit is let go before the WAVs are read, #875):
  - the mix as it is;
  - a clone of the state with the track `muted` **and not soloed**, because a solo overrides a mute in `graph::build`. The clone is never stored, so no node. A muted render the renderer refuses with `InvalidRange`, because nothing else reaches the region, is silence.
- `recorder::punch::build_monitor_from_wavs` streams them into one speaker-format buffer, using the first outside the region and the second inside it with a 5 ms amplitude crossfade at each edge (the renders share every other track, so gains summing to one leave it untouched; equal-power would lift it 3 dB), in the speakers' rate and channels (`convert`: N to 1 averages, 1 to N copies, otherwise the first channels, for a mix; FFT resampler with its delay taken out).
- A late range seeks directly only for complete, packed, project-rate WAV clips in regular files, with supported channel maps and no active effects on contributing nonempty tracks, buses or the master. Existing output destinations must be regular files and must not alias a source; other cases retain the existing prefix-processing path, which warms track effects only (bus and master chains start at the range).

### The take and applying it

- Nothing is locked while the take is recorded.
- `extract` cuts the region at `input_frame_for` (frames before the capture are zeros). A capture that ends before the region does, a `xrun`/lost-frames capture and a missing output origin are refused, never padded or spliced around.
- `convert_take` puts the take in the track's clip rate and channels **by what the microphone delivered** (`take_channel_map`: to mono the loudest channel by RMS; to several channels, when exactly one input channel carries signal and the rest are 40 dB or more below it, that channel on all of them; otherwise the first channels).
- The region is cut at the frames `punch_in` truncates to (`region_frames`) for the monitor, the capture and the tool alike.
- The take is stored in the project as a float WAV named by `audio_hash` in `.audiograph/clipboard/` (`store_clipboard_blob`, like a pasted clipboard: the node records `punch_in` with that path as `reproducible`, so a replay after the history sweep finds it; a temporary file would not survive).
- It is applied with `punch_in` through `run_track_tool_at_project`, which checks the weakly captured live-store identity against the open project and checks the head **in the same hold of the store's lock** the tool runs in. The project slot is released after the identity check, so a later switch cannot redirect the edit.
- A head that moved, a failure, or a cancel pressed after the take means it is **not** applied and (but for the cancel) the take stays in the project, its path in the error.

### Cancel, exclusion and progress

- **Cancel is its own flag in the gate** (`begin_punch` / `cancel_punch` / `punch_cancelled`, command `cancel_punch_record`), for the reason the measurement's is: `tools::progress`'s switch is the agent's `batch_apply`, and a Cancel meant for a batch must not throw away a take with a performer in the room, nor the reverse. Neither punch command may call `progress::begin`, `cancelled` or `request_cancel` (a test reads their text).
- The punch, a measurement, `start_recording` and an armed `timer_record` exclude one another through the same gate (each side sets its own flag and then reads the other's).
- Progress is `{kind: "punch_record", phase: preparing|preroll|recording|postroll|applying, remaining_sec}`, on `ToolProgressBar`'s allow-list.
- The bar keeps **one strip per kind**: a batch, a transcription and a punch-in may run at once, each strip's reports, Cancel and `done` are its own, and a `done` for a kind with no strip is nothing.
- The punch's Cancel calls `cancelPunchRecord` and is not offered in `applying`, and the command sends `done` only if it sent a report.

### The window

- The Punch button is next to ⏱ (`lib/punch.ts`: on with a selection and a track, off while recording or punching). It is also off while a scheduled recording is armed (`punchDisabledReason`).
- It opens a popover with the track, the lead-in and the latency line ("Not calibrated — Settings → Audio" keeps Start off).
- WaveSurfer is paused first, then the new head is read and adopted by a `reconcile` move in `useSession`'s line (the long wait is outside it).
- Drift between the two devices is parts per million of the take (about 3 ms in 30 s at 100 ppm): fine for a line, and the popover says so over 60 s.

### The loopback test (the stop rule)

- `crates/recorder/tests/loopback.rs` (`#[ignore]`; fails without `EDYTLAB_AUDIO_LOOPBACK=1`) is the stop rule. Calibrations of three runs agree within 1 ms, and the stored `L` predicts a fresh run's sweeps within 1 ms while `L = 0` misses by more than 5 ms.
- The same file holds the punch-in's, where the loopback is the performer: the take cut out for the region is the muted monitor's own region at a lag of 0 within 1 ms (0.0 to 0.2 ms measured), and cut without the latency it is late by the latency (33.4 ms on the private daemon with cpal 0.18, 75.6 ms with 0.15).
- The plain nominal splice (the capture's own seconds, no clock model) is only reported there, because on a loopback the device's buffer can cancel the latency by luck.
- Run it with `scripts/audio-loopback.sh`, which uses a **private** PulseAudio daemon (own socket, state and runtime dir under a fresh temp dir, one null sink, killed by PID on exit; never `pkill -f`, never the shared `demo` sink) and refuses to start while `recording.lock` exists. `PULSE_SERVER` / `PULSE_SINK` / `PULSE_SOURCE` steer ALSA's pulse plugin, which is cpal's `default` device.
- It proves the clock model on a real device path; it cannot prove real converters or the air, which only a calibration on the user's machine measures.
