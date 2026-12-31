//! Who may have an account, and when the server stops taking new work
//! (ADR 0013 §7, issue #1194; account deletion's bookkeeping, #1195).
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
//! A deleted account leaves a tombstone, `<data-root>/deleted/<id>` holding
//! the deletion time: while it stands that id is refused everywhere, so a
//! sign-in token issued before the deletion cannot make the account again.
//! It is removed after [`TOMBSTONE_KEEP`], longer than any Supabase access
//! token lives. A deletion that has started always finishes everywhere: one
//! that stopped half way (a crash) is finished at the next start or sweep.
//! Until the user's sign-in record is deleted at Supabase the tombstone says
//! so (`<unix-seconds> sign-in`, [`OWES_SIGN_IN`]); such a tombstone never
//! expires, and the sweep deletes the record ([`Admission::owed_sign_ins`],
//! `account::finish_sign_in_deletions`). The waitlist file is rewritten
//! without a deleted id, so no line of a deleted person comes back when
//! their tombstone expires.
//!
//! Without a data root (local dev) everyone is admitted and nothing is
//! counted.

use std::collections::{HashMap, HashSet};
use std::io;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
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

/// How long a deleted account's id stays refused: a week (the longest
/// access-token lifetime Supabase allows) and a day.
pub const TOMBSTONE_KEEP: Duration = Duration::from_secs(8 * 24 * 60 * 60);

/// The word a tombstone carries after its time while the user's sign-in
/// record at Supabase is still to be deleted.
pub const OWES_SIGN_IN: &str = "sign-in";

/// Sign-in attempts one client address may make at once.
pub const SIGN_IN_BURST: u32 = 20;

/// Sign-in attempts a minute one client address's allowance refills by.
pub const SIGN_IN_PER_MINUTE: u32 = 20;

/// Users the waitlist holds at most. Past it a new user is still refused
/// (403, waitlisted) but not given a place, so the file cannot grow without
/// bound from accounts made at Supabase.
pub const MAX_WAITLIST: usize = 10_000;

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

