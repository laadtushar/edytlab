//! Verified, resumable model downloads.
//!
//! A [`ModelArtifact`] pins what a model is: every file's URL, size and
//! SHA-256. [`ModelStore::fetch`] makes that artifact exist on disk under
//! `<root>/<id>/`, or fails saying why. A file is only ever at its final
//! name once it has the pinned size and hash:
//!
//! - Bytes are streamed to `<file>.part`, hashed as they arrive.
//! - A download that stops (network error, cancel, crash) leaves the
//!   `.part` behind. The next fetch asks for the rest with a `Range`
//!   header, after re-hashing what is already there. A server that
//!   ignores the range (200) or refuses it (416) just means starting over.
//! - When the byte count reaches the pinned size, the hash of the bytes
//!   that arrived is compared, and then the `.part` is measured and
//!   hashed again **from disk**, because what is in the file is not
//!   necessarily what this process wrote to it (see below). Only then is
//!   it renamed into place. A mismatch is refused and the file is fetched
//!   again, once, from scratch; a second mismatch is an
//!   [`Error::Integrity`].
//! - A file already at its final name is trusted only after it is
//!   re-hashed. A truncated or tampered one is deleted and fetched again.
//!
//! [`ModelStore::cached`] answers "is it all here?" without any network
//! and without deleting anything.
//!
//! ## Guarantees worth knowing
//!
//! - **The manifest is validated before any I/O.** An artifact id or file
//!   path that could leave the store (`..`, an absolute path, a
//!   backslash, a drive letter) is an [`Error::InvalidManifest`].
//! - **Fetches of one artifact are exclusive, across processes too.**
//!   edytlab is not a single-instance app: nothing stops a second window,
//!   or the CLI, from running against the same data directory, and two
//!   fetches writing one `.part` corrupt it. So a fetch holds an OS lock
//!   (`flock`, or `LockFileEx` on Windows, through `std::fs::File::try_lock`) on
//!   `<root>/<id>.lock` from before it touches the artifact until it
//!   returns; another fetch of the same artifact, in this process or
//!   another, waits and then finds the cache already valid. In-process
//!   callers queue on a set of artifact directories first, so the OS lock
//!   is only ever contended by other processes. Both waits poll, so a
//!   waiting caller can still be cancelled. The lock file is left in
//!   place: deleting it would let one process lock the old file while
//!   another creates a new one. The lock is advisory and only keeps
//!   cooperating processes apart, which is why the on-disk check before
//!   the rename exists as well: whatever else touches the `.part`, an
//!   unverified file is never given its final name.
//! - **https only.** A manifest URL must be `https://`; `http://` is
//!   accepted only for this machine (`localhost`, `127.0.0.1`, `[::1]`),
//!   which is how the tests talk to a local server. The same rule holds
//!   for every redirect hop, and at most 5 redirects are followed.
//! - **It is safe to call from async code.** `reqwest::blocking` panics
//!   when used on a thread that is inside a tokio runtime, and tools run
//!   inside the async `send_message` command. So the HTTP request runs on
//!   its own thread and the caller only waits on a channel, the same shape
//!   as `crates/mcp/src/http.rs`. That thread is also why cancelling
//!   returns promptly even if the connection is stalled.
//! - **Cancellation** is polled through [`FetchObserver::is_cancelled`]
//!   after each chunk and while waiting for the server to answer. It keeps
//!   the `.part` for a later resume.
//!
//! ## Who calls this
//!
//! Only the user's click. `models::ModelDownloads` wraps [`ModelStore`]
//! for the Settings row (status, start, cancel, remove) and is started by
//! one Tauri command, `download_ml_model`; no tool, agent path or launch
//! code downloads anything (`tests/only_the_user_downloads.rs`). Tools
//! must never download from inside a call, since a model is hundreds of
//! megabytes, a tool's call should not wait on a third party, and the request
//! is the user's to make. The speech model it pins (`models.json`) is run by
//! the `transcribe` tool (#384), which finds it with `models::cached` and
//! never fetches it, as the `diarize` and `separate_stems` tools find theirs (#168, #385).

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions, TryLockError};
#[cfg(feature = "download")]
use std::io::Write;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
#[cfg(feature = "download")]
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::Mutex;
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::{Error, Result};

/// How many redirects one request follows.
#[cfg(feature = "download")]
const MAX_REDIRECTS: usize = 5;

