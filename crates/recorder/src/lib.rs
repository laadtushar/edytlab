//! Microphone capture → WAV file writer.
//!
//! A plain take ([`Recorder`]) streams to its file while it runs: the input
//! callback pushes into a lock-free [`ring`], and a writer thread
//! ([`take`]) drains it to disk (#1203).

pub mod calibration;
pub mod duplex;
pub mod gate;
pub mod identify;
pub mod latency;
pub mod punch;
pub mod ring;
pub mod store;
pub mod take;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum RecorderError {
    #[error("no input device available")]
    NoDevice,
    #[error("no output device available")]
    NoOutputDevice,
    #[error("the audio device changed while this was being prepared; try again")]
    DeviceChanged,
    #[error(
        "cannot tell which {role} \"{name}\" stands for on this system ({why}), so no latency \
         can be measured or kept for them"
    )]
    DeviceUnidentified {
        role: &'static str,
        name: String,
        why: String,
    },
    #[error("stream error: {0}")]
    Stream(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("wav write error: {0}")]
    Wav(#[from] hound::Error),
}

/// Seconds of audio the ring between the callback and the writer holds. The
/// writer drains it every 10 ms or so, so this is the stall it rides out (a
/// slow disk, a busy machine) before frames are lost.
pub const RING_SECONDS: usize = 10;

/// A take being recorded: the input stream, and the writer thread streaming
/// it to its file.
pub struct Recorder {
    stream: Option<cpal::Stream>,
    writer: Option<JoinHandle<Result<take::Written, hound::Error>>>,
    stop: Arc<AtomicBool>,
    stream_failed: Arc<AtomicBool>,
    lost: ring::LostFrames,
    sample_rate: u32,
    channels: u16,
}

/// A finished take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Take {
    pub sample_rate: u32,
    pub channels: u16,
    /// Frames in the file.
    pub frames: u64,
    /// Frames the callback captured that did not reach the file, because the
    /// writer fell more than [`RING_SECONDS`] behind. Zero in a good take.
    pub lost_frames: u64,
    /// The device reported an error while the take ran (it may have been
    /// unplugged); what was captured is in the file.
    pub stream_failed: bool,
    /// The take reached the longest a WAV file holds
    /// ([`take::MAX_DATA_BYTES`]); what came after is not in the file.
    pub too_long: bool,
}

impl Take {
    /// Seconds of audio that were lost.
    pub fn lost_sec(&self) -> f64 {
        self.lost_frames as f64 / f64::from(self.sample_rate.max(1))
    }
}

// The desktop holds a `Recorder` in a `Mutex<Option<Recorder>>`, which
// needs it `Send`. cpal 0.15's `Stream` was not `Send` on every backend and
// this was an `unsafe impl`; since cpal 0.17 every backend's `Stream` is
// `Send + Sync` (and cpal asserts it at compile time), so the compiler now
// proves it, and fails here if a cpal release takes it away.
const _: () = {
    const fn assert_send<T: Send>() {}
    assert_send::<Recorder>();
};

/// The host every stream is opened on. On Linux cpal 0.18's
/// `default_host()` panics when ALSA cannot read its configuration (a
/// `~/.asoundrc` that does not parse), where 0.15's never failed; asking
/// for ALSA by id answers with that error instead, so the person is told
/// why. Elsewhere the default host does not fail.
pub(crate) fn host() -> Result<cpal::Host, RecorderError> {
    #[cfg(target_os = "linux")]
    {
        cpal::host_from_id(cpal::HostId::Alsa).map_err(|e| RecorderError::Stream(e.to_string()))
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(cpal::default_host())
    }
}

