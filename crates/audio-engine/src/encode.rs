//! WAV encoding helper for destructive edits.
//!
//! Tools that mutate sample data (fade, reverse, insert_silence, ...) write
//! the result to a fresh CAS-addressed WAV via [`write_wav`]. The format
//! mirrors the quantization style already used by the streaming render path
//! in [`crate::render::render_streaming`]: interleaved 16-bit PCM, rounded
//! and clamped to `i16` range.
//!
//! Quantization MUST match the render path so a destructive edit that
//! happens to be a no-op (e.g. fade with `start == end`) produces a file
//! whose decoded samples are bit-equal to what the renderer would have
//! emitted from the source. See `render.rs` for the determinism contract.
//!
//! The scale factor is `32_768.0`, matching the render path and the
//! decoder. This used to be `32_767.0`, on the reasoning that a sample
//! of exactly `1.0` should land on `i16::MAX` rather than wrap — but the
//! `clamp` on the next line already guarantees that, so the smaller
//! factor bought nothing and cost accuracy.
//!
//! It cost it asymmetrically. The decoder produces `v as f32 / 32_768.0`
//! for a 16-bit sample `v`, so multiplying by `32_768.0` returns exactly
//! `v` (integers below 2^24 are exact in `f32`), while multiplying by
//! `32_767.0` returns `v - v/32_768`, which rounds down to `v - 1` for
//! every `|v| > 16_384`. Every destructive edit pulled the loud half of
//! the signal one LSB toward zero — and, since edits chain, did it again
//! on the next one. The claim two paragraphs up, that a no-op edit is
//! bit-equal to no edit, was false for exactly that reason.
//!
//! `crates/tools/tests/untested_destructive_tools.rs` pins both halves:
//! a no-op edit is byte-identical to no edit, and ten of them still are.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use hound::{SampleFormat, WavSpec, WavWriter};

use crate::{Error, Result};

/// Quantise one f32 sample to 16-bit.
///
/// Shared by both encoders so a WAV and a FLAC of the same render are
/// sample-identical rather than merely similar. FLAC is lossless, so
/// that is an equality the round-trip test can assert — and it only
/// holds if both formats round the same way. See the scale-factor note
/// in the module docs for why this is `32_768.0`.
#[inline]
pub(crate) fn quantise(s: f32) -> i16 {
    (s * 32_768.0)
        .round()
        .clamp(i16::MIN as f32, i16::MAX as f32) as i16
}

/// The most audio bytes a WAV holds: its sizes are `u32`, and the file
/// counts its header (68 bytes at most, with the extensible format) too.
const WAV_MAX_DATA_BYTES: u64 = u32::MAX as u64 - 60;

/// Refuse `samples` (frames times channels) of `bytes_per_sample` each when
/// a WAV cannot hold them. Asked before anything is written: past 4 GiB the
/// header's sizes would wrap and the file would read as a short one.
pub(crate) fn check_wav_size(samples: u64, bytes_per_sample: u64) -> Result<()> {
    if samples.saturating_mul(bytes_per_sample) > WAV_MAX_DATA_BYTES {
        return Err(Error::WavTooLarge);
    }
    Ok(())
}

/// Write interleaved `samples` to a 16-bit PCM WAV at `out`.
///
/// `channels` is the interleave stride; `samples.len()` must be a
/// multiple of `channels` (the caller is responsible — this function
/// writes whatever it's given and lets `hound` flag spec violations).
pub fn write_wav(samples: &[f32], sample_rate: u32, channels: u16, out: &Path) -> Result<()> {
    check_wav_size(samples.len() as u64, 2)?;
    let file = File::create(out).map_err(|e| Error::from(hound::Error::IoError(e)))?;
    let mut writer = WavChunkWriter::new(file, sample_rate, channels)?;
    writer.write(samples)?;
    writer.finalize()
}

