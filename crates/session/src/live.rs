//! Which project folders have a live [`Store`], by the folder itself (#501,
//! #534, #566).
//!
//! A project's [`Store`] is not owned by one place. The window's `Workspace`
//! holds it, the agent holds the one it was built with for the length of a
//! turn, and a command or a tool can hold a clone for as long as it runs.
//! Two `Store`s on one folder are two writers, each with its own in-memory
//! head over one `.audiograph/head`: the second one's next edit writes a
//! head that skips what the first one appended. So whether a folder has a
//! live store is decided here, once, for every way of opening one, and not
//! by each caller.
//!
//! ## The folder is its identity, not its path
//!
//! Folders are told apart by [`FolderId`]: the device and inode on unix, the
//! volume serial number and file index on Windows. A path, even a canonical
//! one, is a spelling. On a case-insensitive disk (vfat, exFAT, CIFS, a
//! casefolded directory) `Music` and `music` are one folder, and two paths to
//! one folder through a bind mount stay two canonical paths. Both used to be
//! two keys, and so two live stores.
//!
//! An identity only holds while the folder is there to name: once it is
//! deleted, its inode can be given to the next folder made. So the first
//! [`Store`] opened on a folder keeps a handle to it open (the *pin*), shared
//! by every other store on the folder through [`Folder`], and the folder's
//! identity cannot be reused while any of them lives. The pin closes with the
//! last store, not with the registry's entry, so nothing stays open after the
//! project is let go. (It is a handle on an open project's folder: while the
//! project is open the volume cannot be ejected or unmounted, and a folder
//! that cannot be opened for reading cannot be opened as a project. Neither
//! was so before the pin; both are the price of not letting two writers
//! share a folder.)
//!
//! ## A folder replaced at the same path
//!
//! A store writes by path, and a path can come to name another folder: the
//! project is restored from a backup over itself, or trashed and made again.
//! The new folder has a new identity, so nothing in the registry names it;
//! a store opened on it would start with nothing in flight while the store
//! on the old one is still writing, by path, into it. So every store
//! registers the canonical path it reads its folder through and keeps it
//! while it lives (it changes when the project folder is renamed and the
//! store is read again through the new name), and a write open (shared,
//! private, raw) of a path that a *live* store of a different folder writes
//! through is refused with [`Error::FolderReplaced`] until that store is
//! gone. The window's own handle can be let go for it (the
//! desktop app does, when nothing else holds the store: no turn, no staged
//! edit); a turn's cannot, and the user is told to wait for it and open the
//! project again. [`Store::replaced_holder`] says who holds the old store.
//!
//! ## Ways to open a store
//!
//! | Open | Registry | A live store for the folder |
//! |------|----------|-----------------------------|
//! | [`Store::open_shared`] | finds or registers the one live store; takes the process lock | handed back, shared |
//! | [`Store::open_private`] | registers a claim for as long as the store lives; takes the process lock | [`Error::AlreadyOpen`] |
//! | [`Store::open_read_only`] | not registered | no matter: it cannot write |
//! | `Store::open` | not registered | no matter, and no protection: for a folder only the caller can reach (tests; a `raw-open` feature) |
//!
//! A shared store is `Arc<Mutex<Store>>` ([`LiveStore`]); everything that
//! holds the open project's store holds that one. A private store is for
//! code that writes to a folder of its own for a while (`batch_apply`'s
//! per-file projects) and must not do it to a folder anything else has open.
//! It holds a claim on the folder, so the folder cannot be opened shared
//! while it lives either, however the two are timed.
//!
//! Only this module makes a [`LiveStore`], so a type that asks for one
//! (`Workspace`'s open project) cannot be given a store that did not come
//! through the registry.
//!
//! ## One writer across processes
//!
//! The registry sees one process. The first write open ([`Store::open_shared`]
//! or [`Store::open_private`]) of a folder in a process also takes an
//! exclusive advisory lock (`File::try_lock`: `flock` on unix, `LockFileEx`
//! on Windows) and keeps it with the folder's shared record, so it is held as
//! long as any store on the folder lives and the operating system drops it
//! when the process dies. The lock file is not in the project: it is
//! `<volume>-<index>.lock`, named by the folder's [`FolderId`], in the user's
//! own `edytlab/locks/` folder (under [`dirs::data_local_dir`]), or the
//! folder a process chose with [`set_lock_dir`] (the hosted server, whose
//! per-user data folder is read-only, #1409). A file held
//! open inside the project would stop Windows renaming, moving or copying the
//! folder while it is open, and naming it by identity rather than path finds
//! the same lock through any spelling. The cost is that the lock protects
//! only against processes of the same user on the same machine: a window on
//! another machine or account opening the folder over a share is not
//! excluded (the owner's decision, 2026-12-18). Another process that asks
//! for a write open is refused with [`Error::OpenElsewhere`], naming the
//! holder from `<volume>-<index>.holder` beside the lock (a note the holder
//! writes after it has the lock; separate from the lock file because a
//! Windows lock stops the refused process reading the file it covers). A
//! lock that cannot be taken (no per-user folder, or a file system without
//! locks) is refused with [`Error::CannotLock`]. [`Store::open_read_only`]
//! takes no lock, and neither does the raw `Store::open`. A window from
//! before this lock does not take it, so the guarantee holds against windows
//! that have it (ADR 0010, section 2).
//!
//! ## Locking
//!
//! The registry's lock is a leaf: nothing else is taken while it is held. It
//! is taken for a lookup or an insertion and dropped before the caller does
//! anything else. The identity is worked out (it touches the disk) before it
//! is taken, a store is built after it is dropped, and no store,
//! dispatcher or `Workspace` lock is taken under it. The only thing asked of
//! a store under it is [`Mutex::is_poisoned`], which does not lock, and no
//! store is *dropped* under it either: what a lookup upgrades is kept in a
//! `Keep` that outlives the guard, because letting go of a store's last
//! strong reference runs its drop.
//!
//! That is a statement about what is held *while* the registry's lock is
//! held, not about what may be held when it is asked for. The registry can
//! be asked for under a store lock, and is: `batch_apply` and the
//! replay in `tools::rederive` open folders of their own from inside a tool
//! that holds the project's store. That cannot deadlock, because the
//! registry never waits for anything while it holds its lock.
//!
//! The registry is only a view. It holds [`Weak`] references, so it does not
//! keep a store alive: once the last holder lets go the entry is dead and is
//! pruned, and the next open builds a store from the folder as it is then.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

