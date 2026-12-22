//! The outline a timeline lane draws, computed from the file (#1207).
//!
//! A lane used to fetch its whole WAV into the webview and decode it there.
//! Four one-hour stereo tracks took the renderer past 11 GB in Chromium and
//! it was killed; at half an hour three lanes failed to fetch. A lane draws
//! a few pixels a second, so it is handed this instead: the largest
//! magnitude in each bucket of `per_sec` buckets a second, for each of the
//! first two channels (the two WaveSurfer draws).
//!
//! A WAV is read in fixed-size batches, so memory does not grow with the
//! file. Any other format is decoded whole, as `load` already does to it.

use std::path::Path;

use serde::Serialize;

/// What [`lane_peaks`] answers.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LanePeaks {
    /// Length of the audio in seconds, from its frame count and rate.
    pub duration_sec: f64,
    /// One array per channel drawn (one for mono, two otherwise), each the
    /// largest absolute sample in each bucket, in `0.0..=1.0` for PCM.
    pub peaks: Vec<Vec<f32>>,
}

/// Frames read per batch from a WAV.
const BATCH_FRAMES: usize = 16_384;

/// Fold interleaved frames into per-bucket maxima.
struct Folder {
    rate: f64,
    per_sec: f64,
    drawn: usize,
    channels: usize,
    frame: u64,
    peaks: Vec<Vec<f32>>,
}

impl Folder {
    fn new(rate: u32, channels: u16, per_sec: u32, total_frames: u64) -> Self {
        let drawn = (channels as usize).clamp(1, 2);
        let buckets = buckets_for(total_frames, rate, per_sec);
        Folder {
            rate: rate.max(1) as f64,
            per_sec: per_sec as f64,
            drawn,
            channels: (channels as usize).max(1),
            frame: 0,
            peaks: vec![vec![0.0; buckets]; drawn],
        }
    }

    fn fold(&mut self, interleaved: &[f32]) {
        for frame in interleaved.chunks_exact(self.channels) {
            let b = ((self.frame as f64 * self.per_sec) / self.rate) as usize;
            self.frame += 1;
            for (c, peaks) in self.peaks.iter_mut().enumerate().take(self.drawn) {
                if let Some(slot) = peaks.get_mut(b) {
                    let v = frame[c].abs();
                    if v > *slot {
                        *slot = v;
                    }
                }
            }
        }
    }

    fn finish(self) -> LanePeaks {
        LanePeaks {
            duration_sec: self.frame as f64 / self.rate,
            peaks: self.peaks,
        }
    }
}

/// Buckets covering `frames` at `rate`: the last one may be partial.
fn buckets_for(frames: u64, rate: u32, per_sec: u32) -> usize {
    let rate = rate.max(1) as u128;
    (((frames as u128) * per_sec as u128).div_ceil(rate)) as usize
}

/// The outline of the audio file at `path`, `per_sec` buckets a second.
pub fn lane_peaks(path: &Path, per_sec: u32) -> Result<LanePeaks, String> {
    let per_sec = per_sec.max(1);
    if let Ok(mut reader) = audio_decoder::WavStreamReader::open(path) {
        let channels = reader.channels().max(1);
        let mut folder = Folder::new(
            reader.sample_rate(),
            channels,
            per_sec,
            reader.total_frames(),
        );
        let mut buf = vec![0.0f32; BATCH_FRAMES * channels as usize];
        loop {
            let n = reader
                .read_frames(&mut buf)
                .map_err(|e| format!("could not read {}: {e}", path.display()))?;
            if n == 0 {
                break;
            }
            folder.fold(&buf[..n * channels as usize]);
        }
        return Ok(folder.finish());
    }
    let (decoded, _held) = crate::audio_budget::decode_file(path)
        .map_err(|e| format!("could not read {}: {e}", path.display()))?;
    let channels = decoded.channels.max(1);
    let frames = (decoded.samples.len() / channels as usize) as u64;
    let mut folder = Folder::new(decoded.sample_rate, channels, per_sec, frames);
    folder.fold(&decoded.samples);
    Ok(folder.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(path: &Path, rate: u32, channels: u16, frames: &[Vec<i16>]) {
        let spec = hound::WavSpec {
            channels,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for f in frames {
            for s in f {
                w.write_sample(*s).unwrap();
            }
        }
        w.finalize().unwrap();
    }

    #[test]
    fn each_bucket_holds_its_largest_magnitude_per_channel() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.wav");
        // 1000 Hz, 10 buckets a second: 100 frames a bucket, 2.5 s of audio.
        let frames: Vec<Vec<i16>> = (0..2500)
            .map(|i| {
                let b = (i / 100) as i16;
                vec![if i % 100 == 7 { -(b * 1000) } else { 1 }, b * 100]
            })
            .collect();
        wav(&p, 1000, 2, &frames);
        let out = lane_peaks(&p, 10).unwrap();
        assert!((out.duration_sec - 2.5).abs() < 1e-9);
        assert_eq!(out.peaks.len(), 2);
        assert_eq!(out.peaks[0].len(), 25);
        for b in 1..25 {
            assert!(
                (out.peaks[0][b] - (b as f32 * 1000.0 / 32768.0)).abs() < 1e-6,
                "{b}"
            );
            assert!(
                (out.peaks[1][b] - (b as f32 * 100.0 / 32768.0)).abs() < 1e-6,
                "{b}"
            );
        }
    }

    #[test]
    fn a_partial_last_bucket_is_kept_and_mono_draws_one_channel() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("m.wav");
        let frames: Vec<Vec<i16>> = (0..1050)
            .map(|i| vec![if i == 1049 { 32767 } else { 0 }])
            .collect();
        wav(&p, 1000, 1, &frames);
        let out = lane_peaks(&p, 10).unwrap();
        assert_eq!(out.peaks.len(), 1);
        assert_eq!(out.peaks[0].len(), 11);
        assert!(out.peaks[0][10] > 0.99);
        assert!(out.peaks[0][..10].iter().all(|v| *v == 0.0));
    }

    #[test]
    fn a_file_that_is_not_audio_is_an_error_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.wav");
        std::fs::write(&p, b"not audio").unwrap();
        assert!(lane_peaks(&p, 10).is_err());
    }
}