/// How every stream is opened: the device's default format and, on ALSA,
/// 50 ms periods (cpal keeps two, so a 100 ms buffer).
///
/// cpal 0.15 asked ALSA for 25 ms periods in a 100 ms buffer. 0.17 stopped
/// doing that and 0.18 keeps two of the device's own periods, about 5 ms
/// each behind PulseAudio, and on an ordinary busy machine the loopback's
/// calibrations and punch-ins then underran: 1 to 3 of its 5 tests
/// refused as `Dropout`, with ALSA reporting the underrun and then I/O
/// errors (2026-11-02). Fixed 50 ms periods passed 15 of 15 with no error
/// and no lost frame, which is what 0.15 did. The latency this adds is
/// measured with the rest by calibration. A device that cannot take 50 ms
/// gets the nearest period it can (the range cpal reports already allows
/// for the two-period buffer). CoreAudio and WASAPI keep their defaults:
/// their buffers are the device's and the system mixer's, which cpal did
/// not choose under 0.15 either.
pub(crate) fn stream_config(supported: &cpal::SupportedStreamConfig) -> cpal::StreamConfig {
    #[allow(unused_mut)] // only Linux sets the buffer size
    let mut config = supported.config();
    #[cfg(target_os = "linux")]
    {
        let want = supported.sample_rate() / 20;
        let frames = match *supported.buffer_size() {
            cpal::SupportedBufferSize::Range { min, max } => want.clamp(min, max),
            cpal::SupportedBufferSize::Unknown => want,
        };
        config.buffer_size = cpal::BufferSize::Fixed(frames);
    }
    config
}

impl Recorder {
    /// Start recording from the default input device into a new 32-bit float
    /// WAV at `path`, which is created (or truncated) now and written as the
    /// take runs. The caller chooses `path` (the desktop stages it in the open
    /// project, #1201).
    ///
    /// The callback only copies into a ring allocated here: it never locks,
    /// allocates or logs, and its error callback only sets a flag
    /// (`docs/agents/recording.md`).
    pub fn start(path: &Path) -> Result<Self, RecorderError> {
        let host = host()?;
        let device = host.default_input_device().ok_or(RecorderError::NoDevice)?;
        let config = device
            .default_input_config()
            .map_err(|e| RecorderError::Stream(e.to_string()))?;
        let sample_rate = config.sample_rate();
        let channels = config.channels();
        let spec = hound::WavSpec {
            channels,
            sample_rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let writer = hound::WavWriter::create(path, spec)?;
        let (mut producer, consumer) = ring::ring(sample_rate as usize * RING_SECONDS, channels);
        let lost = consumer.lost();
        let stop = Arc::new(AtomicBool::new(false));
        let stream_failed = Arc::new(AtomicBool::new(false));
        let failed = Arc::clone(&stream_failed);
        let stream = device
            .build_input_stream(
                stream_config(&config),
                move |data: &[f32], _: &cpal::InputCallbackInfo| {
                    producer.push(data);
                },
                move |_| failed.store(true, Ordering::Relaxed),
                None,
            )
            .map_err(|e| RecorderError::Stream(e.to_string()))?;
        let writer = take::spawn_writer(consumer, writer, sample_rate, Arc::clone(&stop))?;
        let recorder = Self {
            stream: Some(stream),
            writer: Some(writer),
            stop,
            stream_failed,
            lost,
            sample_rate,
            channels,
        };
        if let Some(stream) = &recorder.stream {
            // On failure `recorder` drops here, which stops the writer.
            stream
                .play()
                .map_err(|e| RecorderError::Stream(e.to_string()))?;
        }
        Ok(recorder)
    }

    /// Stop capturing, let the writer drain the ring and finalize the file,
    /// and say what was written. Blocks for the drain (at most
    /// [`RING_SECONDS`] of audio to write), so call it off the UI thread.
    pub fn stop(mut self) -> Result<Take, RecorderError> {
        self.finish()
    }

    fn finish(&mut self) -> Result<Take, RecorderError> {
        // Dropping the stream stops the callback (cpal joins its thread), so
        // nothing is pushed after the writer is told to stop.
        drop(self.stream.take());
        self.stop.store(true, Ordering::Release);
        let written = match self.writer.take() {
            Some(handle) => handle
                .join()
                .map_err(|_| RecorderError::Stream("the take's writer panicked".into()))??,
            None => take::Written {
                frames: 0,
                too_long: false,
            },
        };
        if self.stream_failed.load(Ordering::Relaxed) {
            tracing::error!("the input device reported an error during the take");
        }
        let take = Take {
            sample_rate: self.sample_rate,
            channels: self.channels,
            frames: written.frames,
            lost_frames: self.lost.get(),
            stream_failed: self.stream_failed.load(Ordering::Relaxed),
            too_long: written.too_long,
        };
        if take.lost_frames > 0 {
            tracing::warn!(
                "the take lost {} frames ({:.2} s): the writer fell behind",
                take.lost_frames,
                take.lost_sec()
            );
        }
        Ok(take)
    }
}

impl Drop for Recorder {
    /// A take dropped without [`stop`](Recorder::stop) (the window closed
    /// mid-take) is still finalized: what was captured stays readable.
    fn drop(&mut self) {
        if self.writer.is_some() {
            let _ = self.finish();
        }
    }
}

pub fn format_seconds(secs: f64) -> String {
    let m = (secs / 60.0) as u64;
    let s = secs as u64 % 60;
    format!("{m}:{s:02}")
}

#[cfg(test)]
mod tests {
    use super::format_seconds;

