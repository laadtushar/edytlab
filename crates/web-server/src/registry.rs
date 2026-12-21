//! Which workspaces are live, who may use them, and when they go (ADR 0013
//! §1, §9 row 8).
//!
//! [`WorkspaceRegistry`] maps a user to their live workspace: v1's limit is
//! one per user (`max_workspaces_per_user = 1`), so a request needs no
//! project id to find it. A request holds a [`Lease`] while it works, and an
//! event stream holds a [`Subscriber`] while it is open; a workspace with
//! neither is idle, and is evicted once it has been idle for
//! [`Limits::idle_ttl`], or sooner, oldest first, when the process is at
//! [`Limits::max_workspaces_per_process`] and another user needs room. A
//! workspace with a lease is busy and is never evicted: a turn holds its
//! request open until it ends (`send_message` answers when the turn does,
//! including a plan card's wait), and so does a render or an ML job, even
//! after its request was answered 202.
//!
//! Eviction loses no project data (every edit is already a node, ADR 0006);
//! it sends `workspace://evicted`, drops the agent and the plan gate, and
//! releases the `LiveStore`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use app_core::host::Host;
use app_core::state::Workspace;

use crate::quota::Quota;
use crate::ServerHost;

/// The event an evicted workspace's subscribers receive before their stream
/// ends.
pub const EVICTED: &str = "workspace://evicted";

/// How long a workspace may sit with no request and no subscriber before it
/// is evicted (§1's starting value).
pub const IDLE_TTL: Duration = Duration::from_secs(15 * 60);

/// A user's storage quota unless the server is told otherwise: 5 GiB, the
/// owner's starting value (2026-12-21) until pricing sets one (§4, point 6).
pub const DEFAULT_QUOTA_BYTES: u64 = 5 * 1024 * 1024 * 1024;

/// What the clock says; a test moves a fake one.
pub trait Clock: Send + Sync {
    /// Now.
    fn now(&self) -> Instant;
}

/// The real clock.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// The settings eviction and the quota follow.
#[derive(Debug, Clone)]
pub struct Limits {
    /// Idle time before eviction ([`IDLE_TTL`]).
    pub idle_ttl: Duration,
    /// Live workspaces one process holds at most.
    pub max_workspaces_per_process: usize,
    /// Bytes a user's folder may hold; `None` enforces none.
    pub quota_bytes: Option<u64>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            idle_ttl: IDLE_TTL,
            max_workspaces_per_process: 1,
            quota_bytes: Some(DEFAULT_QUOTA_BYTES),
        }
    }
}

/// Where users' folders live (§4): `<root>/u/<user-id>/`.
#[derive(Debug, Clone)]
pub struct DataRoot(PathBuf);

impl DataRoot {
    /// A data root at `root`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self(root.into())
    }

    /// The folder of `user`: their config, projects and staged uploads. User
    /// ids are opaque and come from sign-in, never from a request's body.
    pub fn user_dir(&self, user: &str) -> PathBuf {
        self.0.join("u").join(user)
    }
}

/// Why a workspace could not be had.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// The user's workspace is working on another project (409).
    #[error("your other project is still working; wait for it to finish")]
    Busy,
    /// Every workspace in the process is busy (503).
    #[error("the server is full; try again in a minute")]
    Full,
    /// The user has no live workspace to subscribe to (404).
    #[error("no workspace is open")]
    NotOpen,
}

/// One live workspace: §1's `AppState` plus what a server adds.
pub struct Entry {
    user: String,
    workspace: Workspace,
    host: Arc<ServerHost>,
    quota: Quota,
    leases: AtomicUsize,
    subscribers: AtomicUsize,
    last_active: Mutex<Instant>,
}

impl Entry {
    /// The user who owns it.
    pub fn user(&self) -> &str {
        &self.user
    }

    /// The app state its commands run on.
    pub fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    /// The host its commands send events and grants through.
    pub fn host(&self) -> &Arc<ServerHost> {
        &self.host
    }

    /// Its user's storage quota.
    pub fn quota(&self) -> &Quota {
        &self.quota
    }

    fn project_dir(&self) -> Option<PathBuf> {
        lock(&self.workspace.project_dir).clone()
    }

    fn is_idle(&self) -> bool {
        self.leases.load(Ordering::SeqCst) == 0 && self.subscribers.load(Ordering::SeqCst) == 0
    }

    fn touch(&self, now: Instant) {
        *lock(&self.last_active) = now;
    }

    fn idle_since(&self) -> Instant {
        *lock(&self.last_active)
    }

