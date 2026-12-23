//! One memory budget for the decoded audio a server holds (#1188).
//!
//! A server decodes audio for two things at once: an upload being imported
//! and the audio a model job (transcription, speaker detection, stems)
//! works on. A model job holds its decoded audio from before it queues to
//! when it ends, and the 20 workspaces of a process can each start one, so
//! on their own these can add up past the machine's memory (measured on
//! #1188: a 2-hour 48 kHz stereo track holds 2.6 GiB once decoded and 4 GiB
//! while it decodes, the largest upload 1.5 GiB). [`ml_permit`]'s memory
//! floor protects a model's own working set when its turn comes, not what
//! arrives after it.
//!
//! So every server decode takes its memory from one [`Budget`]: the file it
//! reads whole, then the samples as they grow, asked as the decode goes
//! ([`audio_decoder::decode_file_with_room`]), so no header has to be
//! trusted to say how long a file is. A decode that finds the budget full
//! stops with [`audio_decoder::DecodeError::NoRoom`] and is refused as
//! "busy, try again shortly", rather than taking the process past its
//! memory, where the kernel would kill it and every user's session with it.
//! After the decode the file's bytes are given back, and the samples stay
//! held by the returned [`Held`] until whatever uses them drops it.
//!
//! The budget is a weighted counter that refuses instead of waiting, like
//! `tokio::sync::Semaphore::try_acquire_many`
//! (https://docs.rs/tokio/latest/tokio/sync/struct.Semaphore.html#method.try_acquire_many)
//! and Go's `x/sync/semaphore.Weighted.TryAcquire`
//! (https://pkg.go.dev/golang.org/x/sync/semaphore#Weighted.TryAcquire):
//! a decode cannot know its full size up front, so it grows its hold step
//! by step, and a waiting decode would hold the memory it already has.
//!
//! Until a server calls [`configure`], there is no budget: every decode
//! goes ahead, so the desktop, the CLI and `edytlab-mcp` are unchanged.
//!
//! [`ml_permit`]: crate::ml_permit

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use audio_decoder::{DecodeError, DecodedAudio};

const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;

/// How much a hold grows by at a time, so a decode asks the budget once per
/// 16 MiB of samples, not once per packet.
const STEP: u64 = 16 * MIB;

/// What a server keeps out of the budget for everything else: the process,
/// its workspaces and stores, and what the allocator does not hand back
/// (ONNX Runtime left about 2.4 GB resident after a stems run before
/// #959's `malloc_trim`).
pub const RESERVED: u64 = 2 * GIB;

/// The smallest budget [`default_limit`] gives: one large upload's worth.
pub const MIN_LIMIT: u64 = 2 * GIB;

/// The budget for a machine with `total` bytes of memory whose largest model
/// job needs `model_floor` free: what is left after the model and
/// [`RESERVED`], but never under [`MIN_LIMIT`]. 6 GiB on a 12 GiB server
/// with the 4 GiB stems floor.
pub fn default_limit(total: u64, model_floor: u64) -> u64 {
    total
        .saturating_sub(model_floor)
        .saturating_sub(RESERVED)
        .max(MIN_LIMIT)
}

/// A server's budget: `flag_mib` (`--audio-memory-mib`) when given, else
/// [`default_limit`] of the machine's memory `total`. With neither the server
/// would run with no budget at all, so this refuses, naming the flag to set.
pub fn server_limit(
    flag_mib: Option<u64>,
    total: Option<u64>,
    model_floor: u64,
) -> Result<u64, String> {
    match (flag_mib, total) {
        (Some(mib), _) => Ok(mib.saturating_mul(MIB)),
        (None, Some(total)) => Ok(default_limit(total, model_floor)),
        (None, None) => Err(
            "the machine's memory cannot be read, so decoded audio would have no shared \
             budget; pass --audio-memory-mib to set one"
                .to_string(),
        ),
    }
}

