//! Streaming WAV reader for the M22 constant-memory multi-track render path.
//!
//! ### Why a separate streaming reader (and not symphonia)?
//!
//! [`decode_file`](crate::decode_file) decodes the entire file into a single
//! `Vec<f32>` up-front. That's fine for analysis tools and for short clips,
//! but the multi-track mixdown in `audio-engine::render` needs to keep peak
//! memory bounded regardless of session length and track count. Streaming
//! the source frame-by-frame (or chunk-by-chunk) sidesteps the full-decode
//! allocation entirely.
//!
//! Symphonia *does* support packet-by-packet decoding, but the WAV path in
//! particular is just raw interleaved PCM — `hound` parses the header here and
//! the samples are read in blocks (#1237), which is simpler and produces float values that are bit-exact equal to symphonia's i16 →
//! f32 conversion (`s as f32 / 32_768.0` for 16-bit PCM, the only format the
//! current Phase-1/Phase-2 pipeline produces). Producing the same float
//! values is load-bearing for the M22 byte-identity acceptance criterion: a
//! session rendered today (M21 buffered mixer) must produce a byte-equal
//! output WAV after M22 (streaming mixer).
//!
//! ### Scope and limits
//!
//! This is a WAV-only reader. The buffered [`decode_file`](crate::decode_file)
//! path still handles MP3/FLAC for analysis crates that need them; the M22
//! render graph only ever points at WAV sources (rendered intermediate
//! files, on-disk session assets after import) so there is no need to push
//! streaming through the symphonia pipeline yet.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use hound::{SampleFormat, WavReader};

use crate::DecodeError;

/// Streaming, constant-memory reader over a WAV file.
///
/// Created via [`WavStreamReader::open`]. Reads PCM frames in caller-sized
/// batches via [`WavStreamReader::read_frames`] and surfaces sample-rate /
/// channel / total-frame metadata up front so callers can plan output sizing
/// without buffering the full source.
pub struct WavStreamReader {
    /// The file, positioned in the data chunk. Hound parses the header and
    /// hands this back (`WavReader::into_inner`); samples are read here in
    /// blocks rather than through hound's per-sample iterator, which took
    /// 6 s for a one-hour stereo file (#1237).
    reader: BufReader<File>,
    /// Bytes each sample occupies in the data chunk (24-bit audio may be
    /// stored in 3 or 4).
    bytes_per_sample: u16,
    /// Interleaved samples in the data chunk, and how many have been
    /// consumed, as hound counts them.
    num_samples: u64,
    samples_read: u64,
    /// Byte offset of the first sample, for [`seek_frame`](Self::seek_frame).
    data_start: Option<u64>,
    /// Scratch for one block of raw sample bytes.
    scratch: Vec<u8>,
    sample_rate: u32,
    channels: u16,
    bits_per_sample: u16,
    sample_format: SampleFormat,
    total_frames: u64,
    seekable: bool,
    /// Frames already returned by [`read_frames`]; bounds [`frames_remaining`].
    frames_read: u64,
}

/// Byte stride for the sample formats whose hound seeks are supported.
fn packed_sample_bytes(spec: hound::WavSpec) -> Option<u64> {
    match (spec.sample_format, spec.bits_per_sample) {
        (SampleFormat::Int, 8) => Some(1),
        (SampleFormat::Int, 16) => Some(2),
        (SampleFormat::Int, 24) => Some(3),
        (SampleFormat::Int, 32) | (SampleFormat::Float, 32) => Some(4),
        _ => None,
    }
}

/// Check the data chunk against both hound's sample count and the file extent.
/// The reader starts immediately after the data chunk length field.
fn checked_data_extent(
    reader: &mut BufReader<File>,
    samples: u32,
    bytes_per_sample: u64,
    file_length: u64,
) -> Option<u64> {
    let data_start = reader.stream_position().ok()?;
    reader
        .seek(SeekFrom::Start(data_start.checked_sub(4)?))
        .ok()?;
    let mut length = [0_u8; 4];
    reader.read_exact(&mut length).ok()?;
    let data_length = u64::from(u32::from_le_bytes(length));
    if u64::from(samples).checked_mul(bytes_per_sample)? != data_length
        || data_start.checked_add(data_length)? > file_length
    {
        return None;
    }
    Some(data_start)
}

/// Validate the container stride independently of hound's sample count.
fn check_block_alignment(
    reader: &mut BufReader<File>,
    spec: hound::WavSpec,
    bytes_per_sample: u64,
    data_start: u64,
) -> Option<()> {
    reader.seek(SeekFrom::Start(12)).ok()?;
    let expected_alignment = bytes_per_sample.checked_mul(u64::from(spec.channels))?;
    loop {
        let position = reader.stream_position().ok()?;
        if position.checked_add(8)? > data_start {
            return None;
        }
        let mut header = [0_u8; 8];
        reader.read_exact(&mut header).ok()?;
        let size = u64::from(u32::from_le_bytes(header[4..].try_into().ok()?));
        if &header[..4] == b"fmt " {
            return check_format_alignment(reader, size, expected_alignment);
        }
        let next = position
            .checked_add(8)?
            .checked_add(size)?
            .checked_add(size % 2)?;
        if next > data_start {
            return None;
        }
        reader.seek(SeekFrom::Start(next)).ok()?;
    }
}