    /// Ends the workspace: tells its subscribers, then lets go of what an
    /// open project holds.
    fn close(&self) {
        self.host.emit(EVICTED, serde_json::json!({}));
        // Open streams send the eviction, then end.
        self.host.events().close();
        *lock(&self.workspace.store) = None;
        *lock(&self.workspace.project_dir) = None;
        if let Ok(mut agent) = self.workspace.agent.try_lock() {
            *agent = None;
        }
    }
}

/// A request's hold on its workspace: busy until dropped.
pub struct Lease {
    entry: Arc<Entry>,
    clock: Arc<dyn Clock>,
}

impl std::ops::Deref for Lease {
    type Target = Entry;
    fn deref(&self) -> &Entry {
        &self.entry
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.entry.touch(self.clock.now());
        self.entry.leases.fetch_sub(1, Ordering::SeqCst);
    }
}

/// An event stream's hold on its workspace: not idle until dropped.
pub struct Subscriber {
    entry: Arc<Entry>,
    clock: Arc<dyn Clock>,
}

impl std::ops::Deref for Subscriber {
    type Target = Entry;
    fn deref(&self) -> &Entry {
        &self.entry
    }
}

impl Drop for Subscriber {
    fn drop(&mut self) {
        self.entry.touch(self.clock.now());
        self.entry.subscribers.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Every live workspace in the process.
pub struct WorkspaceRegistry {
    live: Mutex<HashMap<String, Arc<Entry>>>,
    limits: Limits,
    data: Option<DataRoot>,
    clock: Arc<dyn Clock>,
}

impl WorkspaceRegistry {
    /// A registry with `limits` over users' folders in `data` (the quota
    /// counts nothing without one), on the real clock.
    pub fn new(limits: Limits, data: Option<DataRoot>) -> Self {
        Self::with_clock(limits, data, Arc::new(SystemClock))
    }

    /// The same on `clock`.
    pub fn with_clock(limits: Limits, data: Option<DataRoot>, clock: Arc<dyn Clock>) -> Self {
        Self {
            live: Mutex::new(HashMap::new()),
            limits,
            data,
            clock,
        }
    }

    /// The limits it follows.
    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    /// The users with a live workspace, sorted.
    pub fn users(&self) -> Vec<String> {
        let mut users: Vec<String> = lock(&self.live).keys().cloned().collect();
        users.sort();
        users
    }

    /// `user`'s workspace, made empty if they have none, held busy until the
    /// lease is dropped.
    pub fn lease(&self, user: &str) -> Result<Lease, Refusal> {
        let mut live = lock(&self.live);
        let entry = match live.get(user) {
            Some(entry) => Arc::clone(entry),
            None => self.insert(&mut live, user, Workspace::new())?,
        };
        entry.leases.fetch_add(1, Ordering::SeqCst);
        entry.touch(self.clock.now());
        Ok(Lease {
            entry,
            clock: Arc::clone(&self.clock),
        })
    }

    /// Opens `dir` as `user`'s workspace with `open` (which opens the project
    /// on a new workspace) and leases it. If the user's workspace already has
    /// `dir` open, that one is leased; if it has another project and is busy,
    /// [`Refusal::Busy`] (§1: one live workspace per user); if idle, it is
    /// evicted first.
    pub fn open<E>(
        &self,
        user: &str,
        dir: &Path,
        open: impl FnOnce(&Workspace) -> Result<(), E>,
    ) -> Result<Result<Lease, E>, Refusal> {
        let mut live = lock(&self.live);
        if let Some(entry) = live.get(user) {
            if entry.project_dir().as_deref() == Some(dir) {
                let entry = Arc::clone(entry);
                drop(live);
                return Ok(Ok(self.hold(entry)));
            }
            if !entry.is_idle() {
                return Err(Refusal::Busy);
            }
            if let Some(old) = live.remove(user) {
                old.close();
            }
        }
        let ws = Workspace::new();
        if let Err(e) = open(&ws) {
            return Ok(Err(e));
        }
        let entry = self.insert(&mut live, user, ws)?;
        app_core::host::grant_project_read(&*entry.host, dir);
        drop(live);
        Ok(Ok(self.hold(entry)))
    }

    /// `user`'s live workspace for an event stream, which keeps it from
    /// going idle until the [`Subscriber`] is dropped.
    pub fn subscribe(&self, user: &str) -> Result<Subscriber, Refusal> {
        let live = lock(&self.live);
        let entry = live.get(user).ok_or(Refusal::NotOpen)?;
        entry.subscribers.fetch_add(1, Ordering::SeqCst);
        entry.touch(self.clock.now());
        Ok(Subscriber {
            entry: Arc::clone(entry),
            clock: Arc::clone(&self.clock),
        })
    }

    /// Evicts every workspace idle for at least [`Limits::idle_ttl`] and
    /// returns their users, sorted.
    pub fn evict_idle(&self) -> Vec<String> {
        let now = self.clock.now();
        let mut live = lock(&self.live);
        let mut gone: Vec<String> = live
            .iter()
            .filter(|(_, e)| {
                e.is_idle() && now.duration_since(e.idle_since()) >= self.limits.idle_ttl
            })
            .map(|(user, _)| user.clone())
            .collect();
        gone.sort();
        for user in &gone {
            if let Some(entry) = live.remove(user) {
                entry.close();
            }
        }
        gone
    }

    /// Calls [`WorkspaceRegistry::evict_idle`] every `period` until the
    /// registry is dropped.
    pub fn spawn_sweeper(self: &Arc<Self>, period: Duration) -> tokio::task::JoinHandle<()> {
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(period);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                let Some(registry) = weak.upgrade() else {
                    return;
                };
                for user in registry.evict_idle() {
                    tracing::info!(user, "evicted an idle workspace");
                }
            }
        })
    }

    fn hold(&self, entry: Arc<Entry>) -> Lease {
        entry.leases.fetch_add(1, Ordering::SeqCst);
        entry.touch(self.clock.now());
        Lease {
            entry,
            clock: Arc::clone(&self.clock),
        }
    }

    /// Adds `user`'s workspace, first evicting the oldest idle one if the
    /// process is full.
    fn insert(
        &self,
        live: &mut HashMap<String, Arc<Entry>>,
        user: &str,
        workspace: Workspace,
    ) -> Result<Arc<Entry>, Refusal> {
        if live.len() >= self.limits.max_workspaces_per_process.max(1) {
            let oldest = live
                .iter()
                .filter(|(_, e)| e.is_idle())
                .min_by_key(|(_, e)| e.idle_since())
                .map(|(user, _)| user.clone())
                .ok_or(Refusal::Full)?;
            if let Some(entry) = live.remove(&oldest) {
                entry.close();
            }
        }
        let dir = self.data.as_ref().map(|d| d.user_dir(user));
        let entry = Arc::new(Entry {
            user: user.to_owned(),
            workspace,
            host: Arc::new(ServerHost::default()),
            quota: Quota::new(dir, self.limits.quota_bytes),
            leases: AtomicUsize::new(0),
            subscribers: AtomicUsize::new(0),
            last_active: Mutex::new(self.clock.now()),
        });
        live.insert(user.to_owned(), Arc::clone(&entry));
        Ok(entry)
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A clock the test moves by hand.
#[cfg(test)]
mod test_support {
    use super::*;

    /// Starts at the real now and moves only by [`FakeClock::advance`].
    pub struct FakeClock(Mutex<Instant>);

    impl Default for FakeClock {
        fn default() -> Self {
            Self(Mutex::new(Instant::now()))
        }
    }

    impl FakeClock {
        /// Moves the clock forward by `by`.
        pub fn advance(&self, by: Duration) {
            *lock(&self.0) += by;
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> Instant {
            *lock(&self.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::FakeClock;
    use super::*;

    const MIN: Duration = Duration::from_secs(60);

    fn registry(max: usize) -> (WorkspaceRegistry, Arc<FakeClock>) {
        let clock = Arc::new(FakeClock::default());
        let limits = Limits {
            max_workspaces_per_process: max,
            ..Limits::default()
        };
        (
            WorkspaceRegistry::with_clock(limits, None, clock.clone()),
            clock,
        )
    }

    #[test]
    fn a_user_gets_the_same_workspace_on_every_request() {
        let (reg, _) = registry(4);
        let a = reg.lease("dana").expect("lease");
        let b = reg.lease("dana").expect("lease");
        assert!(Arc::ptr_eq(&a.entry, &b.entry));
        let other = reg.lease("eve").expect("lease");
        assert!(!Arc::ptr_eq(&a.entry, &other.entry));
        assert_eq!(reg.users(), ["dana", "eve"]);
    }

    #[test]
    fn an_idle_workspace_is_evicted_after_the_ttl_and_not_before() {
        let (reg, clock) = registry(4);
        drop(reg.lease("dana").expect("lease"));
        clock.advance(IDLE_TTL - MIN);
        assert!(reg.evict_idle().is_empty());
        clock.advance(MIN);
        assert_eq!(reg.evict_idle(), ["dana"]);
        assert!(reg.users().is_empty());
    }

    #[test]
    fn a_busy_workspace_is_never_evicted() {
        let (reg, clock) = registry(4);
        let lease = reg.lease("dana").expect("lease");
        clock.advance(IDLE_TTL * 10);
        assert!(reg.evict_idle().is_empty(), "a lease makes it busy");
        drop(lease);
        assert!(
            reg.evict_idle().is_empty(),
            "the idle time starts when the last lease goes"
        );
        clock.advance(IDLE_TTL);
        assert_eq!(reg.evict_idle(), ["dana"]);
    }

    #[test]
    fn a_subscriber_keeps_its_workspace_and_hears_the_eviction() {
        let (reg, clock) = registry(4);
        drop(reg.lease("dana").expect("lease"));
        let sub = reg.subscribe("dana").expect("subscribe");
        clock.advance(IDLE_TTL * 2);
        assert!(reg.evict_idle().is_empty(), "an open tab keeps it");
        drop(sub);
        clock.advance(IDLE_TTL);
        assert_eq!(reg.evict_idle(), ["dana"]);
        assert_eq!(reg.subscribe("dana").err(), Some(Refusal::NotOpen));
    }

    #[test]
    fn a_full_process_evicts_its_oldest_idle_workspace_for_a_new_user() {
        let (reg, clock) = registry(2);
        drop(reg.lease("ann").expect("lease"));
        clock.advance(MIN);
        drop(reg.lease("bob").expect("lease"));
        clock.advance(MIN);
        let _carl = reg.lease("carl").expect("room is made");
        assert_eq!(reg.users(), ["bob", "carl"]);
    }

    #[test]
    fn a_full_process_of_busy_workspaces_refuses_a_new_user() {
        let (reg, _) = registry(1);
        let _ann = reg.lease("ann").expect("lease");
        assert_eq!(reg.lease("bob").err(), Some(Refusal::Full));
        assert_eq!(reg.users(), ["ann"]);
    }

    /// Opens `dir` the way `open_project` would, as far as the registry
    /// can see: the workspace names it.
    fn opener(dir: &Path) -> impl FnOnce(&Workspace) -> Result<(), ()> + '_ {
        move |ws| {
            *lock(&ws.project_dir) = Some(dir.to_path_buf());
            Ok(())
        }
    }

    #[test]
    fn opening_another_project_while_busy_is_refused_and_while_idle_replaces() {
        let (reg, _) = registry(4);
        let a = tempfile::tempdir().expect("tempdir");
        let b = tempfile::tempdir().expect("tempdir");
        let first = reg
            .open("dana", a.path(), opener(a.path()))
            .expect("room")
            .expect("open");
        assert_eq!(
            reg.open("dana", b.path(), opener(b.path())).err(),
            Some(Refusal::Busy),
            "one live workspace per user (§1)"
        );
        let same = reg
            .open("dana", a.path(), opener(a.path()))
            .expect("room")
            .expect("open");
        assert!(
            Arc::ptr_eq(&same.entry, &first.entry),
            "the same project attaches to the same workspace"
        );
        let old = Arc::clone(&first.entry);
        drop((same, first));
        let second = reg
            .open("dana", b.path(), opener(b.path()))
            .expect("room")
            .expect("open");
        assert!(!Arc::ptr_eq(&second.entry, &old), "a new workspace");
        assert!(
            lock(&old.workspace.project_dir).is_none(),
            "the old one was closed"
        );
        assert_eq!(reg.users(), ["dana"]);
    }

    #[test]
    fn a_project_that_fails_to_open_leaves_no_workspace() {
        let (reg, _) = registry(4);
        let a = tempfile::tempdir().expect("tempdir");
        let failed = reg.open("dana", a.path(), |_| Err("bad")).expect("room");
        assert_eq!(failed.err(), Some("bad"));
        assert!(reg.users().is_empty());
    }

    #[test]
    fn eviction_tells_the_subscribers_and_closes_the_project() {
        let (reg, clock) = registry(4);
        let lease = reg.lease("dana").expect("lease");
        *lock(&lease.workspace().project_dir) = Some(PathBuf::from("/p"));
        let entry = Arc::clone(&lease.entry);
        drop(lease);
        clock.advance(IDLE_TTL);
        assert_eq!(reg.evict_idle(), ["dana"]);
        assert!(lock(&entry.workspace.project_dir).is_none());
        assert!(lock(&entry.workspace.store).is_none());
    }

    #[test]
    fn the_quota_counts_the_users_folder_under_the_data_root() {
        let root = tempfile::tempdir().expect("tempdir");
        let data = DataRoot::new(root.path());
        std::fs::create_dir_all(data.user_dir("dana")).expect("mkdir");
        std::fs::write(data.user_dir("dana").join("f"), [0u8; 10]).expect("write");
        let limits = Limits {
            quota_bytes: Some(5),
            ..Limits::default()
        };
        let reg = WorkspaceRegistry::new(limits, Some(data));
        let lease = reg.lease("dana").expect("lease");
        assert_eq!(lease.quota().used(), 10);
        assert!(lease.quota().is_over());
    }
}