/// A memory budget shared by every decode in the process.
#[derive(Debug)]
pub struct Budget {
    limit: u64,
    used: Mutex<u64>,
}

impl Budget {
    /// A budget of `limit` bytes, none of them held.
    pub fn new(limit: u64) -> Arc<Self> {
        Arc::new(Self {
            limit,
            used: Mutex::new(0),
        })
    }

    /// The budget's size, in bytes.
    pub fn limit(&self) -> u64 {
        self.limit
    }

    /// The bytes held now.
    pub fn used(&self) -> u64 {
        *self.lock()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, u64> {
        // A panic while holding this lock leaves a plain number behind.
        self.used.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Adds `bytes` to the held total if it stays within the limit.
    fn try_add(&self, bytes: u64) -> bool {
        let mut used = self.lock();
        match used.checked_add(bytes) {
            Some(total) if total <= self.limit => {
                *used = total;
                true
            }
            _ => false,
        }
    }

    fn release(&self, bytes: u64) {
        let mut used = self.lock();
        *used = used.saturating_sub(bytes);
    }

    /// An empty hold on this budget.
    pub fn hold(self: &Arc<Self>) -> Held {
        Held {
            budget: Some(Arc::clone(self)),
            bytes: 0,
        }
    }
}

/// Bytes held on a [`Budget`], given back when this is dropped. One from
/// [`Held::free`] holds nothing and refuses nothing (no budget configured).
#[derive(Debug)]
#[must_use = "the memory is given back as soon as this is dropped"]
pub struct Held {
    budget: Option<Arc<Budget>>,
    bytes: u64,
}

impl Held {
    /// A hold on no budget: [`Held::grow_to`] always succeeds.
    pub fn free() -> Self {
        Self {
            budget: None,
            bytes: 0,
        }
    }

    /// The bytes held.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Holds at least `bytes`, growing by whole [`STEP`]s past it so the
    /// budget is asked rarely; `false`, holding what it held, when the budget
    /// has no room.
    pub fn grow_to(&mut self, bytes: u64) -> bool {
        let Some(budget) = &self.budget else {
            return true;
        };
        if bytes <= self.bytes {
            return true;
        }
        let want = bytes.saturating_add(STEP).min(budget.limit.max(bytes));
        if budget.try_add(want - self.bytes) {
            self.bytes = want;
            true
        } else if budget.try_add(bytes - self.bytes) {
            // No room for the step past it, but room for what is needed.
            self.bytes = bytes;
            true
        } else {
            false
        }
    }

    /// Gives back all but `bytes`.
    pub fn shrink_to(&mut self, bytes: u64) {
        if bytes >= self.bytes {
            return;
        }
        if let Some(budget) = &self.budget {
            budget.release(self.bytes - bytes);
        }
        self.bytes = bytes;
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.shrink_to(0);
    }
}

static BUDGET: OnceLock<Arc<Budget>> = OnceLock::new();

/// Makes `limit` bytes the budget every decode in this process shares
/// ([`decode`]). Called once, by a server at start; `false` if a budget was
/// already set (the first stays).
///
/// Renders ask it too: the render engine's admission hook
/// ([`audio_engine::admission`]) is pointed here, so a render whose buffers
/// do not fit is refused before it opens its sources.
pub fn configure(limit: u64) -> bool {
    let set = BUDGET.set(Budget::new(limit)).is_ok();
    if set {
        audio_engine::admission::set(|bytes| {
            hold_bytes(bytes)
                .ok()
                .map(|held| Box::new(held) as Box<dyn std::any::Any + Send>)
        });
    }
    set
}

/// The process's budget, if a server configured one.
pub fn configured() -> Option<Arc<Budget>> {
    BUDGET.get().cloned()
}

/// A hold on the process's budget, or a free one where none is configured.
fn process_hold() -> Held {
    configured().map_or_else(Held::free, |b| b.hold())
}

/// Decodes `path` (at most `max_samples` samples, until `deadline` when
/// given) taking its memory from the process's budget, and returns the
/// audio with the hold on its samples: keep the [`Held`] as long as the
/// samples are kept. A budget with no room ends the decode with
/// [`DecodeError::NoRoom`] and gives back what it took.
pub fn decode(
    path: &Path,
    max_samples: usize,
    deadline: Option<Instant>,
) -> Result<(DecodedAudio, Held), DecodeError> {
    decode_on(process_hold(), path, max_samples, deadline)
}

/// [`decode`] with the hold given, for a test with its own [`Budget`].
pub fn decode_on(
    mut held: Held,
    path: &Path,
    max_samples: usize,
    deadline: Option<Instant>,
) -> Result<(DecodedAudio, Held), DecodeError> {
    let decoded =
        audio_decoder::decode_file_with_room(path, max_samples, deadline, &mut |bytes| {
            held.grow_to(bytes)
        })?;
    // The file's bytes are gone; the samples stay.
    held.shrink_to(4 * decoded.samples.len() as u64);
    Ok((decoded, held))
}

/// [`decode`] of a whole file, with no length bound or deadline: for audio
/// the project already holds (a clip's source, a render), which the size
/// limits ([`crate::output_size`]) and the upload checks have bounded. Where
/// no budget is configured (the desktop) this is
/// [`audio_decoder::decode_file`] with a hold on nothing.
pub fn decode_file(path: &Path) -> Result<(DecodedAudio, Held), DecodeError> {
    decode(path, usize::MAX, None)
}

/// A hold of `bytes` on the process's budget, or [`BUSY`] when it has no
/// room. Where no budget is configured it holds nothing and always succeeds.
pub fn hold_bytes(bytes: u64) -> Result<Held, String> {
    let mut held = process_hold();
    if held.grow_to(bytes) {
        // Exactly `bytes`, not the whole step a growing hold takes.
        held.shrink_to(bytes);
        Ok(held)
    } else {
        Err(BUSY.to_string())
    }
}

/// How an edit words a failed decode of `path`: [`BUSY`] when the budget had
/// no room, the decoder's own reason otherwise.
pub fn decode_failed(path: &Path, e: DecodeError) -> String {
    match e {
        DecodeError::NoRoom => BUSY.to_string(),
        e => format!("failed to decode {}: {e}", path.display()),
    }
}

/// What a tool tells the agent when it could not decode a file: [`BUSY`]
/// when the budget was full (a wait fixes it), otherwise why the file did
/// not decode. For a tool that names the file elsewhere in its answer;
/// [`decode_failed`] names it here.
pub fn decode_refused(e: DecodeError) -> String {
    match e {
        DecodeError::NoRoom => BUSY.to_string(),
        e => format!("decode failed: {e}"),
    }
}

/// The refusal of an edit or a read that found the budget full.
pub const BUSY: &str = "the server is short of memory for audio right now; try again in a minute";

/// What a tool tells the agent when a decode found the budget full.
pub fn busy_answer(what: &str, tool: &str) -> String {
    format!(
        "{what} did not start: the server is short of memory for audio right now, because other \
         uploads and audio jobs are using it. Nothing was changed. Tell the user the server is \
         busy and to try again in a few minutes; do not call {tool} again until they ask."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server whose memory cannot be read starts only with the flag.
    #[test]
    fn a_server_with_no_memory_reading_needs_the_flag() {
        let err = server_limit(None, None, 4 * GIB).unwrap_err();
        assert!(err.contains("--audio-memory-mib"), "{err}");
        assert_eq!(server_limit(Some(3_000), None, 4 * GIB), Ok(3_000 * MIB));
        assert_eq!(
            server_limit(None, Some(12 * GIB), 4 * GIB),
            Ok(default_limit(12 * GIB, 4 * GIB))
        );
    }

    /// A render refused for room says what an edit refused for room says,
    /// which is how the server knows either as busy.
    #[test]
    fn a_refused_render_says_busy_in_the_same_words() {
        assert_eq!(audio_engine::Error::NoRoom.to_string(), BUSY);
    }

    fn wav(dir: &Path, seconds: usize) -> std::path::PathBuf {
        let path = dir.join("t.wav");
        let samples: Vec<f32> = (0..48_000 * seconds * 2)
            .map(|i| (i as f32 * 0.01).sin() * 0.5)
            .collect();
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&path, spec).unwrap();
        for s in samples {
            w.write_sample((s * 32767.0) as i16).unwrap();
        }
        w.finalize().unwrap();
        path
    }

    #[test]
    fn a_hold_grows_in_steps_within_the_limit_and_gives_back_on_drop() {
        let budget = Budget::new(40 * MIB);
        let mut a = budget.hold();
        assert!(a.grow_to(MIB));
        assert_eq!(a.bytes(), MIB + STEP, "a step past what was asked");
        assert!(a.grow_to(2 * MIB), "inside what it holds: nothing asked");
        assert_eq!(budget.used(), MIB + STEP);
        let mut b = budget.hold();
        // 17 MiB held, 23 left: a step past 20 does not fit, 20 itself does.
        assert!(b.grow_to(20 * MIB));
        assert_eq!(b.bytes(), 20 * MIB);
        assert!(!b.grow_to(30 * MIB), "past the limit");
        assert_eq!(b.bytes(), 20 * MIB, "a refused grow keeps what it held");
        b.shrink_to(5 * MIB);
        assert_eq!(budget.used(), MIB + STEP + 5 * MIB);
        drop(a);
        drop(b);
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn a_free_hold_refuses_nothing() {
        let mut held = Held::free();
        assert!(held.grow_to(u64::MAX));
        assert_eq!(held.bytes(), 0);
    }

    #[test]
    fn the_default_leaves_the_largest_model_and_the_rest_of_the_process_room() {
        assert_eq!(default_limit(12 * GIB, 4 * GIB), 6 * GIB);
        assert_eq!(default_limit(24 * GIB, 4 * GIB), 18 * GIB);
        assert_eq!(
            default_limit(4 * GIB, 4 * GIB),
            MIN_LIMIT,
            "never under one upload"
        );
    }

    #[test]
    fn a_decode_holds_its_samples_and_gives_back_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = wav(dir.path(), 2);
        let budget = Budget::new(GIB);
        let (decoded, held) = decode_on(budget.hold(), &path, usize::MAX, None).unwrap();
        assert_eq!(decoded.samples.len(), 2 * 48_000 * 2);
        assert_eq!(held.bytes(), 4 * decoded.samples.len() as u64);
        assert_eq!(budget.used(), held.bytes());
        drop(held);
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn a_decode_past_the_budget_stops_and_gives_everything_back() {
        let dir = tempfile::tempdir().unwrap();
        // 10 s of stereo: 3.7 MiB as f32, 1.8 MiB of file.
        let path = wav(dir.path(), 10);
        let budget = Budget::new(3 * MIB);
        let other = {
            let mut h = budget.hold();
            assert!(h.grow_to(MIB));
            h
        };
        let err = decode_on(budget.hold(), &path, usize::MAX, None).unwrap_err();
        assert!(matches!(err, DecodeError::NoRoom), "{err:?}");
        assert_eq!(
            budget.used(),
            other.bytes(),
            "the refused decode holds nothing"
        );
        drop(other);
        // With the room back, the same file still does not fit 3 MiB.
        assert!(matches!(
            decode_on(budget.hold(), &path, usize::MAX, None),
            Err(DecodeError::NoRoom)
        ));
        let roomy = Budget::new(64 * MIB);
        assert!(decode_on(roomy.hold(), &path, usize::MAX, None).is_ok());
    }
}
