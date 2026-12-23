//! Per-user rate limits (ADR 0013 §7, "Rate limits").
//!
//! Two rules, both per signed-in user:
//!
//! - **Request rate**: a token bucket of [`RateLimits::burst`] requests that
//!   refills at [`RateLimits::per_minute`]; past it a request is answered 429.
//! - **One at a time**: one turn (`send_message`) and one render
//!   (`render_preview`, `render_range`, `prepare_compare`) in flight; a second is answered 409,
//!   so a user cannot queue work behind their own (saas-eval §7). ML jobs run
//!   inside a turn on the server, so the turn rule covers them. Uploads
//!   ([`Exclusive::Upload`], asked by the file route) allow [`MAX_UPLOADS_PER_USER`] at
//!   once, so one user cannot stage many 512 MiB bodies together.
//! - **Key tests**: [`KEY_TESTS_PER_DAY`] tests of an API key a day
//!   (`test_api_key`, `test_api_key_for`), so the server is no free checker
//!   for keys taken from someone else; past it a test is answered 429.
//!
//! Values are settings. The same buckets, keyed by client address, limit
//! `POST /auth/session` before sign-in ([`crate::admission`]).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::registry::{Clock, SystemClock};

/// How many of each kind of work each user has in flight.
type Running = Arc<Mutex<HashMap<(String, Exclusive), usize>>>;

/// Uploads one user may have streaming at once.
pub const MAX_UPLOADS_PER_USER: usize = 2;

/// Requests a user may send at once by default.
pub const DEFAULT_BURST: u32 = 120;
/// Requests a minute a user's bucket refills by, by default.
pub const DEFAULT_PER_MINUTE: u32 = 240;

/// Buckets kept before full ones are dropped: the sign-in limit keys them
/// by client address, which anyone can vary.
const PRUNE_ABOVE: usize = 10_000;

/// The text a request over the rate answers with.
pub const TOO_MANY: &str = "too many requests; slow down and try again";

/// Tests of an API key one user may run in a day: a person checking their
/// own key a few times fits; a list of someone else's keys does not.
pub const KEY_TESTS_PER_DAY: u32 = 30;

/// The length of the key-test window, which starts at a user's first test.
const KEY_TEST_WINDOW: Duration = Duration::from_secs(24 * 60 * 60);

/// The text a key test past [`KEY_TESTS_PER_DAY`] answers with.
pub const TOO_MANY_KEY_TESTS: &str = "too many key tests today; try again tomorrow";

/// Work a user may have only a few of in flight ([`Exclusive::cap`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Exclusive {
    /// An agent turn.
    Turn,
    /// A render.
    Render,
    /// A file upload.
    Upload,
}

impl Exclusive {
    /// TEMPORARY (#1387 migration): the old name list, kept only for the
    /// equivalence test in `policy.rs`.
    #[cfg(test)]
    pub fn of(command: &str) -> Option<Self> {
        match command {
            "send_message" => Some(Self::Turn),
            "render_preview" | "render_range" | "prepare_compare" => Some(Self::Render),
            "upload" => Some(Self::Upload),
            _ => None,
        }
    }

    /// How many a user may have in flight at once.
    pub fn cap(self) -> usize {
        match self {
            Self::Turn | Self::Render => 1,
            Self::Upload => MAX_UPLOADS_PER_USER,
        }
    }

    /// Its name in the operator's counts (#1358).
    pub fn name(self) -> &'static str {
        match self {
            Self::Turn => "turn",
            Self::Render => "render",
            Self::Upload => "upload",
        }
    }

    /// The text a second one answers with (409).
    pub fn busy_text(self) -> &'static str {
        match self {
            Self::Turn => "a turn is already running; wait for it to finish",
            Self::Render => "a render is already running; wait for it to finish",
            Self::Upload => "too many uploads at once; wait for one to finish",
        }
    }
}

/// What one request asks of a user's limits: the rate always, and for some
/// work a place it may hold only so many of, or a key test. A command's ask
/// comes from its line in [`crate::policy::COMMANDS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// Only the request rate.
    Light,
    /// The rate and one of the day's [`KEY_TESTS_PER_DAY`].
    KeyTest,
    /// The rate and a place of this kind ([`Exclusive::cap`]).
    Exclusive(Exclusive),
}

/// Why a request was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limited {
    /// Over the request rate (429).
    Rate,
    /// The same kind of work is already running (409).
    Busy(Exclusive),
    /// Past [`KEY_TESTS_PER_DAY`] (429).
    KeyTests,
}

#[derive(Debug, Clone, Copy)]
struct Bucket {
    tokens: f64,
    at: std::time::Instant,
}

/// Every user's buckets and running work.
pub struct RateLimits {
    /// Requests a user may send at once before the rate applies.
    pub burst: u32,
    /// Requests a minute a user's bucket refills by.
    pub per_minute: u32,
    buckets: Mutex<HashMap<String, Bucket>>,
    running: Running,
    /// Each user's key tests: when their window began, and how many so far.
    key_tests: Mutex<HashMap<String, (std::time::Instant, u32)>>,
    clock: Arc<dyn Clock>,
}

