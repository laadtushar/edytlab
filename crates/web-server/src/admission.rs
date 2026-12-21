//! Who may have an account, and when the server stops taking new work
//! (ADR 0013 §7, issue #1194).
//!
//! Open sign-up runs on one small box (owner's choices, 2026-12-21), so the
//! server caps it in three ways, each a launch setting that can be set lower:
//!
//! - **Accounts.** An account is a folder, `<data-root>/u/<id>/`, made the
//!   first time a signed-in user is admitted. While there are
//!   [`AdmissionSettings::max_accounts`] of them (100 to start), a new user
//!   joins a waitlist instead: sign-in still works, `GET /api/account` says
//!   `waitlisted` with their place, and every command answers 403. Places
//!   are kept in `<data-root>/waitlist`, one `<id> <unix-seconds>` line each,
//!   so a raised cap admits the earliest first, on their next request.
//! - **Disk.** Above [`AdmissionSettings::disk_high_water`] percent of the
//!   data volume, no new account is admitted and, server-wide, commands that
//!   write are refused (507) whatever each user's own quota says; reading
//!   and deleting still work. The volume is measured at most every
//!   [`DISK_CHECK_EVERY`].
//! - **Sign-in rate.** `POST /auth/session` is limited per client address
//!   ([`SIGN_IN_BURST`], [`SIGN_IN_PER_MINUTE`]); see [`client_key`].
//!
//! Without a data root (local dev) everyone is admitted and nothing is
//! counted.

use std::collections::HashSet;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::http::HeaderMap;

use crate::registry::{Clock, DataRoot, Refusal, SystemClock};

/// Accounts the server holds unless told otherwise (owner, 2026-12-21).
pub const DEFAULT_MAX_ACCOUNTS: usize = 100;

/// Percent of the data volume past which new work is refused, by default.
pub const DEFAULT_DISK_HIGH_WATER: u8 = 85;

/// How long a measurement of the data volume is trusted.
pub const DISK_CHECK_EVERY: Duration = Duration::from_secs(10);

/// Sign-in attempts one client address may make at once.
pub const SIGN_IN_BURST: u32 = 20;

/// Sign-in attempts a minute one client address's allowance refills by.
pub const SIGN_IN_PER_MINUTE: u32 = 20;

/// The text a write refused for the server's disk answers with (507).
pub const DISK_FULL: &str =
    "the server's storage is nearly full, so new work is paused; reading and deleting still work";

/// The launch settings admission follows.
#[derive(Debug, Clone, Copy)]
pub struct AdmissionSettings {
    /// Accounts the server holds at most; past it new users wait.
    pub max_accounts: usize,
    /// Percent of the data volume past which new work is refused; 100
    /// refuses nothing.
    pub disk_high_water: u8,
}

impl Default for AdmissionSettings {
    fn default() -> Self {
        Self {
            max_accounts: DEFAULT_MAX_ACCOUNTS,
            disk_high_water: DEFAULT_DISK_HIGH_WATER,
        }
    }
}

/// How full a volume is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskUsage {
    /// Its size in bytes.
    pub total: u64,
    /// Bytes an unprivileged process may still write.
    pub available: u64,
}

impl DiskUsage {
    /// Whether at least `percent` of it is used.
    fn is_past(&self, percent: u8) -> bool {
        if percent >= 100 || self.total == 0 {
            return false;
        }
        let used = u128::from(self.total.saturating_sub(self.available));
        used * 100 >= u128::from(self.total) * u128::from(percent)
    }
}

/// Measures the volume a folder is on; a test fakes it.
pub trait Disk: Send + Sync {
    /// How full the volume holding `dir` is.
    fn usage(&self, dir: &Path) -> io::Result<DiskUsage>;
}

/// The real volume, through `statvfs` (`GetDiskFreeSpaceEx` on Windows).
pub struct SystemDisk;

impl Disk for SystemDisk {
    fn usage(&self, dir: &Path) -> io::Result<DiskUsage> {
        let stats = fs4::statvfs(dir)?;
        Ok(DiskUsage {
            total: stats.total_space(),
            available: stats.available_space(),
        })
    }
}

/// Where a user stands, as `GET /api/account` reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// They have an account.
    Active,
    /// They wait; `position` is 1 for the next one in.
    Waitlisted {
        /// Their place in the queue, from 1.
        position: usize,
    },
}

/// The accounts and the waitlist, as last read or written.
#[derive(Default)]
struct Book {
    accounts: HashSet<String>,
    /// In the order they joined, with the Unix second they did.
    waitlist: Vec<(String, u64)>,
}