use crate::store::Store;
use crate::{Error, Result};

/// What a folder is, whatever it is called: its device and inode (unix), or
/// its volume serial number and 128-bit file id (Windows, `FileIdInfo`; the
/// 64-bit file index that older calls return is not guaranteed unique on
/// ReFS, which Dev Drive uses).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FolderId {
    volume: u64,
    index: u128,
}

impl FolderId {
    /// An identity from its two halves, for an [`Identify`] test double.
    /// The real one comes from [`identify`].
    pub const fn new(volume: u64, index: u128) -> Self {
        Self { volume, index }
    }
}

/// An open handle on the folder, kept so its identity cannot be given to
/// another folder while a store is on it (see the module documentation).
#[cfg(unix)]
type Pin = fs::File;
#[cfg(windows)]
type Pin = fs::File;

/// A folder's identity and, for the real one, the handle that pins it.
pub struct Identity {
    id: FolderId,
    pin: Option<Pin>,
}

impl Identity {
    /// Which folder this is.
    pub fn id(&self) -> FolderId {
        self.id
    }

    /// An identity with nothing to pin, for a test double.
    pub const fn unpinned(id: FolderId) -> Self {
        Self { id, pin: None }
    }
}

/// How a registry tells folders apart. A function pointer so a test can make
/// two paths one folder without a bind mount (see `Registry::with_identity`).
pub type Identify = fn(&Path) -> io::Result<Identity>;

/// The identity of the folder at `dir`: the real [`Identify`]. Errors when
/// `dir` cannot be opened for reading, which includes it not existing.
///
/// A regular file answers as well, with the identity that tells it from every
/// other file on the machine whatever it is called: `tools::destination` asks
/// it whether a path to write is a file the project reads (#653).
#[cfg(unix)]
pub fn identify(dir: &Path) -> io::Result<Identity> {
    use std::os::unix::fs::MetadataExt;
    let pin = fs::File::open(dir)?;
    let meta = pin.metadata()?;
    Ok(Identity {
        id: FolderId::new(meta.dev(), u128::from(meta.ino())),
        pin: Some(pin),
    })
}

/// The identity of the folder at `dir`: the real [`Identify`]. Errors when
/// `dir` cannot be opened for reading, which includes it not existing. A
/// regular file answers as well (see the unix variant).
///
/// `GetFileInformationByHandleEx` with `FileIdInfo` gives the 128-bit file id
/// and the 64-bit volume serial number. The older `nFileIndex` is 64 bits
/// and "not guaranteed to be unique on ReFS", which is what a Dev Drive is
/// (<https://learn.microsoft.com/en-us/windows/win32/api/fileapi/ns-fileapi-by_handle_file_information>).
/// A file system that does not answer `FileIdInfo` (FAT, exFAT) falls back
/// to the 64-bit index, which is unique there, and only on the errors that
/// say so ([`lacks_file_id_info`]): on NTFS the two calls give different keys
/// for one folder, so a transient failure that fell back would give a folder
/// two identities, and so two stores. Both calls are `windows-sys` 0.101.0's,
/// already in the lock.
#[cfg(windows)]
pub fn identify(dir: &Path) -> io::Result<Identity> {
    use std::ffi::c_void;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FileIdInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_ID_INFO,
    };

    // A directory is opened with backup semantics. std's default share mode
    // lets it be renamed or deleted while the handle is open.
    let pin = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(dir)?;
    let handle = pin.as_raw_handle();

    // SAFETY: `handle` is open for as long as `pin` is, which outlives both
    // calls; each buffer is a zeroed, correctly typed struct of the size
    // passed, and both are plain integers that any bytes are valid for.
    let id = unsafe {
        let mut wide: FILE_ID_INFO = std::mem::zeroed();
        let ok = GetFileInformationByHandleEx(
            handle,
            FileIdInfo,
            std::ptr::addr_of_mut!(wide).cast::<c_void>(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        );
        if ok != 0 {
            FolderId::new(
                wide.VolumeSerialNumber,
                u128::from_le_bytes(wide.FileId.Identifier),
            )
        } else {
            let failed = io::Error::last_os_error();
            if !lacks_file_id_info(failed.raw_os_error()) {
                return Err(failed);
            }
            let mut narrow: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
            if GetFileInformationByHandle(handle, &mut narrow) == 0 {
                return Err(io::Error::last_os_error());
            }
            FolderId::new(
                u64::from(narrow.dwVolumeSerialNumber),
                (u128::from(narrow.nFileIndexHigh) << 32) | u128::from(narrow.nFileIndexLow),
            )
        }
    };
    Ok(Identity { id, pin: Some(pin) })
}

