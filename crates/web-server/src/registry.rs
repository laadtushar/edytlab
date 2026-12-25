//! Which workspaces are live, who may use them, and when they go (ADR 0013
//! §1, §9 row 8).
//!
//! [`WorkspaceRegistry`] maps a user to their live workspace: v1's limit is
//! one per user (`max_workspaces_per_user = 1`), so a request needs no
//! project id to find it. A request holds a [`Lease`] while it works; a
//! workspace with none is idle, and is evicted once it has been idle for
//! [`Limits::idle_ttl`], or sooner, oldest first, when the process is at
//! [`Limits::max_workspaces_per_process`] and another user needs room. A
//! workspace with a lease is busy and is never evicted: a turn holds its
//! request open until it ends (`send_message` answers when the turn does,
//! including a plan card's wait), and so does a render or an ML job, even
//! after its request was answered 202.
//!
//! An event stream holds a [`Subscriber`], which does not keep its workspace
//! from going idle: one open tab must not pin the process's only workspace
//! and lock every other user out (security review, 2026-12-21). An evicted
//! tab hears [`EVICTED`] and its next request opens the workspace again. A
//! user may hold at most [`MAX_STREAMS_PER_USER`] streams.
//!
//! With a data root, each user's workspace has its own config folder,
//! `<root>/u/<user>/cfg/` (§4): memory, skills, agent profiles, settings,
//! the MCP list and recent projects, with the bundled skills synced into it
//! when the workspace is made. Without one (local dev) the workspace uses
//! the process's `~/.edytlab`, so a server with more than one user needs a
//! data root.
//!
//! Eviction loses no project data (every edit is already a node, ADR 0006);
//! it sends `workspace://evicted`, drops the agent and the plan gate, and
//! releases the `LiveStore`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use app_core::host::Host;
use app_core::state::Workspace;

use crate::admission::Admission;
use tools::ml_permit::MlMeter;

use crate::ml_meter::UserMeter;
use crate::quota::{Quota, UserWriteGate};
use crate::secrets::Secrets;
use crate::usage::{UsageLedger, UserEditMeter, UserRenderMeter};
use crate::ServerHost;

/// The event an evicted workspace's subscribers receive before their stream
/// ends.
pub const EVICTED: &str = "workspace://evicted";

/// How long a workspace may sit with no request and no subscriber before it
/// is evicted (§1's starting value).
pub const IDLE_TTL: Duration = Duration::from_secs(15 * 60);

/// How long Save As, opening another project or deleting the open one waits
/// for the requests in flight to end (#1336). The page's own reads and view
/// writes end in milliseconds; a render or an agent turn does not, and is
/// still refused.
pub const BUSY_WAIT: Duration = Duration::from_secs(2);

/// A user's storage quota unless the server is told otherwise: 5 GiB, the
/// owner's starting value (2026-12-21) until pricing sets one (§4, point 6).
pub const DEFAULT_QUOTA_BYTES: u64 = 5 * 1024 * 1024 * 1024;

/// Event streams one user may have open at once; one more is refused (429).
pub const MAX_STREAMS_PER_USER: usize = 8;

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
/// `edytlab-server`'s default for [`Limits::max_workspaces_per_process`]
/// (#1186): many users share one process now that each workspace has its
/// own config folder, key store and agent confinement (#1183, #1185,
/// #1191).
pub const DEFAULT_MAX_WORKSPACES: usize = 20;

#[derive(Debug, Clone)]
pub struct Limits {
    /// Idle time before eviction ([`IDLE_TTL`]).
    pub idle_ttl: Duration,
    /// Live workspaces one process holds at most.
    pub max_workspaces_per_process: usize,
    /// Bytes a user's folder may hold; `None` enforces none.
    pub quota_bytes: Option<u64>,
    /// How long a body that needs the workspace idle (Save As, opening
    /// another project, deleting the open one) waits for the requests in
    /// flight to end before it refuses [`Refusal::Busy`] ([`BUSY_WAIT`]).
    pub busy_wait: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            idle_ttl: IDLE_TTL,
            max_workspaces_per_process: 1,
            quota_bytes: Some(DEFAULT_QUOTA_BYTES),
            busy_wait: BUSY_WAIT,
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

    /// The data root itself.
    pub fn root(&self) -> &Path {
        &self.0
    }

    /// The folder holding every user's folder: one per account.
    pub fn users_dir(&self) -> PathBuf {
        self.0.join("u")
    }

    /// The folder of `user`: their config, projects and staged uploads. User
    /// ids are opaque and come from sign-in, never from a request's body.
    pub fn user_dir(&self, user: &str) -> PathBuf {
        self.users_dir().join(user)
    }

    /// The waitlist: one `<id> <unix-seconds>` line per waiting user.
    pub fn waitlist_file(&self) -> PathBuf {
        self.0.join("waitlist")
    }

    /// `<root>/locks`: the projects' cross-process locks (`session::live`),
    /// since the per-user data folder is read-only in the container (#1409).
    pub fn locks_dir(&self) -> PathBuf {
        self.0.join("locks")
    }

    /// The folder uploads stage in, one folder per user, beside the users'
    /// folders (`<root>/staging/<id>/`).
    pub fn staging_dir(&self) -> PathBuf {
        self.0.join("staging")
    }

    /// The folder of deleted accounts' tombstones.
    pub fn deleted_dir(&self) -> PathBuf {
        self.0.join("deleted")
    }

    /// `user`'s tombstone, which holds the Unix second they were deleted.
    pub fn tombstone(&self, user: &str) -> PathBuf {
        self.deleted_dir().join(user)
    }

    /// `user`'s config folder, which stands in for `~/.edytlab`.
    pub fn config_dir(&self, user: &str) -> PathBuf {
        self.user_dir(user).join("cfg")
    }

    /// The file `user`'s daily usage is counted in: `<root>/usage/<id>.json`,
    /// outside every folder a user's commands can reach, so no command can
    /// edit or delete the count (#1189).
    pub fn usage_file(&self, user: &str) -> PathBuf {
        self.0.join("usage").join(format!("{user}.json"))
    }

    /// The folder holding `user`'s projects, one folder per project id
    /// (`crate::projects`).
    pub fn projects_dir(&self, user: &str) -> PathBuf {
        self.user_dir(user).join(crate::projects::PROJECTS_DIR)
    }
    /// The file a running server holds locked: `<root>/server.lock`.
    pub fn lock_file(&self) -> PathBuf {
        self.0.join("server.lock")
    }