/// Account admission and the server-wide disk mark.
pub struct Admission {
    data: Option<DataRoot>,
    settings: AdmissionSettings,
    disk: Arc<dyn Disk>,
    clock: Arc<dyn Clock>,
    book: Mutex<Book>,
    /// When the volume was last measured and whether it was past the mark.
    disk_seen: Mutex<Option<(Instant, bool)>>,
}

impl Admission {
    /// Admits everyone and refuses nothing: local dev, and tests that are
    /// not about admission.
    pub fn open() -> Self {
        Self {
            data: None,
            settings: AdmissionSettings {
                max_accounts: usize::MAX,
                disk_high_water: 100,
            },
            disk: Arc::new(SystemDisk),
            clock: Arc::new(SystemClock),
            book: Mutex::new(Book::default()),
            disk_seen: Mutex::new(None),
        }
    }

    /// Admission over the accounts in `data`, read from it now, on the real
    /// disk and clock.
    pub fn load(data: DataRoot, settings: AdmissionSettings) -> io::Result<Self> {
        Self::load_with(data, settings, Arc::new(SystemDisk), Arc::new(SystemClock))
    }

    /// [`Self::load`] on `disk` and `clock`.
    pub fn load_with(
        data: DataRoot,
        settings: AdmissionSettings,
        disk: Arc<dyn Disk>,
        clock: Arc<dyn Clock>,
    ) -> io::Result<Self> {
        std::fs::create_dir_all(data.users_dir())?;
        let mut book = Book::default();
        for entry in std::fs::read_dir(data.users_dir())? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let Some(user) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            book.accounts.insert(user);
        }
        book.waitlist = read_waitlist(&data.waitlist_file())?
            .into_iter()
            .filter(|(user, _)| !book.accounts.contains(user))
            .collect();
        Ok(Self {
            data: Some(data),
            settings,
            disk,
            clock,
            book: Mutex::new(book),
            disk_seen: Mutex::new(None),
        })
    }

    /// The settings it follows.
    pub fn settings(&self) -> AdmissionSettings {
        self.settings
    }

    /// Accounts held now.
    pub fn accounts(&self) -> usize {
        lock(&self.book).accounts.len()
    }

    /// Admits `user` if they have an account or there is room for one (and
    /// the disk is under the mark), making their folder; otherwise puts them
    /// on the waitlist and answers [`Refusal::Waitlisted`].
    pub fn admit(&self, user: &str) -> Result<(), Refusal> {
        self.standing(user).and_then(|standing| match standing {
            Standing::Active => Ok(()),
            Standing::Waitlisted { .. } => Err(Refusal::Waitlisted),
        })
    }

    /// Where `user` stands, admitting them first if they can be (see
    /// [`Self::admit`]).
    pub fn standing(&self, user: &str) -> Result<Standing, Refusal> {
        let Some(data) = &self.data else {
            return Ok(Standing::Active);
        };
        let mut book = lock(&self.book);
        if book.accounts.contains(user) {
            return Ok(Standing::Active);
        }
        let queued = book.waitlist.iter().position(|(u, _)| u == user);
        let ahead = queued.unwrap_or(book.waitlist.len());
        let free = self
            .settings
            .max_accounts
            .saturating_sub(book.accounts.len());
        if ahead < free && !self.disk_is_past_mark() {
            if let Err(e) = std::fs::create_dir_all(data.user_dir(user)) {
                tracing::error!(error = %e, "could not make a new account's folder");
                return Err(Refusal::NoFolder);
            }
            book.accounts.insert(user.to_owned());
            if queued.is_some() {
                book.waitlist.retain(|(u, _)| u != user);
                write_waitlist(&data.waitlist_file(), &book.waitlist);
            }
            tracing::info!(accounts = book.accounts.len(), "admitted a new account");
            return Ok(Standing::Active);
        }
        if queued.is_none() {
            book.waitlist.push((user.to_owned(), unix_now()));
            write_waitlist(&data.waitlist_file(), &book.waitlist);
            tracing::info!(
                waiting = book.waitlist.len(),
                "a new user joined the waitlist"
            );
        }
        Ok(Standing::Waitlisted {
            position: ahead + 1,
        })
    }

    /// Whether commands that write may run: the data volume is under the
    /// high-water mark. A volume that cannot be measured counts as under it
    /// (and is logged), so a failed `statvfs` does not stop every user.
    pub fn disk_ok(&self) -> bool {
        !self.disk_is_past_mark()
    }

    fn disk_is_past_mark(&self) -> bool {
        let Some(data) = &self.data else {
            return false;
        };
        if self.settings.disk_high_water >= 100 {
            return false;
        }
        let now = self.clock.now();
        let mut seen = lock(&self.disk_seen);
        if let Some((at, past)) = *seen {
            if now.saturating_duration_since(at) < DISK_CHECK_EVERY {
                return past;
            }
        }
        let past = match self.disk.usage(data.root()) {
            Ok(usage) => usage.is_past(self.settings.disk_high_water),
            Err(e) => {
                tracing::warn!(error = %e, "could not measure the data volume");
                false
            }
        };
        if past {
            tracing::warn!(
                mark = self.settings.disk_high_water,
                "the data volume is past its high-water mark; writes are paused"
            );
        }
        *seen = Some((now, past));
        past
    }
}

