//! Full-file audio decoder built on `symphonia`.
//!
//! Phase 1 needed only synchronous, full-file decoding into interleaved `f32`
//! PCM in [-1.0, 1.0] — that's still the API contract for [`decode_file`] /
//! [`decode_bytes`] and is what every analysis crate uses.
//!
//! Phase 2 M22 added a streaming WAV reader ([`stream::WavStreamReader`])
//! alongside the buffered API for the constant-memory render path. The
//! buffered API is unchanged — callers that already use [`decode_file`] do
//! NOT need to migrate.

mod compat;
mod isom;
mod opus;
mod os_aac;
mod stream;

pub use stream::WavStreamReader;

use std::fs::File;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::OnceLock;
use std::time::Instant;

use symphonia::core::codecs::audio::well_known::CODEC_ID_OPUS;
use symphonia::core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia::core::io::{
    MediaSource, MediaSourceStream, MediaSourceStreamOptions, ReadOnlySource,
};
use symphonia::core::meta::MetadataOptions;

/// The file extensions the app imports on every platform, lower case and
/// without the dot.
///
/// [`supported_extensions`] is the list for the platform the app is running
/// on: this one plus [`OS_DECODER_EXTENSIONS`] where the system decodes them.
/// `batch_apply`'s folder filter reads that, and the window's file picker and
/// landing screen repeat it in TypeScript, which `tests/supported_extensions.rs`
/// holds equal. Every entry decodes a real fixture in that test. A format is
/// added here and in `Cargo.toml`'s symphonia features together.
///
/// `opus` is Opus in an Ogg file (RFC 7845), and so is an `ogg` file that
/// holds Opus rather than Vorbis: the container is found from the bytes.
///
/// Left out on purpose (#764): `m4a`, whose AAC only the operating system
/// decodes (see [`OS_DECODER_EXTENSIONS`]).
pub const SUPPORTED_EXTENSIONS: &[&str] = &["wav", "mp3", "flac", "ogg", "opus", "aif", "aiff"];

/// Container extensions whose audio is decoded by codec, not by extension:
/// M4A. ALAC (Apple Lossless) in it is decoded in the app on every platform
/// (#867); AAC in it only by the operating system's own decoder, on macOS
/// (AudioToolbox) and Windows (Media Foundation), because AAC decoders need a
/// patent licence the project does not hold (#764). It is offered on every
/// platform (#1120); an AAC file where the system has no decoder (Linux) is
/// refused with [`DecodeError::OsDecoderUnavailable`], naming AAC and the
/// platform.
pub const OS_DECODER_EXTENSIONS: &[&str] = &["m4a"];

/// Whether this platform has an operating-system decoder for the AAC in
/// [`OS_DECODER_EXTENSIONS`]: true on macOS and Windows.
pub const OS_DECODER_AVAILABLE: bool = os_aac::AVAILABLE;

/// The extensions the app imports on this platform: [`SUPPORTED_EXTENSIONS`]
/// and [`OS_DECODER_EXTENSIONS`], on every platform (#1120). Every platform
/// decodes ALAC in an M4A; whether AAC in one decodes is
/// [`OS_DECODER_AVAILABLE`], and where it does not the file is refused by name.
pub fn supported_extensions() -> Vec<&'static str> {
    let mut all = SUPPORTED_EXTENSIONS.to_vec();
    all.extend_from_slice(OS_DECODER_EXTENSIONS);
    all
}

/// Decoded PCM audio, always interleaved (`L, R, L, R, ...` for stereo).
#[derive(Debug, Clone)]
pub struct DecodedAudio {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
    pub channels: u16,
    /// Audio of the file that is not in `samples`, one sentence each for the
    /// person; empty when the whole file decoded.
    pub warnings: Vec<String>,
}