fn check_format_alignment(
    reader: &mut BufReader<File>,
    size: u64,
    expected_alignment: u64,
) -> Option<()> {
    if size < 16 {
        return None;
    }
    let mut format = [0_u8; 16];
    reader.read_exact(&mut format).ok()?;
    let alignment = u64::from(u16::from_le_bytes([format[12], format[13]]));
    if alignment != expected_alignment {
        return None;
    }
    Some(())
}

impl WavStreamReader {
    /// Open `path` and parse the WAV header. Does not read any samples.
    pub fn open(path: &Path) -> Result<Self, DecodeError> {
        let file = File::open(path)?;
        let inner = WavReader::new(Tap::new(BufReader::with_capacity(READ_BUFFER, file)))
            .map_err(map_hound_err)?;
        Ok(Self::from_header(inner, None))
    }

    /// Take the parsed header and the reader, positioned at the first
    /// sample, out of hound.
    fn from_header(inner: WavReader<Tap<BufReader<File>>>, data_start: Option<u64>) -> Self {
        let spec = inner.spec();
        let num_samples = u64::from(inner.len());
        let total_frames = u64::from(inner.duration());
        let tap = inner.into_inner();
        // Hound reads the data chunk's length last, just before the first
        // sample, and has checked that it is `num_samples` whole samples.
        let data_len = u64::from(u32::from_le_bytes(tap.last));
        let bytes_per_sample = match data_len.checked_div(num_samples) {
            Some(n) if n > 0 => u16::try_from(n).unwrap_or(u16::MAX),
            _ => spec.bits_per_sample.div_ceil(8),
        };
        Self {
            reader: tap.inner,
            bytes_per_sample,
            num_samples,
            samples_read: 0,
            data_start,
            scratch: Vec::new(),
            sample_rate: spec.sample_rate,
            channels: spec.channels,
            bits_per_sample: spec.bits_per_sample,
            sample_format: spec.sample_format,
            total_frames,
            seekable: data_start.is_some(),
            frames_read: 0,
        }
    }

    /// Open a regular, complete, packed PCM WAV for direct frame seeks.
    ///
    /// Hound's seek uses `bits_per_sample / 8`, not the WAV container's
    /// block alignment. In particular it cannot seek 24 valid bits stored
    /// in four bytes. Probe the same file handle and fall back to `open`
    /// for any layout or file whose seek safety cannot be established.
    pub fn open_seekable(path: &Path) -> Option<Self> {
        // Do not consume a FIFO producer just to check eligibility. This
        // path check is point-in-time: a concurrent replacement between it
        // and File::open can still change the kind of file being opened.
        if !std::fs::metadata(path).ok()?.is_file() {
            return None;
        }
        let file = File::open(path).ok()?;
        let metadata = file.metadata().ok()?;
        if !metadata.is_file() {
            return None;
        }
        let mut reader = BufReader::new(file);
        let (spec, samples) = {
            let probe = WavReader::new(&mut reader).ok()?;
            (probe.spec(), probe.len())
        };
        let bytes_per_sample = packed_sample_bytes(spec)?;
        let data_start =
            checked_data_extent(&mut reader, samples, bytes_per_sample, metadata.len())?;
        check_block_alignment(&mut reader, spec, bytes_per_sample, data_start)?;
        reader.rewind().ok()?;
        let inner = WavReader::new(Tap::new(reader)).ok()?;
        Some(Self::from_header(inner, Some(data_start)))
    }

    /// Seek an `open_seekable` reader to a frame at or before its end.
    ///
    /// Readers made by [`Self::open`] reject this operation; only
    /// [`Self::open_seekable`] validates hound's byte stride.
    pub fn seek_frame(&mut self, frame: u64) -> Result<(), DecodeError> {
        if !self.seekable
            || frame > self.total_frames
            || frame
                .checked_mul(u64::from(self.channels))
                .is_none_or(|n| n > u64::from(u32::MAX))
        {
            return Err(DecodeError::Corrupt);
        }
        let data_start = self.data_start.ok_or(DecodeError::Corrupt)?;
        let sample = frame * u64::from(self.channels);
        self.reader.seek(SeekFrom::Start(
            data_start + sample * u64::from(self.bytes_per_sample),
        ))?;
        self.samples_read = sample;
        self.frames_read = frame;
        Ok(())
    }

