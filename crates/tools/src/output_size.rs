//! How long an edit's result may be, checked before the edit allocates it.
//!
//! The rule: **no tool makes a track, a clip timeline or a generated buffer
//! longer than the track ceiling, and it finds that out from its input
//! length and its arguments before it allocates the result.** The sum is
//! done in `f64` seconds, which cannot overflow, and only a size that passed
//! is turned into a `usize`. A tool whose result length comes from an
//! argument (a silence's duration, a repeat count, a speed factor, a target
//! rate, a beat grid, a clip position) calls [`admit`]; everything that lays
//! a track out end to end checks the timeline with [`check_frames`] first, so
//! a chain of edits that are each allowed (copy and paste, again and again)
//! stops at the ceiling too.
//!
//! The ceiling is [`DESKTOP_MAX_SECONDS`] (24 hours) unless a server sets a
//! lower one with [`configure`] (`edytlab-server --max-track-minutes`). The
//! desktop number is far past any real session and exists so a mistyped
//! argument is refused instead of asking the allocator for terabytes, which
//! aborts the process. Edits that already had their own, lower limit keep it:
//! `paulstretch` and a ramped `time_stretch` (1,200 s, `MAX_OUTPUT_SEC`), the
//! three `generate_*` tools built on `generated_audio::frame_count` (600 s).
//!
//! [`admit`] also holds the result's size on the memory budget
//! ([`crate::audio_budget`]) when a server has one, so an edit that would not
//! fit beside the other decodes is refused as busy rather than run. The
//! storage quota check before a writing tool can read the same estimate from
//! [`OutputSize::bytes_on_disk`].

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::audio_budget::{self, Held};

/// The longest track any edit makes when nothing lower is configured:
/// 24 hours.
pub const DESKTOP_MAX_SECONDS: f64 = 24.0 * 3600.0;

/// The highest sample rate an edit writes (`resample_track`), the same bound
/// uploads and the model tools use.
pub const MAX_SAMPLE_RATE: u32 = 384_000;

/// The most channels an edit's result may have.
pub const MAX_CHANNELS: u16 = 64;

/// The configured ceiling in seconds, as `f64` bits; 0 means not configured.
static CEILING_BITS: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static TEST_CEILING: Cell<Option<f64>> = const { Cell::new(None) };
}

/// Set the ceiling for this process (a server, from its flags). A value that
/// is not a positive finite number of seconds, or is over
/// [`DESKTOP_MAX_SECONDS`], is ignored: a server can only lower it.
///
/// This is the one call that puts the process in server mode: from it on
/// [`on_server`] is true, and reads are confined to each project's own
/// store (`session::relocate::confine_reads`, #1367), both at once so no
/// start-up order can have one without the other.
pub fn configure(max_seconds: f64) {
    if max_seconds.is_finite() && max_seconds > 0.0 && max_seconds <= DESKTOP_MAX_SECONDS {
        session::relocate::confine_reads();
        CEILING_BITS.store(max_seconds.to_bits(), Ordering::Relaxed);
    }
}

/// Whether a server set its limits ([`configure`]): the shared-server checks
/// that would take something away from the desktop (a track mixed twice)
/// apply only then.
pub fn on_server() -> bool {
    CEILING_BITS.load(Ordering::Relaxed) != 0
}

/// The longest result, in seconds, an edit may make right now.
pub fn max_seconds() -> f64 {
    if let Some(seconds) = TEST_CEILING.with(Cell::get) {
        return seconds;
    }
    match CEILING_BITS.load(Ordering::Relaxed) {
        0 => DESKTOP_MAX_SECONDS,
        bits => f64::from_bits(bits),
    }
}

/// Run `f` with the ceiling at `max_seconds` on this thread only, so a test
/// can reach the edge without allocating 24 hours of audio.
#[doc(hidden)]
pub fn with_ceiling<R>(max_seconds: f64, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<f64>);
    impl Drop for Restore {
        fn drop(&mut self) {
            TEST_CEILING.with(|c| c.set(self.0));
        }
    }
    let _restore = Restore(TEST_CEILING.with(|c| c.replace(Some(max_seconds))));
    f()
}

/// The size of an edit's result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputSize {
    /// Frames (samples per channel).
    pub frames: u64,
    /// Interleaved channels.
    pub channels: u16,
    /// Frames per second.
    pub sample_rate: u32,
}

impl OutputSize {
    /// How long the result plays.
    pub fn seconds(&self) -> f64 {
        self.frames as f64 / f64::from(self.sample_rate.max(1))
    }

    /// Bytes the result takes in memory as `f32` samples.
    pub fn bytes_f32(&self) -> u64 {
        self.frames
            .saturating_mul(u64::from(self.channels))
            .saturating_mul(4)
    }