/// Errors returned by [`decode_file`] / [`decode_bytes`].
#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    /// Reading the file failed.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// The bytes are not audio the decoder can read, or are damaged.
    #[error("corrupt or unrecognised audio data")]
    Corrupt,

    /// The container opened, but its codec has no decoder here.
    #[error("unsupported codec")]
    UnsupportedCodec,

    /// The container has no audio track (a video-only file, for example).
    #[error("no audio track found in container")]
    NoAudioTrack,

    /// The operating system's own decoder (used for M4A/AAC on macOS and
    /// Windows) is missing or cannot be used, or the platform has none (AAC on
    /// Linux). The text is the whole message, written for the person, and says
    /// what to install or do instead.
    #[error("{0}")]
    OsDecoderUnavailable(String),

    /// The audio decodes to more than the caller's limit
    /// ([`decode_file_within`]). Decoding stops at the limit, so a small file
    /// that would decode to a huge one costs no more than the limit.
    #[error("the audio is longer than {limit} samples allows")]
    TooLong {
        /// The limit, in samples (frames times channels).
        limit: usize,
    },

    /// The decode was still running at the caller's deadline
    /// ([`decode_file_until`]). Checked between packets, so it ends a decode
    /// that keeps producing packets; it cannot stop one stuck inside a
    /// single packet.
    #[error("the audio took too long to decode")]
    TooSlow,

    /// The caller had no memory to spare for the decode to go on
    /// ([`decode_file_with_room`]): asked before the file is read and before
    /// the decoded audio grows, it answered no.
    #[error("there is no memory to spare for this decode right now")]
    NoRoom,

    /// The decode needs more memory than the caller has in all, so it can
    /// never be given room, however long it waits. [`decode_file_with_room`]
    /// itself reports [`DecodeError::NoRoom`]; a caller that knows its whole
    /// limit (the server's audio budget) tells the two apart.
    #[error("the audio needs more memory than there is for audio in all")]
    TooLarge,

    /// A format the decoder recognises by its bytes and does not open. The
    /// name is for the person: it is what to convert from.
    #[error(
        "{0} files are not supported yet. Convert the file to WAV, FLAC, MP3, Ogg Vorbis, Opus or AIFF and load that"
    )]
    UnsupportedFormat(&'static str),

    /// An Opus file whose channel layout is not mono or stereo (surround,
    /// ambisonics, or a layout this decoder does not know). The text says
    /// which, for the person.
    #[error(
        "this Opus file uses {0}, and only mono and stereo Opus is supported. Convert the file to WAV, FLAC, MP3, Ogg Vorbis or AIFF and load that"
    )]
    UnsupportedOpusLayout(String),
}

pub type Result<T> = std::result::Result<T, DecodeError>;

/// symphonia's codecs for the enabled features, and Opus (symphonia 0.6 has
/// no Opus codec; see [`opus`]).
fn codecs() -> &'static CodecRegistry {
    static REGISTRY: OnceLock<CodecRegistry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = CodecRegistry::new();
        symphonia::default::register_enabled_codecs(&mut registry);
        registry.register_audio_decoder::<opus::OpusPacketDecoder>();
        registry
    })
}

/// How every file is decoded. Gapless playback is off: symphonia 0.6 turns it
/// on by default and then trims the encoder delay and padding a container
/// declares (an MP3's LAME tag, an Ogg stream's granule positions), while 0.5
/// kept every decoded frame. Off, a file decodes to the frames it always did,
/// and Opus is trimmed by `opus.rs` and [`decode_inner`] (RFC 7845), as before.
fn decoder_options() -> AudioDecoderOptions {
    AudioDecoderOptions::default().gapless(false)
}

/// The container's first audio track whose codec is known, as symphonia 0.5's
/// "first track whose codec is not null" picked it.
fn first_audio_track(format: &dyn FormatReader) -> Option<(u32, &AudioCodecParameters)> {
    let track = format.first_track_known_codec(TrackType::Audio)?;
    let params = track.codec_params.as_ref()?.audio()?;
    Some((track.id, params))
}

/// Decode a full audio file from disk.
///
/// An M4A/MP4 file (by its bytes) holding ALAC is decoded in the app; one
/// holding AAC goes to the operating system's decoder on macOS and Windows,
/// and on other platforms is refused as [`DecodeError::OsDecoderUnavailable`],
/// naming AAC and the platform.
pub fn decode_file(path: &Path) -> Result<DecodedAudio> {
    decode_file_limited(path, &mut Bounds::samples(usize::MAX))
}

/// [`decode_file`], refusing with [`DecodeError::TooLong`] as soon as the
/// decoded samples (frames times channels) pass `max_samples`. For audio from
/// someone else: a file of a few kilobytes can decode to gigabytes (digital
/// silence compresses thousands to one), and this bounds what it costs.
///
/// The bound holds for every format the app decodes itself; an M4A handed to
/// the operating system's decoder (AAC on macOS and Windows) is decoded whole
/// first and then checked.
pub fn decode_file_within(path: &Path, max_samples: usize) -> Result<DecodedAudio> {
    decode_file_limited(path, &mut Bounds::samples(max_samples))
}

