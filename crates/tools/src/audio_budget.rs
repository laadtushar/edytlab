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
//! One user may not crowd out the rest (#1309): each hold is counted to the
//! user whose request took it ([`as_user`]), and while another user holds
//! memory no user may grow past a share of the budget (half by default).
//! A user alone may use all of it, so on a quiet server any job that fits
//! the budget runs as before.
//!
//! Until a server calls [`configure`], there is no budget: every decode
//! goes ahead, so the desktop, the CLI and `edytlab-mcp` are unchanged.
//!
//! [`ml_permit`]: crate::ml_permit

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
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

/// The share of the budget one user may hold while another user holds
/// memory, by default (`--audio-memory-user-percent`, #1309).
pub const DEFAULT_USER_PERCENT: u8 = 50;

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
    /// The most one user may hold while another user holds anything
    /// (#1309); [`Budget::limit`] for no share at all.
    user_share: u64,
    used: Mutex<Usage>,
}

/// What a [`Budget`] has handed out: in all, and to each user who holds
/// something now (a user holding nothing has no entry).
#[derive(Debug, Default)]
struct Usage {
    total: u64,
    by_user: HashMap<Arc<str>, u64>,
}

impl Usage {
    /// Whether a user other than `user` holds anything.
    fn others_hold(&self, user: &str) -> bool {
        self.by_user.keys().any(|u| &**u != user)
    }
}

impl Budget {
    /// A budget of `limit` bytes, none of them held, with no per-user share.
    pub fn new(limit: u64) -> Arc<Self> {
        Self::shared(limit, 100)
    }

    /// A budget of `limit` bytes of which one user may hold at most
    /// `user_percent` while another user holds anything (#1309). A user
    /// alone may use all of it, so any job that fits the budget still runs
    /// on a quiet server; once a second user holds memory, neither may grow
    /// past the share, so the one who came first cannot take the rest.
    /// Memory already held is not taken back: a hold past the share stays
    /// until it is dropped, but grows no further. `user_percent` is clamped
    /// to 1..=100.
    pub fn shared(limit: u64, user_percent: u8) -> Arc<Self> {
        let percent = u64::from(user_percent.clamp(1, 100));
        let user_share =
            u64::try_from(u128::from(limit) * u128::from(percent) / 100).unwrap_or(limit);
        Arc::new(Self {
            limit,
            user_share,
            used: Mutex::new(Usage::default()),
        })
    }

    /// The budget's size, in bytes.
    pub fn limit(&self) -> u64 {
        self.limit
    }

    /// The most one user may hold while another user holds memory.
    pub fn user_share(&self) -> u64 {
        self.user_share
    }

    /// The bytes held now.
    pub fn used(&self) -> u64 {
        self.lock().total
    }