    #[test]
    fn formats_duration() {
        assert_eq!(format_seconds(65.3), "1:05");
        assert_eq!(format_seconds(3.0), "0:03");
    }
}

// =============================================================================
// Timer record (#203 §2)
// =============================================================================

/// When an unattended recording should begin and how long it should run.
///
/// Both halves are optional and independent: "start in ten minutes" and
/// "record for thirty seconds" are different requests, and either alone
/// is useful. Neither means "record now until I say stop", which is the
/// existing behaviour and stays the default.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Schedule {
    /// Seconds from when the schedule was armed until capture begins.
    pub start_after_sec: Option<f64>,
    /// Seconds of capture once begun.
    pub duration_sec: Option<f64>,
}

/// What the caller should do at this instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Nothing yet — still counting down to the start.
    Wait,
    /// Begin capturing.
    Start,
    /// Keep capturing.
    Continue,
    /// Stop and save.
    Stop,
}

/// Decide what to do, given how long the schedule has been armed and
/// whether capture is already running.
///
/// A pure function on purpose. The device call it drives cannot be
/// exercised without a sound card, but *when to start and when to stop*
/// is the part with the off-by-one in it — an unattended recording that
/// stops a second early has clipped the last word of a take nobody was
/// in the room for. So the decision is separated from the device and
/// tested directly.
///
/// `elapsed_sec` is measured from the moment the schedule was armed,
/// not from when capture began; `Stop` accounts for the start delay so
/// `duration_sec` is time *recorded*, which is what a person means by
/// "record for thirty seconds".
pub fn next_action(schedule: &Schedule, elapsed_sec: f64, recording: bool) -> Action {
    let start_at = schedule.start_after_sec.unwrap_or(0.0).max(0.0);

    if !recording {
        return if elapsed_sec >= start_at {
            Action::Start
        } else {
            Action::Wait
        };
    }

    match schedule.duration_sec {
        // No duration: runs until stopped by hand, which is the
        // existing behaviour.
        None => Action::Continue,
        Some(d) if elapsed_sec >= start_at + d.max(0.0) => Action::Stop,
        Some(_) => Action::Continue,
    }
}

impl Schedule {
    /// Whether this schedule asks for anything at all. An empty one is
    /// ordinary press-to-record, and the caller should not arm a timer
    /// for it.
    pub fn is_armed(&self) -> bool {
        self.start_after_sec.is_some() || self.duration_sec.is_some()
    }