/// Whether a Win32 error from `GetFileInformationByHandleEx(FileIdInfo)` says
/// the file system or Windows has no 128-bit file ids, as opposed to the call
/// having failed: `ERROR_INVALID_FUNCTION` (1), `ERROR_NOT_SUPPORTED` (50),
/// `ERROR_INVALID_PARAMETER` (87) and `ERROR_INVALID_LEVEL` (124). Any other
/// error is the open's. Spelt as numbers, not `windows-sys` constants, so the
/// decision can be tested on every platform; a Windows test pins the numbers.
#[cfg_attr(not(windows), allow(dead_code))]
fn lacks_file_id_info(code: Option<i32>) -> bool {
    matches!(code, Some(1 | 50 | 87 | 124))
}

/// What every [`Store`] open on one folder in this process shares.
pub(crate) struct Folder {
    pub(crate) id: FolderId,
    /// How this folder was identified, so a store can tell whether a
    /// spelling still reaches it ([`Store::reread`]).
    pub(crate) identify: Identify,
    /// How many staged handles on the folder are alive, from any `Store`
    /// opened on it. See [`Store::staged_in_flight`].
    pub(crate) in_flight: AtomicUsize,
    /// The paths the stores on this folder write through right now.
    pub(crate) spellings: Arc<Spellings>,
    /// The cross-process lock (see "One writer across processes"), taken by the first
    /// write open on the folder in this process and held for as long as any
    /// store lives (see "One writer across processes").
    lock: Mutex<Option<ProcessLock>>,
    _pin: Option<Pin>,
}