    /// The bytes `user` holds now.
    pub fn used_by(&self, user: &str) -> u64 {
        self.lock().by_user.get(user).copied().unwrap_or(0)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Usage> {
        // A panic while holding this lock leaves plain numbers behind.
        self.used.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Adds `bytes` to the held total, and to `user`'s, if the total stays
    /// within the limit and `user` stays within the share or is the only
    /// user holding memory. A hold with no user (work no user's request
    /// started, or the desktop) is counted in the total only.
    fn try_add(&self, user: Option<&Arc<str>>, bytes: u64) -> bool {
        let mut used = self.lock();
        let Some(total) = used.total.checked_add(bytes).filter(|t| *t <= self.limit) else {
            return false;
        };
        if let Some(user) = user {
            let mine = used.by_user.get(user).copied().unwrap_or(0);
            let Some(after) = mine.checked_add(bytes) else {
                return false;
            };
            if after > self.user_share && used.others_hold(user) {
                return false;
            }
            if after > 0 {
                used.by_user.insert(Arc::clone(user), after);
            }
        }
        used.total = total;
        true
    }

    fn release(&self, user: Option<&Arc<str>>, bytes: u64) {
        let mut used = self.lock();
        used.total = used.total.saturating_sub(bytes);
        if let Some(user) = user {
            if let Some(mine) = used.by_user.get_mut(user) {
                *mine = mine.saturating_sub(bytes);
                if *mine == 0 {
                    used.by_user.remove(user);
                }
            }
        }
    }

    /// An empty hold on this budget, for the user whose request this thread
    /// is serving ([`as_user`]), if any.
    pub fn hold(self: &Arc<Self>) -> Held {
        self.hold_for(current_user())
    }

    /// An empty hold on this budget for `user` (`None` for work no user
    /// started).
    pub fn hold_for(self: &Arc<Self>, user: Option<Arc<str>>) -> Held {
        Held {
            budget: Some(Arc::clone(self)),
            user,
            bytes: 0,
            needed: 0,
            request: CURRENT_REQUEST.with(|r| r.borrow().clone()),
        }
    }
}

thread_local! {
    /// The user whose request this thread is serving, set by [`as_user`].
    static CURRENT_USER: std::cell::RefCell<Option<Arc<str>>> =
        const { std::cell::RefCell::new(None) };
    /// What the holds taken in this thread's request need in all, set by the
    /// outermost [`as_user`]: what tells work that needs more than the whole
    /// budget from work that only has to wait ([`Held::refusal`]).
    static CURRENT_REQUEST: std::cell::RefCell<Option<Arc<AtomicU64>>> =
        const { std::cell::RefCell::new(None) };
}

/// Runs `f` with every hold taken on this thread counted as `user`'s, so
/// the budget can keep one user from crowding out the rest (#1309). A server
/// wraps each request in this (the dispatcher and a command's scope do it
/// for a workspace whose user is set). Scopes nest: the inner user counts
/// until it returns, and the outer one is back after, even on a panic.
/// Work a request moves to another thread is counted to no user there.
///
/// The outermost scope is also one request: what its holds need together
/// is summed, so a refusal past the whole budget is told from a full one
/// even when the request holds its audio in several pieces (an edit holds
/// its source and its result).
pub fn as_user<R>(user: &Arc<str>, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Arc<str>>, bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            CURRENT_USER.with(|c| *c.borrow_mut() = self.0.take());
            if self.1 {
                CURRENT_REQUEST.with(|r| *r.borrow_mut() = None);
            }
        }
    }
    let previous = CURRENT_USER.with(|c| c.replace(Some(Arc::clone(user))));
    let started = CURRENT_REQUEST.with(|r| {
        let mut r = r.borrow_mut();
        r.is_none() && r.replace(Arc::new(AtomicU64::new(0))).is_none()
    });
    let _restore = Restore(previous, started);
    f()
}

/// The user [`as_user`] set on this thread, if any.
pub fn current_user() -> Option<Arc<str>> {
    CURRENT_USER.with(|c| c.borrow().clone())
}

/// Bytes held on a [`Budget`], given back when this is dropped. One from
/// [`Held::free`] holds nothing and refuses nothing (no budget configured).
#[derive(Debug)]
#[must_use = "the memory is given back as soon as this is dropped"]
pub struct Held {
    budget: Option<Arc<Budget>>,
    /// Whose request took it; `None` for work no user started.
    user: Option<Arc<str>>,
    /// Bytes granted: what was asked, rounded up by a [`STEP`].
    bytes: u64,
    /// Bytes asked for and kept, without the rounding.
    needed: u64,
    /// What the request that took it needs in all ([`as_user`]); this
    /// hold's `needed` is part of it.
    request: Option<Arc<AtomicU64>>,
}

impl Held {
    /// A hold on no budget: [`Held::grow_to`] always succeeds.
    pub fn free() -> Self {
        Self {
            budget: None,
            user: None,
            bytes: 0,
            needed: 0,
            request: None,
        }
    }