/// [`decode_file_within`], also refusing with [`DecodeError::TooSlow`] once
/// `deadline` passes, so a file that makes the decoder crawl or loop ends by
/// itself instead of holding its thread. Checked between packets; the
/// operating system's M4A decoder is not bounded by it.
pub fn decode_file_until(
    path: &Path,
    max_samples: usize,
    deadline: Instant,
) -> Result<DecodedAudio> {
    let mut bounds = Bounds::samples(max_samples);
    bounds.deadline = Some(deadline);
    decode_file_limited(path, &mut bounds)
}

/// [`decode_file_until`] (with `deadline` optional), also asking `room`
/// before the decode takes more memory: once with the file's length before
/// the file is read, then with the bytes the decode would hold (the file and
/// the decoded samples so far, as `f32`) before the decoded audio grows. An
/// answer of `false` stops the decode with [`DecodeError::NoRoom`]. For a
/// server whose decodes share one memory budget (`tools::audio_budget`).
/// The operating system's M4A decoder is not asked as it decodes: `room` is
/// asked for the file before it, and for the file and all its samples after.
pub fn decode_file_with_room(
    path: &Path,
    max_samples: usize,
    deadline: Option<Instant>,
    room: &mut dyn FnMut(u64) -> bool,
) -> Result<DecodedAudio> {
    decode_file_limited(
        path,
        &mut Bounds {
            max_samples,
            deadline,
            room: Some(room),
        },
    )
}

/// What may end a decode early: its length, its deadline, and the memory
/// its caller has for it.
struct Bounds<'a> {
    max_samples: usize,
    deadline: Option<Instant>,
    room: Option<&'a mut dyn FnMut(u64) -> bool>,
}

impl Bounds<'_> {
    /// Only a length.
    fn samples(max_samples: usize) -> Self {
        Self {
            max_samples,
            deadline: None,
            room: None,
        }
    }

    /// Whether the decode may hold `bytes`; [`DecodeError::NoRoom`] if not.
    fn take(&mut self, bytes: u64) -> Result<()> {
        match self.room.as_mut() {
            Some(room) => {
                if room(bytes) {
                    Ok(())
                } else {
                    Err(DecodeError::NoRoom)
                }
            }
            None => Ok(()),
        }
    }
}

fn decode_file_limited(path: &Path, bounds: &mut Bounds<'_>) -> Result<DecodedAudio> {
    // Only the first bytes are read before the decoder is chosen. An M4A is
    // handed to the system decoder by its path (the system decoders open
    // files, so that branch opens the path again and a pipe cannot be an
    // M4A); every other file keeps this handle and reads the rest from it, so
    // a path that can be read only once (a pipe) still works.
    let mut file = File::open(path)?;
    let mut bytes = Vec::new();
    (&mut file)
        .take(SNIFF_BYTES as u64)
        .read_to_end(&mut bytes)?;
    // The whole file is read into memory before it decodes.
    let file_bytes = file.metadata().map_or(0, |m| m.len());
    bounds.take(file_bytes)?;
    if let Some(decoded) = os_aac::decode_file_if_m4a(path, &bytes) {
        // The system decoder decodes whole and cannot be asked as it goes,
        // so its samples are asked for once it is done: a caller that holds
        // what it was granted then counts them, not only the file.
        return decoded.and_then(|d| {
            let d = within(d, bounds.max_samples)?;
            bounds.take(file_bytes + 4 * d.samples.len() as u64)?;
            Ok(d)
        });
    }
    file.read_to_end(&mut bytes)?;
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    decode_with_hint(bytes, hint, bounds)
}

fn within(decoded: DecodedAudio, limit: usize) -> Result<DecodedAudio> {
    if decoded.samples.len() > limit {
        Err(DecodeError::TooLong { limit })
    } else {
        Ok(decoded)
    }
}

/// Decode an in-memory audio buffer. Used by the corrupt-input property test
/// and by callers that already have bytes in hand.
pub fn decode_bytes(bytes: &[u8]) -> Result<DecodedAudio> {
    if let Some(decoded) = os_aac::decode_bytes_if_m4a(bytes) {
        return decoded;
    }
    // MediaSource requires Send+Sync+'static, so we own the buffer.
    decode_with_hint(
        bytes.to_vec(),
        Hint::new(),
        &mut Bounds::samples(usize::MAX),
    )
}

