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
    /// Bytes each sample occupies in the data chunk: its container, which
    /// may be wider than its valid bits (24 valid bits stored in 4 bytes).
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
    sample_format: SampleFormat,
    total_frames: u64,
    seekable: bool,
    /// Frames already returned by [`read_frames`]; bounds [`frames_remaining`].
    frames_read: u64,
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

/// The bytes one sample's container takes, read from the `fmt ` chunk
/// hound and the buffered decoder both read (the last before the samples),
/// when the chunk is consistent: its block alignment is exactly one
/// container per channel, the container (`wBitsPerSample`) is a whole
/// number of bytes, and no narrower than the valid bits. A file that breaks
/// this is read differently by the buffered decoder, which sizes a sample
/// by `wBitsPerSample`, than by a reader that steps by the block alignment,
/// so the stream reader does not read it at all; a real 24-bit file in
/// 4-byte samples says 32 bits there and passes.
fn container_bytes(
    reader: &mut BufReader<File>,
    spec: hound::WavSpec,
    data_start: u64,
) -> Option<u16> {
    let (channels, alignment, bits) = last_format(reader, data_start)?;
    if bits == 0 || bits % 8 != 0 || channels != spec.channels {
        return None;
    }
    let bytes = bits / 8;
    if channels.checked_mul(bytes)? != alignment || bits < spec.bits_per_sample {
        return None;
    }
    Some(bytes)
}

/// The channel count, block alignment and `wBitsPerSample` of the last
/// `fmt ` chunk before the samples at `data_start`, walking the chunks as
/// hound does (a chunk's length, no pad byte), so it is the chunk hound
/// took. `None` unless the walk lands exactly on the `data` chunk hound
/// stopped at.
fn last_format(reader: &mut BufReader<File>, data_start: u64) -> Option<(u16, u16, u16)> {
    reader.seek(SeekFrom::Start(12)).ok()?;
    let mut found = None;
    loop {
        let position = reader.stream_position().ok()?;
        let body = position.checked_add(8)?;
        if body > data_start {
            return None;
        }
        let mut header = [0_u8; 8];
        reader.read_exact(&mut header).ok()?;
        if body == data_start {
            return (&header[..4] == b"data").then_some(found?);
        }
        let size = u64::from(u32::from_le_bytes(header[4..].try_into().ok()?));
        if &header[..4] == b"fmt " {
            if size < 16 {
                return None;
            }
            let mut format = [0_u8; 16];
            reader.read_exact(&mut format).ok()?;
            let field = |at: usize| u16::from_le_bytes([format[at], format[at + 1]]);
            found = Some((field(2), field(12), field(14)));
        }
        let next = body.checked_add(size)?;
        if next > data_start {
            return None;
        }
        reader.seek(SeekFrom::Start(next)).ok()?;
    }
}