/// The key a sign-in attempt is rate-limited under: the connecting address,
/// or, behind a reverse proxy that appends the client's address to
/// `X-Forwarded-For` (Caddy and nginx do), that header's last entry. Only
/// trust the header behind such a proxy: anyone can send it.
pub fn client_key(headers: &HeaderMap, peer: Option<SocketAddr>, behind_proxy: bool) -> String {
    let forwarded = behind_proxy
        .then(|| {
            headers
                .get_all("x-forwarded-for")
                .iter()
                .filter_map(|v| v.to_str().ok())
                .flat_map(|v| v.split(','))
                .last()
                .and_then(|ip| ip.trim().parse::<IpAddr>().ok())
        })
        .flatten();
    match forwarded.or(peer.map(|p| p.ip())) {
        Some(ip) => format!("ip:{ip}"),
        None => "ip:unknown".to_owned(),
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Writes `bytes` to `path` through a temporary file and a rename, so a
/// crash leaves the old file or the new one.
fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp: PathBuf = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

fn write_waitlist(path: &Path, waitlist: &[(String, u64)]) {
    let text: String = waitlist
        .iter()
        .map(|(user, at)| format!("{user} {at}\n"))
        .collect();
    if let Err(e) = write_atomic(path, text.as_bytes()) {
        // The places held in memory still order this run; a restart would
        // lose only the newest.
        tracing::error!(error = %e, "could not save the waitlist");
    }
}

fn read_waitlist(path: &Path) -> io::Result<Vec<(String, u64)>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut seen = HashSet::new();
    Ok(text
        .lines()
        .filter_map(|line| {
            let (user, at) = line.split_once(' ')?;
            Some((user.to_owned(), at.trim().parse().ok()?))
        })
        .filter(|(user, _)| seen.insert(user.clone()))
        .collect())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use axum::http::HeaderValue;

    use super::*;

    /// A volume whose fill the test sets, counting how often it is measured.
    #[derive(Default)]
    struct FakeDisk {
        used_percent: AtomicU64,
        reads: AtomicU64,
    }

    impl FakeDisk {
        fn fill(&self, percent: u64) {
            self.used_percent.store(percent, Ordering::SeqCst);
        }
    }

    impl Disk for FakeDisk {
        fn usage(&self, _: &Path) -> io::Result<DiskUsage> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            Ok(DiskUsage {
                total: 1000,
                available: 1000 - self.used_percent.load(Ordering::SeqCst) * 10,
            })
        }
    }

    #[derive(Default)]
    struct FakeClock(Mutex<Option<Instant>>);

    impl FakeClock {
        fn advance(&self, by: Duration) {
            let mut at = lock(&self.0);
            *at = Some(at.unwrap_or_else(Instant::now) + by);
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> Instant {
            *lock(&self.0).get_or_insert_with(Instant::now)
        }
    }

    struct Rig {
        root: tempfile::TempDir,
        disk: Arc<FakeDisk>,
        clock: Arc<FakeClock>,
    }

    impl Rig {
        fn new() -> Self {
            Self {
                root: tempfile::tempdir().expect("tempdir"),
                disk: Arc::new(FakeDisk::default()),
                clock: Arc::new(FakeClock::default()),
            }
        }

        fn data(&self) -> DataRoot {
            DataRoot::new(self.root.path())
        }

        fn admission(&self, max_accounts: usize) -> Admission {
            let settings = AdmissionSettings {
                max_accounts,
                disk_high_water: 85,
            };
            Admission::load_with(self.data(), settings, self.disk.clone(), self.clock.clone())
                .expect("load")
        }
    }

    #[test]
    fn accounts_are_admitted_up_to_the_cap_then_users_wait_in_order() {
        let rig = Rig::new();
        let adm = rig.admission(2);
        assert_eq!(adm.standing("ann"), Ok(Standing::Active));
        assert_eq!(adm.standing("bob"), Ok(Standing::Active));
        assert!(
            rig.data().user_dir("ann").is_dir(),
            "an account is a folder"
        );
        assert_eq!(
            adm.standing("carl"),
            Ok(Standing::Waitlisted { position: 1 })
        );
        assert_eq!(adm.admit("dora"), Err(Refusal::Waitlisted));
        assert_eq!(
            adm.standing("carl"),
            Ok(Standing::Waitlisted { position: 1 }),
            "asking again keeps the place"
        );
        assert!(
            !rig.data().user_dir("carl").exists(),
            "no folder for a waiter"
        );
        assert_eq!(
            adm.standing("ann"),
            Ok(Standing::Active),
            "existing accounts stay"
        );
        assert_eq!(adm.accounts(), 2);
    }

    #[test]
    fn a_raised_cap_admits_the_earliest_waiter_first() {
        let rig = Rig::new();
        {
            let adm = rig.admission(1);
            adm.admit("ann").expect("first account");
            assert_eq!(adm.admit("bob"), Err(Refusal::Waitlisted));
            assert_eq!(adm.admit("carl"), Err(Refusal::Waitlisted));
        }
        let adm = rig.admission(2);
        assert_eq!(
            adm.standing("carl"),
            Ok(Standing::Waitlisted { position: 2 }),
            "bob joined first, so carl still waits"
        );
        assert_eq!(adm.standing("bob"), Ok(Standing::Active));
        assert_eq!(
            adm.standing("carl"),
            Ok(Standing::Waitlisted { position: 1 })
        );
    }

    #[test]
    fn the_count_and_the_waitlist_survive_a_restart() {
        let rig = Rig::new();
        {
            let adm = rig.admission(1);
            adm.admit("ann").expect("first account");
            assert_eq!(adm.admit("bob"), Err(Refusal::Waitlisted));
        }
        let adm = rig.admission(1);
        assert_eq!(adm.accounts(), 1);
        assert_eq!(
            adm.standing("bob"),
            Ok(Standing::Waitlisted { position: 1 })
        );
    }

    #[test]
    fn past_the_disk_mark_no_account_is_made_and_writes_stop() {
        let rig = Rig::new();
        let adm = rig.admission(100);
        adm.admit("ann").expect("room");
        rig.disk.fill(85);
        rig.clock.advance(DISK_CHECK_EVERY);
        assert!(!adm.disk_ok());
        assert_eq!(adm.admit("bob"), Err(Refusal::Waitlisted));
        assert_eq!(
            adm.admit("ann"),
            Ok(()),
            "an existing account still signs in"
        );
        rig.disk.fill(84);
        assert!(!adm.disk_ok(), "the last measure holds for a while");
        rig.clock.advance(DISK_CHECK_EVERY);
        assert!(adm.disk_ok());
        assert_eq!(
            adm.admit("bob"),
            Ok(()),
            "bob is first in line once there is room"
        );
    }

    #[test]
    fn the_disk_is_measured_at_most_every_few_seconds() {
        let rig = Rig::new();
        let adm = rig.admission(100);
        for _ in 0..50 {
            assert!(adm.disk_ok());
        }
        assert_eq!(rig.disk.reads.load(Ordering::SeqCst), 1);
        rig.clock.advance(DISK_CHECK_EVERY);
        assert!(adm.disk_ok());
        assert_eq!(rig.disk.reads.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_mark_of_100_and_no_data_root_refuse_nothing() {
        assert!(DiskUsage {
            total: 10,
            available: 0
        }
        .is_past(99));
        assert!(!DiskUsage {
            total: 10,
            available: 0
        }
        .is_past(100));
        assert!(!DiskUsage {
            total: 0,
            available: 0
        }
        .is_past(50));
        let adm = Admission::open();
        assert!(adm.disk_ok());
        assert_eq!(adm.standing("anyone"), Ok(Standing::Active));
    }

    #[test]
    fn the_client_key_trusts_forwarded_for_only_behind_a_proxy() {
        let peer: SocketAddr = "10.0.0.1:5000".parse().expect("addr");
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("1.1.1.1, 203.0.113.7"),
        );
        assert_eq!(client_key(&headers, Some(peer), false), "ip:10.0.0.1");
        assert_eq!(client_key(&headers, Some(peer), true), "ip:203.0.113.7");
        headers.insert("x-forwarded-for", HeaderValue::from_static("junk"));
        assert_eq!(client_key(&headers, Some(peer), true), "ip:10.0.0.1");
        assert_eq!(client_key(&HeaderMap::new(), None, false), "ip:unknown");
    }
}