    /// Sample rate in Hz from the WAV header.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Number of interleaved samples in each frame.
    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// Total frame count from the WAV header. Each frame contains
    /// [`channels`](Self::channels) samples.
    pub fn total_frames(&self) -> u64 {
        self.total_frames
    }

    /// Frames not yet returned by [`read_frames`].
    pub fn frames_remaining(&self) -> u64 {
        self.total_frames.saturating_sub(self.frames_read)
    }

    /// Skip up to `frames` frames forward without returning them.
    ///
    /// Drains the existing iterator, including malformed and unusual WAV
    /// layouts for which direct seeking could change decoding behaviour.
    /// This stays O(1) memory regardless of how far we skip.
    pub fn skip_frames(&mut self, frames: u64) -> Result<(), DecodeError> {
        let available = self.frames_remaining();
        let to_skip = frames.min(available);
        let total_samples = to_skip
            .checked_mul(self.channels as u64)
            .ok_or(DecodeError::Corrupt)?;
        let layout = Layout::of(self.sample_format, self.bits_per_sample)?;
        let mut remaining = total_samples;
        while remaining > 0 {
            let want = remaining.min(BLOCK_SAMPLES as u64) as usize;
            let got = self.read_block(layout, want)?;
            if got == 0 {
                break;
            }
            remaining -= got as u64;
        }
        let frames_actually_skipped = (total_samples - remaining) / self.channels as u64;
        self.frames_read += frames_actually_skipped;
        Ok(())
    }

    /// Read up to `dst.len() / channels` frames into `dst` as interleaved
    /// `f32` PCM in `[-1.0, 1.0]`. Returns the number of FRAMES (not samples)
    /// written. A return of `0` means EOF — the entire source has been
    /// drained.
    ///
    /// `dst.len()` MUST be a multiple of `channels()`; otherwise the call
    /// returns [`DecodeError::Corrupt`] (unaligned destination buffer).
    ///
    /// The conversion from native sample format to `f32` matches symphonia's
    /// (`s as f32 / 32_768.0` for 16-bit PCM, `s as f32 / 2^31` for 32-bit,
    /// etc.) so values produced here are bit-equal to the buffered
    /// [`decode_file`](crate::decode_file) path. That equality is what lets
    /// the M22 streaming render preserve byte-identical output relative to
    /// the M21 buffered render.
    pub fn read_frames(&mut self, dst: &mut [f32]) -> Result<usize, DecodeError> {
        let chans = self.channels as usize;
        if chans == 0 {
            return Err(DecodeError::Corrupt);
        }
        if !dst.len().is_multiple_of(chans) {
            return Err(DecodeError::Corrupt);
        }
        let want_frames = dst.len() / chans;
        if want_frames == 0 {
            return Ok(0);
        }
        let want_samples = want_frames * chans;
        let dst = &mut dst[..want_samples];
        let layout = Layout::of(self.sample_format, self.bits_per_sample)?;
        let mut written_samples = 0;
        while written_samples < want_samples {
            let want = (want_samples - written_samples).min(BLOCK_SAMPLES);
            let got = self.read_block(layout, want)?;
            if got == 0 {
                break;
            }
            layout.convert(
                &self.scratch[..got * usize::from(self.bytes_per_sample)],
                &mut dst[written_samples..written_samples + got],
            );
            written_samples += got;
        }

        // Partial trailing frame would mean the source was truncated mid-
        // frame; surface that as Corrupt so callers don't accidentally
        // operate on a misaligned tail.
        if !written_samples.is_multiple_of(chans) {
            return Err(DecodeError::Corrupt);
        }
        let frames = written_samples / chans;
        self.frames_read += frames as u64;
        Ok(frames)
    }

    /// Read up to `want` raw samples into `scratch`, as hound's iterator
    /// would: nothing past the data chunk, an error for a layout hound
    /// cannot read as the type `layout` names, and an I/O error (and no
    /// samples) for a file cut short.
    fn read_block(&mut self, layout: Layout, want: usize) -> Result<usize, DecodeError> {
        let n = want.min((self.num_samples - self.samples_read) as usize);
        if n == 0 {
            return Ok(0);
        }
        layout.check(self.bytes_per_sample)?;
        let bytes = n * usize::from(self.bytes_per_sample);
        self.scratch.resize(bytes, 0);
        // Hound counts a sample as read before it reads its bytes.
        self.samples_read += n as u64;
        self.reader
            .read_exact(&mut self.scratch[..bytes])
            .map_err(|e| match e.kind() {
                // The error hound gave for a file cut short.
                std::io::ErrorKind::UnexpectedEof => {
                    std::io::Error::other("Failed to read enough bytes.")
                }
                _ => e,
            })?;
        Ok(n)
    }
}