/// The accounts, the waitlist and the tombstones, as last read or written.
#[derive(Default)]
struct Book {
    accounts: HashSet<String>,
    /// In the order they joined, with the Unix second they did.
    waitlist: Vec<(String, u64)>,
    /// Deleted ids and the Unix second they were deleted.
    deleted: HashMap<String, u64>,
    /// Deleted ids whose sign-in record is still to be deleted at Supabase.
    owes_sign_in: HashSet<String>,
    /// Deletions a request of this process is carrying out now, which the
    /// sweep leaves to it: the request may still take the deletion back.
    in_progress: HashSet<String>,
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
    /// disk and clock. Finishes any deletion a crash left half done.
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
        std::fs::create_dir_all(data.deleted_dir())?;
        let (deleted, owes_sign_in) = read_tombstones(&data.deleted_dir())?;
        let mut book = Book {
            deleted,
            owes_sign_in,
            ..Book::default()
        };
        for entry in std::fs::read_dir(data.users_dir())? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let Some(user) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !book.deleted.contains_key(&user) {
                book.accounts.insert(user);
            }
        }
        book.waitlist = read_waitlist(&data.waitlist_file())?
            .into_iter()
            .filter(|(user, _)| !book.accounts.contains(user) && !book.deleted.contains_key(user))
            .collect();
        let admission = Self {
            data: Some(data),
            settings,
            disk,
            clock,
            book: Mutex::new(book),
            disk_seen: Mutex::new(None),
        };
        admission.finish_deletions();
        Ok(admission)
    }

    /// The settings it follows.
    pub fn settings(&self) -> AdmissionSettings {
        self.settings
    }

    /// Accounts held now.
    pub fn accounts(&self) -> usize {
        lock(&self.book).accounts.len()
    }

    /// How many wait on the waitlist now, for the operator's counts (#1358).
    pub fn waiting(&self) -> usize {
        lock(&self.book).waitlist.len()
    }

    /// The percent of the data volume in use, as the high-water mark counts
    /// it (total less what an unprivileged process may still write), for the
    /// operator's counts (#1358). `None` with no data root or when it cannot
    /// be measured.
    pub fn disk_used_percent(&self) -> Option<u64> {
        let usage = self.disk.usage(self.data.as_ref()?.root()).ok()?;
        if usage.total == 0 {
            return None;
        }
        let used = u128::from(usage.total.saturating_sub(usage.available));
        Some((used * 100 / u128::from(usage.total)) as u64)
    }

    /// Admits `user` if they have an account or there is room for one (and
    /// the disk is under the mark), making their folder; otherwise puts them
    /// on the waitlist and answers [`Refusal::Waitlisted`]. A deleted id is
    /// [`Refusal::Deleted`].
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
        if book.deleted.contains_key(user) {
            return Err(Refusal::Deleted);
        }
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
            tools::counters::bump("accounts", "created");
            return Ok(Standing::Active);
        }
        if queued.is_none() {
            if book.waitlist.len() >= MAX_WAITLIST {
                tracing::warn!("the waitlist is full; a new user was turned away");
                tools::counters::refused("waitlist_full");
                return Ok(Standing::Waitlisted {
                    position: ahead + 1,
                });
            }
            let entry = (user.to_owned(), unix_now());
            append_waitlist(&data.waitlist_file(), &entry);
            book.waitlist.push(entry);
            tools::counters::bump("accounts", "waitlisted");
            tracing::info!(
                waiting = book.waitlist.len(),
                "a new user joined the waitlist"
            );
        }
        Ok(Standing::Waitlisted {
            position: ahead + 1,
        })
    }

    /// Whether `user` was deleted (and the tombstone still stands).
    pub fn is_deleted(&self, user: &str) -> bool {
        lock(&self.book).deleted.contains_key(user)
    }

    /// Whether commands that write may run: the data volume is under the
    /// high-water mark. A volume that cannot be measured counts as past it
    /// (logged as an error): writes stop rather than risk filling the disk.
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
                tracing::error!(error = %e, "could not measure the data volume; writes are paused");
                true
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

    /// Starts deleting `user`: writes their tombstone, so from now on every
    /// request of theirs is refused, and takes them off the account list
    /// and the waitlist. The tombstone owes the sign-in record's deletion
    /// until [`Self::sign_in_deleted`]. Their folder stays until
    /// [`Self::finish_delete`].
    ///
    /// `Ok(false)`, with nothing changed, while a deletion of `user` is
    /// already being carried out: a second one would hand the first to the
    /// sweep (or take its tombstone back) when it ended.
    pub fn begin_delete(&self, user: &str) -> io::Result<bool> {
        let mut book = lock(&self.book);
        if book.in_progress.contains(user) {
            return Ok(false);
        }
        let now = unix_now();
        if let Some(data) = &self.data {
            write_atomic(
                &data.tombstone(user),
                format!("{now} {OWES_SIGN_IN}").as_bytes(),
            )?;
        }
        book.deleted.insert(user.to_owned(), now);
        book.owes_sign_in.insert(user.to_owned());
        book.in_progress.insert(user.to_owned());
        Ok(true)
    }

    /// Records that `user`'s sign-in record is deleted (or never existed):
    /// the tombstone keeps only its time, and expires as usual. If it cannot
    /// be rewritten the sweep deletes the record again, which Supabase
    /// answers as already gone.
    pub fn sign_in_deleted(&self, user: &str) {
        let mut book = lock(&self.book);
        book.in_progress.remove(user);
        let Some(&at) = book.deleted.get(user) else {
            return;
        };
        if let Some(data) = &self.data {
            if let Err(e) = write_atomic(&data.tombstone(user), at.to_string().as_bytes()) {
                tracing::error!(error = %e, "could not record a deleted sign-in; the sweep retries");
                return;
            }
        }
        book.owes_sign_in.remove(user);
    }

    /// Deleted users whose sign-in record is still to be deleted, leaving
    /// out a deletion a request is carrying out now.
    pub fn owed_sign_ins(&self) -> Vec<String> {
        let book = lock(&self.book);
        let mut owed: Vec<String> = book
            .owes_sign_in
            .difference(&book.in_progress)
            .cloned()
            .collect();
        owed.sort();
        owed
    }

    /// Undoes [`Self::begin_delete`] when the deletion could not go ahead
    /// (the sign-in record could not be deleted): the account stands as it
    /// was, and this answers true. If the tombstone cannot be removed it
    /// would finish the deletion at the next start, so the deletion goes
    /// ahead now instead: the user stays deleted, the sweep takes it over,
    /// and this answers false.
    pub fn cancel_delete(&self, user: &str) -> bool {
        let mut book = lock(&self.book);
        book.in_progress.remove(user);
        if let Some(data) = &self.data {
            match std::fs::remove_file(data.tombstone(user)) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => {
                    tracing::error!(
                        error = %e,
                        "could not take back a deletion's tombstone; the deletion goes ahead"
                    );
                    return false;
                }
            }
        }
        book.deleted.remove(user);
        book.owes_sign_in.remove(user);
        true
    }

    /// Hands a deletion a request was carrying out over to the sweep, as it
    /// stands: called when the request's task ends however it ends, so a
    /// panic cannot leave the deletion unfinished until the next start.
    /// Does nothing once the request finished or took the deletion back.
    pub fn release(&self, user: &str) {
        lock(&self.book).in_progress.remove(user);
    }

    /// Deletes `user`'s folder and their waitlist place. The tombstone
    /// stays for [`TOMBSTONE_KEEP`]. If the folder cannot be removed now,
    /// the next sweep tries again.
    pub fn finish_delete(&self, user: &str) -> io::Result<()> {
        {
            let mut book = lock(&self.book);
            if book.accounts.remove(user) {
                tools::counters::bump("accounts", "deleted");
            }
            let Some(data) = &self.data else {
                return Ok(());
            };
            if book.waitlist.iter().any(|(u, _)| u == user) {
                book.waitlist.retain(|(u, _)| u != user);
                write_waitlist(&data.waitlist_file(), &book.waitlist);
            }
        }
        // Outside the book's lock, which every request's admission takes: a
        // folder of gigabytes takes a while to remove. The tombstone keeps
        // the id refused meanwhile, so nothing makes the folder again.
        match &self.data {
            Some(data) => remove_leftovers(data, user),
            None => Ok(()),
        }
    }

    /// Removes the files of deleted accounts that are still on disk, their
    /// lines in the waitlist file, and tombstones older than
    /// [`TOMBSTONE_KEEP`] that owe nothing more. Run at start and by the
    /// sweeper.
    pub fn finish_deletions(&self) {
        let Some(data) = &self.data else {
            return;
        };
        let now = unix_now();
        let mut book = lock(&self.book);
        // The book left deleted ids out of the waitlist when it was read; the
        // file must drop them too, or a line returns once the tombstone goes.
        match read_waitlist(&data.waitlist_file()) {
            Ok(saved) if saved.iter().any(|(u, _)| book.deleted.contains_key(u)) => {
                let book = &mut *book;
                book.waitlist.retain(|(u, _)| !book.deleted.contains_key(u));
                write_waitlist(&data.waitlist_file(), &book.waitlist);
            }
            Ok(_) => {}
            Err(e) => tracing::error!(error = %e, "could not read the waitlist"),
        }
        // A deletion a request is carrying out is left to it: the request
        // may still take it back ([`Self::cancel_delete`]), and then the
        // account must be there as it was.
        let deleted: Vec<(String, u64)> = book
            .deleted
            .iter()
            .filter(|(user, _)| !book.in_progress.contains(*user))
            .map(|(user, at)| (user.clone(), *at))
            .collect();
        // The files go outside the book's lock, which every request's
        // admission takes. A deleted id stays refused, so nothing makes
        // its folder again meanwhile, and only a request's own deletion
        // marks an id in progress, which a deleted id cannot start.
        drop(book);
        let removed: Vec<(String, u64)> = deleted
            .into_iter()
            .filter(|(user, _)| match remove_leftovers(data, user) {
                Ok(()) => true,
                Err(e) => {
                    tracing::error!(error = %e, "could not remove a deleted account's files");
                    false
                }
            })
            .collect();
        let mut book = lock(&self.book);
        let mut expired = Vec::new();
        for (user, at) in &removed {
            if book.owes_sign_in.contains(user) || book.in_progress.contains(user) {
                // Kept until the sign-in record is gone, so the id stays
                // refused while it can still sign in.
                continue;
            }
            if now.saturating_sub(*at) >= TOMBSTONE_KEEP.as_secs() {
                expired.push(user.clone());
            }
        }
        for user in expired {
            match std::fs::remove_file(data.tombstone(&user)) {
                Ok(()) => {
                    book.deleted.remove(&user);
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    book.deleted.remove(&user);
                }
                Err(e) => tracing::error!(error = %e, "could not remove an old tombstone"),
            }
        }
    }

    /// Calls [`Self::finish_deletions`] every `period` until dropped.
    pub fn spawn_sweeper(self: &Arc<Self>, period: Duration) -> tokio::task::JoinHandle<()> {
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(period);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                let Some(admission) = weak.upgrade() else {
                    return;
                };
                tokio::task::spawn_blocking(move || admission.finish_deletions());
            }
        })
    }
}

