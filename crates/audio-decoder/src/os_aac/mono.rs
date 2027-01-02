//! Mono AAC that a system decoder hands back as two channels (#1477).
//!
//! Media Foundation's AAC decoder reports the channels after parametric
//! stereo, so a mono HE-AAC file comes out as two identical channels
//! (learn.microsoft.com, "AAC Decoder"); macOS decodes the same file as one.
//! Such a file goes back to one channel only when the file itself says mono
//! ([`crate::isom::aac_declares_mono`]) and the two channels are the same
//! signal. A file that declares two channels stays two, even when they are
//! identical, and a mono-declared file whose channels differ (parametric
//! stereo signalled only in the audio) stays two as well. The arithmetic has
//! no platform in it, so it is tested on every platform.

#![cfg_attr(not(target_os = "windows"), allow(dead_code))]

/// The most two "same" channels may differ by, per sample. Media Foundation's
/// copies measured equal to within this on the mono fixture (#867).
pub(crate) const SAME_SIGNAL: f32 = 1e-4;

/// Folds interleaved two-channel `samples` to one channel, the mean of each
/// pair, when every pair is within [`SAME_SIGNAL`]; returns whether it did.
/// Otherwise `samples` is left as it was.
pub(crate) fn fold_identical_stereo(samples: &mut Vec<f32>) -> bool {
    if !samples.len().is_multiple_of(2)
        || !samples
            .chunks_exact(2)
            .all(|p| (p[0] - p[1]).abs() <= SAME_SIGNAL)
    {
        return false;
    }
    let mono: Vec<f32> = samples
        .chunks_exact(2)
        .map(|p| (p[0] + p[1]) * 0.5)
        .collect();
    *samples = mono;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_pairs_fold_to_one_channel() {
        let mut s = vec![0.5, 0.5, -0.25, -0.25, 0.0, 0.00005];
        assert!(fold_identical_stereo(&mut s));
        assert_eq!(s.len(), 3);
        assert_eq!(&s[..2], &[0.5, -0.25]);
    }

    #[test]
    fn different_channels_stay_as_they_are() {
        let before = vec![0.5, 0.5, 0.1, -0.1];
        let mut s = before.clone();
        assert!(!fold_identical_stereo(&mut s));
        assert_eq!(s, before);
        // An odd count is not whole frames.
        let mut odd = vec![0.0; 3];
        assert!(!fold_identical_stereo(&mut odd));
        assert_eq!(odd.len(), 3);
    }
}