/// Bytes read from the file at a time when the caller's own buffer is
/// smaller; reads of this size or larger skip the `BufReader`'s copy.
const READ_BUFFER: usize = 1 << 16;
/// Most samples decoded per block (256 KiB of scratch at 4 bytes a sample).
const BLOCK_SAMPLES: usize = 1 << 16;

/// Passes reads through and keeps the last four bytes, which after hound's
/// header parse are the data chunk's length.
struct Tap<R> {
    inner: R,
    last: [u8; 4],
}

impl<R> Tap<R> {
    fn new(inner: R) -> Self {
        Tap {
            inner,
            last: [0; 4],
        }
    }
}

impl<R: Read> Read for Tap<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        for &b in &buf[..n] {
            self.last = [self.last[1], self.last[2], self.last[3], b];
        }
        Ok(n)
    }
}

/// The sample type hound is asked for, by format and bit depth, exactly as
/// the iterator-based reader chose it: `i16` for 8- and 16-bit PCM, `i32`
/// for 24- and 32-bit, `f32` for float.
#[derive(Clone, Copy)]
enum Layout {
    I8,
    I16,
    I24,
    I32,
    F32,
}

impl Layout {
    fn of(format: SampleFormat, bits: u16) -> Result<Self, DecodeError> {
        Ok(match (format, bits) {
            (SampleFormat::Int, 8) => Layout::I8,
            (SampleFormat::Int, 16) => Layout::I16,
            (SampleFormat::Int, 24) => Layout::I24,
            (SampleFormat::Int, 32) => Layout::I32,
            (SampleFormat::Int, other) => return Err(unsupported_bits(other)),
            (SampleFormat::Float, _) => Layout::F32,
        })
    }

    /// The error hound's `Sample::read` gives for this byte width, if any.
    fn check(self, bytes: u16) -> Result<(), DecodeError> {
        let (ok, widest) = match self {
            Layout::I8 => (bytes == 1, 2),
            Layout::I16 => (bytes == 2, 2),
            Layout::I24 => (bytes == 3 || bytes == 4, 4),
            Layout::I32 => (bytes == 4, 4),
            Layout::F32 => (bytes == 4, 4),
        };
        match (ok, bytes > widest) {
            (true, _) => Ok(()),
            (false, true) => Err(map_hound_err(hound::Error::TooWide)),
            (false, false) => Err(map_hound_err(hound::Error::Unsupported)),
        }
    }

    /// Convert raw little-endian samples to `f32` with the arithmetic the
    /// buffered decoder uses, so the two stay bit-equal.
    fn convert(self, raw: &[u8], dst: &mut [f32]) {
        let width = raw.len() / dst.len();
        match (self, width) {
            (Layout::I8, _) => {
                for (d, &b) in dst.iter_mut().zip(raw) {
                    // Unsigned on disk; hound centres it on zero.
                    let s = (b as i16 - 128) as i8;
                    *d = s as f32 / 128.0;
                }
            }
            (Layout::I16, _) => {
                for (d, c) in dst.iter_mut().zip(raw.chunks_exact(2)) {
                    *d = i16::from_le_bytes([c[0], c[1]]) as f32 / 32_768.0;
                }
            }
            (Layout::I24, 3) => {
                let denom = (1i32 << 23) as f32;
                for (d, c) in dst.iter_mut().zip(raw.chunks_exact(3)) {
                    // Sign-extend from bit 23.
                    let s = i32::from_le_bytes([0, c[0], c[1], c[2]]) >> 8;
                    *d = s as f32 / denom;
                }
            }
            (Layout::I24, _) => {
                let denom = (1i32 << 23) as f32;
                for (d, c) in dst.iter_mut().zip(raw.chunks_exact(4)) {
                    // The low three bytes, sign-extended; the fourth is padding.
                    let s = i32::from_le_bytes([0, c[0], c[1], c[2]]) >> 8;
                    *d = s as f32 / denom;
                }
            }
            (Layout::I32, _) => {
                let denom = (1i64 << 31) as f32;
                for (d, c) in dst.iter_mut().zip(raw.chunks_exact(4)) {
                    *d = i32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f32 / denom;
                }
            }
            (Layout::F32, _) => {
                for (d, c) in dst.iter_mut().zip(raw.chunks_exact(4)) {
                    *d = f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                }
            }
        }
    }
}

fn map_hound_err(e: hound::Error) -> DecodeError {
    match e {
        hound::Error::IoError(io) => DecodeError::Io(io),
        hound::Error::FormatError(_)
        | hound::Error::TooWide
        | hound::Error::UnfinishedSample
        | hound::Error::InvalidSampleFormat => DecodeError::Corrupt,
        hound::Error::Unsupported => DecodeError::UnsupportedCodec,
    }
}

fn unsupported_bits(_bits: u16) -> DecodeError {
    DecodeError::UnsupportedCodec
}