    /// Takes the data root for this process until the answer is dropped, or
    /// answers [`DataRootTaken`] while another process holds it. Start-up
    /// work that assumes it is the only server (clearing half-sent uploads,
    /// finishing deletions) runs only after this. The lock is the operating
    /// system's, so a server that is killed lets go of it at once.
    pub fn lock(&self) -> Result<DataRootLock, DataRootTaken> {
        let io = |e: std::io::Error| DataRootTaken::Io(self.lock_file(), e);
        if !self.0.exists() {
            std::fs::create_dir_all(&self.0).map_err(io)?;
        }
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = options.open(self.lock_file()).map_err(io)?;
        match file.try_lock() {
            Ok(()) => Ok(DataRootLock(file)),
            Err(std::fs::TryLockError::WouldBlock) => Err(DataRootTaken::Held(self.0.clone())),
            Err(std::fs::TryLockError::Error(e)) => Err(io(e)),
        }
    }

    /// Makes `user`'s folder and config folder, both private to the server
    /// (see [`make_private_dir`]), and returns the config folder.
    pub fn make_user_dirs(&self, user: &str) -> std::io::Result<PathBuf> {
        make_private_dir(&self.0.join("u"))?;
        make_private_dir(&self.user_dir(user))?;
        let cfg = self.config_dir(user);
        make_private_dir(&cfg)?;
        Ok(cfg)
    }
}

/// A data root held by this process ([`DataRoot::lock`]); dropping it lets go.
#[derive(Debug)]
pub struct DataRootLock(#[allow(dead_code)] std::fs::File);

/// Why [`DataRoot::lock`] could not take the data root.
#[derive(Debug)]
pub enum DataRootTaken {
    /// Another process holds it: another server is running on this root.
    Held(PathBuf),
    /// The lock file could not be made or locked.
    Io(PathBuf, std::io::Error),
}

impl std::fmt::Display for DataRootTaken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Held(root) => write!(
                f,
                "another edytlab-server is running on {}; one server per data root",
                root.display()
            ),
            Self::Io(file, e) => write!(f, "{}: {e}", file.display()),
        }
    }
}

/// Makes `dir` (and any missing parents) readable, writable and searchable by
/// the server's own user only, and tightens it to that if it already exists.
/// Path checks inside a user's folder rely on the server being its only
/// writer (ADR 0013 §7.4), so a folder that another account owns is refused.
pub fn make_private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        let meta = std::fs::symlink_metadata(dir)?;
        if !meta.is_dir() {
            return Err(std::io::Error::other("not a folder"));
        }
        let parent_uid = dir
            .parent()
            .map(std::fs::metadata)
            .transpose()?
            .map(|m| m.uid());
        if parent_uid.is_some_and(|uid| uid != meta.uid()) {
            return Err(std::io::Error::other("folder owned by another account"));
        }
        if meta.mode() & 0o777 != 0o700 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(dir)?;
    Ok(())
}

/// Why a workspace could not be had.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// The user's workspace is working on another request (409).
    #[error("your project is still working on another request; wait for it to finish")]
    Busy,
    /// Every workspace in the process is busy (503).
    #[error("the server is full; try again in a minute")]
    Full,
    /// The user has no live workspace to subscribe to (404).
    #[error("no workspace is open")]
    NotOpen,
    /// The user already has [`MAX_STREAMS_PER_USER`] event streams (429).
    #[error("too many open event streams; close a tab")]
    TooManyStreams,
    /// The user's config folder could not be made (500).
    #[error("could not prepare your folder")]
    NoFolder,
    /// The server is at its account cap, or its disk at the high-water
    /// mark, and the user has no account yet: they wait (403).
    #[error("you are on the waitlist; we will let you in as soon as there is room")]
    Waitlisted,
    /// The account was deleted (403).
    #[error("this account was deleted")]
    Deleted,
}

/// One live workspace: §1's `AppState` plus what a server adds.
pub struct Entry {
    user: String,
    workspace: Workspace,
    host: Arc<ServerHost>,
    quota: Arc<Quota>,
    leases: AtomicUsize,
    /// Set while one request holds the workspace alone ([`WorkspaceRegistry::exclusive`]):
    /// every other lease is refused [`Refusal::Busy`].
    exclusive: AtomicBool,
    /// Woken when the last lease is dropped, for a body waiting for the
    /// workspace to go idle ([`WorkspaceRegistry::exclusive`],
    /// [`WorkspaceRegistry::settle`]).
    drained: tokio::sync::Notify,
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

    /// The folder of the project it has open, if any.
    pub fn project_dir(&self) -> Option<PathBuf> {
        lock(&self.workspace.project_dir).clone()
    }

    /// No request holds it and none has claimed it alone: it may be closed,
    /// evicted or moved to another project.
    fn is_idle(&self) -> bool {
        self.leases.load(Ordering::SeqCst) == 0 && !self.is_exclusive()
    }

    fn is_exclusive(&self) -> bool {
        self.exclusive.load(Ordering::SeqCst)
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
    /// This lease holds the workspace alone; dropping it lets others in.
    exclusive: bool,
}

impl Lease {
    /// A handle to the workspace that does not keep it busy: for work after
    /// the answer (the quota's recount) that must not make the user's next
    /// `open_project` or project delete see a busy workspace.
    pub fn handle(&self) -> Arc<Entry> {
        Arc::clone(&self.entry)
    }
}

impl std::ops::Deref for Lease {
    type Target = Entry;
    fn deref(&self) -> &Entry {
        &self.entry
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if self.exclusive {
            self.entry.exclusive.store(false, Ordering::SeqCst);
        }
        self.entry.touch(self.clock.now());
        if self.entry.leases.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.entry.drained.notify_waiters();
        }
    }
}

/// A workspace claimed alone while the requests in flight end: until it
/// becomes a [`Lease`] or is dropped (a timeout, or the request was cut
/// off), every other lease is refused [`Refusal::Busy`].
struct Claim {
    entry: Option<Arc<Entry>>,
}

impl Drop for Claim {
    fn drop(&mut self) {
        if let Some(entry) = self.entry.take() {
            entry.exclusive.store(false, Ordering::SeqCst);
        }
    }
}

/// An event stream's place on its workspace, counted against
/// [`MAX_STREAMS_PER_USER`]; it does not keep the workspace from idling.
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

/// What [`WorkspaceRegistry::prepare`] found.
pub enum Opening {
    /// The user's workspace already has the project open: a lease on it.
    Attached(Lease),
    /// A new workspace to open the project on, then commit.
    Fresh(Prepared),
}

/// A workspace being opened, not live yet: no request can reach it until
/// [`WorkspaceRegistry::commit`]. Dropping it gives up the open.
pub struct Prepared {
    entry: Arc<Entry>,
    dir: PathBuf,
}