    /// Bytes the result takes on disk as the 16-bit WAV an edit writes.
    pub fn bytes_on_disk(&self) -> u64 {
        self.frames
            .saturating_mul(u64::from(self.channels))
            .saturating_mul(2)
            .saturating_add(44)
    }

    /// The sample count as a `usize`, for the allocation. Only a size that
    /// passed [`check`] is below the ceiling, so this cannot overflow there.
    pub fn samples(&self) -> usize {
        usize::try_from(self.frames.saturating_mul(u64::from(self.channels))).unwrap_or(usize::MAX)
    }
}

/// `frames` (any `f64`, from a sum or a product of arguments) at `rate` with
/// `channels`, checked against the ceiling; rounded to whole frames.
pub fn check(frames: f64, channels: usize, sample_rate: u32) -> Result<OutputSize, String> {
    check_within(max_seconds(), frames, channels, sample_rate)
}

/// [`check`] for a frame count that is already an integer (a timeline end).
pub fn check_frames(frames: u64, channels: usize, sample_rate: u32) -> Result<OutputSize, String> {
    check(frames as f64, channels, sample_rate)
}

/// A timeline position: a clip or track that would end at `end_seconds`.
/// Moving a clip allocates nothing itself, but the next edit of its track
/// lays the track out to that end, so a position past the ceiling is refused
/// where it is set.
pub fn check_end(end_seconds: f64) -> Result<(), String> {
    let max = max_seconds();
    if end_seconds.is_nan() || end_seconds > max {
        return Err(format!(
            "this would put audio {} from the start of the timeline; the longest track this \
             editor makes is {}",
            duration(end_seconds),
            duration(max)
        ));
    }
    Ok(())
}

/// [`check`] against an explicit ceiling.
pub fn check_within(
    max_seconds: f64,
    frames: f64,
    channels: usize,
    sample_rate: u32,
) -> Result<OutputSize, String> {
    if sample_rate == 0 || sample_rate > MAX_SAMPLE_RATE {
        return Err(format!(
            "the sample rate must be between 1 and {MAX_SAMPLE_RATE} Hz; got {sample_rate}"
        ));
    }
    if channels == 0 || channels > usize::from(MAX_CHANNELS) {
        return Err(format!(
            "the channel count must be between 1 and {MAX_CHANNELS}; got {channels}"
        ));
    }
    if frames.is_nan() || frames < 0.0 {
        return Err("the result's length is not a number of frames".into());
    }
    let rate = f64::from(sample_rate);
    let frames = frames.round();
    // Compared in frames, not seconds, so the edge is exact: a result of
    // exactly the ceiling passes and one frame more does not.
    if frames > (max_seconds * rate).floor() {
        return Err(too_long(frames / rate, max_seconds));
    }
    Ok(OutputSize {
        frames: frames as u64,
        channels: channels as u16,
        sample_rate,
    })
}

/// The length check for audio coming in from a file (an upload, `load`):
/// a track longer than the ceiling could be loaded but never edited, since
/// every edit lays the track out end to end, so it is refused at the door,
/// in words that fit a file. Only the length is checked: a file's rate and
/// channel count are whatever the file has.
pub fn check_loaded(frames: u64, sample_rate: u32) -> Result<(), String> {
    let max = max_seconds();
    let rate = f64::from(sample_rate.max(1));
    if frames as f64 > (max * rate).floor() {
        return Err(format!(
            "this audio is {} long; the longest track this editor works on is {}. \
             Split it into shorter parts and add those",
            duration(frames as f64 / rate),
            duration(max)
        ));
    }
    Ok(())
}

/// The refusal a too-long result gets, in words a user can act on.
pub fn too_long(result_seconds: f64, max_seconds: f64) -> String {
    format!(
        "this edit would make audio {} long; the longest this editor makes is {}. \
         Use a shorter span, fewer repeats, a factor closer to 1 or a lower sample rate",
        duration(result_seconds),
        duration(max_seconds)
    )
}

/// Check `frames` as [`check`] does, ask the storage gate in scope for its
/// size on disk (`write_gate`, none on a desktop), then hold its `f32` size on the memory
/// budget for as long as the returned [`Held`] lives (nothing on a desktop,
/// which has no budget). Call it before allocating the result.
pub fn admit(frames: f64, channels: usize, sample_rate: u32) -> Result<(OutputSize, Held), String> {
    let size = check(frames, channels, sample_rate)?;
    // The admission order (docs/agents/agent-tools.md): the ceiling, then
    // the storage the result will take on disk, then its memory.
    crate::write_gate::admit(size.bytes_on_disk())?;
    let held = audio_budget::hold_bytes(size.bytes_f32())?;
    Ok((size, held))
}

