//! A hook a server sets so that a render asks for its working memory before
//! it opens its sources.
//!
//! A streaming render keeps buffers for every contributing clip at once (a
//! second of audio, twice, plus a reader), so its memory grows with the clip
//! count, not with the track's length: a track split thousands of times can
//! ask for more than the machine has. The engine knows the estimate; the
//! server's shared audio budget (`tools::audio_budget`) knows whether it
//! fits. With no hook set (the desktop) every render is admitted.

use std::any::Any;
use std::sync::OnceLock;

/// Answers whether a render may hold `bytes`: a token to keep for the
/// render's length, or `None` to refuse it.
pub type Admit = fn(bytes: u64) -> Option<Box<dyn Any + Send>>;

static ADMIT: OnceLock<Admit> = OnceLock::new();

/// Sets the process's hook; `false` if one was already set (the first stays).
pub fn set(admit: Admit) -> bool {
    ADMIT.set(admit).is_ok()
}

/// The hook's answer for `bytes`: `Some` token (a unit one with no hook set)
/// or `None` when refused.
pub(crate) fn admit(bytes: u64) -> Option<Box<dyn Any + Send>> {
    match ADMIT.get() {
        Some(admit) => admit(bytes),
        None => Some(Box::new(())),
    }
}

/// A source reader's buffers (its file buffer and its block of samples), as
/// a streaming render keeps one per contributing clip.
const READER_BYTES: u64 = 256 * 1024;

/// What a streaming render's readers hold for `contributing` clips, asked
/// before they are opened.
pub(crate) fn reader_bytes(contributing: usize) -> u64 {
    READER_BYTES.saturating_mul(contributing as u64)
}

/// What a streaming render at `rate` into `channels` holds besides its
/// readers: per contributing clip a chunk and an accumulator (a second each,
/// see `master_chunk_frames`), and the master chunk.
pub(crate) fn buffer_bytes(contributing: usize, rate: u32, channels: usize) -> u64 {
    let chunk = u64::from(rate)
        .saturating_mul(channels as u64)
        .saturating_mul(4);
    chunk
        .saturating_mul(2)
        .saturating_mul(contributing as u64)
        .saturating_add(chunk)
}