/// The sample rate of a file, read from its header alone.
///
/// A clip's `start_in_track`, `source_offset` and `length` are counted
/// in **its own source's** frames, not the project's (#234). Converting
/// between seconds and those fields therefore needs the source's rate,
/// and callers that only need the rate should not pay for a full decode
/// to learn it — `list_tracks` runs on every UI refresh and would decode
/// every clip on the timeline.
///
/// This reads the container's headers and stops. No packets are decoded.
/// (An M4A file on macOS or Windows is the exception: the system decoder is
/// asked for the rate it decodes at, which is the file decoded. Clips never
/// name an M4A source, because `load` makes a WAV of it.)
pub fn probe_sample_rate(path: &Path) -> Result<u32> {
    probe_layout(path).map(|layout| layout.sample_rate)
}

/// What a file's header says about its audio, before any of it is decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub sample_rate: u32,
    /// `None` where the header does not say (some formats learn it from the
    /// first packet).
    pub channels: Option<u16>,
}

/// The sample rate and, where the header says, the channel count of a file,
/// read as [`probe_sample_rate`] reads the rate: headers only, no packets
/// (an M4A on macOS or Windows, decoded by the system, is the exception).
/// For a caller that turns a length in seconds into a sample limit for
/// [`decode_file_within`].
pub fn probe_layout(path: &Path) -> Result<Layout> {
    // The file is opened once for symphonia: its first bytes decide the
    // decoder and name the format on failure, then go back in front of the
    // rest, so a path that can be read only once (a pipe) is read once. An
    // M4A is the exception: the system decoder is given the path, so that
    // branch opens it again.
    let mut file = File::open(path)?;
    let mut head = Vec::new();
    (&mut file)
        .take(SNIFF_BYTES as u64)
        .read_to_end(&mut head)?;
    if let Some(decoded) = os_aac::decode_file_if_m4a(path, &head) {
        return decoded.map(|d| Layout {
            sample_rate: d.sample_rate,
            channels: Some(d.channels),
        });
    }
    // symphonia's isomp4 reads the header of a file whose codec the app does
    // not decode (AAC is refused above; this is anything else), so say what a
    // decode says: only ALAC is in-app.
    if !os_aac::AVAILABLE && os_aac::is_m4a(&head) && !isom::is_alac(&mut file) {
        return Err(DecodeError::UnsupportedFormat("M4A and MP4"));
    }
    let source: Box<dyn MediaSource> = match file.seek(SeekFrom::Start(0)) {
        Ok(_) if !compat::read_forward_only(&head) => Box::new(file),
        Ok(_) => Box::new(ReadOnlySource::new(file)),
        Err(_) => Box::new(ReadOnlySource::new(Cursor::new(head.clone()).chain(file))),
    };
    probe_sample_rate_inner(path, source).map_err(|e| match e {
        DecodeError::Corrupt | DecodeError::UnsupportedCodec | DecodeError::NoAudioTrack => {
            name_unsupported(e, &head)
        }
        other => other,
    })
}

fn probe_sample_rate_inner(path: &Path, source: Box<dyn MediaSource>) -> Result<Layout> {
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mss = MediaSourceStream::new(source, MediaSourceStreamOptions::default());
    let format = symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(map_probe_err)?;

    let (_, params) = first_audio_track(format.as_ref()).ok_or(DecodeError::NoAudioTrack)?;
    let sample_rate = params.sample_rate.ok_or(DecodeError::NoAudioTrack)?;
    let channels = params
        .channels
        .as_ref()
        .and_then(|c| u16::try_from(c.count()).ok())
        .filter(|n| *n > 0);
    Ok(Layout {
        sample_rate,
        channels,
    })
}

fn decode_with_hint(bytes: Vec<u8>, hint: Hint, bounds: &mut Bounds<'_>) -> Result<DecodedAudio> {
    // Kept only to name the format if the decode fails.
    let head = bytes[..bytes.len().min(SNIFF_BYTES)].to_vec();
    decode_inner(bytes, hint, bounds).map_err(|e| name_unsupported(e, &head))
}