impl Folder {
    /// Take the folder's cross-process lock if this process does not hold it
    /// yet. A leaf: nothing else is taken, and it is not called under the
    /// registry's lock (it touches the disk).
    ///
    /// A folder that cannot be locked ([`Error::CannotLock`]) is refused
    /// under [`Locking::Strict`], and under [`Locking::Lenient`] opened
    /// anyway with one warning, as it was before the lock existed. A lock
    /// another process really holds ([`Error::OpenElsewhere`]) refuses both.
    fn lock_for_writing(&self, dir: &Path, locker: Locker, policy: Locking) -> Result<()> {
        let mut held = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        if held.is_none() {
            match locker(dir, self.id) {
                Ok(lock) => *held = Some(lock),
                Err(Error::CannotLock { path, reason }) if policy == Locking::Lenient => {
                    tracing::warn!(
                        path = %path.display(),
                        %reason,
                        "the cross-process lock is unavailable on this folder; another \
                         process could open the project at the same time"
                    );
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

/// What a write open does with a folder that cannot be locked.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Locking {
    /// Open it, with a warning: the window's choice (a project on a network
    /// share still opens, as it did before the lock).
    Lenient,
    /// Refuse it ([`Error::CannotLock`]): the MCP server's choice, since an
    /// unattended writer on a folder it cannot protect is the bug the lock
    /// exists to prevent.
    Strict,
}

/// How a registry takes a folder's lock. A function pointer so a test can
/// make a folder unlockable (see `Registry::with_locker`).
pub(crate) type Locker = fn(&Path, FolderId) -> Result<ProcessLock>;

/// The folder of locks a process chose with [`set_lock_dir`], if it did.
static LOCK_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Keeps this process's cross-process locks in `dir` instead of the per-user
/// data folder. For the hosted server, whose per-user data folder is
/// read-only in its container, so every project open warned that it could
/// not lock (#1409). Set once, before the first project opens; a second call
/// changes nothing and returns `false`.
pub fn set_lock_dir(dir: PathBuf) -> bool {
    LOCK_DIR.set(dir).is_ok()
}

/// The user's folder of locks, under the per-user local data folder: the same
/// for the window and `edytlab-mcp` run by the same user, whatever their
/// environment's temporary folder is. A process that called
/// [`set_lock_dir`] uses its own folder instead.
fn lock_dir() -> Option<PathBuf> {
    if let Some(dir) = LOCK_DIR.get() {
        return Some(dir.clone());
    }
    dirs::data_local_dir().map(|d| d.join("edytlab").join("locks"))
}

/// An exclusive advisory lock on a project folder, held in a file outside it
/// (see "One writer across processes"). The operating system drops it when
/// the process dies, so there is no stale lock to clear. The file is never
/// removed: removing a lock file another process has open would let a third
/// lock a new one beside it.
pub(crate) struct ProcessLock {
    file: fs::File,
}

impl ProcessLock {
    /// The lock for the folder `id` in the user's folder of locks.
    pub(crate) fn take(dir: &Path, id: FolderId) -> Result<Self> {
        let Some(locks) = lock_dir() else {
            return Err(Error::CannotLock {
                path: dir.to_path_buf(),
                reason: "there is no per-user data folder to keep the lock in".into(),
            });
        };
        Self::take_at(
            dir,
            &locks,
            &format!("{:016x}-{:032x}", id.volume, id.index),
        )
    }

    /// The lock for a registry with an identity double: in the project's own
    /// `.audiograph/`, since a double gives unrelated test folders one
    /// [`FolderId`] (`Music` and `music`), and two tests sharing a lock in
    /// the user's folder would refuse each other.
    #[cfg(any(test, feature = "raw-open"))]
    fn take_in_folder(dir: &Path, _id: FolderId) -> Result<Self> {
        Self::take_at(dir, &dir.join(crate::store::STORE_DIR), "open")
    }

    /// Lock `<stem>.lock` in `locks`; the holder's note is `<stem>.holder`.
    fn take_at(dir: &Path, locks: &Path, stem: &str) -> Result<Self> {
        let cannot = |e: std::io::Error| Error::CannotLock {
            path: dir.to_path_buf(),
            reason: e.to_string(),
        };
        fs::create_dir_all(locks).map_err(cannot)?;
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(locks.join(format!("{stem}.lock")))
            .map_err(cannot)?;
        // Who holds the lock, for the refusal's message only. A separate file:
        // on Windows `LockFileEx` is mandatory, so the lock file itself cannot
        // be read by the process that was refused.
        let holder_path = locks.join(format!("{stem}.holder"));
        match file.try_lock() {
            Ok(()) => {
                // Best effort: the text is only for the next process's message.
                let _ = fs::write(&holder_path, holder_text());
                Ok(Self { file })
            }
            Err(fs::TryLockError::WouldBlock) => Err(Error::OpenElsewhere {
                path: dir.to_path_buf(),
                holder: fs::read_to_string(&holder_path)
                    .ok()
                    .map(|t| t.trim().to_string())
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| "another process".to_string()),
            }),
            Err(fs::TryLockError::Error(e)) => Err(Error::CannotLock {
                path: dir.to_path_buf(),
                reason: e.to_string(),
            }),
        }
    }
}

impl Drop for ProcessLock {
    fn drop(&mut self) {
        // The note stays: it is rewritten by the next holder after it has the
        // lock, and read only when a lock attempt fails, so a leftover one is
        // never shown for a holder that is gone.
        let _ = self.file.unlock();
    }
}

/// `edytlab (pid 4121)`: the running program's name and process id.
fn holder_text() -> String {
    let name = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_stem().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "edytlab".to_string());
    format!("{name} (pid {})", std::process::id())
}

/// Held by a store (and by every staged handle made from it) for as long as
/// it writes through the path it was registered under.
pub(crate) struct Spelling;

/// The canonical paths the live stores of one folder write through.
///
/// A store writes by the path it was opened with (`project_dir`), and that
/// moves: the project folder is renamed and the next open reads it through
/// its new name ([`Store::reread_into`]). The old path is then free, and
/// the new one is the one a replaced folder would have to be refused at. So
/// each store registers the path it was read under and keeps it while it
/// lives, and a staged handle keeps the one it was staged with after the
/// store has moved on, because that is the path its edit still writes
/// through. A record has no spelling of its own.
#[derive(Default)]
pub(crate) struct Spellings(Mutex<Vec<(PathBuf, Weak<Spelling>)>>);

impl Spellings {
    fn list(&self) -> MutexGuard<'_, Vec<(PathBuf, Weak<Spelling>)>> {
        // Nothing under it can panic (it only edits the list).
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Record that a store reads the folder through `dir`; the store keeps
    /// the returned token for as long as it does. A leaf under the
    /// registry's lock: nothing is taken while it is held.
    pub(crate) fn register(&self, dir: &Path) -> Arc<Spelling> {
        let spelling = spelling_of(dir);
        let token = Arc::new(Spelling);
        let mut list = self.list();
        list.retain(|(_, token)| token.strong_count() > 0);
        list.push((spelling, Arc::downgrade(&token)));
        token
    }

    /// Whether a live store writes through `spelling`.
    fn writes_through(&self, spelling: &Path) -> bool {
        let mut list = self.list();
        list.retain(|(_, token)| token.strong_count() > 0);
        list.iter().any(|(path, _)| path == spelling)
    }
}

/// Held by a private store for as long as it lives: the registry's record
/// that the folder has a writer of its own.
pub(crate) struct Claim;

/// What stands in the registry for a folder's store.
enum Holder {
    Shared(Weak<Mutex<Store>>),
    Private(Weak<Claim>),
}

/// A holder that excludes another open, as it is now.
enum Live {
    Shared(Arc<Mutex<Store>>),
    Private,
}

/// Stores a lookup upgraded under the registry's lock and has no further
/// use for. Declared before the guard, so it is dropped after it: letting go
/// of a store's last strong reference runs its drop, and nothing runs under
/// the registry's lock but edits to the maps.
type Keep = Vec<Arc<Mutex<Store>>>;

impl Holder {
    fn alive(&self) -> bool {
        match self {
            Holder::Shared(store) => store.strong_count() > 0,
            Holder::Private(claim) => claim.strong_count() > 0,
        }
    }

    /// The holder, if it still excludes another open. A shared store that
    /// can no longer be locked does not: a tool that panicked with the lock
    /// held poisons it for good, and every command on it then fails, so it
    /// is not one to hand to the next open, which builds a working one. It
    /// goes into `keep` rather than being dropped here.
    ///
    /// The release profile unwinds too (#908), so this is how a shipped
    /// build recovers from a tool that panicked: the poisoned store is set
    /// aside and the next open builds a working one.
    fn live(&self, keep: &mut Keep) -> Option<Live> {
        match self {
            Holder::Shared(store) => {
                let store = store.upgrade()?;
                if store.is_poisoned() {
                    keep.push(store);
                    return None;
                }
                Some(Live::Shared(store))
            }
            Holder::Private(claim) => (claim.strong_count() > 0).then_some(Live::Private),
        }
    }
}

/// A folder's shared record, and the paths its stores write through (see
/// "A folder replaced at the same path" above).
struct FolderEntry {
    folder: Weak<Folder>,
    spellings: Arc<Spellings>,
}

#[derive(Default)]
struct Maps {
    folders: HashMap<FolderId, FolderEntry>,
    holders: HashMap<FolderId, Holder>,
}

impl Maps {
    fn prune(&mut self) {
        self.folders
            .retain(|_, entry| entry.folder.strong_count() > 0);
        self.holders.retain(|_, holder| holder.alive());
    }

    fn live(&self, id: &FolderId, keep: &mut Keep) -> Option<Live> {
        self.holders.get(id).and_then(|holder| holder.live(keep))
    }

    /// The identities of live records of *other* folders whose stores write
    /// through `spelling`.
    fn replaced(&self, id: &FolderId, spelling: &Path) -> Vec<FolderId> {
        self.folders
            .iter()
            .filter(|(other, entry)| {
                *other != id
                    && entry.folder.strong_count() > 0
                    && entry.spellings.writes_through(spelling)
            })
            .map(|(other, _)| *other)
            .collect()
    }
}

/// Whether an open may write to the folder, and so must not share a path
/// with a live record of another folder.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Writer,
    Reader,
}

/// A store opened shared, and whether this open is the one that built it.
pub enum Opened {
    /// Nobody had the folder open: the store was built from it just now and
    /// has read it.
    New(LiveStore),
    /// A store was already alive for the folder (held by the window, the
    /// agent mid-turn, a command), and this is it. Its in-memory state is
    /// whatever it was; [`Store::reread`] reads the folder into it.
    Existing(LiveStore),
}

impl Opened {
    /// Whether the store was built by this open.
    pub fn is_new(&self) -> bool {
        matches!(self, Opened::New(_))
    }

