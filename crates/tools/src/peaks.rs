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

/// A stretch of a [`LanePeaks`]: what `get_lane_peaks` answers (#1245).
///
/// A lane asks for the seconds it shows rather than the whole file, so a
/// reply stays a few MB however long the track is: an hour of stereo at
/// 1,000 buckets a second is about 70 MB of JSON whole.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct LaneWindow {
    /// Length of the whole audio in seconds.
    pub duration_sec: f64,
    /// Buckets the whole audio has at this rate, per channel.
    pub total_buckets: usize,
    /// Index of the first bucket in `peaks`.
    pub start_bucket: usize,
    /// One array per channel drawn, buckets `start_bucket..` of each.
    pub peaks: Vec<Vec<f32>>,
}

impl LanePeaks {
    /// Buckets `per_sec` a second covering `start_sec..end_sec`, at most
    /// `max_buckets` a channel from the first one. Seconds past the end
    /// of the audio are dropped, so a window past it is empty.
    pub fn window(
        &self,
        per_sec: u32,
        start_sec: f64,
        end_sec: f64,
        max_buckets: usize,
    ) -> LaneWindow {
        let total = self.peaks.first().map_or(0, Vec::len);
        let rate = per_sec.max(1) as f64;
        let start = ((start_sec.max(0.0) * rate).floor() as usize).min(total);
        let end = ((end_sec.max(0.0) * rate).ceil() as usize)
            .clamp(start, total)
            .min(start.saturating_add(max_buckets));
        LaneWindow {
            duration_sec: self.duration_sec,
            total_buckets: total,
            start_bucket: start,
            peaks: self.peaks.iter().map(|c| c[start..end].to_vec()).collect(),
        }
    }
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
    /// The buckets' memory on the server's audio budget (#1309): up to
    /// 128 MB for the longest WAV an upload holds, at 1,000 a second, and
    /// recomputed each call when it is too big to cache, so many at once
    /// could pass the budget unseen. Held until the outline is returned.
    _held: crate::audio_budget::Held,
}

impl Folder {
    /// A folder for `total_frames`, its buckets held on the audio budget
    /// first, or [`crate::audio_budget::BUSY`] when the budget has no room.
    fn new(rate: u32, channels: u16, per_sec: u32, total_frames: u64) -> Result<Self, String> {
        let drawn = (channels as usize).clamp(1, 2);
        let buckets = buckets_for(total_frames, rate, per_sec);
        let bytes = (buckets as u64)
            .saturating_mul(drawn as u64)
            .saturating_mul(std::mem::size_of::<f32>() as u64);
        let held = crate::audio_budget::hold_bytes(bytes)?;
        Ok(Folder {
            rate: rate.max(1) as f64,
            per_sec: per_sec as f64,
            drawn,
            channels: (channels as usize).max(1),
            frame: 0,
            peaks: vec![vec![0.0; buckets]; drawn],
            _held: held,
        })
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
///
/// An error names no path: the hosted server passes it on to the browser,
/// which must not see where a user's files live (#1245). The caller says
/// which track it was.
pub fn lane_peaks(path: &Path, per_sec: u32) -> Result<LanePeaks, String> {
    if let Some(peaks) = wav_peaks(path, per_sec) {
        return peaks;
    }
    let per_sec = per_sec.max(1);
    // Budgeted like every whole decode on a server (#1188).
    let (decoded, _held) = crate::audio_budget::decode_file(path)
        .map_err(|e| format!("could not read the audio: {e}"))?;
    let channels = decoded.channels.max(1);
    let frames = (decoded.samples.len() / channels as usize) as u64;
    let mut folder = Folder::new(decoded.sample_rate, channels, per_sec, frames)?;
    folder.fold(&decoded.samples);
    Ok(folder.finish())
}

/// A WAV's length in frames and its rate, from its header alone; `None` for
/// a file that is not a WAV the lane reader takes.
pub fn wav_length(path: &Path) -> Option<(u64, u32)> {
    let reader = audio_decoder::WavStreamReader::open(path).ok()?;
    Some((reader.total_frames(), reader.sample_rate()))
}

/// [`lane_peaks`] for a WAV the streaming reader opens, and a refusal for
/// anything else rather than the whole-file decode, which holds every
/// sample of the file at once (#1245, the hosted server: its clips are WAVs
/// it imported, and a decode there is unbounded until #1217).
pub fn lane_peaks_wav_only(path: &Path, per_sec: u32) -> Result<LanePeaks, String> {
    wav_peaks(path, per_sec).unwrap_or_else(|| Err("only WAV audio can be drawn here".to_string()))
}

/// The outline of a WAV read a batch at a time, or `None` when the
/// streaming reader cannot open `path`.
fn wav_peaks(path: &Path, per_sec: u32) -> Option<Result<LanePeaks, String>> {
    let per_sec = per_sec.max(1);
    let mut reader = audio_decoder::WavStreamReader::open(path).ok()?;
    let channels = reader.channels().max(1);
    let mut folder = match Folder::new(
        reader.sample_rate(),
        channels,
        per_sec,
        reader.total_frames(),
    ) {
        Ok(folder) => folder,
        Err(busy) => return Some(Err(busy)),
    };
    let mut buf = vec![0.0f32; BATCH_FRAMES * channels as usize];
    loop {
        let n = match reader.read_frames(&mut buf) {
            Ok(n) => n,
            Err(e) => return Some(Err(format!("could not read the audio: {e}"))),
        };
        if n == 0 {
            break;
        }
        folder.fold(&buf[..n * channels as usize]);
    }
    Some(Ok(folder.finish()))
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
        let err = lane_peaks(&p, 10).unwrap_err();
        assert!(!err.contains(&*dir.path().to_string_lossy()), "{err}");
    }

    fn ramp(buckets: usize) -> LanePeaks {
        let c: Vec<f32> = (0..buckets).map(|i| i as f32).collect();
        LanePeaks {
            duration_sec: buckets as f64 / 10.0,
            peaks: vec![c.clone(), c],
        }
    }

    #[test]
    fn a_window_is_the_buckets_of_its_seconds() {
        let w = ramp(100).window(10, 2.0, 3.05, 1_000);
        assert_eq!((w.total_buckets, w.start_bucket), (100, 20));
        assert_eq!(w.peaks.len(), 2);
        assert_eq!(w.peaks[1], (20..31).map(|i| i as f32).collect::<Vec<_>>());
        assert!((w.duration_sec - 10.0).abs() < 1e-9);
    }

    #[test]
    fn a_window_is_capped_and_stops_at_the_end_of_the_audio() {
        let p = ramp(100);
        let capped = p.window(10, 0.0, 1e9, 30);
        assert_eq!((capped.start_bucket, capped.peaks[0].len()), (0, 30));
        let tail = p.window(10, 9.5, 1e9, 1_000);
        assert_eq!((tail.start_bucket, tail.peaks[0].len()), (95, 5));
        let past = p.window(10, 50.0, 60.0, 1_000);
        assert_eq!((past.start_bucket, past.peaks[0].len()), (100, 0));
    }
}