impl WavStreamReader {
    /// Open `path` and parse the WAV header. Does not read any samples.
    ///
    /// A regular file whose `fmt ` chunk is inconsistent (block alignment
    /// not one whole container per channel) is refused as
    /// [`DecodeError::Corrupt`]: the buffered decoder would read other
    /// samples from it than this reader, so a caller transcodes it from the
    /// decoder instead, and what plays is what was analysed.
    pub fn open(path: &Path) -> Result<Self, DecodeError> {
        let file = File::open(path)?;
        let regular = file.metadata()?.is_file();
        let mut reader = BufReader::with_capacity(READ_BUFFER, file);
        // A regular file's `fmt ` chunk must be one the buffered decoder
        // reads the same way ([`container_bytes`]); a FIFO is read once, as
        // it comes, and cannot be looked at first.
        if regular {
            let spec = WavReader::new(&mut reader).map_err(map_hound_err)?.spec();
            let data_start = reader.stream_position()?;
            container_bytes(&mut reader, spec, data_start).ok_or(DecodeError::Corrupt)?;
            reader.rewind()?;
        }
        let inner = WavReader::new(Tap::new(reader)).map_err(map_hound_err)?;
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
            sample_format: spec.sample_format,
            total_frames,
            seekable: data_start.is_some(),
            frames_read: 0,
        }
    }

    /// Open a regular, complete PCM WAV for direct frame seeks.
    ///
    /// Seeks step by the container (the block alignment's share of a
    /// channel), which may be wider than the valid bits: 24 valid bits in
    /// four bytes seek like 32-bit samples. Probe the same file handle and
    /// fall back to `open` for any layout or file whose seek safety cannot
    /// be established.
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
        // The container is the block alignment's share of one channel;
        // hound counted `samples` in containers of the same width.
        let data_start = reader.stream_position().ok()?;
        let bytes_per_sample = container_bytes(&mut reader, spec, data_start)?;
        Layout::of(spec.sample_format, bytes_per_sample).ok()?;
        let bytes_per_sample = u64::from(bytes_per_sample);
        reader.seek(SeekFrom::Start(data_start)).ok()?;
        let data_start =
            checked_data_extent(&mut reader, samples, bytes_per_sample, metadata.len())?;
        reader.rewind().ok()?;
        let inner = WavReader::new(Tap::new(reader)).ok()?;
        Some(Self::from_header(inner, Some(data_start)))
    }

    /// Whether [`Self::seek_frame`] works on this reader: it was made by
    /// [`Self::open_seekable`].
    pub fn is_seekable(&self) -> bool {
        self.seekable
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
        // A layout the reader cannot convert is refused on a skip as on a
        // read.
        Layout::of(self.sample_format, self.bytes_per_sample)?;
        let mut remaining = total_samples;
        while remaining > 0 {
            let want = remaining.min(BLOCK_SAMPLES as u64) as usize;
            let got = self.read_block(want)?;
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
        let layout = Layout::of(self.sample_format, self.bytes_per_sample)?;
        let mut written_samples = 0;
        while written_samples < want_samples {
            let want = (want_samples - written_samples).min(BLOCK_SAMPLES);
            let got = self.read_block(want)?;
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
    /// would: nothing past the data chunk, and an I/O error (and no
    /// samples) for a file cut short. `layout` was checked against the
    /// container width when the caller made it.
    fn read_block(&mut self, want: usize) -> Result<usize, DecodeError> {
        let n = want.min((self.num_samples - self.samples_read) as usize);
        if n == 0 {
            return Ok(0);
        }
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

/// How one sample's container is read, by format and container width.
///
/// Valid bits narrower than the container sit at its top (the WAV format's
/// rule for `WAVE_FORMAT_EXTENSIBLE`: "the valid bits (the actual PCM
/// data) are left-aligned within the container. The unused bits in the
/// least-significant portion of the container should be set to zero"), so
/// an integer sample is the whole container read as a signed integer of
/// its width: 24 valid bits in four bytes read as 32-bit, 20 in three as
/// 24-bit, 12 in two as 16-bit. That is how the buffered decoder
/// (symphonia) reads them too, so the two stay bit-equal.
#[derive(Clone, Copy)]
enum Layout {
    I8,
    I16,
    I24,
    I32,
    F32,
}

impl Layout {
    fn of(format: SampleFormat, container_bytes: u16) -> Result<Self, DecodeError> {
        Ok(match (format, container_bytes) {
            (SampleFormat::Int, 1) => Layout::I8,
            (SampleFormat::Int, 2) => Layout::I16,
            (SampleFormat::Int, 3) => Layout::I24,
            (SampleFormat::Int, 4) => Layout::I32,
            (SampleFormat::Float, 4) => Layout::F32,
            (_, n) if n > 4 => return Err(map_hound_err(hound::Error::TooWide)),
            _ => return Err(map_hound_err(hound::Error::Unsupported)),
        })
    }

    /// Convert raw little-endian samples to `f32` with the arithmetic the
    /// buffered decoder uses, so the two stay bit-equal.
    fn convert(self, raw: &[u8], dst: &mut [f32]) {
        match self {
            Layout::I8 => {
                for (d, &b) in dst.iter_mut().zip(raw) {
                    // Unsigned on disk; hound centres it on zero.
                    let s = (b as i16 - 128) as i8;
                    *d = s as f32 / 128.0;
                }
            }
            Layout::I16 => {
                for (d, c) in dst.iter_mut().zip(raw.chunks_exact(2)) {
                    *d = i16::from_le_bytes([c[0], c[1]]) as f32 / 32_768.0;
                }
            }
            Layout::I24 => {
                let denom = (1i32 << 23) as f32;
                for (d, c) in dst.iter_mut().zip(raw.chunks_exact(3)) {
                    // Sign-extend from bit 23.
                    let s = i32::from_le_bytes([0, c[0], c[1], c[2]]) >> 8;
                    *d = s as f32 / denom;
                }
            }
            Layout::I32 => {
                let denom = (1i64 << 31) as f32;
                for (d, c) in dst.iter_mut().zip(raw.chunks_exact(4)) {
                    *d = i32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f32 / denom;
                }
            }
            Layout::F32 => {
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