/// The key a sign-in attempt is rate-limited under: the client's address,
/// with an IPv6 address cut to its /64 (one host usually holds a whole
/// /64). With `proxy_hops` reverse proxies in front, each appending the
/// address it saw to `X-Forwarded-For` (Caddy, nginx and Cloudflare do), the
/// client is the entry `proxy_hops` from the end: 1 for nginx alone, 2 for
/// Cloudflare then nginx. Entries before it are whatever the client sent. A
/// header too short for the hops falls back to the connecting address. Set
/// hops only when the proxy alone can reach the port (firewall it): a client
/// that reaches the port directly can write any address there.
pub fn client_key(headers: &HeaderMap, peer: Option<SocketAddr>, proxy_hops: usize) -> String {
    let forwarded = (proxy_hops > 0)
        .then(|| {
            let hops: Vec<&str> = headers
                .get_all("x-forwarded-for")
                .iter()
                .filter_map(|v| v.to_str().ok())
                .flat_map(|v| v.split(','))
                .map(str::trim)
                .collect();
            let at = hops.len().checked_sub(proxy_hops)?;
            hops.get(at)?.parse::<IpAddr>().ok()
        })
        .flatten();
    match forwarded.or(peer.map(|p| p.ip())) {
        Some(IpAddr::V6(ip)) => match ip.to_ipv4_mapped() {
            Some(v4) => format!("ip:{v4}"),
            None => {
                let net = u128::from(ip) & !(u128::from(u64::MAX));
                format!("ip:{}/64", Ipv6Addr::from(net))
            }
        },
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

fn remove_dir_if_present(dir: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Removes everything a deleted `user` left under the data root except
/// their tombstone, which stays for [`TOMBSTONE_KEEP`] so their old tokens
/// stay refused: their folder, the day's usage counts and any half-sent
/// upload. Deleting an account wipes all of it, usage counts included (the
/// owner's choice on #1262), so signing up again starts afresh.
fn remove_leftovers(data: &DataRoot, user: &str) -> io::Result<()> {
    remove_dir_if_present(&data.user_dir(user))?;
    let usage = data.usage_file(user);
    remove_file_if_present(&usage)?;
    // A save cut short leaves its temporary copy (`UsageLedger::save`).
    remove_file_if_present(&usage.with_extension("json.tmp"))?;
    remove_dir_if_present(&data.staging_dir().join(user))
}

fn remove_file_if_present(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Writes `bytes` to `path` through a temporary file and a rename, so a
/// crash leaves the old file or the new one.
fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let tmp: PathBuf = path.with_extension("tmp");
    // Synced before the rename, and the folder after it: a power cut could
    // otherwise leave a new tombstone empty, which reads as one that owes
    // nothing, so a sign-in record due for deletion would be kept.
    let mut file = std::fs::File::create(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path)?;
    // The file is in place now, so a folder that can't be synced (some
    // mounts refuse it) is only warned about: failing here would report a
    // write that happened as one that did not.
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        if let Err(e) = std::fs::File::open(dir).and_then(|d| d.sync_all()) {
            tracing::warn!(error = %e, "could not sync the folder of a file just written");
        }
    }
    Ok(())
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

/// Adds one line to the waitlist; a join never rewrites the file.
fn append_waitlist(path: &Path, (user, at): &(String, u64)) {
    use std::io::Write as _;
    let appended = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut f| writeln!(f, "{user} {at}"));
    if let Err(e) = appended {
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

/// The tombstones in `dir`: each deleted id with its time, and the ids whose
/// tombstone still owes the sign-in record's deletion.
fn read_tombstones(dir: &Path) -> io::Result<(HashMap<String, u64>, HashSet<String>)> {
    let mut deleted = HashMap::new();
    let mut owes_sign_in = HashSet::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let Some(user) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if user.ends_with(".tmp") {
            continue;
        }
        let text = std::fs::read_to_string(entry.path()).unwrap_or_default();
        let mut words = text.split_whitespace();
        // An unreadable time counts as now: kept the full time.
        let at = words
            .next()
            .and_then(|t| t.parse().ok())
            .unwrap_or_else(unix_now);
        if words.any(|w| w == OWES_SIGN_IN) {
            owes_sign_in.insert(user.clone());
        }
        deleted.insert(user, at);
    }
    Ok((deleted, owes_sign_in))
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
    fn a_deleted_account_is_refused_and_its_folder_goes() {
        let rig = Rig::new();
        let adm = rig.admission(1);
        adm.admit("ann").expect("room");
        std::fs::write(rig.data().user_dir("ann").join("f"), b"x").expect("write");
        adm.begin_delete("ann").expect("tombstone");
        assert_eq!(adm.admit("ann"), Err(Refusal::Deleted));
        adm.finish_delete("ann").expect("rm");
        assert!(!rig.data().user_dir("ann").exists());
        assert_eq!(adm.accounts(), 0);
        assert_eq!(adm.admit("bob"), Ok(()), "the place is free again");
        let reloaded = rig.admission(5);
        assert_eq!(
            reloaded.admit("ann"),
            Err(Refusal::Deleted),
            "the tombstone outlives a restart"
        );
    }

    #[test]
    fn a_cancelled_deletion_leaves_the_account_as_it_was() {
        let rig = Rig::new();
        let adm = rig.admission(1);
        adm.admit("ann").expect("room");
        adm.begin_delete("ann").expect("tombstone");
        adm.cancel_delete("ann");
        assert_eq!(adm.admit("ann"), Ok(()));
        assert!(rig.data().user_dir("ann").is_dir());
        assert!(!rig.data().tombstone("ann").exists());
    }

    /// The sweep leaves a deletion a request is carrying out to it: run while
    /// the request still waits on the workspace or on Supabase, it must not
    /// take the files of an account the request may yet give back.
    #[test]
    fn the_sweep_leaves_a_deletion_in_progress_alone() {
        let rig = Rig::new();
        let adm = rig.admission(1);
        adm.admit("ann").expect("room");
        let take = rig.data().user_dir("ann").join("take.wav");
        std::fs::write(&take, b"audio").expect("a file");
        adm.begin_delete("ann").expect("tombstone");
        adm.finish_deletions();
        assert!(
            take.is_file(),
            "the sweep took an account still being deleted"
        );
        assert!(adm.cancel_delete("ann"));
        assert_eq!(adm.admit("ann"), Ok(()));
        assert!(take.is_file(), "given back whole");

        // Once the request lets go, the sweep finishes it.
        adm.begin_delete("ann").expect("tombstone");
        adm.release("ann");
        adm.finish_deletions();
        assert!(!rig.data().user_dir("ann").exists());
    }

    #[test]
    fn a_deletion_cut_short_is_finished_at_the_next_start() {
        let rig = Rig::new();
        {
            let adm = rig.admission(1);
            adm.admit("ann").expect("room");
            adm.begin_delete("ann").expect("tombstone");
            // The process stops here, before finish_delete, with the day's
            // usage counts and a half-sent upload on disk.
        }
        let data = rig.data();
        std::fs::create_dir_all(data.usage_file("ann").parent().expect("parent")).expect("mkdir");
        std::fs::write(data.usage_file("ann"), b"{}").expect("write");
        let tmp = data.usage_file("ann").with_extension("json.tmp");
        std::fs::write(&tmp, b"{}").expect("write");
        std::fs::create_dir_all(data.staging_dir().join("ann")).expect("mkdir");
        assert!(data.user_dir("ann").is_dir());
        let adm = rig.admission(1);
        assert!(!data.user_dir("ann").exists());
        assert!(!data.usage_file("ann").exists(), "usage counts go (#1262)");
        assert!(!tmp.exists(), "a save cut short goes too");
        assert!(!data.staging_dir().join("ann").exists());
        assert!(data.tombstone("ann").exists(), "the tombstone stays");
        assert_eq!(adm.accounts(), 0);
    }

    #[test]
    fn old_tombstones_are_removed_and_recent_ones_kept() {
        let rig = Rig::new();
        let data = rig.data();
        std::fs::create_dir_all(data.deleted_dir()).expect("mkdir");
        let old = unix_now() - TOMBSTONE_KEEP.as_secs();
        std::fs::write(data.tombstone("old"), old.to_string()).expect("write");
        std::fs::write(data.tombstone("new"), unix_now().to_string()).expect("write");
        let adm = rig.admission(5);
        assert!(!adm.is_deleted("old"));
        assert!(!data.tombstone("old").exists());
        assert!(adm.is_deleted("new"));
    }

    #[test]
    fn a_waiter_who_deletes_their_account_leaves_the_queue() {
        let rig = Rig::new();
        let adm = rig.admission(0);
        assert_eq!(adm.admit("ann"), Err(Refusal::Waitlisted));
        assert_eq!(adm.admit("bob"), Err(Refusal::Waitlisted));
        adm.begin_delete("ann").expect("tombstone");
        adm.finish_delete("ann").expect("nothing to remove");
        assert_eq!(
            adm.standing("bob"),
            Ok(Standing::Waitlisted { position: 1 })
        );
        let saved = std::fs::read_to_string(rig.data().waitlist_file()).expect("read");
        assert!(!saved.contains("ann"), "{saved}");
    }

    #[test]
    fn a_waiter_whose_deletion_was_cut_short_never_returns_to_the_queue() {
        let rig = Rig::new();
        {
            let adm = rig.admission(0);
            assert_eq!(adm.admit("ann"), Err(Refusal::Waitlisted));
            assert_eq!(adm.admit("bob"), Err(Refusal::Waitlisted));
            adm.begin_delete("ann").expect("tombstone");
            // The process stops here, before finish_delete.
        }
        let adm = rig.admission(0);
        let saved = std::fs::read_to_string(rig.data().waitlist_file()).expect("read");
        assert!(!saved.contains("ann"), "the start drops the line: {saved}");
        drop(adm);
        // Long after: the tombstone expires once nothing more is owed.
        let old = unix_now() - TOMBSTONE_KEEP.as_secs();
        std::fs::write(rig.data().tombstone("ann"), old.to_string()).expect("age");
        let adm = rig.admission(0);
        assert!(!adm.is_deleted("ann"), "the tombstone went");
        assert_eq!(
            adm.standing("bob"),
            Ok(Standing::Waitlisted { position: 1 }),
            "ann did not come back ahead of bob"
        );
    }

    #[test]
    fn a_tombstone_owes_the_sign_in_until_it_is_deleted_and_never_expires_before() {
        let rig = Rig::new();
        {
            let adm = rig.admission(5);
            adm.admit("ann").expect("room");
            adm.begin_delete("ann").expect("tombstone");
            assert!(
                adm.owed_sign_ins().is_empty(),
                "the request carrying the deletion out owns it"
            );
            // The process stops before the Supabase call.
        }
        let saved = std::fs::read_to_string(rig.data().tombstone("ann")).expect("read");
        assert!(saved.ends_with(&format!(" {OWES_SIGN_IN}")), "{saved}");
        // Aged past the keep time while still owed: it stays.
        let old = unix_now() - TOMBSTONE_KEEP.as_secs();
        std::fs::write(rig.data().tombstone("ann"), format!("{old} {OWES_SIGN_IN}")).expect("age");
        let adm = rig.admission(5);
        assert!(
            !rig.data().user_dir("ann").exists(),
            "the files went at start"
        );
        assert!(adm.is_deleted("ann"), "an owed tombstone does not expire");
        assert_eq!(adm.owed_sign_ins(), vec!["ann".to_owned()]);
        adm.sign_in_deleted("ann");
        assert!(adm.owed_sign_ins().is_empty());
        assert_eq!(
            std::fs::read_to_string(rig.data().tombstone("ann")).expect("read"),
            old.to_string()
        );
        adm.finish_deletions();
        assert!(!adm.is_deleted("ann"), "now it expires");
    }

    #[test]
    fn a_cancelled_deletion_owes_nothing() {
        let rig = Rig::new();
        let adm = rig.admission(5);
        adm.admit("ann").expect("room");
        adm.begin_delete("ann").expect("tombstone");
        assert!(adm.cancel_delete("ann"));
        assert!(adm.owed_sign_ins().is_empty());
        assert!(rig.admission(5).owed_sign_ins().is_empty());
    }

    /// A tombstone that cannot be taken back would delete the account at
    /// the next start; the deletion goes ahead now instead, and the sweep
    /// owes the sign-in.
    #[test]
    fn a_deletion_whose_tombstone_cannot_be_taken_back_goes_ahead() {
        let rig = Rig::new();
        let adm = rig.admission(5);
        adm.admit("ann").expect("room");
        adm.begin_delete("ann").expect("tombstone");
        // A folder in the tombstone's place cannot be removed as a file,
        // root or not.
        let stone = rig.data().tombstone("ann");
        std::fs::remove_file(&stone).expect("remove");
        std::fs::create_dir_all(stone.join("stuck")).expect("folder");
        assert!(!adm.cancel_delete("ann"));
        assert!(adm.is_deleted("ann"));
        assert_eq!(adm.owed_sign_ins(), vec!["ann".to_owned()]);
    }

    #[test]
    fn a_released_deletion_is_left_to_the_sweep() {
        let rig = Rig::new();
        let adm = rig.admission(5);
        adm.admit("ann").expect("room");
        adm.begin_delete("ann").expect("tombstone");
        assert!(adm.owed_sign_ins().is_empty(), "the request carries it out");
        adm.release("ann");
        assert_eq!(adm.owed_sign_ins(), vec!["ann".to_owned()]);
        assert!(adm.is_deleted("ann"));
    }

    #[test]
    fn the_client_key_trusts_forwarded_for_only_for_the_proxy_hops() {
        let peer: SocketAddr = "10.0.0.1:5000".parse().expect("addr");
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("6.6.6.6, 203.0.113.7, 198.51.100.9"),
        );
        assert_eq!(client_key(&headers, Some(peer), 0), "ip:10.0.0.1");
        assert_eq!(client_key(&headers, Some(peer), 1), "ip:198.51.100.9");
        assert_eq!(
            client_key(&headers, Some(peer), 2),
            "ip:203.0.113.7",
            "Cloudflare then nginx: the client is two from the end"
        );
        assert_eq!(
            client_key(&headers, Some(peer), 4),
            "ip:10.0.0.1",
            "too short"
        );
        headers.insert("x-forwarded-for", HeaderValue::from_static("junk"));
        assert_eq!(client_key(&headers, Some(peer), 1), "ip:10.0.0.1");
        assert_eq!(client_key(&HeaderMap::new(), None, 0), "ip:unknown");
    }

    #[test]
    fn ipv6_clients_share_a_bucket_per_64() {
        let a: SocketAddr = "[2001:db8:1:2:aaaa::1]:1".parse().expect("addr");
        let b: SocketAddr = "[2001:db8:1:2:ffff::9]:1".parse().expect("addr");
        let other: SocketAddr = "[2001:db8:1:3::1]:1".parse().expect("addr");
        let mapped: SocketAddr = "[::ffff:203.0.113.7]:1".parse().expect("addr");
        let none = HeaderMap::new();
        assert_eq!(client_key(&none, Some(a), 0), "ip:2001:db8:1:2::/64");
        assert_eq!(client_key(&none, Some(a), 0), client_key(&none, Some(b), 0));
        assert_ne!(
            client_key(&none, Some(a), 0),
            client_key(&none, Some(other), 0)
        );
        assert_eq!(client_key(&none, Some(mapped), 0), "ip:203.0.113.7");
    }

    /// A volume that cannot be measured.
    struct BrokenDisk;

    impl Disk for BrokenDisk {
        fn usage(&self, _: &Path) -> io::Result<DiskUsage> {
            Err(io::Error::other("statvfs failed"))
        }
    }

    #[test]
    fn a_volume_that_cannot_be_measured_stops_writes_and_new_accounts() {
        let rig = Rig::new();
        let adm = Admission::load_with(
            rig.data(),
            AdmissionSettings::default(),
            Arc::new(BrokenDisk),
            rig.clock.clone(),
        )
        .expect("load");
        assert!(!adm.disk_ok());
        assert_eq!(adm.admit("ann"), Err(Refusal::Waitlisted));
    }

    #[test]
    fn a_full_waitlist_turns_new_users_away_without_growing() {
        let rig = Rig::new();
        let data = rig.data();
        let lines: String = (0..MAX_WAITLIST).map(|i| format!("w{i} 1\n")).collect();
        std::fs::write(data.waitlist_file(), lines).expect("write");
        let adm = rig.admission(0);
        assert_eq!(
            adm.standing("late"),
            Ok(Standing::Waitlisted {
                position: MAX_WAITLIST + 1
            })
        );
        let saved = std::fs::read_to_string(data.waitlist_file()).expect("read");
        assert_eq!(saved.lines().count(), MAX_WAITLIST, "not stored");
        assert_eq!(adm.standing("w0"), Ok(Standing::Waitlisted { position: 1 }));
    }
}