    pub fn into_store(self) -> LiveStore {
        match self {
            Opened::New(store) | Opened::Existing(store) => store,
        }
    }
}

/// The shared handle of a project's store, as the registry made it.
///
/// This is the only way to get one: the field is private to this module, so
/// a type that holds a `LiveStore` (`Workspace`'s open project) holds a store
/// the registry knows about, and a second one for the same folder cannot be
/// built around it. It is `Arc<Mutex<Store>>` underneath: [`Deref`] gives the
/// `Mutex`, and [`LiveStore::handle`] the `Arc`, for what takes one (the
/// agent, the tool dispatcher).
///
/// Building one around a store of your own does not compile:
///
/// ```compile_fail
/// use std::sync::{Arc, Mutex};
/// let dir = std::env::temp_dir().join("a-project");
/// let store = session::Store::open_private(&dir).unwrap();
/// let _live = session::LiveStore(Arc::new(Mutex::new(store)));
/// ```
///
/// What does compile is asking the registry:
///
/// ```no_run
/// let dir = std::env::temp_dir().join("a-project");
/// let live: session::LiveStore = session::Store::open_shared(&dir).unwrap();
/// let _head = live.lock().unwrap().head();
/// ```
#[derive(Clone)]
pub struct LiveStore(Arc<Mutex<Store>>);

impl LiveStore {
    /// A clone of the shared handle.
    pub fn handle(&self) -> Arc<Mutex<Store>> {
        Arc::clone(&self.0)
    }

    /// The shared handle, borrowed.
    pub fn as_arc(&self) -> &Arc<Mutex<Store>> {
        &self.0
    }

    /// Whether both are the one store.
    pub fn ptr_eq(&self, other: &LiveStore) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Deref for LiveStore {
    type Target = Mutex<Store>;

    fn deref(&self) -> &Mutex<Store> {
        &self.0
    }
}

impl From<LiveStore> for Arc<Mutex<Store>> {
    fn from(live: LiveStore) -> Self {
        live.0
    }
}

/// What a shared open of `dir` gets from a holder that is already there: the
/// store, or a refusal when the holder is a private writer.
fn taken(dir: &Path, live: Live) -> Result<Opened> {
    match live {
        Live::Shared(store) => Ok(Opened::Existing(LiveStore(store))),
        Live::Private => Err(Error::AlreadyOpen {
            path: dir.to_path_buf(),
        }),
    }
}

/// The stores that are alive, by folder. There is one for the process
/// ([`Registry::global`]); a test makes its own with
/// `Registry::with_identity` to choose which paths are one folder.
pub struct Registry {
    identify: Identify,
    locker: Locker,
    maps: Mutex<Maps>,
}

/// The canonical path of `dir`, or `dir` as given when it cannot be resolved
/// (a folder opened here exists by then, so that is the unusual case).
fn spelling_of(dir: &Path) -> PathBuf {
    fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())
}

impl Registry {
    fn new(identify: Identify) -> Self {
        Self {
            identify,
            locker: ProcessLock::take,
            maps: Mutex::new(Maps::default()),
        }
    }

    /// [`Registry::with_identity`] with a stand-in for taking the folder's
    /// lock, so a test can make a folder that cannot be locked.
    #[cfg(test)]
    fn with_locker(identify: Identify, locker: Locker) -> Self {
        Self {
            locker,
            ..Self::new(identify)
        }
    }

    /// A registry that tells folders apart with `identify`, for a test that
    /// needs two paths to be one folder (a case-insensitive disk, a bind
    /// mount) on a machine that has neither. The stores it opens share
    /// nothing with the process's own registry, so a second registry is a
    /// second writer on a folder: it exists only in a test build or with the
    /// `raw-open` feature, like the raw open.
    /// Its cross-process lock is kept in the project's own `.audiograph/`
    /// rather than the user's folder of locks, since a double can give
    /// unrelated folders one identity.
    #[cfg(any(test, feature = "raw-open"))]
    pub fn with_identity(identify: Identify) -> Self {
        Self {
            locker: ProcessLock::take_in_folder,
            ..Self::new(identify)
        }
    }