    /// The bytes held.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Why a [`Held::grow_to`] of `bytes` was refused: [`TOO_LARGE`] when
    /// `bytes`, with what the rest of its request holds, is past the whole
    /// budget, so no wait makes room for it (#1309); else [`BUSY`].
    pub fn refusal(&self, bytes: u64) -> &'static str {
        let Some(budget) = &self.budget else {
            return BUSY;
        };
        let rest = self
            .request
            .as_ref()
            .map_or(0, |r| r.load(Ordering::Relaxed).saturating_sub(self.needed));
        if rest.saturating_add(bytes) > budget.limit {
            TOO_LARGE
        } else {
            BUSY
        }
    }

    /// Records `needed` as what this hold keeps, in its request's total.
    fn set_needed(&mut self, needed: u64) {
        if let Some(request) = &self.request {
            if needed >= self.needed {
                request.fetch_add(needed - self.needed, Ordering::Relaxed);
            } else {
                request.fetch_sub(self.needed - needed, Ordering::Relaxed);
            }
        }
        self.needed = needed;
    }

    /// Holds at least `bytes`, growing by whole [`STEP`]s past it so the
    /// budget is asked rarely; `false`, holding what it held, when the budget
    /// has no room.
    pub fn grow_to(&mut self, bytes: u64) -> bool {
        let Some(budget) = &self.budget else {
            return true;
        };
        if bytes <= self.bytes {
            if bytes > self.needed {
                self.set_needed(bytes);
            }
            return true;
        }
        let want = bytes.saturating_add(STEP).min(budget.limit.max(bytes));
        let user = self.user.as_ref();
        if budget.try_add(user, want - self.bytes) {
            self.bytes = want;
        } else if budget.try_add(user, bytes - self.bytes) {
            // No room for the step past it, but room for what is needed.
            self.bytes = bytes;
        } else {
            return false;
        }
        self.set_needed(bytes);
        true
    }

    /// Gives back all but `bytes`.
    pub fn shrink_to(&mut self, bytes: u64) {
        if bytes < self.needed {
            self.set_needed(bytes);
        }
        if bytes >= self.bytes {
            return;
        }
        if let Some(budget) = &self.budget {
            budget.release(self.user.as_ref(), self.bytes - bytes);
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
/// ([`decode`]), with no per-user share. Called once, by a server at start;
/// `false` if a budget was already set (the first stays).
///
/// Renders ask it too: the render engine's admission hook
/// ([`audio_engine::admission`]) is pointed here, so a render whose buffers
/// do not fit is refused before it opens its sources.
pub fn configure(limit: u64) -> bool {
    configure_shared(limit, 100)
}

/// [`configure`] with a per-user share of `user_percent` ([`Budget::shared`],
/// #1309): what a server starts with.
pub fn configure_shared(limit: u64, user_percent: u8) -> bool {
    let set = BUDGET.set(Budget::shared(limit, user_percent)).is_ok();
    if set {
        audio_engine::admission::set(
            |bytes| {
                hold_bytes(bytes)
                    .ok()
                    .map(|held| Box::new(held) as Box<dyn std::any::Any + Send>)
            },
            limit,
        );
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
    // A refusal past the whole budget can never be given room: told apart
    // from a full budget, so it is not answered "try again" (#1309).
    let mut too_large = false;
    let decoded = audio_decoder::decode_file_with_room(path, max_samples, deadline, &mut |bytes| {
        let room = held.grow_to(bytes);
        too_large |= !room && held.refusal(bytes) == TOO_LARGE;
        room
    });
    let decoded = match decoded {
        Err(DecodeError::NoRoom) if too_large => return Err(DecodeError::TooLarge),
        other => other?,
    };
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
        Err(held.refusal(bytes).to_string())
    }
}

/// How an edit words a failed decode of `path`: [`BUSY`] when the budget had
/// no room, the decoder's own reason otherwise.
pub fn decode_failed(path: &Path, e: DecodeError) -> String {
    match e {
        DecodeError::NoRoom => BUSY.to_string(),
        DecodeError::TooLarge => TOO_LARGE.to_string(),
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
        DecodeError::TooLarge => TOO_LARGE.to_string(),
        e => format!("decode failed: {e}"),
    }
}

/// The refusal of an edit or a read that found the budget full.
pub const BUSY: &str = "the server is short of memory for audio right now; try again in a minute";

/// The refusal of work that needs more than the whole budget, which no wait
/// makes room for (#1309). The render engine says the same words
/// (`audio_engine::Error::TooLarge`), which is how the server knows either.
pub const TOO_LARGE: &str = "this needs more memory for audio than this server has in all, \
     so it cannot be done here; try a shorter track or a lower sample rate";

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

    /// The planned test server's budget (`MEM_LIMIT` 10g: 4096 MiB), and the
    /// largest single job the size limits allow on it, measured on #1309
    /// (release, x86-64): an edit of a 60-minute 48 kHz stereo track, the
    /// longest a server track may be, peaked at 2636 MiB held; loading it,
    /// 1987 MiB; the largest upload 1.54 GiB (#1188); a render of it 1 MiB.
    const SERVER_BUDGET: u64 = 4096 * MIB;
    const LARGEST_EDIT: u64 = 2636 * MIB;

    fn user(name: &str) -> Arc<str> {
        Arc::from(name)
    }

    /// A user alone on the server may use the whole budget, so the largest
    /// job the size limits allow, which is past half of it, still runs on a
    /// quiet server with the default share (#1309).
    #[test]
    fn a_user_alone_runs_the_largest_job_and_may_use_the_whole_budget() {
        let budget = Budget::shared(SERVER_BUDGET, DEFAULT_USER_PERCENT);
        assert_eq!(budget.user_share(), 2048 * MIB);
        let mut edit = budget.hold_for(Some(user("a")));
        assert!(edit.grow_to(LARGEST_EDIT), "the largest edit, alone");
        let mut more = budget.hold_for(Some(user("a")));
        assert!(
            more.grow_to(SERVER_BUDGET - edit.bytes()),
            "the rest, alone"
        );
        assert_eq!(budget.used_by("a"), SERVER_BUDGET);
        drop((edit, more));
        assert_eq!((budget.used(), budget.used_by("a")), (0, 0));
    }

    /// While another user holds memory, no user may grow past the share:
    /// the second user keeps the rest of the budget.
    #[test]
    fn while_another_user_holds_memory_no_one_grows_past_the_share() {
        let budget = Budget::shared(SERVER_BUDGET, DEFAULT_USER_PERCENT);
        let mut b = budget.hold_for(Some(user("b")));
        assert!(b.grow_to(MIB));
        b.shrink_to(MIB);
        let mut a = budget.hold_for(Some(user("a")));
        assert!(!a.grow_to(LARGEST_EDIT), "past the share while b holds");
        assert_eq!(a.bytes(), 0, "a refused hold takes nothing");
        assert!(a.grow_to(budget.user_share()), "up to the share");
        assert!(!a.grow_to(budget.user_share() + 1));
        // b still has the rest, up to its own share.
        assert!(b.grow_to(budget.user_share()));
        assert!(!b.grow_to(budget.user_share() + 1));
        drop(b);
        // Alone again: a may take the whole budget.
        assert!(a.grow_to(SERVER_BUDGET));
        drop(a);
        assert_eq!(budget.used(), 0);
    }

    /// A user already past the share when another arrives keeps what it
    /// holds, grows no further, and the newcomer gets what is left.
    #[test]
    fn a_hold_past_the_share_stays_but_grows_no_further_once_another_user_holds() {
        let budget = Budget::shared(SERVER_BUDGET, DEFAULT_USER_PERCENT);
        let mut a = budget.hold_for(Some(user("a")));
        assert!(a.grow_to(LARGEST_EDIT));
        a.shrink_to(LARGEST_EDIT);
        let mut b = budget.hold_for(Some(user("b")));
        assert!(b.grow_to(SERVER_BUDGET - LARGEST_EDIT), "what is left");
        assert!(!b.grow_to(SERVER_BUDGET - LARGEST_EDIT + 1), "the total");
        assert!(!a.grow_to(LARGEST_EDIT + 1), "a grows no further");
        assert_eq!(a.bytes(), LARGEST_EDIT, "and keeps what it had");
        b.shrink_to(0);
        assert!(a.grow_to(LARGEST_EDIT + MIB), "b holds nothing now");
    }

    /// Work no user started (and the desktop's) is counted in the total
    /// only: it is not held to a share and does not stop a user borrowing.
    #[test]
    fn a_hold_for_no_user_counts_in_the_total_only() {
        let budget = Budget::shared(SERVER_BUDGET, DEFAULT_USER_PERCENT);
        let mut nobody = budget.hold_for(None);
        assert!(nobody.grow_to(3000 * MIB));
        nobody.shrink_to(3000 * MIB);
        let mut a = budget.hold_for(Some(user("a")));
        assert!(a.grow_to(SERVER_BUDGET - 3000 * MIB));
        assert!(
            !a.grow_to(SERVER_BUDGET - 3000 * MIB + 1),
            "the total still binds"
        );
        // 100 % is no share: the old first come, first served.
        let plain = Budget::new(SERVER_BUDGET);
        let mut b = plain.hold_for(Some(user("b")));
        assert!(b.grow_to(MIB));
        let mut a = plain.hold_for(Some(user("a")));
        assert!(a.grow_to(SERVER_BUDGET - b.bytes()));
    }

    /// A hold takes the user its thread is serving; scopes nest and the
    /// outer user is back after, even when the inner one panics.
    #[test]
    fn a_hold_counts_to_the_user_in_scope_and_scopes_nest() {
        let budget = Budget::shared(SERVER_BUDGET, DEFAULT_USER_PERCENT);
        assert!(current_user().is_none());
        let (a, b) = (user("a"), user("b"));
        as_user(&a, || {
            let mut outer = budget.hold();
            assert!(outer.grow_to(MIB));
            as_user(&b, || {
                let mut inner = budget.hold();
                assert!(inner.grow_to(MIB));
                assert!(budget.used_by("b") >= MIB);
            });
            assert_eq!(current_user().as_deref(), Some("a"));
            let unwound = std::panic::catch_unwind(|| as_user(&b, || panic!("inner")));
            assert!(unwound.is_err());
            assert_eq!(current_user().as_deref(), Some("a"));
            assert!(budget.used_by("a") >= MIB);
        });
        assert!(current_user().is_none());
        assert_eq!(budget.used(), 0);
    }

    /// A render refused for room says what an edit refused for room says,
    /// which is how the server knows either as busy.
    #[test]
    fn a_refused_render_says_busy_in_the_same_words() {
        assert_eq!(audio_engine::Error::NoRoom.to_string(), BUSY);
        assert_eq!(audio_engine::Error::TooLarge.to_string(), TOO_LARGE);
        assert!(!TOO_LARGE.contains(BUSY) && !BUSY.contains(TOO_LARGE));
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
        let budget = Budget::new(8 * MIB);
        let other = {
            let mut h = budget.hold();
            assert!(h.grow_to(6 * MIB));
            h.shrink_to(6 * MIB);
            h
        };
        // It would fit the budget alone: busy, so worth trying again.
        let err = decode_on(budget.hold(), &path, usize::MAX, None).unwrap_err();
        assert!(matches!(err, DecodeError::NoRoom), "{err:?}");
        assert_eq!(decode_refused(err), BUSY);
        assert_eq!(
            budget.used(),
            other.bytes(),
            "the refused decode holds nothing"
        );
        drop(other);
        assert!(decode_on(budget.hold(), &path, usize::MAX, None).is_ok());
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn a_decode_past_the_whole_budget_is_too_large_not_busy() {
        let dir = tempfile::tempdir().unwrap();
        let path = wav(dir.path(), 10);
        // An empty budget smaller than the decode: no wait makes room (#1309).
        let budget = Budget::new(3 * MIB);
        let err = decode_on(budget.hold(), &path, usize::MAX, None).unwrap_err();
        assert!(matches!(err, DecodeError::TooLarge), "{err:?}");
        assert_eq!(decode_refused(err), TOO_LARGE);
        assert_eq!(budget.used(), 0, "the refused decode holds nothing");
    }

    #[test]
    fn a_hold_past_the_whole_budget_is_too_large_and_one_that_waits_is_busy() {
        let budget = Budget::new(64 * MIB);
        let mut big = budget.hold();
        assert!(!big.grow_to(65 * MIB));
        assert_eq!(big.refusal(65 * MIB), TOO_LARGE);
        assert!(big.grow_to(40 * MIB));
        let mut more = budget.hold();
        assert!(!more.grow_to(30 * MIB));
        assert_eq!(more.refusal(30 * MIB), BUSY);
        // No budget at all never refuses, so never calls anything too large.
        assert_eq!(Held::free().refusal(u64::MAX), BUSY);
    }

    #[test]
    fn a_request_in_pieces_past_the_whole_budget_is_too_large() {
        let budget = Budget::new(64 * MIB);
        let user: Arc<str> = Arc::from("a");
        as_user(&user, || {
            // Its source, then its result: each fits, both do not.
            let mut source = budget.hold();
            assert!(source.grow_to(40 * MIB));
            let mut result = budget.hold();
            assert!(!result.grow_to(30 * MIB));
            assert_eq!(result.refusal(30 * MIB), TOO_LARGE);
            // Once the source is given back, the same ask only waits.
            source.shrink_to(10 * MIB);
            assert_eq!(result.refusal(30 * MIB), BUSY);
        });
        // Another request's holds are not this one's.
        let mut theirs = budget.hold_for(None);
        assert!(theirs.grow_to(40 * MIB));
        as_user(&user, || {
            let mut mine = budget.hold();
            assert!(!mine.grow_to(30 * MIB));
            assert_eq!(mine.refusal(30 * MIB), BUSY);
        });
    }
}