/// How long the HTTP thread waits to establish a connection.
#[cfg(feature = "download")]
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// How long one `read` may block before the download counts as stalled.
///
/// This is not a limit on the whole download. In `reqwest::blocking` the
/// client timeout applies to each `Read::read` of the body (and to waiting
/// for the response headers), so a slow connection that keeps delivering
/// bytes is never cut off. That is only true when the body is streamed
/// through `Read`: `Response::bytes()` applies it to the whole body.
#[cfg(feature = "download")]
const STALL_TIMEOUT: Duration = Duration::from_secs(60);

/// Size of one read from the socket, and so of one channel message.
const CHUNK: usize = 64 * 1024;

/// Progress is reported once at least this many bytes have arrived since
/// the last report.
#[cfg(feature = "download")]
const REPORT_EVERY: u64 = 256 * 1024;

/// How often a waiting caller looks at [`FetchObserver::is_cancelled`].
const CANCEL_POLL: Duration = Duration::from_millis(50);

/// One file of a model artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelFile {
    /// Path under the artifact's directory: relative, `/`-separated,
    /// no `.` or `..` components.
    pub path: String,
    /// Where to download it from: `https://`, or `http://` for this
    /// machine only (`localhost`, `127.0.0.1`, `[::1]`).
    pub url: String,
    /// Expected SHA-256 of the whole file: 64 lowercase hex digits.
    pub sha256: String,
    /// Expected size in bytes.
    pub size: u64,
}

/// A named set of files that together make one model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelArtifact {
    /// Directory name under the store root: lowercase letters, digits,
    /// `.`, `_` and `-`, starting with a letter or digit, and not ending
    /// in `.lock` (that is the name of another artifact's lock file).
    pub id: String,
    pub files: Vec<ModelFile>,
}

/// A progress event from [`ModelStore::fetch`].
///
/// `bytes_done` counts verified-or-in-flight bytes across the whole
/// artifact, so it climbs to `bytes_total`. It only goes backwards when
/// a download has to start over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FetchProgress<'a> {
    pub artifact: &'a str,
    /// The file being worked on.
    pub file: &'a str,
    pub bytes_done: u64,
    pub bytes_total: u64,
}

/// Receives progress and can cancel a fetch. Both methods default to doing
/// nothing, and `()` is the observer that ignores everything.
pub trait FetchObserver {
    /// Called at the start of each file, whenever 256 KiB or more has
    /// arrived since the last call, and at the end of each file. The last
    /// call of a successful fetch has `bytes_done == bytes_total`.
    fn on_progress(&mut self, _progress: &FetchProgress<'_>) {}

    /// Polled after every chunk, and while waiting for the server. Return
    /// `true` to stop: the fetch ends with [`Error::Cancelled`] and keeps
    /// its partial file so a later fetch can resume.
    fn is_cancelled(&self) -> bool {
        false
    }
}

impl FetchObserver for () {}

/// What an artifact takes on disk, as [`ModelStore::on_disk`] counts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnDisk {
    /// Bytes of finished files plus the partial files of unfinished ones.
    pub bytes: u64,
    /// Every file is at its final name with its pinned size (not hashed).
    pub complete: bool,
}

/// An observer that has always been cancelled: with it, waiting for the
/// artifact lock becomes "take it if it is free".
struct AlreadyCancelled;

impl FetchObserver for AlreadyCancelled {
    fn is_cancelled(&self) -> bool {
        true
    }
}