impl Prepared {
    /// The workspace to open the project on.
    pub fn workspace(&self) -> &Workspace {
        &self.entry.workspace
    }

    /// The host its open sends events through (no one listens yet).
    pub fn host(&self) -> &Arc<ServerHost> {
        &self.entry.host
    }
}

/// Which idle workspace of the user's an open may close and replace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Replace {
    /// Any: the person asked for this project.
    AnyIdle,
    /// Only one with no project open: an evicted tab coming back.
    OnlyEmpty,
}

impl Replace {
    fn allows(self, entry: &Entry) -> bool {
        match self {
            Replace::AnyIdle => true,
            Replace::OnlyEmpty => entry.project_dir().is_none(),
        }
    }
}

/// Every live workspace in the process.
pub struct WorkspaceRegistry {
    live: Mutex<HashMap<String, Arc<Entry>>>,
    limits: Limits,
    data: Option<DataRoot>,
    bundled_skills: Option<PathBuf>,
    admission: Arc<Admission>,
    usage: Option<Arc<UsageLedger>>,
    secrets: Option<Arc<Secrets>>,
    clock: Arc<dyn Clock>,
    /// Users with a project folder being opened, copied into or deleted
    /// ([`WorkspaceRegistry::hold_projects`]).
    projects_held: Mutex<HashSet<String>>,
    projects_freed: Condvar,
}

/// One user's project folders, held by an open, a Save As or a delete
/// until dropped: they never overlap, so a delete cannot remove a folder an
/// open is about to bring back (#1380).
pub struct ProjectsHold<'a> {
    registry: &'a WorkspaceRegistry,
    user: String,
}