/// Write interleaved `samples` to a 32-bit float WAV at `out`, exactly.
///
/// For audio that must read back as the same samples it was written
/// from — a clipboard blob, which a replayed paste splices in and whose
/// name is the hash of those samples. [`write_wav`] quantises to 16 bits,
/// which is lossless only for audio that came from 16-bit samples; a copy
/// of a float or 24-bit source, or of audio after a gain change, would
/// read back different, and the paste would replay to different audio.
pub fn write_wav_f32(samples: &[f32], sample_rate: u32, channels: u16, out: &Path) -> Result<()> {
    let spec = WavSpec {
        channels,
        sample_rate,
        bits_per_sample: 32,
        sample_format: SampleFormat::Float,
    };
    check_wav_size(samples.len() as u64, 4)?;
    let file = File::create(out).map_err(|e| Error::from(hound::Error::IoError(e)))?;
    let mut writer = WavWriter::new(BufWriter::new(file), spec).map_err(Error::from)?;
    for &s in samples {
        writer.write_sample(s).map_err(Error::from)?;
    }
    writer.finalize().map_err(Error::from)
}

/// A 16-bit PCM WAV written a chunk at a time.
///
/// For output too long to hold in memory at once. It quantises exactly
/// as [`write_wav`] does — `write_wav` is this writer given one chunk —
/// so the same samples make the same file whichever way they arrive.
///
/// Takes an open [`File`] rather than a path so a caller can write into
/// a temporary file and rename it into place once it is complete.
pub struct WavChunkWriter {
    inner: WavWriter<BufWriter<File>>,
    written: u64,
}

