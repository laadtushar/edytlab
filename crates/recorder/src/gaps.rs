//! Frames the system dropped before a take's callback saw them (#1422).
//!
//! A take's own ring counts what *edytlab* failed to write ([`crate::ring`]).
//! It cannot see audio the operating system never delivered: when CoreAudio's
//! I/O cycle for this process runs late (a busy machine, a stalled virtual
//! CPU), the HAL skips that cycle's input and the next callback simply starts
//! later. Nothing in the samples says so, and cpal reports it only sometimes
//! (an overload as `ErrorKind::Xrun`; a failed `AudioUnitRender` drops the
//! buffer before cpal's callback runs at all).
//!
//! What does say so is the cycle's timestamp. On CoreAudio cpal 0.18.2 sets
//! [`cpal::InputStreamTimestamp::callback`] from the input cycle's
//! `mHostTime` (`host/coreaudio/macos/device.rs`), the host time of its first
//! frame, which the HAL keeps in step with the device's sample clock, so
//! consecutive callbacks are `frames / sample_rate` apart unless frames went
//! missing between them. (`capture` is that less a latency computed from the
//! buffer's size, so it would wobble with a buffer whose size changes.) Chromium counts lost input the same way
//! on macOS (`media/audio/apple/glitch_helper.cc`:
//! `lost_frames = sample_time_diff - last_number_of_frames_`).
//!
//! [`GapCheck`] compares consecutive callbacks only, never against the take's
//! start, so a device clock a few parts per million off its nominal rate
//! never adds up to a warning (100 ppm is 1 µs across a 10 ms buffer).
//!
//! It is used only where the timestamps are good enough ([`ENABLED`]):
//! - CoreAudio: the host time of the data, from the HAL's clock model.
//! - WASAPI: cpal's timestamps is the packet's QPC position, which was
//!   measured to jitter about 1 ms in one open in four on the test rig
//!   (the #1415 probe, PR 1421), close enough to [`TOLERANCE`] to raise a
//!   false warning; WASAPI reports a real gap itself
//!   (`AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY`, which cpal 0.18.2 hands the
//!   error callback as `Xrun`).
//! - ALSA: timestamps come from the sound server's period, not the device;
//!   ALSA reports its own xruns, which cpal hands over as `Xrun`.

use std::time::Duration;

/// Whether takes check their capture timestamps for gaps on this platform.
pub const ENABLED: bool = cfg!(target_os = "macos");

/// How much later than expected a callback may start before the difference
/// counts as dropped audio. Sub-millisecond wobble in the HAL's clock model
/// stays under it; the drops seen on the test rig were 13.6 and 18.3 ms
/// (652 and 876 frames at 48 kHz, `release-next/dropouts-1422/`).
pub const TOLERANCE: Duration = Duration::from_millis(2);

/// Consecutive capture timestamps of one input stream, checked for gaps.
#[derive(Debug, Clone)]
pub struct GapCheck {
    sample_rate: f64,
    /// Capture time of the previous callback's first frame, and its frames.
    prev: Option<(u128, u64)>,
}

impl GapCheck {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate: f64::from(sample_rate.max(1)),
            prev: None,
        }
    }

    /// Forget the previous callback, so the next one is a fresh reference
    /// (the stream moved to another device).
    pub fn reset(&mut self) {
        self.prev = None;
    }

    /// Note a callback whose first frame was captured at `capture_ns` (a
    /// stream instant in nanoseconds) and which delivered `frames` frames.
    /// Answers how many frames went missing just before it, or 0.
    ///
    /// A timestamp earlier than expected (the HAL re-anchoring its clock, a
    /// first callback with no reference) is not a gap: it only resets the
    /// reference, so the check cannot raise a warning on time it did not see
    /// pass. Called on the audio thread: arithmetic only.
    pub fn observe(&mut self, capture_ns: u128, frames: u64) -> u64 {
        let dropped = match self.prev {
            Some((prev_ns, prev_frames)) if capture_ns > prev_ns => {
                let expected = prev_ns + (prev_frames as f64 / self.sample_rate * 1e9) as u128;
                let late = capture_ns.saturating_sub(expected);
                if late > TOLERANCE.as_nanos() {
                    (late as f64 * self.sample_rate / 1e9).round() as u64
                } else {
                    0
                }
            }
            _ => 0,
        };
        self.prev = Some((capture_ns, frames));
        dropped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: u32 = 48_000;
    const BUF: u64 = 512;

    fn ns(frames: u64) -> u128 {
        (frames as u128 * 1_000_000_000) / u128::from(SR)
    }

    /// Feeds callbacks of `BUF` frames whose capture times start at the given
    /// frame positions and answers what each reported.
    fn feed(check: &mut GapCheck, starts: &[u64]) -> Vec<u64> {
        starts
            .iter()
            .map(|&f| check.observe(ns(f) + 5_000_000_000, BUF))
            .collect()
    }

    #[test]
    fn a_steady_stream_reports_nothing() {
        let mut c = GapCheck::new(SR);
        let starts: Vec<u64> = (0..10_000).map(|i| i * BUF).collect();
        assert!(feed(&mut c, &starts).iter().all(|&d| d == 0));
    }

    #[test]
    fn a_skipped_cycle_is_counted_in_frames() {
        let mut c = GapCheck::new(SR);
        // The rig's long take lost 652 frames between two callbacks.
        let got = feed(&mut c, &[0, BUF, 2 * BUF + 652, 3 * BUF + 652]);
        assert_eq!(got, vec![0, 0, 652, 0]);
    }

    #[test]
    fn wobble_under_the_tolerance_is_not_a_gap() {
        let mut c = GapCheck::new(SR);
        // Each callback up to 0.7 ms off its ideal time, so up to 1.4 ms late
        // against its predecessor.
        let jitter = [0i64, 33, -30, 33, -33, 15, 0, 33];
        let mut out = Vec::new();
        for (i, j) in jitter.iter().enumerate() {
            let f = (i as i64 * BUF as i64 + j) as u64;
            out.push(c.observe(ns(f) + 1_000_000_000, BUF));
        }
        assert!(out.iter().all(|&d| d == 0), "{out:?}");
    }

    #[test]
    fn a_clock_off_by_a_few_hundred_ppm_never_adds_up() {
        let mut c = GapCheck::new(SR);
        // 300 ppm slow over ten minutes of 512-frame buffers.
        let mut t = 1_000_000_000f64;
        let step = BUF as f64 / f64::from(SR) * 1e9 * 1.0003;
        for _ in 0..56_250 {
            assert_eq!(c.observe(t as u128, BUF), 0);
            t += step;
        }
    }

    #[test]
    fn a_timestamp_that_goes_back_resets_without_a_warning() {
        let mut c = GapCheck::new(SR);
        let got = feed(&mut c, &[10 * BUF, 11 * BUF, 4 * BUF, 5 * BUF, 6 * BUF]);
        assert_eq!(got, vec![0, 0, 0, 0, 0]);
    }

    #[test]
    fn buffers_of_changing_size_are_followed() {
        let mut c = GapCheck::new(SR);
        let t0 = 2_000_000_000u128;
        assert_eq!(c.observe(t0, 471), 0);
        assert_eq!(c.observe(t0 + ns(471), 512), 0);
        assert_eq!(c.observe(t0 + ns(471 + 512), 300), 0);
        assert_eq!(c.observe(t0 + ns(471 + 512 + 300 + 1000), 512), 1000);
    }
}