/// Check `frames` as [`check`] does and ask the storage gate in scope for
/// its size on disk, for audio already decoded in memory that is about to
/// be written as a WAV (`load`'s import on a server, #1367). Holds nothing
/// on the memory budget: the decoded audio is held already.
pub fn admit_stored(frames: f64, channels: usize, sample_rate: u32) -> Result<(), String> {
    let size = check(frames, channels, sample_rate)?;
    crate::write_gate::admit(size.bytes_on_disk())
}

/// Seconds as "1 h 2 min", "3 min 4 s" or "5.0 s"; very long values in days.
fn duration(seconds: f64) -> String {
    if !seconds.is_finite() || seconds >= 1.0e9 {
        return "more than 30 years".into();
    }
    let total = seconds.round() as u64;
    if seconds < 60.0 {
        format!("{seconds:.1} s")
    } else if total < 3600 {
        format!("{} min {} s", total / 60, total % 60)
    } else if total < 172_800 {
        format!("{} h {} min", total / 3600, (total % 3600) / 60)
    } else {
        format!("{} days", total / 86_400)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_edge_is_exact_in_frames() {
        assert_eq!(
            check_within(10.0, 441_000.0, 1, 44_100).unwrap().frames,
            441_000
        );
        assert!(check_within(10.0, 441_001.0, 1, 44_100).is_err());
    }

    #[test]
    fn absurd_lengths_are_refused_without_overflow() {
        for frames in [f64::INFINITY, 1.0e300, 4.0e9 * 44_100.0] {
            let err = check_within(DESKTOP_MAX_SECONDS, frames, 2, 44_100).unwrap_err();
            assert!(
                err.contains("longest this editor makes is 24 h 0 min"),
                "{err}"
            );
        }
        assert!(check_within(10.0, f64::NAN, 1, 44_100).is_err());
        assert!(check_within(10.0, -1.0, 1, 44_100).is_err());
    }

    #[test]
    fn rates_and_channels_are_bounded() {
        assert!(check_within(10.0, 1.0, 1, MAX_SAMPLE_RATE).is_ok());
        assert!(check_within(10.0, 1.0, 1, MAX_SAMPLE_RATE + 1).is_err());
        assert!(check_within(10.0, 1.0, 1, 0).is_err());
        assert!(check_within(10.0, 1.0, 0, 44_100).is_err());
        assert!(check_within(10.0, 1.0, 65, 44_100).is_err());
    }

    #[test]
    fn sizes_in_bytes() {
        let size = check_within(10.0, 48_000.0, 2, 48_000).unwrap();
        assert_eq!(size.bytes_f32(), 384_000);
        assert_eq!(size.bytes_on_disk(), 192_044);
        assert_eq!(size.samples(), 96_000);
        assert!((size.seconds() - 1.0).abs() < 1e-12);
    }

    #[test]
    fn the_test_ceiling_is_this_threads_and_is_restored() {
        let outer = max_seconds();
        with_ceiling(5.0, || {
            assert_eq!(max_seconds(), 5.0);
            std::thread::spawn(|| assert_eq!(max_seconds(), DESKTOP_MAX_SECONDS))
                .join()
                .unwrap();
        });
        assert_eq!(max_seconds(), outer);
    }

    #[test]
    fn a_server_can_only_lower_the_ceiling() {
        configure(DESKTOP_MAX_SECONDS * 2.0);
        configure(f64::NAN);
        configure(0.0);
        assert_eq!(CEILING_BITS.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_position_past_the_ceiling_is_refused() {
        with_ceiling(10.0, || {
            assert!(check_end(10.0).is_ok());
            assert!(check_end(10.001).is_err());
            assert!(check_end(f64::NAN).is_err());
            assert!(check_end(f64::INFINITY).is_err());
        });
    }

    #[test]
    fn audio_from_a_file_is_refused_in_a_files_words() {
        with_ceiling(60.0, || {
            assert!(check_loaded(60 * 8_000, 8_000).is_ok());
            let err = check_loaded(75 * 8_000, 8_000).unwrap_err();
            assert_eq!(
                err,
                "this audio is 1 min 15 s long; the longest track this editor works on is \
                 1 min 0 s. Split it into shorter parts and add those"
            );
        });
    }

    #[test]
    fn durations_read_as_words() {
        assert_eq!(duration(5.0), "5.0 s");
        assert_eq!(duration(3_725.0), "1 h 2 min");
        assert_eq!(duration(1.0e6), "11 days");
        assert_eq!(duration(f64::INFINITY), "more than 30 years");
    }
}