impl WavChunkWriter {
    pub fn new(file: File, sample_rate: u32, channels: u16) -> Result<Self> {
        let spec = WavSpec {
            channels,
            sample_rate,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let inner = WavWriter::new(BufWriter::new(file), spec).map_err(Error::from)?;
        Ok(Self { inner, written: 0 })
    }

    /// Append interleaved samples. A chunk need not end on a frame
    /// boundary, though every caller's does.
    pub fn write(&mut self, samples: &[f32]) -> Result<()> {
        let written = self.written + samples.len() as u64;
        check_wav_size(written, 2)?;
        self.written = written;
        for &s in samples {
            self.inner.write_sample(quantise(s)).map_err(Error::from)?;
        }
        Ok(())
    }

    /// Write the header's final lengths and flush. Dropping the writer
    /// without this leaves a header that claims no audio.
    pub fn finalize(self) -> Result<()> {
        self.inner.finalize().map_err(Error::from)
    }
}

/// Write interleaved `samples` to a 16-bit FLAC at `out`.
///
/// ## Why `flac-codec`
///
/// Chosen for what it *doesn’t* bring: four small pure-Rust
/// dependencies, no build script, no `-sys` crate. The workspace builds
/// on macOS, Windows and Linux in CI, and a native dependency is the
/// kind of thing that breaks all three at once — it is why Rubber Band
/// stayed out of the tree and the time-stretch tools sat unimplemented
/// for months (see `crates/audio-time/src/vocoder.rs`). MIT/Apache-2.0
/// also matches this repo’s licence.
///
/// ## Buffered, not streaming
///
/// The render path writes WAV chunk-by-chunk through `hound`. This
/// takes the whole buffer instead. `render_final` already materialises
/// the mix before calling an encoder, so nothing is made worse today;
/// if that stops being true, `FlacSampleWriter::write` accepts
/// successive slices and this can be fed incrementally without changing
/// its callers.
pub fn write_flac(samples: &[f32], sample_rate: u32, channels: u16, out: &Path) -> Result<()> {
    use flac_codec::encode::{FlacSampleWriter, Options};

    let channel_count =
        u8::try_from(channels.max(1)).map_err(|_| Error::UnsupportedChannelMap {
            from: channels,
            to: 8,
        })?;

    let file = std::fs::File::create(out)?;
    let writer = std::io::BufWriter::new(file);

    // `total_samples` is deliberately `None`. The encoder errors if the
    // declared count and the written count disagree, and passing a
    // length we would have to keep in step with the loop below is a
    // second source of truth for no benefit — the header is patched on
    // finalize either way.
    let mut enc = FlacSampleWriter::new(
        writer,
        Options::default(),
        sample_rate,
        16,
        channel_count,
        None,
    )
    .map_err(|e| Error::Encode(e.to_string()))?;

    // The encoder takes i32 holding 16-bit-range values, quantised
    // identically to the WAV path so the two agree sample-for-sample.
    let quantised: Vec<i32> = samples.iter().map(|&s| quantise(s) as i32).collect();
    enc.write(&quantised)
        .map_err(|e| Error::Encode(e.to_string()))?;
    enc.finalize().map_err(|e| Error::Encode(e.to_string()))?;
    Ok(())
}

/// Default MP3 bitrate, in kbps.
///
/// 192 CBR is the "obviously fine" setting: transparent enough for
/// delivery on most material, universally decodable, and unambiguous in
/// a way a VBR quality index is not when someone reads it back later.
pub const MP3_DEFAULT_KBPS: u32 = 192;

/// Write interleaved `samples` to an MP3 at `out`.
///
/// `bitrate_kbps` is a CBR target, snapped by the encoder to the nearest
/// valid Layer III value. `None` uses [`MP3_DEFAULT_KBPS`].
///
/// Unlike [`write_wav`] and [`write_flac`], this one is **lossy**, so
/// none of the byte-identity guarantees in the module docs apply to it.
/// It quantises through the same [`quantise`] so what the encoder sees
/// is exactly what the other two would have written, but what comes back
/// out is a psychoacoustic approximation and the round-trip test asserts
/// a tolerance rather than equality.
///
/// The encoder is `rusty_mp3` — pure Rust, Apache-2.0, no C and no build
/// script. That mattered: this export sat unimplemented because the
/// obvious path was LAME through FFI, which means a native dependency on
/// three CI targets and an LGPL interaction with this repo's MIT.
pub fn write_mp3(
    samples: &[f32],
    sample_rate: u32,
    channels: u16,
    bitrate_kbps: Option<u32>,
    out: &Path,
) -> Result<()> {
    use rusty_mp3::{Mp3Encoder, Mp3EncoderConfig};

    if channels == 0 {
        return Err(Error::UnsupportedChannelMap { from: 0, to: 2 });
    }

    let mut enc = Mp3Encoder::new(Mp3EncoderConfig {
        bitrate_kbps: bitrate_kbps.unwrap_or(MP3_DEFAULT_KBPS),
        vbr_quality: None,
    });

    // Round-trip through the 16-bit grid the other two encoders write,
    // so "export the same render as WAV and as MP3" starts from the same
    // numbers rather than from the float mix in one case and the
    // quantised mix in the other.
    let quantised: Vec<f32> = samples
        .iter()
        .map(|&s| quantise(s) as f32 / 32_768.0)
        .collect();

    enc.push_pcm_f32(&quantised, channels, sample_rate)
        .map_err(|e| Error::Encode(format!("mp3 encode: {e:?}")))?;

    let mut bytes: Vec<u8> = Vec::new();
    // `next_packet` returns `Err(Again)` when it wants more PCM and
    // `Err(Eof)` once finished and drained, so draining to the first
    // error is the documented shape both before and after `finish`.
    while let Ok(p) = enc.next_packet() {
        bytes.extend_from_slice(&p);
    }
    enc.finish();
    while let Ok(p) = enc.next_packet() {
        bytes.extend_from_slice(&p);
    }

    if bytes.is_empty() {
        return Err(Error::Encode(
            "mp3 encoder produced no frames — the input may be shorter than one frame".into(),
        ));
    }
    std::fs::write(out, &bytes)?;
    Ok(())
}

#[cfg(test)]
mod wav_size_tests {
    use super::{check_wav_size, WAV_MAX_DATA_BYTES};
    use crate::Error;

    #[test]
    fn a_wav_is_refused_once_its_sizes_would_not_fit_the_header() {
        let most = WAV_MAX_DATA_BYTES / 2;
        assert!(check_wav_size(most, 2).is_ok());
        assert!(matches!(
            check_wav_size(most + 1, 2),
            Err(Error::WavTooLarge)
        ));
        assert!(matches!(
            check_wav_size(u64::MAX, 4),
            Err(Error::WavTooLarge)
        ));
    }
}