/// Starting values: 240 requests a minute with bursts of 120. One page load
/// sends about 20 commands in a second, so a few reloads in a row and a burst
/// of edits fit; a loop hammering the API does not. `--rate-burst` and
/// `--rate-per-minute` set them at launch.
impl Default for RateLimits {
    fn default() -> Self {
        Self::new(DEFAULT_BURST, DEFAULT_PER_MINUTE)
    }
}

impl RateLimits {
    /// Limits of `burst` requests refilling at `per_minute`, on the real clock.
    pub fn new(burst: u32, per_minute: u32) -> Self {
        Self::with_clock(burst, per_minute, Arc::new(SystemClock))
    }

    /// The same on `clock`.
    pub fn with_clock(burst: u32, per_minute: u32, clock: Arc<dyn Clock>) -> Self {
        Self {
            burst,
            per_minute,
            buckets: Mutex::new(HashMap::new()),
            running: Arc::new(Mutex::new(HashMap::new())),
            key_tests: Mutex::new(HashMap::new()),
            clock,
        }
    }

    /// Admits one request by `user` that asks `ask`. The returned [`Slot`]
    /// holds an exclusive place until dropped, so keep it for as long as the
    /// work runs.
    pub fn admit(&self, user: &str, ask: Ask) -> Result<Slot, Limited> {
        self.take_token(user)?;
        let kind = match ask {
            Ask::Light => return Ok(Slot(None)),
            Ask::KeyTest => {
                self.count_key_test(user)?;
                return Ok(Slot(None));
            }
            Ask::Exclusive(kind) => kind,
        };
        let key = (user.to_owned(), kind);
        {
            let mut running = lock(&self.running);
            let count = running.entry(key.clone()).or_insert(0);
            if *count >= kind.cap() {
                return Err(Limited::Busy(kind));
            }
            *count += 1;
        }
        Ok(Slot(Some((Arc::clone(&self.running), key))))
    }

    /// Whether `user` has `kind` of work in flight now.
    pub fn is_running(&self, user: &str, kind: Exclusive) -> bool {
        lock(&self.running)
            .get(&(user.to_owned(), kind))
            .is_some_and(|n| *n > 0)
    }

    fn take_token(&self, user: &str) -> Result<(), Limited> {
        let now = self.clock.now();
        let burst = f64::from(self.burst.max(1));
        let rate = f64::from(self.per_minute) / 60.0;
        let mut buckets = lock(&self.buckets);
        if buckets.len() > PRUNE_ABOVE {
            // A bucket that has refilled is the same as no bucket.
            buckets.retain(|_, b| {
                b.tokens + now.saturating_duration_since(b.at).as_secs_f64() * rate < burst
            });
        }
        let bucket = buckets.entry(user.to_owned()).or_insert(Bucket {
            tokens: burst,
            at: now,
        });
        let elapsed = now.saturating_duration_since(bucket.at).as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * rate).min(burst);
        bucket.at = now;
        if bucket.tokens < 1.0 {
            return Err(Limited::Rate);
        }
        bucket.tokens -= 1.0;
        Ok(())
    }

    fn count_key_test(&self, user: &str) -> Result<(), Limited> {
        let now = self.clock.now();
        let mut tests = lock(&self.key_tests);
        let (began, count) = tests.entry(user.to_owned()).or_insert((now, 0));
        if now.saturating_duration_since(*began) >= KEY_TEST_WINDOW {
            (*began, *count) = (now, 0);
        }
        if *count >= KEY_TESTS_PER_DAY {
            return Err(Limited::KeyTests);
        }
        *count += 1;
        Ok(())
    }

    /// How long until `user` may test a key again; zero if now.
    pub fn key_tests_retry_after(&self, user: &str) -> Duration {
        let tests = lock(&self.key_tests);
        match tests.get(user) {
            Some((began, count)) if *count >= KEY_TESTS_PER_DAY => {
                KEY_TEST_WINDOW.saturating_sub(self.clock.now().saturating_duration_since(*began))
            }
            _ => Duration::ZERO,
        }
    }

    /// Whether `user` has a turn, a render or an upload in flight.
    pub fn in_flight(&self, user: &str) -> bool {
        lock(&self.running).keys().any(|(u, _)| u == user)
    }

    /// How long until `user` may send one more request; zero if now.
    pub fn retry_after(&self, user: &str) -> Duration {
        let buckets = lock(&self.buckets);
        let Some(bucket) = buckets.get(user) else {
            return Duration::ZERO;
        };
        let missing = 1.0 - bucket.tokens;
        if missing <= 0.0 || self.per_minute == 0 {
            return Duration::ZERO;
        }
        Duration::from_secs_f64(missing * 60.0 / f64::from(self.per_minute))
    }
}

/// A command's place among a user's one-at-a-time work; empty for a
/// command that has none.
#[must_use = "dropping the slot frees the user's turn, render or upload at once"]
pub struct Slot(Option<(Running, (String, Exclusive))>);