/// The length of the regular file at `path`, or `None` when there is none
/// (nothing there, or something that is not a file).
fn regular_file_len(path: &Path) -> Result<Option<u64>> {
    match fs::metadata(path) {
        Ok(m) if m.is_file() => Ok(Some(m.len())),
        Ok(_) => Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// A directory of downloaded model artifacts.
#[derive(Debug, Clone)]
pub struct ModelStore {
    root: PathBuf,
}

impl ModelStore {
    /// A store rooted at `root`. Nothing is created until a fetch.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Where `artifact` lives: `<root>/<id>`. Validates the manifest, so a
    /// hostile id cannot name a directory outside the store.
    pub fn artifact_dir(&self, artifact: &ModelArtifact) -> Result<PathBuf> {
        validate(artifact)?;
        Ok(self.root.join(&artifact.id))
    }

    /// The artifact's directory if every file is there with its pinned
    /// size and SHA-256, otherwise `None`.
    ///
    /// Makes no network request and deletes nothing. It does read every
    /// file to hash it, which for a model is a fraction of a second per
    /// hundred megabytes, so do not call it per frame.
    pub fn cached(&self, artifact: &ModelArtifact) -> Result<Option<PathBuf>> {
        let dir = self.artifact_dir(artifact)?;
        for file in &artifact.files {
            if !is_verified(&dir.join(&file.path), file)? {
                return Ok(None);
            }
        }
        Ok(Some(dir))
    }

    /// What `artifact` takes on disk right now, without hashing anything.
    ///
    /// `bytes` counts each file at its final name with the pinned size, and
    /// the partial file of each one that is not there yet. `complete` says
    /// every file is at its final name with the pinned size, which is
    /// necessary for [`Self::cached`] to answer `Some` and cheap to find
    /// out; only `cached` reads the bytes.
    pub fn on_disk(&self, artifact: &ModelArtifact) -> Result<OnDisk> {
        let dir = self.artifact_dir(artifact)?;
        let mut usage = OnDisk {
            bytes: 0,
            complete: true,
        };
        for file in &artifact.files {
            let final_path = dir.join(&file.path);
            match regular_file_len(&final_path)? {
                Some(len) if len == file.size => usage.bytes += len,
                _ => {
                    usage.complete = false;
                    if let Some(len) = regular_file_len(&part_path(&final_path))? {
                        usage.bytes += len.min(file.size);
                    }
                }
            }
        }
        Ok(usage)
    }

    /// Delete `artifact`'s files: each one the manifest lists, its partial
    /// file, and then the folders that leaves empty, the artifact's own
    /// last. Anything else under the artifact's folder stays, and so does
    /// every other artifact; the lock file is left in place (see the module
    /// doc). Returns the bytes freed.
    ///
    /// Takes the artifact lock without waiting: [`Error::Busy`] when a
    /// fetch of it is running, in this process or another. A path where the
    /// manifest names a file but a folder is found is left alone. Nothing is
    /// created for an artifact that was never fetched.
    pub fn remove(&self, artifact: &ModelArtifact) -> Result<u64> {
        let dir = self.artifact_dir(artifact)?;
        if !dir.exists() {
            return Ok(0);
        }
        let _lock = lock_artifact(&self.root, &dir, &artifact.id, &AlreadyCancelled).map_err(
            |e| match e {
                Error::Cancelled => Error::Busy {
                    artifact: artifact.id.clone(),
                },
                other => other,
            },
        )?;

        let mut freed = 0u64;
        for file in &artifact.files {
            let final_path = dir.join(&file.path);
            for path in [part_path(&final_path), final_path] {
                match fs::symlink_metadata(&path) {
                    Ok(meta) if meta.is_file() => {
                        fs::remove_file(&path)?;
                        freed += meta.len();
                    }
                    Ok(meta) if meta.file_type().is_symlink() => fs::remove_file(&path)?,
                    // A folder where a file should be is not ours to delete.
                    Ok(_) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
            }
        }

        // Folders that held only these files, deepest first. `remove_dir`
        // refuses a folder with anything in it, which is the point.
        let mut folders = BTreeSet::new();
        for file in &artifact.files {
            let mut folder = dir.join(&file.path);
            while folder.pop() && folder.starts_with(&dir) {
                folders.insert(folder.clone());
                if folder == dir {
                    break;
                }
            }
        }
        for folder in folders.iter().rev() {
            let _ = fs::remove_dir(folder);
        }
        Ok(freed)
    }

    /// Make `artifact` exist under [`Self::artifact_dir`], downloading
    /// whatever is missing, partial or wrong, and return that directory.
    ///
    /// Blocks until done. Safe to call from inside a tokio runtime (see
    /// the module doc), but do not call it from a tool: it can run for
    /// minutes. Errors: [`Error::InvalidManifest`] (nothing touched),
    /// [`Error::Download`] (network or HTTP; a partial file is kept for
    /// resume), [`Error::Integrity`] (the server's bytes were wrong twice
    /// in a row), [`Error::Cancelled`], and [`Error::Io`] for the disk.
    #[cfg(feature = "download")]
    pub fn fetch(
        &self,
        artifact: &ModelArtifact,
        observer: &mut dyn FetchObserver,
    ) -> Result<PathBuf> {
        let dir = self.artifact_dir(artifact)?;
        let _lock = lock_artifact(&self.root, &dir, &artifact.id, observer)?;

        // `validate` has checked that the sizes add up without overflow.
        let total: u64 = artifact.files.iter().map(|f| f.size).sum();
        let mut done = 0u64;
        fs::create_dir_all(&dir)?;

        for file in &artifact.files {
            if observer.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let report = |observer: &mut dyn FetchObserver, bytes_done: u64| {
                observer.on_progress(&FetchProgress {
                    artifact: &artifact.id,
                    file: &file.path,
                    bytes_done,
                    bytes_total: total,
                });
            };
            report(observer, done);

            let final_path = dir.join(&file.path);
            if let Some(parent) = final_path.parent() {
                fs::create_dir_all(parent)?;
            }

            if final_path.exists() {
                if is_verified(&final_path, file)? {
                    // A finished file with a leftover partial is stale.
                    let _ = fs::remove_file(part_path(&final_path));
                    done += file.size;
                    report(observer, done);
                    continue;
                }
                tracing::warn!(
                    artifact = %artifact.id,
                    file = %file.path,
                    "cached model file has the wrong size or hash; fetching it again"
                );
                remove_existing(&final_path)?;
            }

            let ctx = FileJob {
                artifact: &artifact.id,
                file,
                final_path: &final_path,
                part: part_path(&final_path),
                base: done,
                total,
            };
            download_file(&ctx, observer)?;
            done += file.size;
            report(observer, done);
        }
        debug_assert_eq!(done, total);
        Ok(dir)
    }
}

/// Resolve `artifact` to a verified local directory, downloading it if
/// needed. [`ModelStore::fetch`] under the name callers asked for.
#[cfg(feature = "download")]
pub fn fetched_model_path(
    store: &ModelStore,
    artifact: &ModelArtifact,
    observer: &mut dyn FetchObserver,
) -> Result<PathBuf> {
    store.fetch(artifact, observer)
}

// ---------------------------------------------------------------------
// Manifest validation
// ---------------------------------------------------------------------

fn invalid<T>(reason: impl Into<String>) -> Result<T> {
    Err(Error::InvalidManifest(reason.into()))
}

fn validate(artifact: &ModelArtifact) -> Result<()> {
    let id = &artifact.id;
    let id_ok = id
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
        && !id.contains("..")
        // `<root>/x.lock` is the lock file of artifact `x`.
        && !id.ends_with(".lock");
    if !id_ok {
        return invalid(format!(
            "artifact id {id:?} must be lowercase letters, digits, '.', '_' or '-', start with a \
             letter or digit, and neither contain \"..\" nor end in \".lock\""
        ));
    }
    if artifact.files.is_empty() {
        return invalid(format!("artifact {id:?} has no files"));
    }

    let mut seen: Vec<String> = Vec::with_capacity(artifact.files.len());
    let mut total = 0u64;
    for file in &artifact.files {
        validate_path(&file.path)?;
        let url = match url::Url::parse(&file.url) {
            Ok(url) => url,
            Err(e) => {
                return invalid(format!(
                    "{:?}: url {:?} is not valid: {e}",
                    file.path, file.url
                ))
            }
        };
        if !is_allowed_url(&url) {
            return invalid(format!(
                "{:?}: url must be https (http is allowed for this machine only), got {:?}",
                file.path, file.url
            ));
        }
        let hex_ok = file.sha256.len() == 64
            && file
                .sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if !hex_ok {
            return invalid(format!(
                "{:?}: sha256 must be 64 lowercase hex digits",
                file.path
            ));
        }
        if file.size == 0 {
            return invalid(format!("{:?}: size must be greater than zero", file.path));
        }
        total = match total.checked_add(file.size) {
            Some(t) => t,
            None => return invalid("file sizes add up to more than a u64"),
        };

        // Compared case-insensitively: the store may sit on a filesystem
        // that treats `A` and `a` as one file.
        let key = file.path.to_ascii_lowercase();
        for other in &seen {
            if *other == key {
                return invalid(format!("{:?} is listed twice", file.path));
            }
            if other.starts_with(&format!("{key}/")) || key.starts_with(&format!("{other}/")) {
                return invalid(format!(
                    "{:?} is both a file and a directory holding another file",
                    file.path
                ));
            }
        }
        seen.push(key);
    }
    Ok(())
}

fn validate_path(path: &str) -> Result<()> {
    if path.is_empty() {
        return invalid("a file path is empty");
    }
    if path.contains('\\') || path.contains(':') || path.chars().any(char::is_control) {
        return invalid(format!(
            "file path {path:?} must use '/' separators and no ':' or control characters"
        ));
    }
    // `.part` is the suffix of the partial file, so a final name with it
    // would collide with another file's partial.
    if path.to_ascii_lowercase().ends_with(".part") {
        return invalid(format!("file path {path:?} must not end in \".part\""));
    }
    let p = Path::new(path);
    if p.is_absolute() || p.has_root() {
        return invalid(format!("file path {path:?} must be relative"));
    }
    // `Component::Normal` only: no `..`, `.`, root or drive prefix. An
    // empty segment ("a//b") or trailing slash is dropped by `components`
    // and would hide a mistake, so require the text to round-trip.
    let mut rebuilt = Vec::new();
    for c in p.components() {
        match c {
            Component::Normal(s) => rebuilt.push(s.to_string_lossy().into_owned()),
            _ => {
                return invalid(format!(
                    "file path {path:?} must not contain '.', '..' or a root"
                ))
            }
        }
    }
    if rebuilt.join("/") != path {
        return invalid(format!("file path {path:?} is not in canonical form"));
    }
    Ok(())
}

// ---------------------------------------------------------------------
// Locking
// ---------------------------------------------------------------------

/// The artifact directories being fetched right now by this process.
static IN_FLIGHT: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// Held for the length of a fetch of one artifact directory; dropping it
/// (also when the fetch panics) lets the next caller in.
struct Flight(PathBuf);

impl Drop for Flight {
    fn drop(&mut self) {
        IN_FLIGHT
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

/// What a fetch holds while it works on one artifact: the claim on its
/// directory in this process, and the OS lock on its lock file, which keeps
/// other processes out.
struct ArtifactLock {
    /// The lock file, open, with the lock held on it. Closing it releases
    /// the lock.
    file: File,
    /// Declared after `file`, so it is released after it: a caller in this
    /// process is let in only once the OS lock is free again.
    _flight: Flight,
}

impl Drop for ArtifactLock {
    fn drop(&mut self) {
        // Closing the file releases the lock as well. Asking first makes
        // the release immediate; on Windows the system may otherwise take
        // its time over a closed handle's lock.
        let _ = self.file.unlock();
    }
}

/// Wait until no other fetch of this artifact is running, in this process
/// or in another, then take it.
///
/// First the in-process claim on `dir`, then the OS lock on
/// `<root>/<id>.lock`, always in that order. Both waits poll rather than
/// block, so a caller waiting behind a long download can still be
/// cancelled.
fn lock_artifact(
    root: &Path,
    dir: &Path,
    id: &str,
    observer: &dyn FetchObserver,
) -> Result<ArtifactLock> {
    let flight = claim_in_process(dir, observer)?;

    fs::create_dir_all(root)?;
    let path = root.join(format!("{id}.lock"));
    let lock_error = |e: io::Error| {
        Error::Io(io::Error::new(
            e.kind(),
            format!("could not lock {}: {e}", path.display()),
        ))
    };
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(lock_error)?;
    loop {
        match file.try_lock() {
            Ok(()) => {
                return Ok(ArtifactLock {
                    file,
                    _flight: flight,
                })
            }
            Err(TryLockError::WouldBlock) => {
                if observer.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                std::thread::sleep(CANCEL_POLL);
            }
            Err(TryLockError::Error(e)) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(TryLockError::Error(e)) => return Err(lock_error(e)),
        }
    }
}

/// Wait until no other fetch of `dir` is running in this process, then
/// claim it.
fn claim_in_process(dir: &Path, observer: &dyn FetchObserver) -> Result<Flight> {
    loop {
        let claimed = IN_FLIGHT
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(dir.to_path_buf());
        if claimed {
            return Ok(Flight(dir.to_path_buf()));
        }
        if observer.is_cancelled() {
            return Err(Error::Cancelled);
        }
        std::thread::sleep(CANCEL_POLL);
    }
}

// ---------------------------------------------------------------------
// One file
// ---------------------------------------------------------------------

#[cfg(feature = "download")]
struct FileJob<'a> {
    artifact: &'a str,
    file: &'a ModelFile,
    final_path: &'a Path,
    part: PathBuf,
    /// Bytes of the artifact finished before this file.
    base: u64,
    total: u64,
}

fn part_path(final_path: &Path) -> PathBuf {
    // Appended to the whole file name. `with_extension` would replace an
    // existing one, so `model.onnx` and `model.bin` would share a partial.
    let mut name = final_path.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    final_path.with_file_name(name)
}

#[cfg(feature = "download")]
fn remove_existing(path: &Path) -> Result<()> {
    if path.is_dir() {
        fs::remove_dir_all(path)?;
    } else {
        fs::remove_file(path)?;
    }
    Ok(())
}

/// Whether `path` is a regular file with the pinned size and SHA-256.
fn is_verified(path: &Path, file: &ModelFile) -> Result<bool> {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    if !meta.is_file() || meta.len() != file.size {
        return Ok(false);
    }
    let mut hasher = Sha256::new();
    hash_file_into(path, &mut hasher)?;
    Ok(hex(&hasher.finalize()) == file.sha256)
}

fn hash_file_into(path: &Path, hasher: &mut Sha256) -> Result<()> {
    let mut f = File::open(path)?;
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        hasher.update(&buf[..n]);
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// Download one file to its `.part`, verify it, and rename it into place.
///
/// Resumes a partial file if there is one. If the bytes then fail
/// verification, it starts over from nothing, once.
#[cfg(feature = "download")]
fn download_file(job: &FileJob<'_>, observer: &mut dyn FetchObserver) -> Result<()> {
    match attempt(job, observer, true) {
        Err(Error::Integrity { file, reason }) => {
            tracing::warn!(
                file = %file,
                %reason,
                "downloaded model file failed verification; fetching it again from the start"
            );
            let _ = fs::remove_file(&job.part);
            match attempt(job, observer, false) {
                Err(e @ Error::Integrity { .. }) => {
                    let _ = fs::remove_file(&job.part);
                    Err(e)
                }
                other => other,
            }
        }
        other => other,
    }
}

#[cfg(feature = "download")]
fn integrity(job: &FileJob<'_>, reason: impl Into<String>) -> Error {
    Error::Integrity {
        file: job.file.path.clone(),
        reason: reason.into(),
    }
}

#[cfg(feature = "download")]
fn download_error(job: &FileJob<'_>, status: Option<u16>, reason: impl Into<String>) -> Error {
    Error::Download {
        url: job.file.url.clone(),
        status,
        reason: reason.into(),
    }
}

/// One pass at getting the file: pick the start offset, ask the server,
/// stream, verify, rename.
#[cfg(feature = "download")]
fn attempt(job: &FileJob<'_>, observer: &mut dyn FetchObserver, resume: bool) -> Result<()> {
    let size = job.file.size;

    let mut from = if resume {
        match fs::metadata(&job.part) {
            Ok(m) if m.is_file() => m.len(),
            Ok(_) => {
                remove_existing(&job.part)?;
                0
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
            Err(e) => return Err(e.into()),
        }
    } else {
        let _ = fs::remove_file(&job.part);
        0
    };
    if from > size {
        // Longer than the file can be, so it is not a prefix of it.
        let _ = fs::remove_file(&job.part);
        from = 0;
    }

    let mut hasher = Sha256::new();
    if from > 0 {
        hash_file_into(&job.part, &mut hasher)?;
    }
    if from == size {
        // The whole file is already here (a download that was cut off
        // between the last byte and the rename). No request needed.
        return finish(job, hasher);
    }

    let rx = spawn_worker(job.file.url.clone(), from).map_err(|e| {
        download_error(
            job,
            None,
            format!("could not start the download thread: {e}"),
        )
    })?;

    // The server's answer decides where we are.
    let (status, content_range) = match wait_for(&rx, observer)? {
        Msg::Head {
            status,
            content_range,
        } => (status, content_range),
        Msg::Fail(reason) => return Err(download_error(job, None, reason)),
        _ => {
            return Err(download_error(
                job,
                None,
                "download thread sent data before a status",
            ))
        }
    };
    let mut written = from;
    let mut out = match status {
        206 if from > 0 && range_starts_at(content_range.as_deref(), from) => {
            OpenOptions::new().append(true).open(&job.part)?
        }
        // A partial answer that does not start where we asked cannot be
        // appended. Start over, which the caller does for an Integrity.
        206 if from > 0 => {
            return Err(integrity(
                job,
                format!(
                    "the server answered a request from byte {from} with Content-Range {content_range:?}"
                ),
            ));
        }
        200 => {
            // Full body: either the first request, or a server that
            // ignored `Range`. Whatever we had is not a prefix to keep.
            written = 0;
            hasher = Sha256::new();
            File::create(&job.part)?
        }
        416 if from > 0 => {
            // The server says our offset is past its file. Start over.
            drop(rx);
            let _ = fs::remove_file(&job.part);
            return attempt(job, observer, false);
        }
        other => {
            let reason = reqwest::StatusCode::from_u16(other)
                .ok()
                .and_then(|s| s.canonical_reason())
                .unwrap_or("unexpected response");
            return Err(download_error(job, Some(other), reason));
        }
    };

    let mut since_report = 0u64;
    let report = |observer: &mut dyn FetchObserver, written: u64| {
        observer.on_progress(&FetchProgress {
            artifact: job.artifact,
            file: &job.file.path,
            bytes_done: job.base + written,
            bytes_total: job.total,
        });
    };
    report(observer, written);

    loop {
        match wait_for(&rx, observer)? {
            Msg::Chunk(bytes) => {
                if written + bytes.len() as u64 > size {
                    drop(out);
                    drop(rx);
                    let _ = fs::remove_file(&job.part);
                    return Err(integrity(
                        job,
                        format!("the server sent more than {size} bytes"),
                    ));
                }
                out.write_all(&bytes)?;
                hasher.update(&bytes);
                written += bytes.len() as u64;
                since_report += bytes.len() as u64;
                if since_report >= REPORT_EVERY {
                    since_report = 0;
                    report(observer, written);
                }
                if observer.is_cancelled() {
                    let _ = out.sync_all();
                    drop(out);
                    drop(rx);
                    return Err(Error::Cancelled);
                }
            }
            Msg::End => {
                if written < size {
                    let _ = out.sync_all();
                    return Err(download_error(
                        job,
                        None,
                        format!("connection closed after {written} of {size} bytes"),
                    ));
                }
                out.sync_all()?;
                // Windows will not rename a file that is still open.
                drop(out);
                return finish(job, hasher);
            }
            Msg::Fail(reason) => {
                let _ = out.sync_all();
                return Err(download_error(job, None, reason));
            }
            Msg::Head { .. } => {
                return Err(download_error(
                    job,
                    None,
                    "download thread sent a second status",
                ));
            }
        }
    }
}

/// Verify a complete `.part` and move it into place.
///
/// Two checks, because they answer different questions. The hash of the
/// bytes this process received says the server sent the right file. It says
/// nothing about what is in the `.part` now: a second process fetching the
/// same artifact (one that does not take the artifact lock) can have
/// truncated, extended or overwritten it, and renaming that would give a
/// corrupt file its final name while `fetch` reports success. So the file
/// that is about to be renamed is measured and hashed again, from disk.
///
/// That narrows the window rather than closing it: the file is not held
/// open across the rename (Windows will not rename an open file), so a
/// writer that ignores the lock could still get in between. The lock is
/// what keeps cooperating processes out; the next `cached` or `fetch`
/// hashes the final file again either way.
#[cfg(feature = "download")]
fn finish(job: &FileJob<'_>, hasher: Sha256) -> Result<()> {
    let got = hex(&hasher.finalize());
    if got != job.file.sha256 {
        return Err(integrity(
            job,
            format!("SHA-256 is {got}, expected {}", job.file.sha256),
        ));
    }
    verify_part_on_disk(job)?;
    fs::rename(&job.part, job.final_path)?;
    Ok(())
}

/// The `.part` as it is on disk: a regular file of the pinned size whose
/// SHA-256 is the pinned one. Anything else is an [`Error::Integrity`], so
/// the caller starts the file over.
#[cfg(feature = "download")]
fn verify_part_on_disk(job: &FileJob<'_>) -> Result<()> {
    let len = match fs::metadata(&job.part) {
        Ok(m) if m.is_file() => m.len(),
        Ok(_) => {
            return Err(integrity(
                job,
                "the partial file on disk is no longer a regular file",
            ))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(integrity(job, "the partial file on disk is gone"))
        }
        Err(e) => return Err(e.into()),
    };
    if len != job.file.size {
        return Err(integrity(
            job,
            format!(
                "the partial file on disk is {len} bytes, expected {}; something else wrote to it",
                job.file.size
            ),
        ));
    }
    let mut hasher = Sha256::new();
    hash_file_into(&job.part, &mut hasher)?;
    let got = hex(&hasher.finalize());
    if got != job.file.sha256 {
        return Err(integrity(
            job,
            format!(
                "the partial file on disk has SHA-256 {got}, expected {}; something else wrote to it",
                job.file.sha256
            ),
        ));
    }
    Ok(())
}

#[cfg(feature = "download")]
fn range_starts_at(content_range: Option<&str>, from: u64) -> bool {
    content_range.is_some_and(|v| v.trim().starts_with(&format!("bytes {from}-")))
}

// ---------------------------------------------------------------------
// The HTTP thread
// ---------------------------------------------------------------------

#[cfg(feature = "download")]
enum Msg {
    Head {
        status: u16,
        content_range: Option<String>,
    },
    Chunk(Vec<u8>),
    End,
    Fail(String),
}

/// Start the thread that makes the request, and return the channel its
/// answer arrives on.
///
/// The thread is detached on purpose. Joining it would make a cancel wait
/// for a stalled socket; instead the caller drops the receiver, the
/// thread's next `send` fails, and it exits on its own. It owns only
/// plain data.
#[cfg(feature = "download")]
fn spawn_worker(url: String, from: u64) -> io::Result<Receiver<Msg>> {
    let (tx, rx) = mpsc::sync_channel(4);
    std::thread::Builder::new()
        .name("model-download".into())
        .spawn(move || {
            if let Err(reason) = run_request(&url, from, &tx) {
                let _ = tx.send(Msg::Fail(reason));
            }
        })?;
    Ok(rx)
}

#[cfg(feature = "download")]
fn run_request(url: &str, from: u64, tx: &SyncSender<Msg>) -> std::result::Result<(), String> {
    // Built here, not by the caller: `reqwest::blocking::Client` panics
    // when created or dropped on a thread inside a tokio runtime.
    let mut builder = reqwest::blocking::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(STALL_TIMEOUT)
        // `validate` has already refused a plain-http manifest URL; this
        // keeps it true for the request itself, and for every hop of a
        // redirect chain that starts at a remote host.
        .https_only(!is_loopback(url))
        .redirect(redirect_policy())
        .user_agent(concat!("edytlab/", env!("CARGO_PKG_VERSION")));
    if is_loopback(url) {
        // Never send a request for this machine through a proxy.
        builder = builder.no_proxy();
    }
    let client = builder.build().map_err(|e| describe(&e))?;

    let mut request = client
        .get(url)
        // A model file is already compressed, and a byte range of a
        // compressed body is not a range of the file.
        .header(reqwest::header::ACCEPT_ENCODING, "identity");
    if from > 0 {
        request = request.header(reqwest::header::RANGE, format!("bytes={from}-"));
    }
    let mut response = request.send().map_err(|e| describe(&e))?;

    let status = response.status().as_u16();
    let content_range = response
        .headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    if tx
        .send(Msg::Head {
            status,
            content_range,
        })
        .is_err()
    {
        return Ok(());
    }
    if status != 200 && status != 206 {
        // The caller reports it; the body (an error page) is not wanted.
        return Ok(());
    }

    // Streamed through `Read`, never `.bytes()`: see STALL_TIMEOUT.
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = response.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            let _ = tx.send(Msg::End);
            return Ok(());
        }
        if tx.send(Msg::Chunk(buf[..n].to_vec())).is_err() {
            return Ok(());
        }
    }
}

#[cfg(feature = "download")]
fn is_loopback(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| is_loopback_host(&u))
}

/// Whether `url` names this machine: `localhost`, or a loopback address.
fn is_loopback_host(url: &url::Url) -> bool {
    match url.host_str() {
        Some("localhost") => true,
        // IPv6 hosts come back in brackets.
        Some(host) => host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback()),
        None => false,
    }
}

/// Whether a model file may be fetched from `url`: https, or plain http to
/// this machine (which is how the tests talk to a local server).
fn is_allowed_url(url: &url::Url) -> bool {
    url.scheme() == "https" || (url.scheme() == "http" && is_loopback_host(url))
}

/// Follow at most [`MAX_REDIRECTS`] redirects, each to a URL that passes
/// [`is_allowed_url`].
///
/// `https_only` on the client makes the same refusal when the request
/// starts at a remote host. This is also what stops a download that starts
/// on this machine, where http is allowed, being sent on to plain http
/// somewhere else.
#[cfg(feature = "download")]
fn redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        // `previous` holds every URL requested so far, the first included.
        if attempt.previous().len() > MAX_REDIRECTS {
            attempt.error(format!("stopped after {MAX_REDIRECTS} redirects"))
        } else if !is_allowed_url(attempt.url()) {
            let to = attempt.url().to_string();
            attempt.error(format!(
                "refusing to follow a redirect to {to}: model files are fetched over https only"
            ))
        } else {
            attempt.follow()
        }
    })
}

/// A `reqwest` error with its causes: the top-level message alone is
/// usually just "error sending request".
#[cfg(feature = "download")]
fn describe(err: &reqwest::Error) -> String {
    use std::error::Error as _;
    let mut out = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        let text = cause.to_string();
        if !out.contains(&text) {
            out.push_str(": ");
            out.push_str(&text);
        }
        source = cause.source();
    }
    out
}

/// Wait for the next message from the HTTP thread, looking at
/// cancellation while it does.
#[cfg(feature = "download")]
fn wait_for(rx: &Receiver<Msg>, observer: &dyn FetchObserver) -> Result<Msg> {
    loop {
        match rx.recv_timeout(CANCEL_POLL) {
            Ok(msg) => return Ok(msg),
            Err(RecvTimeoutError::Timeout) => {
                if observer.is_cancelled() {
                    return Err(Error::Cancelled);
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Ok(Msg::Fail("the download thread ended unexpectedly".into()));
            }
        }
    }
}