impl Drop for ProjectsHold<'_> {
    fn drop(&mut self) {
        lock(&self.registry.projects_held).remove(&self.user);
        self.registry.projects_freed.notify_all();
    }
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
            bundled_skills: None,
            admission: Arc::new(Admission::open()),
            usage: None,
            secrets: None,
            clock,
            projects_held: Mutex::new(HashSet::new()),
            projects_freed: Condvar::new(),
        }
    }

    /// Waits until no other open, Save As or delete of `user`'s holds their
    /// project folders, then holds them until the hold is dropped. Blocks:
    /// call it off the async workers. Take it before the registry's lock,
    /// never while holding it.
    pub fn hold_projects(&self, user: &str) -> ProjectsHold<'_> {
        let mut held = lock(&self.projects_held);
        while held.contains(user) {
            held = self
                .projects_freed
                .wait(held)
                .unwrap_or_else(PoisonError::into_inner);
        }
        held.insert(user.to_owned());
        ProjectsHold {
            registry: self,
            user: user.to_owned(),
        }
    }

    /// Admits new accounts through `admission` (the account cap, the disk
    /// mark and deleted accounts) instead of letting everyone in.
    pub fn with_admission(mut self, admission: Arc<Admission>) -> Self {
        self.admission = admission;
        self
    }

    /// Who may have an account, and whether the disk takes writes.
    pub fn admission(&self) -> &Arc<Admission> {
        &self.admission
    }

    /// Syncs the skills in `dir` (the app's bundled ones) into each user's
    /// config folder when their workspace is made, as the desktop does at
    /// launch. The sync never overwrites a skill the user changed.
    pub fn with_bundled_skills(mut self, dir: PathBuf) -> Self {
        self.bundled_skills = Some(dir);
        self
    }

    /// Charges each user's AI audio jobs (stems, transcription, diarization)
    /// to `ledger`, so their daily allowance holds across workspaces,
    /// evictions and restarts (#1189). Without one those jobs are uncounted.
    pub fn with_usage(mut self, ledger: Arc<UsageLedger>) -> Self {
        self.usage = Some(ledger);
        self
    }

    /// Keeps each user's provider settings and API keys in their config
    /// folder through `secrets` (#1185). Without it, or without a data root,
    /// a workspace refuses to save a key (`app_core::secrets::Unconfigured`).
    pub fn with_secrets(mut self, secrets: Arc<Secrets>) -> Self {
        self.secrets = Some(secrets);
        self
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
    ///
    /// The registry's lock is held only to look up and to insert: making a
    /// workspace (its folder, the skill sync, the quota count) happens
    /// outside it, so one user's slow start never stalls another's request.
    pub fn lease(&self, user: &str) -> Result<Lease, Refusal> {
        self.refuse_deleted(user)?;
        {
            let live = lock(&self.live);
            if let Some(entry) = live.get(user) {
                if entry.is_exclusive() {
                    return Err(Refusal::Busy);
                }
                return Ok(self.hold(Arc::clone(entry)));
            }
            self.check_room(&live)?;
        }
        let made = self.build_entry(user, self.new_workspace(user)?);
        let (lease, evicted) = {
            let mut live = lock(&self.live);
            // Checked again under the lock: a deletion that ran while the
            // workspace was made outside it must not get a live one back.
            self.refuse_deleted(user)?;
            match live.get(user) {
                // Another request made it meanwhile: use theirs.
                Some(entry) if entry.is_exclusive() => return Err(Refusal::Busy),
                Some(entry) => (self.hold(Arc::clone(entry)), Vec::new()),
                None => {
                    let evicted = self.make_room(&mut live)?;
                    live.insert(user.to_owned(), Arc::clone(&made));
                    tools::counters::bump("workspaces", "opened");
                    (self.hold(made), evicted)
                }
            }
        };
        close_all(evicted);
        Ok(lease)
    }

    /// `user`'s live workspace, held busy like [`Self::lease`], or
    /// [`Refusal::NotOpen`]: never makes one, so a read (a file, an export)
    /// cannot evict another user's workspace to make room.
    pub fn existing(&self, user: &str) -> Result<Lease, Refusal> {
        self.refuse_deleted(user)?;
        let live = lock(&self.live);
        let entry = live.get(user).ok_or(Refusal::NotOpen)?;
        if entry.is_exclusive() {
            return Err(Refusal::Busy);
        }
        Ok(self.hold(Arc::clone(entry)))
    }

    /// `user`'s live workspace, without holding or touching it: for a status
    /// read, which must not keep an idle workspace alive.
    pub fn peek(&self, user: &str) -> Option<Arc<Entry>> {
        lock(&self.live).get(user).cloned()
    }

    /// `user`'s live workspace held alone, until the lease is dropped: for a
    /// body that changes which project the workspace has open in place (Save
    /// As), so no request checked against the old project runs on the new
    /// one. Requests already in flight are waited for, up to
    /// [`Limits::busy_wait`], and no new one starts meanwhile; past that, or
    /// if another body holds it alone, [`Refusal::Busy`] (#1336).
    pub async fn exclusive(&self, user: &str) -> Result<Lease, Refusal> {
        let entry = {
            let live = lock(&self.live);
            let entry = Arc::clone(live.get(user).ok_or(Refusal::NotOpen)?);
            if entry
                .exclusive
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                return Err(Refusal::Busy);
            }
            entry
        };
        let mut claim = Claim {
            entry: Some(Arc::clone(&entry)),
        };
        let deadline = tokio::time::Instant::now() + self.limits.busy_wait;
        loop {
            let drained = entry.drained.notified();
            tokio::pin!(drained);
            drained.as_mut().enable();
            {
                let live = lock(&self.live);
                // Nothing closes a claimed workspace, but a claim must never
                // turn into a lease on one that is no longer the user's.
                if !live.get(user).is_some_and(|e| Arc::ptr_eq(e, &entry)) {
                    return Err(Refusal::NotOpen);
                }
                if entry.leases.load(Ordering::SeqCst) == 0 {
                    claim.entry = None;
                    let mut lease = self.hold(Arc::clone(&entry));
                    lease.exclusive = true;
                    return Ok(lease);
                }
            }
            if tokio::time::timeout_at(deadline, drained).await.is_err() {
                return Err(Refusal::Busy);
            }
        }
    }

    /// Waits, up to [`Limits::busy_wait`], until `user`'s workspace has no
    /// request in flight, when `needs_idle` says the body about to run needs
    /// it idle (opening another project, deleting the open one). It claims
    /// nothing: the body's own check, made after, still decides (#1336).
    pub async fn settle(&self, user: &str, needs_idle: impl Fn(&Entry) -> bool) {
        let deadline = tokio::time::Instant::now() + self.limits.busy_wait;
        loop {
            let Some(entry) = lock(&self.live).get(user).cloned() else {
                return;
            };
            let drained = entry.drained.notified();
            tokio::pin!(drained);
            drained.as_mut().enable();
            if entry.leases.load(Ordering::SeqCst) == 0 || !needs_idle(&entry) {
                return;
            }
            if tokio::time::timeout_at(deadline, drained).await.is_err() {
                return;
            }
        }
    }

    /// Opens `dir` as `user`'s workspace with `open` (which opens the project
    /// on a new workspace) and leases it. If the user's workspace already has
    /// `dir` open, that one is leased; if it has another project and is busy,
    /// [`Refusal::Busy`] (§1: one live workspace per user); if idle, it is
    /// evicted first. A sync wrapper over [`Self::prepare`] and
    /// [`Self::commit`].
    pub fn open<E>(
        &self,
        user: &str,
        dir: &Path,
        open: impl FnOnce(&Workspace) -> Result<(), E>,
    ) -> Result<Result<Lease, E>, Refusal> {
        self.open_replacing(user, dir, Replace::AnyIdle, open)
    }

    /// [`Self::open`], with `replace` saying which idle workspace of the
    /// user's it may close: [`Replace::OnlyEmpty`] for a tab whose workspace
    /// was evicted, so a project another tab opened meanwhile is never
    /// replaced ([`Refusal::Busy`] instead, checked before the open and
    /// again under the lock when it commits).
    pub fn open_replacing<E>(
        &self,
        user: &str,
        dir: &Path,
        replace: Replace,
        open: impl FnOnce(&Workspace) -> Result<(), E>,
    ) -> Result<Result<Lease, E>, Refusal> {
        self.refuse_deleted(user)?;
        let _hold = self.hold_projects(user);
        let prepared = match self.prepare_with(user, dir, replace)? {
            Opening::Attached(lease) => return Ok(Ok(lease)),
            Opening::Fresh(prepared) => prepared,
        };
        if let Err(e) = open(prepared.workspace()) {
            return Ok(Err(e));
        }
        self.commit_with(prepared, replace).map(Ok)
    }

    /// The first half of opening `dir` for `user`: the checks [`Self::open`]
    /// makes, then either a lease on the workspace that already has `dir`
    /// open, or a new workspace that is not live yet. Open the project on
    /// [`Prepared::workspace`] (an async body may), then [`Self::commit`] it;
    /// to give up, drop it. The registry's lock is not held in between, so a
    /// slow open never stalls another user.
    pub fn prepare(&self, user: &str, dir: &Path) -> Result<Opening, Refusal> {
        self.prepare_with(user, dir, Replace::AnyIdle)
    }

    fn prepare_with(&self, user: &str, dir: &Path, replace: Replace) -> Result<Opening, Refusal> {
        self.refuse_deleted(user)?;
        {
            let live = lock(&self.live);
            if let Some(entry) = live.get(user) {
                if entry.is_exclusive() {
                    return Err(Refusal::Busy);
                }
                if entry.project_dir().as_deref() == Some(dir) {
                    return Ok(Opening::Attached(self.hold(Arc::clone(entry))));
                }
                if !entry.is_idle() || !replace.allows(entry) {
                    return Err(Refusal::Busy);
                }
            } else {
                self.check_room(&live)?;
            }
        }
        let entry = self.build_entry(user, self.new_workspace(user)?);
        Ok(Opening::Fresh(Prepared {
            entry,
            dir: dir.to_path_buf(),
        }))
    }

    /// Makes a prepared workspace live and leases it, checking again: if a
    /// request took the user's workspace meanwhile, theirs wins (a lease on
    /// it when it has the same project, else [`Refusal::Busy`] while it
    /// works), and the prepared one is dropped. An idle workspace the user
    /// had is closed and replaced.
    pub fn commit(&self, prepared: Prepared) -> Result<Lease, Refusal> {
        self.commit_with(prepared, Replace::AnyIdle)
    }

    fn commit_with(&self, prepared: Prepared, replace: Replace) -> Result<Lease, Refusal> {
        let Prepared { entry: made, dir } = prepared;
        let (lease, evicted) = {
            let mut live = lock(&self.live);
            // The project opened outside the lock, which can take seconds: a
            // deletion that ran meanwhile must not get a live workspace back,
            // whose writes would remake the deleted folder.
            self.refuse_deleted(&made.user)?;
            let mut evicted = Vec::new();
            if let Some(entry) = live.get(&made.user) {
                if entry.is_exclusive() {
                    return Err(Refusal::Busy);
                }
                if entry.project_dir().as_deref() == Some(dir.as_path()) {
                    return Ok(self.hold(Arc::clone(entry)));
                }
                if !entry.is_idle() || !replace.allows(entry) {
                    return Err(Refusal::Busy);
                }
                evicted.extend(live.remove(&made.user));
            }
            evicted.extend(self.make_room(&mut live)?);
            app_core::host::grant_project_read(&*made.host, &dir);
            live.insert(made.user.clone(), Arc::clone(&made));
            tools::counters::bump("workspaces", "opened");
            (self.hold(made), evicted)
        };
        close_all(evicted);
        Ok(lease)
    }

    /// Closes `user`'s workspace if it has `dir` open (before the project is
    /// deleted); [`Refusal::Busy`] while it works. Nothing to do if `dir` is
    /// not their open project.
    pub fn close_project(&self, user: &str, dir: &Path) -> Result<(), Refusal> {
        let evicted = {
            let mut live = lock(&self.live);
            match live.get(user) {
                Some(entry) if entry.project_dir().as_deref() == Some(dir) => {
                    if !entry.is_idle() {
                        return Err(Refusal::Busy);
                    }
                    live.remove(user).into_iter().collect()
                }
                _ => Vec::new(),
            }
        };
        close_all(evicted);
        Ok(())
    }

    /// How many workspaces are live now, for the operator's counts (#1358).
    pub fn live_count(&self) -> usize {
        lock(&self.live).len()
    }

    /// Where users' folders live, if this server has a data root.
    pub fn data(&self) -> Option<&DataRoot> {
        self.data.as_ref()
    }

    /// `user`'s live workspace for an event stream, which keeps it from
    /// going idle until the [`Subscriber`] is dropped.
    pub fn subscribe(&self, user: &str) -> Result<Subscriber, Refusal> {
        self.refuse_deleted(user)?;
        let live = lock(&self.live);
        let entry = live.get(user).ok_or(Refusal::NotOpen)?;
        let held = entry.subscribers.fetch_add(1, Ordering::SeqCst);
        if held >= MAX_STREAMS_PER_USER {
            entry.subscribers.fetch_sub(1, Ordering::SeqCst);
            return Err(Refusal::TooManyStreams);
        }
        entry.touch(self.clock.now());
        Ok(Subscriber {
            entry: Arc::clone(entry),
            clock: Arc::clone(&self.clock),
        })
    }

    /// Closes and drops `user`'s live workspace, if they have one: its
    /// subscribers hear [`EVICTED`] and its project is let go, as on
    /// eviction. [`Refusal::Busy`] while a request holds it (a turn, a
    /// render, an upload), so nothing is cut off mid-write. Account deletion
    /// calls it after the user's tombstone is written, so no new lease can
    /// be taken in between.
    pub fn remove(&self, user: &str) -> Result<(), Refusal> {
        let mut live = lock(&self.live);
        if let Some(entry) = live.get(user) {
            if !entry.is_idle() {
                return Err(Refusal::Busy);
            }
        }
        if let Some(entry) = live.remove(user) {
            entry.close();
        }
        Ok(())
    }

    fn refuse_deleted(&self, user: &str) -> Result<(), Refusal> {
        if self.admission.is_deleted(user) {
            return Err(Refusal::Deleted);
        }
        Ok(())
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
        let evicted: Vec<_> = gone.iter().filter_map(|user| live.remove(user)).collect();
        drop(live);
        close_all(evicted);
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

    /// A new workspace for `user`: with a data root, on their own config
    /// folder with the bundled skills synced into it. A user with no
    /// account yet is admitted first, or refused while the server is full
    /// ([`Refusal::Waitlisted`]).
    fn new_workspace(&self, user: &str) -> Result<Workspace, Refusal> {
        self.admission.admit(user)?;
        // What the web does not offer. Stems, on a machine too small for them
        // ever to run, so the agent is not told about a tool that only says
        // no; and any provider address but the provider's own, so no user can
        // point the server's requests at its own network (§8).
        let offered = |ws: Workspace| {
            ws.agent_settings.offer_fixed_hosts_only();
            #[cfg(feature = "stand-in-model")]
            crate::stand_in_model::equip(&ws);
            if !tools::ml_permit::stems_possible() {
                lock(&ws.dispatcher).unregister("separate_stems");
            }
            // Each user's AI audio minutes are charged to the ledger (#1189).
            if let Some(ledger) = &self.usage {
                let meter: Arc<dyn MlMeter> = Arc::new(UserMeter::new(Arc::clone(ledger), user));
                lock(&ws.dispatcher).set_ml_meter(meter);
                // Every render the workspace makes counts against the user's
                // render time, whichever command or tool makes it (#1215).
                ws.set_render_meter(Arc::new(UserRenderMeter::new(Arc::clone(ledger), user)));
                // The seconds its tools hold an edit slot count against the
                // user's editing minutes (#1340).
                lock(&ws.dispatcher)
                    .set_edit_meter(Arc::new(UserEditMeter::new(Arc::clone(ledger), user)));
            }
            ws
        };
        let Some(data) = &self.data else {
            // Only a registry with no data root, which the binary never makes
            // (it refuses to start without `--data-root`): tests that open a
            // temporary project anywhere. Its agent is not confined (§7).
            tracing::warn!("a workspace with no data root: the agent's tools are not confined");
            return Ok(offered(Workspace::new()));
        };
        let cfg = match data.make_user_dirs(user) {
            Ok(cfg) => cfg,
            Err(e) => {
                tracing::error!(error = %e, "could not make a user's config folder");
                return Err(Refusal::NoFolder);
            }
        };
        let ws = match &self.secrets {
            Some(secrets) => {
                // Offered before anything is read, so no agent is ever built
                // from a stored address.
                let ws = offered(Workspace::with_secrets(Arc::new(
                    secrets.for_user(user, cfg.clone()),
                )));
                // What the desktop reads at launch: the active provider, its
                // key and each provider's model. A file that does not open
                // is kept as the read error `has_api_key` reports.
                app_core::agent_settings::load_at_startup(&ws);
                ws
            }
            None => offered(Workspace::new()),
        };
        if let Some(bundled) = &self.bundled_skills {
            let synced = app_core::bundled_skills::sync(
                bundled,
                &cfg.join("skills"),
                &app_core::bundled_skills::PreManifestHashes::embedded(),
            );
            if let Err(e) = synced {
                // As on the desktop: the user's own skills still load.
                tracing::warn!(error = %e, "bundled skills did not sync");
            }
        }
        // §7: the agent's tools, and the command bodies that run tools or
        // rebuild history, reach only this user's projects (`u/<id>/p/<name>`)
        // and, for a read, their uploads; never `cfg/` (#1191). A workspace
        // that cannot be confined is not handed out.
        let user_dir = data.user_dir(user);
        let confined = make_private_dir(&user_dir.join(tools::confine::PROJECTS_DIR))
            .map_err(|e| e.to_string())
            .and_then(|()| ws.confine_tools(&user_dir, &["uploads"]));
        if let Err(e) = confined {
            tracing::error!(error = %e, "could not confine a user's workspace");
            return Err(Refusal::NoFolder);
        }
        ws.install_config_dir(cfg);
        Ok(ws)
    }

    fn hold(&self, entry: Arc<Entry>) -> Lease {
        entry.leases.fetch_add(1, Ordering::SeqCst);
        entry.touch(self.clock.now());
        Lease {
            entry,
            clock: Arc::clone(&self.clock),
            exclusive: false,
        }
    }

    /// Refuses a new workspace when the process is full of busy ones, so a
    /// request does not make one only to throw it away.
    fn check_room(&self, live: &HashMap<String, Arc<Entry>>) -> Result<(), Refusal> {
        if live.len() >= self.max() && !live.values().any(|e| e.is_idle()) {
            return Err(Refusal::Full);
        }
        Ok(())
    }

    /// Takes out the oldest idle workspace if the process is full, for the
    /// caller to close once the lock is let go.
    fn make_room(
        &self,
        live: &mut HashMap<String, Arc<Entry>>,
    ) -> Result<Vec<Arc<Entry>>, Refusal> {
        if live.len() < self.max() {
            return Ok(Vec::new());
        }
        let oldest = live
            .iter()
            .filter(|(_, e)| e.is_idle())
            .min_by_key(|(_, e)| e.idle_since())
            .map(|(user, _)| user.clone())
            .ok_or(Refusal::Full)?;
        Ok(live.remove(&oldest).into_iter().collect())
    }

    fn max(&self) -> usize {
        self.limits.max_workspaces_per_process.max(1)
    }

    /// `user`'s entry around `workspace`, counting their folder once.
    fn build_entry(&self, user: &str, workspace: Workspace) -> Arc<Entry> {
        let dir = self.data.as_ref().map(|d| d.user_dir(user));
        let quota = Arc::new(Quota::new(dir, self.limits.quota_bytes));
        if self.data.is_some() {
            // Every tool that writes asks the quota and the disk mark first,
            // also inside a chat turn or a recipe, and the folder is counted
            // again after it (security pass, 22 Dec).
            let gate = UserWriteGate::new(Arc::clone(&quota), Arc::clone(&self.admission));
            lock(&workspace.dispatcher).set_write_gate(Arc::new(gate));
        }
        // The audio memory this user's work holds is counted to them, so
        // one user cannot crowd the rest out of the shared budget (#1309).
        lock(&workspace.dispatcher).set_audio_user(Arc::from(user));
        Arc::new(Entry {
            user: user.to_owned(),
            workspace,
            host: Arc::new(ServerHost::default()),
            quota,
            leases: AtomicUsize::new(0),
            exclusive: AtomicBool::new(false),
            drained: tokio::sync::Notify::new(),
            subscribers: AtomicUsize::new(0),
            last_active: Mutex::new(self.clock.now()),
        })
    }
}