    /// Seconds until the next transition, for a countdown a user can
    /// read. `None` when nothing is pending.
    pub fn remaining(&self, elapsed_sec: f64, recording: bool) -> Option<f64> {
        let start_at = self.start_after_sec.unwrap_or(0.0).max(0.0);
        if !recording {
            let left = start_at - elapsed_sec;
            return (left > 0.0).then_some(left);
        }
        let d = self.duration_sec?;
        let left = (start_at + d.max(0.0)) - elapsed_sec;
        (left > 0.0).then_some(left)
    }
}

#[cfg(test)]
mod schedule_tests {
    use super::*;

    fn armed(start: Option<f64>, dur: Option<f64>) -> Schedule {
        Schedule {
            start_after_sec: start,
            duration_sec: dur,
        }
    }

    /// No schedule is press-to-record: begin at once, run until stopped.
    #[test]
    fn an_empty_schedule_starts_now_and_runs_until_stopped() {
        let s = Schedule::default();
        assert!(!s.is_armed());
        assert_eq!(next_action(&s, 0.0, false), Action::Start);
        assert_eq!(next_action(&s, 3_600.0, true), Action::Continue);
    }

    /// A delayed start waits, then begins — the "walk into the booth
    /// first" case.
    #[test]
    fn a_delayed_start_waits_and_then_begins() {
        let s = armed(Some(10.0), None);
        assert_eq!(next_action(&s, 0.0, false), Action::Wait);
        assert_eq!(next_action(&s, 9.9, false), Action::Wait);
        assert_eq!(next_action(&s, 10.0, false), Action::Start);
    }

    /// **The off-by-one that matters.** `duration_sec` is time
    /// *recorded*, not time since the timer was armed — so a delayed
    /// start does not eat into the take. An unattended recording that
    /// stops early has clipped the last word of something nobody was in
    /// the room for.
    #[test]
    fn the_duration_is_time_recorded_not_time_since_armed() {
        let s = armed(Some(10.0), Some(30.0));

        // Nine seconds into a thirty-second take, twenty-one to go.
        assert_eq!(next_action(&s, 19.0, true), Action::Continue);
        // Twenty-nine seconds in — still recording.
        assert_eq!(next_action(&s, 39.0, true), Action::Continue);
        // Thirty seconds of audio captured.
        assert_eq!(next_action(&s, 40.0, true), Action::Stop);
    }

    /// A duration with no delay stops after exactly that long.
    #[test]
    fn a_duration_alone_stops_on_time() {
        let s = armed(None, Some(5.0));
        assert_eq!(next_action(&s, 0.0, false), Action::Start);
        assert_eq!(next_action(&s, 4.9, true), Action::Continue);
        assert_eq!(next_action(&s, 5.0, true), Action::Stop);
    }

    /// A delay with no duration begins late and then behaves like
    /// press-to-record.
    #[test]
    fn a_delay_without_a_duration_never_stops_itself() {
        let s = armed(Some(2.0), None);
        assert_eq!(next_action(&s, 2.0, false), Action::Start);
        assert_eq!(next_action(&s, 10_000.0, true), Action::Continue);
    }

    /// Negative values are a caller slip, not an instruction to stop
    /// before starting.
    #[test]
    fn negative_times_are_treated_as_zero() {
        let s = armed(Some(-5.0), Some(-1.0));
        assert_eq!(next_action(&s, 0.0, false), Action::Start);
        assert_eq!(next_action(&s, 0.0, true), Action::Stop);
    }

    /// The countdown a user reads: time to the start before capture,
    /// time to the stop during it, and nothing when nothing is pending.
    #[test]
    fn the_countdown_tracks_whichever_transition_is_next() {
        let s = armed(Some(10.0), Some(30.0));

        assert_eq!(s.remaining(4.0, false), Some(6.0));
        assert_eq!(s.remaining(10.0, false), None, "no countdown once due");
        assert_eq!(s.remaining(25.0, true), Some(15.0));
        assert_eq!(s.remaining(40.0, true), None, "nor once the take is done");

        // Press-to-record has nothing to count down.
        assert_eq!(Schedule::default().remaining(0.0, false), None);
        assert_eq!(Schedule::default().remaining(99.0, true), None);
    }
}