    /// The process's registry, with the real [`identify`]. What
    /// [`Store::open_shared`] and the other opens on [`Store`] go through.
    pub fn global() -> &'static Registry {
        static GLOBAL: OnceLock<Registry> = OnceLock::new();
        GLOBAL.get_or_init(|| Registry::new(identify))
    }

    /// The registry lock. Nothing under it can panic (it only edits the
    /// maps), so a poisoned lock holds maps that are whole.
    fn maps(&self) -> MutexGuard<'_, Maps> {
        self.maps.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The record the stores on `dir`'s folder share, made if none is alive.
    /// For a writer, [`Error::FolderReplaced`] when a live store of another
    /// folder writes through the same path.
    fn folder(&self, dir: &Path, scope: Scope) -> Result<Arc<Folder>> {
        let Identity { id, pin } = (self.identify)(dir)?;
        let spelling = spelling_of(dir);
        let mut maps = self.maps();
        maps.prune();
        if scope == Scope::Writer && !maps.replaced(&id, &spelling).is_empty() {
            return Err(Error::FolderReplaced {
                path: dir.to_path_buf(),
            });
        }
        if let Some(folder) = maps.folders.get(&id).and_then(|e| e.folder.upgrade()) {
            return Ok(folder);
        }
        let spellings = Arc::new(Spellings::default());
        let folder = Arc::new(Folder {
            id,
            identify: self.identify,
            in_flight: AtomicUsize::new(0),
            spellings: Arc::clone(&spellings),
            lock: Mutex::new(None),
            _pin: pin,
        });
        maps.folders.insert(
            id,
            FolderEntry {
                folder: Arc::downgrade(&folder),
                spellings,
            },
        );
        Ok(folder)
    }

    /// The store alive for the project at `dir`, or a new one built from the
    /// folder and registered; see [`Store::open_shared`].
    pub fn open_shared(&self, dir: &Path) -> Result<LiveStore> {
        Ok(self.open_shared_status(dir)?.into_store())
    }

    /// [`Registry::open_shared`], saying whether the store is new.
    pub fn open_shared_status(&self, dir: &Path) -> Result<Opened> {
        self.open_shared_between(dir, Locking::Lenient, || {})
    }

    /// [`Registry::open_shared`] that refuses a folder it cannot lock
    /// ([`Error::CannotLock`]) instead of opening it unprotected; see
    /// [`Store::open_shared_strict`].
    pub fn open_shared_strict(&self, dir: &Path) -> Result<LiveStore> {
        Ok(self
            .open_shared_between(dir, Locking::Strict, || {})?
            .into_store())
    }

    /// [`Registry::open_shared_status`] with `between` run after the registry
    /// has said "none" and the store is built, and before it is registered:
    /// the moment a competing open can get in.
    fn open_shared_between(
        &self,
        dir: &Path,
        policy: Locking,
        between: impl FnOnce(),
    ) -> Result<Opened> {
        fs::create_dir_all(dir)?;
        let folder = self.folder(dir, Scope::Writer)?;
        let mut keep = Keep::new();
        let existing = self.maps().live(&folder.id, &mut keep);
        if let Some(live) = existing {
            return taken(dir, live);
        }
        folder.lock_for_writing(dir, self.locker, policy)?;
        let built = Store::assemble(dir, Arc::clone(&folder), None, false)?;
        between();
        let built = Arc::new(Mutex::new(built));

        let lost = {
            let mut maps = self.maps();
            maps.prune();
            match maps.live(&folder.id, &mut keep) {
                // Two opens of a folder nothing had open can both build a
                // store. The first to get here is the one that is
                // registered; this one takes it and its own is dropped.
                Some(live) => Some(live),
                None => {
                    maps.holders
                        .insert(folder.id, Holder::Shared(Arc::downgrade(&built)));
                    None
                }
            }
        };
        match lost {
            Some(live) => taken(dir, live),
            None => Ok(Opened::New(LiveStore(built))),
        }
    }

    /// A store for the project at `dir` that nothing else will use, or
    /// [`Error::AlreadyOpen`] when the folder has a live store, shared or
    /// private; see [`Store::open_private`].
    pub fn open_private(&self, dir: &Path) -> Result<Store> {
        fs::create_dir_all(dir)?;
        let folder = self.folder(dir, Scope::Writer)?;
        folder.lock_for_writing(dir, self.locker, Locking::Lenient)?;
        let claim = Arc::new(Claim);
        let mut keep = Keep::new();
        let refused = {
            let mut maps = self.maps();
            maps.prune();
            let live = maps.live(&folder.id, &mut keep);
            if live.is_none() {
                maps.holders
                    .insert(folder.id, Holder::Private(Arc::downgrade(&claim)));
            }
            live
        };
        if refused.is_some() {
            return Err(Error::AlreadyOpen {
                path: dir.to_path_buf(),
            });
        }
        // A failure to read the folder drops the claim with it.
        Store::assemble(dir, folder, Some(claim), false)
    }

    /// A store that reads the project at `dir` and cannot write; see
    /// [`Store::open_read_only`].
    pub fn open_read_only(&self, dir: &Path) -> Result<Store> {
        let folder = self.folder(dir, Scope::Reader)?;
        Store::assemble(dir, folder, None, true)
    }

    /// A store that is not in the registry; see `Store::open`.
    #[cfg(any(test, feature = "raw-open"))]
    pub fn open_unregistered(&self, dir: &Path) -> Result<Store> {
        fs::create_dir_all(dir)?;
        let folder = self.folder(dir, Scope::Writer)?;
        Store::assemble(dir, folder, None, false)
    }