/// Closes evicted workspaces, outside the registry's lock: closing lets go
/// of a project's store.
fn close_all(evicted: Vec<Arc<Entry>>) {
    tools::counters::add("workspaces", "closed", evicted.len() as u64);
    for entry in evicted {
        entry.close();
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

    /// Every route's workspace is metered from the moment it exists, not
    /// from the first command (#1215), and each user's meter is their own.
    #[test]
    fn a_new_workspace_counts_renders_against_its_user() {
        let (reg, _) = registry(4);
        let ledger = Arc::new(UsageLedger::new(crate::usage::Budgets::default(), None));
        let reg = reg.with_usage(Arc::clone(&ledger));
        let dana = reg.lease("dana").expect("lease");
        let meter = dana.workspace().render_meter().expect("metered at birth");
        meter.record(30.0);
        assert_eq!(ledger.used("dana", crate::usage::Meter::Render), 30.0);
        assert_eq!(ledger.used("eve", crate::usage::Meter::Render), 0.0);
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
    fn an_open_tab_alone_does_not_keep_its_workspace() {
        let (reg, clock) = registry(4);
        drop(reg.lease("dana").expect("lease"));
        let sub = reg.subscribe("dana").expect("subscribe");
        clock.advance(IDLE_TTL);
        assert_eq!(
            reg.evict_idle(),
            ["dana"],
            "an idle tab must not lock other users out (owner's choice, 2026-12-21)"
        );
        drop(sub);
        assert_eq!(reg.subscribe("dana").err(), Some(Refusal::NotOpen));
    }

    #[test]
    fn an_open_tab_does_not_stop_a_new_user_taking_the_only_slot() {
        let (reg, _) = registry(1);
        drop(reg.lease("dana").expect("lease"));
        let _tab = reg.subscribe("dana").expect("subscribe");
        let _eve = reg.lease("eve").expect("dana's idle workspace makes room");
        assert_eq!(reg.users(), ["eve"]);
    }

    #[test]
    fn a_user_may_hold_only_so_many_event_streams() {
        let (reg, _) = registry(4);
        drop(reg.lease("dana").expect("lease"));
        let held: Vec<_> = (0..MAX_STREAMS_PER_USER)
            .map(|_| reg.subscribe("dana").expect("subscribe"))
            .collect();
        assert_eq!(reg.subscribe("dana").err(), Some(Refusal::TooManyStreams));
        drop(held);
        assert!(
            reg.subscribe("dana").is_ok(),
            "closing a stream frees its place"
        );
    }

    #[test]
    fn existing_never_makes_a_workspace_or_evicts_one() {
        let (reg, _) = registry(1);
        drop(reg.lease("dana").expect("lease"));
        assert_eq!(reg.existing("eve").err(), Some(Refusal::NotOpen));
        assert_eq!(reg.users(), ["dana"], "dana's idle workspace stays");
        assert!(reg.existing("dana").is_ok());
    }

    #[test]
    fn twenty_users_start_at_once_each_with_their_own_workspace() {
        let (reg, _) = registry(20);
        let reg = Arc::new(reg);
        let leases: Vec<Lease> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..20)
                .map(|i| {
                    let reg = Arc::clone(&reg);
                    scope.spawn(move || reg.lease(&format!("user{i:02}")).expect("room"))
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().expect("thread"))
                .collect()
        });
        assert_eq!(reg.users().len(), 20);
        for (i, a) in leases.iter().enumerate() {
            for b in &leases[i + 1..] {
                assert!(!Arc::ptr_eq(&a.entry, &b.entry));
            }
        }
        assert_eq!(
            reg.lease("user20").err(),
            Some(Refusal::Full),
            "all 20 busy"
        );
    }

    #[test]
    fn one_user_racing_gets_one_workspace() {
        let (reg, _) = registry(20);
        let reg = Arc::new(reg);
        let leases: Vec<Lease> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..16)
                .map(|_| {
                    let reg = Arc::clone(&reg);
                    scope.spawn(move || reg.lease("dana").expect("room"))
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().expect("thread"))
                .collect()
        });
        assert_eq!(reg.users(), ["dana"]);
        assert!(leases
            .iter()
            .all(|l| Arc::ptr_eq(&l.entry, &leases[0].entry)));
    }

    #[test]
    fn a_slow_project_open_does_not_stall_other_users() {
        let (reg, _) = registry(4);
        let reg = Arc::new(reg);
        let dir = tempfile::tempdir().expect("tempdir");
        let (started, wait_started) = std::sync::mpsc::channel();
        let (release, wait_release) = std::sync::mpsc::channel::<()>();
        std::thread::scope(|scope| {
            let opening = {
                let reg = Arc::clone(&reg);
                let dir = dir.path().to_path_buf();
                scope.spawn(move || {
                    reg.open("dana", &dir, |ws| {
                        started.send(()).expect("send");
                        wait_release.recv().expect("release");
                        *lock(&ws.project_dir) = Some(dir.clone());
                        Ok::<(), ()>(())
                    })
                    .expect("room")
                    .expect("open")
                })
            };
            wait_started.recv().expect("dana's open started");
            let eve = reg
                .lease("eve")
                .expect("eve is served while dana's project opens");
            drop(eve);
            release.send(()).expect("release");
            drop(opening.join().expect("thread"));
        });
        assert_eq!(reg.users(), ["dana", "eve"]);
    }

    #[test]
    fn a_prepared_open_loses_to_a_request_that_came_first() {
        let (reg, _) = registry(4);
        let a = tempfile::tempdir().expect("tempdir");
        let b = tempfile::tempdir().expect("tempdir");
        let Opening::Fresh(slow) = reg.prepare("dana", a.path()).expect("room") else {
            panic!("nothing open yet");
        };
        *lock(&slow.workspace().project_dir) = Some(a.path().into());
        let fast = reg
            .open("dana", b.path(), opener(b.path()))
            .expect("room")
            .expect("open");
        assert_eq!(
            reg.commit(slow).err(),
            Some(Refusal::Busy),
            "dana's other project is working"
        );
        assert_eq!(
            lock(&fast.workspace().project_dir).as_deref(),
            Some(b.path())
        );
        assert_eq!(reg.users(), ["dana"]);
    }

    #[test]
    fn an_evicted_tabs_reopen_never_replaces_a_project_opened_meanwhile() {
        let (reg, _) = registry(4);
        let a = tempfile::tempdir().expect("tempdir");
        let b = tempfile::tempdir().expect("tempdir");
        // An empty workspace (the evicted tab's first lease) may be replaced.
        drop(reg.lease("dana").expect("room"));
        let back = reg
            .open_replacing("dana", a.path(), Replace::OnlyEmpty, opener(a.path()))
            .expect("room")
            .expect("open");
        assert_eq!(
            lock(&back.workspace().project_dir).as_deref(),
            Some(a.path())
        );
        drop(back);

        // An idle workspace with another project open is not: before the
        // open, and when another tab opens one while it runs.
        assert_eq!(
            reg.open_replacing("dana", b.path(), Replace::OnlyEmpty, opener(b.path()))
                .err(),
            Some(Refusal::Busy)
        );
        reg.remove("dana").expect("idle");
        drop(reg.lease("dana").expect("room"));
        let Opening::Fresh(slow) = reg
            .prepare_with("dana", a.path(), Replace::OnlyEmpty)
            .expect("empty")
        else {
            panic!("a is not open");
        };
        drop(
            reg.open("dana", b.path(), opener(b.path()))
                .expect("room")
                .expect("open"),
        );
        assert_eq!(
            reg.commit_with(slow, Replace::OnlyEmpty).err(),
            Some(Refusal::Busy)
        );
        let still = reg.lease("dana").expect("live");
        assert_eq!(
            lock(&still.workspace().project_dir).as_deref(),
            Some(b.path())
        );
    }

    #[test]
    fn an_account_deleted_while_its_project_opens_gets_no_workspace() {
        let (reg, _) = registry(4);
        let a = tempfile::tempdir().expect("tempdir");
        let Opening::Fresh(slow) = reg.prepare("dana", a.path()).expect("room") else {
            panic!("nothing open yet");
        };
        // The deletion runs while the project opens outside the lock.
        reg.admission().begin_delete("dana").expect("tombstone");
        reg.remove("dana").expect("nothing live yet");
        assert_eq!(reg.commit(slow).err(), Some(Refusal::Deleted));
        assert!(reg.users().is_empty());
        assert_eq!(reg.lease("dana").err(), Some(Refusal::Deleted));
    }

    #[test]
    fn a_dropped_prepare_leaves_nothing_live() {
        let (reg, _) = registry(4);
        let a = tempfile::tempdir().expect("tempdir");
        drop(reg.prepare("dana", a.path()).expect("room"));
        assert!(reg.users().is_empty());
    }

    #[test]
    fn closing_a_project_closes_its_idle_workspace_and_refuses_a_busy_one() {
        let (reg, _) = registry(4);
        let a = tempfile::tempdir().expect("tempdir");
        let other = tempfile::tempdir().expect("tempdir");
        let lease = reg
            .open("dana", a.path(), opener(a.path()))
            .expect("room")
            .expect("open");
        assert_eq!(reg.close_project("dana", a.path()), Err(Refusal::Busy));
        drop(lease);
        assert_eq!(
            reg.close_project("dana", other.path()),
            Ok(()),
            "not open: nothing to do"
        );
        assert_eq!(reg.users(), ["dana"]);
        assert_eq!(reg.close_project("dana", a.path()), Ok(()));
        assert!(reg.users().is_empty());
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
    fn a_failed_open_leaves_the_open_project_open() {
        let (reg, _) = registry(1);
        let a = tempfile::tempdir().expect("tempdir");
        let first = reg
            .open("dana", a.path(), opener(a.path()))
            .expect("room")
            .expect("open");
        let kept = Arc::clone(&first.entry);
        drop(first);
        let failed = reg
            .open("dana", Path::new("/nowhere"), |_| Err("bad path"))
            .expect("room");
        assert_eq!(failed.err(), Some("bad path"));
        let again = reg.existing("dana").expect("still open");
        assert!(Arc::ptr_eq(&again.entry, &kept));
        assert_eq!(again.entry.project_dir().as_deref(), Some(a.path()));
    }

    /// [`registry`] whose bodies wait `wait` for the requests in flight.
    fn registry_waiting(wait: Duration) -> WorkspaceRegistry {
        let limits = Limits {
            max_workspaces_per_process: 4,
            busy_wait: wait,
            ..Limits::default()
        };
        WorkspaceRegistry::with_clock(limits, None, Arc::new(FakeClock::default()))
    }

    #[tokio::test]
    async fn an_exclusive_lease_keeps_every_other_lease_out() {
        let reg = registry_waiting(Duration::from_millis(20));
        let a = tempfile::tempdir().expect("tempdir");
        assert_eq!(reg.exclusive("dana").await.err(), Some(Refusal::NotOpen));
        drop(
            reg.open("dana", a.path(), opener(a.path()))
                .expect("room")
                .expect("open"),
        );
        let alone = reg.exclusive("dana").await.expect("idle");
        assert_eq!(reg.lease("dana").err(), Some(Refusal::Busy));
        assert_eq!(reg.existing("dana").err(), Some(Refusal::Busy));
        assert_eq!(reg.exclusive("dana").await.err(), Some(Refusal::Busy));
        assert_eq!(
            reg.open("dana", a.path(), opener(a.path())).err(),
            Some(Refusal::Busy),
            "not even the same project"
        );
        assert!(reg.evict_idle().is_empty(), "it is busy");
        drop(alone);
        assert!(reg.lease("dana").is_ok(), "dropping it lets others in");
    }

    /// #1336: a request that ends in a moment (the page's view save) is
    /// waited for, and while Save As waits nothing else starts, closes or
    /// evicts the workspace.
    #[tokio::test]
    async fn an_exclusive_lease_waits_for_a_short_request_and_holds_the_door() {
        let reg = registry_waiting(Duration::from_secs(5));
        let a = tempfile::tempdir().expect("tempdir");
        let held = reg
            .open("dana", a.path(), opener(a.path()))
            .expect("room")
            .expect("open");
        let meanwhile = async {
            tokio::time::sleep(Duration::from_millis(30)).await;
            assert_eq!(reg.lease("dana").err(), Some(Refusal::Busy), "claimed");
            assert_eq!(reg.close_project("dana", a.path()), Err(Refusal::Busy));
            assert_eq!(reg.remove("dana"), Err(Refusal::Busy));
            assert!(reg.evict_idle().is_empty(), "a claimed workspace is busy");
            drop(held);
        };
        let (alone, ()) = tokio::join!(reg.exclusive("dana"), meanwhile);
        let alone = alone.expect("the short request ended");
        assert!(alone.exclusive);
        assert_eq!(reg.lease("dana").err(), Some(Refusal::Busy));
    }

    /// A request that outlasts the wait (a render, a turn) is still refused,
    /// and the refusal lets go of the claim.
    #[tokio::test]
    async fn an_exclusive_lease_gives_up_on_a_long_request() {
        let reg = registry_waiting(Duration::from_millis(40));
        let a = tempfile::tempdir().expect("tempdir");
        let held = reg
            .open("dana", a.path(), opener(a.path()))
            .expect("room")
            .expect("open");
        assert_eq!(reg.exclusive("dana").await.err(), Some(Refusal::Busy));
        let other = reg.lease("dana").expect("the claim is let go");
        drop((held, other));
        assert!(reg.exclusive("dana").await.is_ok());
    }

    /// A Save As whose request is cut off while it waits lets go of the claim.
    #[tokio::test]
    async fn a_cut_off_wait_lets_go_of_the_claim() {
        let reg = registry_waiting(Duration::from_secs(5));
        let a = tempfile::tempdir().expect("tempdir");
        let held = reg
            .open("dana", a.path(), opener(a.path()))
            .expect("room")
            .expect("open");
        let cut = tokio::time::timeout(Duration::from_millis(20), reg.exclusive("dana")).await;
        assert!(cut.is_err(), "still waiting when cut off");
        assert!(reg.lease("dana").is_ok(), "the claim is gone");
        drop(held);
        assert_eq!(
            reg.close_project("dana", a.path()),
            Ok(()),
            "and the workspace idles"
        );
    }

    /// Opening another project or deleting the open one waits for a short
    /// request, and gives up after the wait without claiming anything.
    #[tokio::test]
    async fn settle_waits_for_a_short_request_and_only_when_asked() {
        let reg = registry_waiting(Duration::from_secs(5));
        let a = tempfile::tempdir().expect("tempdir");
        let held = reg
            .open("dana", a.path(), opener(a.path()))
            .expect("room")
            .expect("open");
        // Not needed: back at once although a lease is held.
        tokio::time::timeout(Duration::from_millis(500), reg.settle("dana", |_| false))
            .await
            .expect("does not wait");
        let release = async {
            tokio::time::sleep(Duration::from_millis(30)).await;
            assert!(reg.lease("dana").is_ok(), "settle claims nothing");
            drop(held);
        };
        tokio::join!(reg.settle("dana", |_| true), release);
        assert_eq!(reg.close_project("dana", a.path()), Ok(()));
        // No workspace: nothing to wait for.
        reg.settle("eve", |_| true).await;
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

    #[cfg(unix)]
    #[test]
    fn a_users_folders_are_private_to_the_server_even_when_they_already_existed() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).expect("stat").permissions().mode() & 0o777;
        let root = tempfile::tempdir().expect("tempdir");
        let data = DataRoot::new(root.path());
        // A folder left over from an older build, made with the umask's 0755.
        std::fs::create_dir_all(data.user_dir("eve")).expect("mkdir");
        std::fs::set_permissions(data.user_dir("eve"), std::fs::Permissions::from_mode(0o755))
            .expect("chmod");
        let reg = WorkspaceRegistry::new(Limits::default(), Some(data.clone()));
        drop(reg.lease("dana").expect("lease"));
        for dir in [
            root.path().join("u"),
            data.user_dir("dana"),
            data.config_dir("dana"),
        ] {
            assert_eq!(mode(&dir), 0o700, "{}", dir.display());
        }
        let cfg = data.make_user_dirs("eve").expect("eve's folders");
        assert_eq!(mode(&data.user_dir("eve")), 0o700);
        assert_eq!(mode(&cfg), 0o700);
    }

    #[cfg(unix)]
    #[test]
    fn a_file_where_a_users_folder_should_be_is_refused() {
        let root = tempfile::tempdir().expect("tempdir");
        let data = DataRoot::new(root.path());
        std::fs::create_dir_all(root.path().join("u")).expect("mkdir");
        std::fs::write(data.user_dir("dana"), b"x").expect("write");
        assert!(data.make_user_dirs("dana").is_err());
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
