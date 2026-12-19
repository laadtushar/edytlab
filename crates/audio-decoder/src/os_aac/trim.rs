//! Which decoded frames of an M4A are the file's audio, for a system decoder
//! that hands back every frame of every packet (Media Foundation does; #867).
//!
//! The encoder's priming comes first: the MP4's edit list starts the timeline
//! after it, so the decoder stamps those frames at or before time zero. The
//! last packet's padding comes after the file's duration. Both are cut here.
//! The arithmetic has no platform in it, so it is tested on every platform.

#![cfg_attr(not(target_os = "windows"), allow(dead_code))]

use std::ops::Range;

/// The usual bound on a cut: the most frames of priming (before time zero) or
/// of padding after the end that are taken off on one signal alone. An AAC
/// frame is 1,024 samples (2,048 for HE-AAC), so more than a few frames means
/// either the timestamps are not what this assumes or the edit list skips
/// audio on purpose. A longer lead is cut only when the file's duration agrees
/// with it (see [`frames_to_keep`]).
pub(crate) const MAX_TRIM_FRAMES: usize = 8_192;

/// The priming read from one decoded sample: `before_frames` frames came out
/// ahead of it, and its timestamp, as a frame count, is `start_frame`. The
/// difference is the frames that sit before time zero. A start before zero
/// (an edit list that skips more than one packet) adds to it rather than
/// being read as zero.
pub(crate) fn lead_from(before_frames: usize, start_frame: i128) -> usize {
    let lead = i128::try_from(before_frames).unwrap_or(i128::MAX) - start_frame;
    usize::try_from(lead.max(0)).unwrap_or(usize::MAX)
}

/// The range of the `decoded` frames that is the file's audio, given the
/// priming read from the timestamps (`lead`) and the file's duration as a
/// frame count (`wanted`).
///
/// A lead up to [`MAX_TRIM_FRAMES`] is cut on the timestamps alone. A longer
/// one (an edit list that starts the audio well into the track) is cut only
/// when the duration agrees: what is left after it covers the duration, with
/// no more than [`MAX_TRIM_FRAMES`] of padding over. Two signals that agree
/// are not a misread timestamp. Then the padding past the duration is cut,
/// up to [`MAX_TRIM_FRAMES`]. Anything the signals do not support is kept, so
/// a wrong guess leaves a few extra frames rather than cutting audio.
pub(crate) fn frames_to_keep(
    decoded: usize,
    lead: Option<usize>,
    wanted: Option<usize>,
) -> Range<usize> {
    let wanted = wanted.filter(|&w| w > 0);
    let duration_agrees = |lead: usize| {
        wanted.is_some_and(|w| {
            let left = decoded - lead;
            w <= left && left - w <= MAX_TRIM_FRAMES
        })
    };
    let start = lead
        .filter(|&lead| lead < decoded && (lead <= MAX_TRIM_FRAMES || duration_agrees(lead)))
        .unwrap_or(0);
    let after = decoded - start;
    let end = match wanted {
        Some(w) if w < after && after - w <= MAX_TRIM_FRAMES => start + w,
        _ => decoded,
    };
    start..end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_priming_is_the_frames_ahead_of_the_samples_time() {
        // The usual case: one 1,024-frame packet of priming, the second
        // sample stamped at zero.
        assert_eq!(lead_from(1_024, 0), 1_024);
        // 2,112 frames of priming (Apple's encoder): the second sample is
        // stamped 1,088 frames before zero.
        assert_eq!(lead_from(1_024, -1_088), 2_112);
        // An edit list that skips past the first packet: the second sample is
        // still before zero, and that adds to the lead.
        assert_eq!(lead_from(1_024, 1_024 - 13_024), 13_024);
        // A sample stamped later than the frames so far: no priming.
        assert_eq!(lead_from(1_024, 2_048), 0);
    }

    #[test]
    fn a_short_lead_and_padding_are_cut_on_their_own() {
        // AAC-LC, 0.5 s at 48 kHz: 25 packets, 1,024 frames of priming.
        assert_eq!(
            frames_to_keep(25_600, Some(1_024), Some(24_000)),
            1_024..25_024
        );
        // No duration: the lead alone.
        assert_eq!(frames_to_keep(25_600, Some(1_024), None), 1_024..25_600);
        // A zero duration is no duration.
        assert_eq!(frames_to_keep(25_600, Some(1_024), Some(0)), 1_024..25_600);
    }

    #[test]
    fn a_long_lead_is_cut_when_the_duration_agrees() {
        // 1 s at 48 kHz (48 packets) with an edit list that starts 0.25 s in:
        // 13,024 frames before zero, 36,000 frames of audio.
        assert_eq!(
            frames_to_keep(49_152, Some(13_024), Some(36_000)),
            13_024..49_024
        );
    }

    #[test]
    fn a_long_lead_the_duration_does_not_support_is_kept() {
        // No duration to check it against.
        assert_eq!(frames_to_keep(49_152, Some(13_024), None), 0..49_152);
        // A duration longer than what is left after the lead.
        assert_eq!(
            frames_to_keep(49_152, Some(13_024), Some(40_000)),
            0..49_152
        );
        // A duration that would leave far more than a packet's padding over.
        assert_eq!(
            frames_to_keep(49_152, Some(13_024), Some(20_000)),
            0..49_152
        );
    }

    #[test]
    fn a_lead_of_the_whole_decode_is_not_cut() {
        // Only the padding past the duration goes.
        assert_eq!(frames_to_keep(2_048, Some(2_048), Some(1_000)), 0..1_000);
        assert_eq!(frames_to_keep(0, Some(0), Some(0)), 0..0);
    }

    #[test]
    fn padding_past_the_bound_is_kept() {
        assert_eq!(frames_to_keep(25_600, Some(0), Some(10_000)), 0..25_600);
        assert_eq!(frames_to_keep(25_600, None, Some(25_600)), 0..25_600);
    }
}