    /// Whether a store is live for the folder at `dir`: a shared one that
    /// can still be locked, or a private one. A folder that is not there has
    /// none, and nothing is made.
    pub fn is_open(&self, dir: &Path) -> bool {
        let Ok(Identity { id, .. }) = (self.identify)(dir) else {
            return false;
        };
        let mut keep = Keep::new();
        let live = {
            let mut maps = self.maps();
            maps.prune();
            maps.live(&id, &mut keep)
        };
        live.is_some()
    }

    /// The shared store that is alive for the folder *that used to be* at
    /// `dir`, if the path now names another folder; see
    /// [`Store::replaced_holder`].
    pub fn replaced_holder(&self, dir: &Path) -> Option<LiveStore> {
        let Identity { id, .. } = (self.identify)(dir).ok()?;
        let spelling = spelling_of(dir);
        let mut keep = Keep::new();
        let found = {
            let mut maps = self.maps();
            maps.prune();
            let others = maps.replaced(&id, &spelling);
            others
                .iter()
                .find_map(|other| match maps.live(other, &mut keep) {
                    Some(Live::Shared(store)) => Some(store),
                    _ => None,
                })
        };
        found.map(LiveStore)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    /// A disk that does not tell `Music` from `music`: the folder is named
    /// by its last component, folded to lower case. The two spellings are
    /// two real folders on the machine running the test; the registry is
    /// the one that has to take them for one.
    fn casefolded(dir: &Path) -> io::Result<Identity> {
        let name = dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_lowercase();
        let hash = name
            .bytes()
            .fold(0u64, |h, b| h.wrapping_mul(31).wrapping_add(u64::from(b)));
        Ok(Identity::unpinned(FolderId::new(0, u128::from(hash))))
    }

    /// Two opens of a folder nothing has open can both find no live store
    /// and both build one. The registry keeps whichever registers first, and
    /// the other open must take that one instead of returning its own: its
    /// own would be a second live store for the folder.
    ///
    /// The competing open runs exactly between the registry saying "none"
    /// and this one registering.
    #[test]
    fn an_open_that_loses_the_race_to_register_takes_the_winners_store() {
        let tmp = tempdir().unwrap();
        let registry = Registry::with_identity(identify);
        let mut competitor = None;

        let got = registry
            .open_shared_between(tmp.path(), Locking::Lenient, || {
                let won = registry.open_shared_status(tmp.path()).unwrap();
                assert!(won.is_new(), "the competitor registers first");
                competitor = Some(won.into_store());
            })
            .unwrap();

        let competitor = competitor.unwrap();
        assert!(
            !got.is_new(),
            "a store another open registered is not new: it has to be read"
        );
        assert!(
            got.into_store().ptr_eq(&competitor),
            "the open that lost the race went on with a store of its own"
        );
        assert!(registry
            .open_shared(tmp.path())
            .unwrap()
            .ptr_eq(&competitor));
    }

    /// A lookup under the registry's lock must not be the one to let go of a
    /// store: if its upgrade turns out to be the last strong reference, the
    /// store's drop would run under the lock. A poisoned store, which a
    /// lookup passes over, is handed to the caller's `keep`, which outlives
    /// the guard, instead of being dropped where it was found.
    #[test]
    fn a_poisoned_store_a_lookup_passes_over_is_kept_not_dropped() {
        let tmp = tempdir().unwrap();
        let registry = Registry::with_identity(identify);
        let broken = registry.open_shared(tmp.path()).unwrap();
        {
            let broken = broken.handle();
            let _ = std::thread::spawn(move || {
                let _held = broken.lock().unwrap();
                panic!("a tool panicked with the store locked");
            })
            .join();
        }
        assert!(broken.is_poisoned());

        let id = (registry.identify)(tmp.path()).unwrap().id();
        let mut keep = Keep::new();
        let live = registry.maps().live(&id, &mut keep);

        assert!(live.is_none(), "a poisoned store is not live");
        assert_eq!(keep.len(), 1, "the upgrade was dropped where it was made");
        assert!(Arc::ptr_eq(&keep[0], broken.as_arc()));
    }

    /// The fallback from a folder's 128-bit id to its 64-bit index is for a
    /// file system that cannot give the first. A failure that is not that (a
    /// handle gone bad, access denied, an I/O error) would give the same
    /// folder a different key from the one it had, and so a second store.
    #[test]
    fn only_the_not_supported_errors_fall_back_to_the_narrow_file_index() {
        for code in [1, 50, 87, 124] {
            assert!(lacks_file_id_info(Some(code)), "error {code}");
        }
        for code in [2, 3, 5, 6, 32, 123, 1117, 1450] {
            assert!(!lacks_file_id_info(Some(code)), "error {code}");
        }
        assert!(!lacks_file_id_info(None), "an error with no OS code");
    }

    #[cfg(windows)]
    #[test]
    fn the_not_supported_codes_are_win32s() {
        use windows_sys::Win32::Foundation::{
            ERROR_INVALID_FUNCTION, ERROR_INVALID_LEVEL, ERROR_INVALID_PARAMETER,
            ERROR_NOT_SUPPORTED,
        };
        for code in [
            ERROR_INVALID_FUNCTION,
            ERROR_NOT_SUPPORTED,
            ERROR_INVALID_PARAMETER,
            ERROR_INVALID_LEVEL,
        ] {
            assert!(lacks_file_id_info(Some(code as i32)), "error {code}");
        }
    }

    /// Two registries in one process stand for two processes: each lock is
    /// its own open file description, and those exclude each other.
    #[test]
    fn a_second_holder_is_refused_with_the_first_ones_name_and_freed_on_drop() {
        let tmp = tempdir().unwrap();
        let first = Registry::with_identity(identify);
        let second = Registry::with_identity(identify);
        let held = first.open_shared(tmp.path()).unwrap();

        match second.open_shared(tmp.path()) {
            Err(Error::OpenElsewhere { holder, .. }) => {
                assert!(
                    holder.contains(&format!("pid {}", std::process::id())),
                    "{holder}"
                );
            }
            other => panic!("expected OpenElsewhere, got {:?}", other.map(|_| ())),
        }
        assert!(matches!(
            second.open_private(tmp.path()),
            Err(Error::OpenElsewhere { .. })
        ));
        // A read-only open does not need the lock.
        second.open_read_only(tmp.path()).unwrap();

        drop(held);
        second.open_shared(tmp.path()).unwrap();
    }

    /// The lock the window and `edytlab-mcp` take is in the user's folder of
    /// locks, named by the folder's identity: a second holder is refused, and
    /// nothing is held open inside the project, so the folder can be renamed
    /// while it is open (Windows refuses to rename a folder with a file open
    /// in it).
    #[test]
    fn the_lock_is_kept_outside_the_project_and_still_refuses_a_second_holder() {
        let tmp = tempdir().unwrap();
        let project = tmp.path().join("p");
        let first = Registry::with_locker(identify, ProcessLock::take);
        let second = Registry::with_locker(identify, ProcessLock::take);
        let held = first.open_shared(&project).unwrap();
        match second.open_shared(&project) {
            Err(Error::OpenElsewhere { holder, .. }) => assert!(
                holder.contains(&format!("pid {}", std::process::id())),
                "{holder}"
            ),
            other => panic!("expected OpenElsewhere, got {:?}", other.map(|_| ())),
        }
        let store_dir = project.join(crate::store::STORE_DIR);
        assert!(!store_dir.join("open.lock").exists());
        assert!(!store_dir.join("open.holder").exists());

        // Renamed while held: the lock follows the folder, not the path.
        let moved = tmp.path().join("q");
        fs::rename(&project, &moved).expect("nothing in the project is held open");
        assert!(matches!(
            second.open_shared(&moved),
            Err(Error::OpenElsewhere { .. })
        ));
        drop(held);
        second.open_shared(&moved).expect("the first holder let go");
    }

    fn unlockable(dir: &Path, _id: FolderId) -> Result<ProcessLock> {
        Err(Error::CannotLock {
            path: dir.to_path_buf(),
            reason: "no locks on this file system".into(),
        })
    }

    /// A folder that cannot be locked: the window's open proceeds (with a
    /// warning), the server's refuses, and neither weakens a lock that is
    /// really held.
    #[test]
    fn an_unlockable_folder_opens_for_the_window_and_is_refused_for_the_server() {
        let tmp = tempdir().unwrap();
        let registry = Registry::with_locker(identify, unlockable);
        assert!(matches!(
            registry.open_shared_strict(tmp.path()),
            Err(Error::CannotLock { .. })
        ));
        let private = registry.open_private(tmp.path()).expect("lenient open");
        drop(private);
        let window = registry.open_shared(tmp.path()).expect("lenient open");
        drop(window);
    }

    #[test]
    fn a_held_lock_refuses_the_strict_open_too() {
        let tmp = tempdir().unwrap();
        let first = Registry::with_identity(identify);
        let second = Registry::with_identity(identify);
        let _held = first.open_shared(tmp.path()).unwrap();
        assert!(matches!(
            second.open_shared_strict(tmp.path()),
            Err(Error::OpenElsewhere { .. })
        ));
    }

    #[test]
    fn a_second_open_in_the_same_process_does_not_lock_twice() {
        let tmp = tempdir().unwrap();
        let registry = Registry::with_identity(identify);
        let live = registry.open_shared(tmp.path()).unwrap();
        let again = registry.open_shared(tmp.path()).unwrap();
        assert!(live.ptr_eq(&again));
        assert!(matches!(
            registry.open_private(tmp.path()),
            Err(Error::AlreadyOpen { .. })
        ));
    }

    #[test]
    fn a_dead_entry_is_pruned_by_any_later_look() {
        let (a, b) = (tempdir().unwrap(), tempdir().unwrap());
        let registry = Registry::with_identity(identify);
        let held = registry.open_shared(a.path()).unwrap();
        assert_eq!(registry.maps().holders.len(), 1);
        assert_eq!(registry.maps().folders.len(), 1);

        drop(held);
        assert!(!registry.is_open(b.path()), "another folder is not open");

        let maps = registry.maps();
        assert_eq!(maps.holders.len(), 0, "the dead holder was not pruned");
        assert_eq!(maps.folders.len(), 0, "the dead folder was not pruned");
    }

    #[test]
    fn two_names_for_one_identity_are_one_folder_to_the_registry() {
        let tmp = tempdir().unwrap();
        let registry = Registry::with_identity(casefolded);

        let upper = registry.open_shared(&tmp.path().join("Music")).unwrap();
        let lower = registry
            .open_shared_status(&tmp.path().join("music"))
            .unwrap();

        assert!(!lower.is_new());
        assert!(upper.ptr_eq(&lower.into_store()));
        assert!(registry.is_open(&tmp.path().join("MUSIC")));
    }
}