fn decode_inner(bytes: Vec<u8>, hint: Hint, bounds: &mut Bounds<'_>) -> Result<DecodedAudio> {
    let max_samples = bounds.max_samples;
    let deadline = bounds.deadline;
    // What the decode holds besides its samples: the file, read whole.
    let file_bytes = bytes.len() as u64;
    // An Ogg Opus file says how long each of its streams is in that stream's
    // last page (RFC 7845 §4.4).
    let mut opus_ends = opus::link_granules(&bytes).unwrap_or_default().into_iter();
    let source: Box<dyn MediaSource> = if compat::read_forward_only(&bytes) {
        Box::new(ReadOnlySource::new(Cursor::new(bytes)))
    } else {
        Box::new(Cursor::new(bytes))
    };
    let mss = MediaSourceStream::new(source, MediaSourceStreamOptions::default());

    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(map_probe_err)?;

    let mut link = Link::open(format.as_ref(), 0)?;
    // Streams after the first in a chained Ogg file, and packets that did not
    // decode, for the warnings.
    let mut links = 1_usize;
    let mut skipped = 0_usize;
    let mut warnings = Vec::new();
    let mut samples_out: Vec<f32> = Vec::new();
    let mut sample_rate: u32 = 0;
    let mut channels: u16 = 0;
    let mut have_spec = false;

    loop {
        if deadline.is_some_and(|d| Instant::now() >= d) {
            return Err(DecodeError::TooSlow);
        }
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            // The end of the stream.
            Ok(None) => break,
            // A file cut short in the middle of a packet: keep what decoded
            // before it, as symphonia 0.5 did (it signalled the end of every
            // stream this way, and 0.6 only a truncated one).
            Err(SymphoniaError::IoError(ref e))
                if e.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            // A chained Ogg file: another stream starts here (a recording of
            // several tracks, or two files joined end to end).
            Err(SymphoniaError::ResetRequired) => {
                link.trim(opus_ends.next(), &mut samples_out, channels);
                links += 1;
                match Link::open(format.as_ref(), samples_out.len()) {
                    Ok(next) => link = next,
                    Err(_) => {
                        warnings.push(chain_left_out(links));
                        break;
                    }
                }
                continue;
            }
            // What came before a later stream that cannot be read is kept.
            Err(_) if links > 1 => {
                warnings.push(chain_left_out(links));
                break;
            }
            Err(e) => return Err(map_runtime_err(e)),
        };

        if packet.track_id != link.track_id {
            continue;
        }

        match link.decoder.decode(&packet) {
            Ok(audio_buf) => {
                if !have_spec {
                    // First-packet spec is held for the entire decode; mid-stream
                    // changes surface as ResetRequired and we break out of the loop.
                    let spec = audio_buf.spec();
                    sample_rate = spec.rate();
                    channels = spec.channels().count() as u16;
                    have_spec = true;
                }
                // Audio of another rate or layout cannot be appended.
                let spec = audio_buf.spec();
                if spec.rate() != sample_rate || spec.channels().count() != usize::from(channels) {
                    warnings.push(chain_left_out(links));
                    break;
                }
                if !link.output.keep() {
                    continue;
                }
                // Planar -> interleaved and any native sample format -> f32
                // in one call, appended after what is already decoded.
                let start = samples_out.len();
                let end = start + audio_buf.samples_interleaved();
                if end > max_samples {
                    return Err(DecodeError::TooLong { limit: max_samples });
                }
                bounds.take(file_bytes + 4 * end as u64)?;
                samples_out.resize(end, 0.0);
                audio_buf.copy_to_slice_interleaved(&mut samples_out[start..]);
                link.output.shape(&mut samples_out[start..]);
            }
            // Per symphonia docs, decode errors on a single packet are
            // recoverable; skip the packet and continue. An Opus packet that
            // does not decode keeps its place as silence instead, so the
            // packets after it stay where the file put them. `block_dur` is
            // the packet's whole length: 0.6's `dur` leaves out any frames a
            // gapless decoder would trim, and 0.5's (gapless off) did not.
            Err(SymphoniaError::DecodeError(_)) => {
                if link.opus_head.is_none() {
                    skipped += 1;
                } else if channels > 0 {
                    let frames = (packet.block_dur().get() as usize).min(5_760);
                    let end = samples_out.len() + frames * channels as usize;
                    if end > max_samples {
                        return Err(DecodeError::TooLong { limit: max_samples });
                    }
                    bounds.take(file_bytes + 4 * end as u64)?;
                    samples_out.resize(end, 0.0);
                }
                continue;
            }
            Err(e) => return Err(map_runtime_err(e)),
        }
    }

    if sample_rate == 0 || channels == 0 {
        return Err(DecodeError::Corrupt);
    }

    link.trim(opus_ends.next(), &mut samples_out, channels);
    if skipped > 0 {
        warnings.push(format!(
            "{skipped} damaged packet(s) could not be decoded and were left out, so the audio \
             is shorter than the file says."
        ));
    }

    Ok(DecodedAudio {
        samples: samples_out,
        sample_rate,
        channels,
        warnings,
    })
}

