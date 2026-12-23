//! Offline rendering for edytlab: builds a render graph from a [`session::SessionState`] and renders it to WAV ([`render_state_to_wav`]), with WAV, AIFF, FLAC, MP3 and Ogg Opus encoders and tag writers alongside.
//!
//! There is no native playback. The app plays audio in the webview — WaveSurfer and `<audio>` elements reading rendered files over the asset protocol — so this crate opens no output device and links no audio backend (#388; `tests/no_native_output.rs` holds that).

pub mod admission;
pub mod aiff;
pub mod effect_chain;
pub mod encode;
pub mod graph;
pub mod metadata;
pub mod meter;
pub mod mixer;
pub mod ogg_opus;
pub mod open_sources;
pub mod render;

pub use aiff::write_aiff;
pub use encode::{
    write_flac, write_mp3, write_wav, write_wav_f32, WavChunkWriter, MP3_DEFAULT_KBPS,
};
pub use metadata::{read_flac_tags, tag_flac, tag_mp3, Chapter, Tags};
pub use ogg_opus::{write_ogg_opus, OPUS_DEFAULT_KBPS, OPUS_MAX_KBPS_PER_CHANNEL, OPUS_MIN_KBPS};
pub use render::render_warnings;

use std::path::Path;

use session::SessionState;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("session has no tracks")]
    NoTrack,
    #[error("track has no clips")]
    NoClip,
    #[error("a track sends to bus '{0}', which the session does not define")]
    UnknownBus(String),
    #[error("render range end is before start")]
    InvalidRange,
    #[error("unsupported channel map: source has {from} channels, render target has {to}")]
    UnsupportedChannelMap { from: u16, to: u16 },
    #[error("rubato resampler construction failed: {0}")]
    ResamplerInit(rubato::ResamplerConstructionError),
    #[error("rubato resampler process failed: {0}")]
    ResamplerProcess(rubato::ResampleError),
    #[error("resampler buffers have the wrong shape: {0}")]
    ResamplerBuffer(rubato::audioadapter_buffers::SizeError),
    #[error("decode error: {0}")]
    Decode(#[from] audio_decoder::DecodeError),
    #[error("wav writer error: {0}")]
    Wav(#[from] hound::Error),
    #[error("encoder error: {0}")]
    Encode(String),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    /// The [`meter::RenderMeter`] in scope refused the render; the text is
    /// its sentence.
    #[error("{0}")]
    OverBudget(String),
    /// The server's audio budget had no room for the render's buffers
    /// ([`admission`]); never on the desktop.
    #[error("the server is short of memory for audio right now; try again in a minute")]
    NoRoom,
    /// The render needs more memory than the server's whole audio budget,
    /// so no wait makes room for it ([`admission`], #1309).
    #[error(
        "this needs more memory for audio than this server has in all, so it cannot be done \
         here; try a shorter track or a lower sample rate"
    )]
    TooLarge,
    /// More clips play at once from audio files that can only be read from
    /// their start than one render may hold open
    /// ([`open_sources::refuse_unseekable_past_budget`]); never on the
    /// desktop.
    #[error(
        "more than {max} clips play at once from audio files that can only be read from \
         their start; {}",
        open_sources::IMPORT_AGAIN
    )]
    TooManySources { max: usize },
}

pub type Result<T> = std::result::Result<T, Error>;

/// Inclusive-start, exclusive-end range on the project mixdown timeline,
/// measured in frames at the project's sample rate.
#[derive(Debug, Clone, Copy)]
pub struct TimeRange {
    pub start_frame: u64,
    pub end_frame: u64,
}

#[derive(Debug, Clone)]
pub struct RenderReport {
    pub frames_written: u64,
    pub sample_rate: u32,
    pub channels: u16,
    pub peak_dbfs: f32,
    /// Things the render did that its caller should hear about, one
    /// sentence each; empty when there is nothing to say.
    ///
    /// Today that is one thing: a stored effect the renderer cannot run
    /// (a kind that is not streamable yet, or one that does not exist) is
    /// left out of its chain, and the render succeeds without it (#520).
    /// Each such entry gets a warning naming the chain it is in (a track
    /// by index and name, a bus, or the master), its position in that
    /// chain and its kind. The same list is available without rendering
    /// from [`render_warnings`].
    pub warnings: Vec<String>,
}

/// Completion of a controlled range render. Cancellation is not a render
/// failure and carries no report for a partial output.
#[derive(Debug)]
pub enum RenderOutcome {
    Complete(RenderReport),
    Cancelled,
}

/// Render `state` to a 16-bit PCM WAV at `out`. Always uses the source
/// sample rate and channel count.
pub fn render_state_to_wav(
    state: &SessionState,
    out: &Path,
    range: Option<TimeRange>,
) -> Result<RenderReport> {
    let charge = meter::Charge::take(state, range)?;
    let report = render::render(state, out, range);
    charge.settle(report.is_ok());
    report
}

/// Render a range to 16-bit PCM WAV, checking `cancel` before setup,
/// before each existing prefix-discard and output block, and after the
/// final block. Blocks contain at most one second of project frames;
/// setup and an in-progress block are not interrupted.
///
/// A pre-cancelled call leaves `out` untouched. Later cancellation may
/// leave a partial WAV at `out`; the caller owns its cleanup and must
/// publish the file only after [`RenderOutcome::Complete`]. A callback
/// that always returns false preserves the legacy range render's bytes
/// and report. Whole renders retain their existing byte-copy fast path
/// through [`render_state_to_wav`].
pub fn render_state_range_to_wav_cancellable(
    state: &SessionState,
    out: &Path,
    range: TimeRange,
    cancel: &dyn Fn() -> bool,
) -> Result<RenderOutcome> {
    let charge = meter::Charge::take(state, Some(range))?;
    let outcome = render::render_range_cancellable(state, out, range, cancel);
    charge.settle(matches!(outcome, Ok(RenderOutcome::Complete(_))));
    outcome
}