impl Drop for Slot {
    fn drop(&mut self) {
        if let Some((running, key)) = self.0.take() {
            let mut running = lock(&running);
            if let Some(count) = running.get_mut(&key) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    running.remove(&key);
                }
            }
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    const TURN: Ask = Ask::Exclusive(Exclusive::Turn);
    const RENDER: Ask = Ask::Exclusive(Exclusive::Render);
    const UPLOAD: Ask = Ask::Exclusive(Exclusive::Upload);

    #[derive(Default)]
    struct Fake(Mutex<Option<Instant>>);

    impl Fake {
        fn advance(&self, by: Duration) {
            let mut at = lock(&self.0);
            *at = Some(at.unwrap_or_else(Instant::now) + by);
        }
    }

    impl Clock for Fake {
        fn now(&self) -> Instant {
            *lock(&self.0).get_or_insert_with(Instant::now)
        }
    }

    #[test]
    fn a_burst_is_admitted_then_the_rate_applies_and_refills() {
        let clock = Arc::new(Fake::default());
        let limits = RateLimits::with_clock(3, 60, clock.clone());
        for _ in 0..3 {
            drop(limits.admit("dana", Ask::Light).expect("in the burst"));
        }
        assert_eq!(limits.admit("dana", Ask::Light).err(), Some(Limited::Rate));
        assert_eq!(limits.retry_after("dana"), Duration::from_secs(1));
        assert!(limits.admit("eve", Ask::Light).is_ok(), "per user");
        clock.advance(Duration::from_secs(1));
        assert!(
            limits.admit("dana", Ask::Light).is_ok(),
            "one token a second"
        );
    }

    #[test]
    fn key_tests_stop_at_the_daily_cap_and_come_back_a_day_later() {
        let clock = Arc::new(Fake::default());
        let limits = RateLimits::with_clock(1000, 1000, clock.clone());
        for _ in 0..KEY_TESTS_PER_DAY {
            drop(limits.admit("dana", Ask::KeyTest).expect("under the cap"));
        }
        assert_eq!(
            limits.admit("dana", Ask::KeyTest).err(),
            Some(Limited::KeyTests)
        );
        assert_eq!(limits.key_tests_retry_after("dana"), KEY_TEST_WINDOW);
        assert!(
            limits.admit("dana", Ask::Light).is_ok(),
            "other commands go on"
        );
        assert!(limits.admit("eve", Ask::KeyTest).is_ok(), "per user");
        clock.advance(KEY_TEST_WINDOW);
        assert!(limits.admit("dana", Ask::KeyTest).is_ok(), "a new day");
    }

    #[test]
    fn a_second_turn_is_refused_until_the_first_ends() {
        let limits = RateLimits::new(100, 100);
        let turn = limits.admit("dana", TURN).expect("first turn");
        assert_eq!(
            limits.admit("dana", TURN).err(),
            Some(Limited::Busy(Exclusive::Turn))
        );
        let render = limits.admit("dana", RENDER);
        assert!(render.is_ok(), "a render beside a turn is allowed");
        assert!(limits.admit("eve", TURN).is_ok(), "per user");
        drop(turn);
        assert!(limits.admit("dana", TURN).is_ok());
    }

    #[test]
    fn a_user_may_stream_two_uploads_at_once_not_three() {
        let limits = RateLimits::new(100, 100);
        let a = limits.admit("dana", UPLOAD).expect("first");
        let _b = limits.admit("dana", UPLOAD).expect("second");
        assert_eq!(
            limits.admit("dana", UPLOAD).err(),
            Some(Limited::Busy(Exclusive::Upload))
        );
        assert!(limits.admit("eve", UPLOAD).is_ok(), "per user");
        drop(a);
        assert!(
            limits.admit("dana", UPLOAD).is_ok(),
            "a finished upload frees its place"
        );
    }

    #[test]
    fn full_buckets_are_dropped_when_there_are_too_many() {
        let clock = Arc::new(Fake::default());
        let limits = RateLimits::with_clock(2, 60, clock.clone());
        for i in 0..=PRUNE_ABOVE {
            drop(limits.admit(&format!("ip:{i}"), Ask::Light));
        }
        drop(limits.admit("ip:x", Ask::Light));
        drop(limits.admit("ip:x", Ask::Light));
        clock.advance(Duration::from_secs(2));
        drop(limits.admit("ip:y", Ask::Light));
        assert!(lock(&limits.buckets).len() <= 2, "refilled buckets went");
    }

    #[test]
    fn work_in_flight_is_seen_until_its_slot_drops() {
        let limits = RateLimits::new(100, 100);
        assert!(!limits.in_flight("dana"));
        let upload = limits.admit("dana", UPLOAD).expect("upload");
        assert!(limits.in_flight("dana"));
        assert!(!limits.in_flight("eve"));
        drop(upload);
        assert!(!limits.in_flight("dana"));
    }

    #[test]
    fn both_render_commands_share_one_slot() {
        let limits = RateLimits::new(100, 100);
        let _preview = limits.admit("dana", RENDER).expect("first");
        assert_eq!(
            limits.admit("dana", RENDER).err(),
            Some(Limited::Busy(Exclusive::Render))
        );
    }
}