/// The warning for a chained file whose stream number `link` was not added.
fn chain_left_out(link: usize) -> String {
    format!(
        "This file holds several recordings joined end to end. Number {link} and any after it \
         were left out: it could not be read, or its sample rate or channel count differs from \
         the first."
    )
}

/// What decodes one stream of a file: the whole of most files, one link of a
/// chained Ogg.
struct Link {
    track_id: u32,
    decoder: Box<dyn AudioDecoder>,
    output: compat::Output,
    opus_head: Option<opus::OpusHead>,
    /// Where its audio starts in the output.
    start: usize,
}

impl Link {
    fn open(format: &dyn FormatReader, start: usize) -> Result<Self> {
        let (track_id, codec_params) =
            first_audio_track(format).ok_or(DecodeError::NoAudioTrack)?;

        // Opus: say why a layout is refused, which the codec registry cannot.
        let opus_head = if codec_params.codec == CODEC_ID_OPUS {
            let extra = codec_params.extra_data.as_deref().unwrap_or_default();
            Some(opus::parse_head(extra)?)
        } else {
            None
        };

        let decoder = codecs()
            .make_audio_decoder(codec_params, &decoder_options())
            .map_err(|e| match e {
                SymphoniaError::Unsupported(_) => DecodeError::UnsupportedCodec,
                other => map_runtime_err(other),
            })?;

        Ok(Self {
            track_id,
            decoder,
            output: compat::Output::for_codec(codec_params.codec),
            opus_head,
            start,
        })
    }

    /// Cut an Opus stream's last packet to the length its last page states.
    fn trim(&mut self, granule: Option<u64>, samples: &mut Vec<f32>, channels: u16) {
        // Once: a later stream's granule must not cut this one.
        if let (Some(head), Some(granule)) = (self.opus_head.take(), granule) {
            let frames = granule.saturating_sub(u64::from(head.pre_skip));
            let keep = (frames as usize).saturating_mul(usize::from(channels));
            samples.truncate(self.start.saturating_add(keep));
        }
    }
}

/// How much of the start of a file is read to name a format the decoder does
/// not open. An Ogg stream's first page, with its `OpusHead`, is well inside.
pub(crate) const SNIFF_BYTES: usize = 4096;

/// A failed decode of a file whose bytes say it is M4A/MP4 becomes
/// [`DecodeError::UnsupportedFormat`], and of one that is Opus of a layout
/// that is not opened, [`DecodeError::UnsupportedOpusLayout`]; any other failure is returned as it
/// was. Only called on a failure, so a file that decodes is never renamed.
fn name_unsupported(e: DecodeError, head: &[u8]) -> DecodeError {
    if !matches!(
        e,
        DecodeError::Corrupt | DecodeError::UnsupportedCodec | DecodeError::NoAudioTrack
    ) {
        return e;
    }
    // ISO base media: a box size, then `ftyp` (M4A, MP4, MOV, 3GP). Only a
    // platform with no system decoder gets here for one of these.
    if os_aac::is_m4a(head) {
        return DecodeError::UnsupportedFormat("M4A and MP4");
    }
    // Ogg whose first packet is an Opus header, of a layout that is not opened
    // (surround, ambisonics): the container layer refuses those itself.
    if let Some(Err(layout @ DecodeError::UnsupportedOpusLayout(_))) = opus::head_in_ogg(head) {
        return layout;
    }
    e
}

// Errors during initial probe (header parse, codec lookup) collapse to
// `Corrupt` unless they are clearly an OS I/O issue or unsupported codec.
fn map_probe_err(e: SymphoniaError) -> DecodeError {
    match e {
        SymphoniaError::IoError(io) if io.kind() != std::io::ErrorKind::UnexpectedEof => {
            DecodeError::Io(io)
        }
        SymphoniaError::Unsupported(_) => DecodeError::UnsupportedCodec,
        _ => DecodeError::Corrupt,
    }
}

// Errors during the streaming decode loop. UnexpectedEof in the middle of a
// packet means the file was truncated, so it's `Corrupt`, not real I/O.
fn map_runtime_err(e: SymphoniaError) -> DecodeError {
    match e {
        SymphoniaError::IoError(io) if io.kind() == std::io::ErrorKind::UnexpectedEof => {
            DecodeError::Corrupt
        }
        SymphoniaError::IoError(io) => DecodeError::Io(io),
        SymphoniaError::Unsupported(_) => DecodeError::UnsupportedCodec,
        _ => DecodeError::Corrupt,
    }
}
