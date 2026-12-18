//! The models the app can download, and the user-started download of them
//! (#383).
//!
//! [`Catalog`] is `models.json`: for each model its Hugging Face
//! repository and commit and, for every file, the URL, byte size and
//! SHA-256. [`ModelDownloads`] is what the Settings row drives: it tells
//! whether a model is on disk, starts a download on a thread of its own,
//! cancels it, and removes the model's files. The transfer itself is
//! [`ModelStore::fetch`], so everything `download.rs` promises holds: a
//! file only ever has its final name once its size and hash match, a
//! stopped download is resumed with a `Range` request, and nothing is
//! fetched over plain http.
//!
//! ## Who may download
//!
//! Only the user. [`ModelDownloads::start_download`] is called from one
//! place, the `download_ml_model` command, which the Settings row's
//! Download button invokes; `tests/only_the_user_downloads.rs` fails if a
//! tool, the agent loop or the launch code can reach it. Tools never
//! download: a model is about 139 MB, a tool runs holding the session and
//! engine locks, and the request goes to a third party.
//!
//! ## Threads and locks
//!
//! The download runs on its own `std::thread`. It takes none of the
//! caller's locks; the only locks here are the artifact lock `fetch` takes
//! (a file under the models folder) and one small `Mutex` over the table
//! of states. That one is held for a field or two, never across the
//! transfer or a call to the listener; `remove` is the exception, and
//! holds it across its few `unlink` calls on purpose, so that a start
//! cannot slip in between its check and its deletion. The listener is
//! called on whichever thread changed the state, so it must not block (the
//! app's emits an event).
//!
//! ## What a status means
//!
//! - [`ModelState::Downloading`]: a transfer is running in this process.
//! - [`ModelState::Failed`]: the last transfer ended with an error, kept
//!   in memory until the next start or remove. The partial file is kept
//!   too, for a retry to resume.
//! - [`ModelState::Ready`]: every file is at its final name with the
//!   pinned size and SHA-256 (read and hashed again, so a file that was
//!   replaced since is not "ready").
//! - [`ModelState::NotDownloaded`]: none of the above. `bytes` says how
//!   much of the model is on disk, so a cancelled download shows as one a
//!   click will resume.
//!
//! Nothing here runs a model. A model on disk is what the `transcribe` tool
//! reads (#384), found with [`cached`]; downloading it turns nothing on by
//! itself.

use std::collections::HashMap;
#[cfg(feature = "download")]
use std::panic::{catch_unwind, AssertUnwindSafe};

// The download thread's guard needs unwinding to catch anything (#908).
const _: () = assert!(
    cfg!(panic = "unwind"),
    "ml-pipeline relies on catch_unwind around the model download; build with panic = \"unwind\" (#908)"
);
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
#[cfg(feature = "download")]
use std::time::{Duration, Instant};

use serde::Deserialize;

#[cfg(feature = "download")]
use crate::download::{FetchObserver, FetchProgress};
use crate::download::{ModelArtifact, ModelFile, ModelStore};
use crate::{Error, Result};

/// `crates/ml-pipeline/models.json`, the one place the models are pinned.
const MANIFEST: &str = include_str!("../models.json");

/// The id of the speech model: what `ml_model_status` and the other model
/// commands are asked about, and the directory name under the models
/// folder.
pub const WHISPER_BASE_ID: &str = "whisper-base";

/// The id of the speaker model (#168 §2): the segmentation and the speaker
/// embedding networks `diarize` runs, pinned as one download.
pub const SPEAKER_DIARIZATION_ID: &str = "speaker-diarization";

/// The id of the stem model (#385): the htdemucs graph and its weights, which
/// `separate_stems` runs, pinned as one download. Named for the model, not
/// for the feature, as `whisper-base` is; the Settings row calls it the stem
/// model.
pub const HTDEMUCS_ID: &str = "htdemucs";

/// At most one progress report per this long, so a fast connection does
/// not turn every 256 KiB into an event for the window to draw.
#[cfg(feature = "download")]
const REPORT_EVERY: Duration = Duration::from_millis(100);

// ---------------------------------------------------------------------
// The catalog
// ---------------------------------------------------------------------

/// One model the app can download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogModel {
    /// `whisper-base`: the id the commands take and the folder name.
    pub id: String,
    /// What the window calls it.
    pub title: String,
    /// The Hugging Face repository, `owner/name`.
    pub repo: String,
    /// The commit of that repository the files are fetched at: 40 hex
    /// digits, never a branch.
    pub revision: String,
    /// SPDX id (or expression, `MIT AND CC-BY-4.0`) of the model the export was
    /// made from.
    pub license: String,
    /// The files, with their URLs, sizes and hashes.
    pub artifact: ModelArtifact,
    /// Where each file comes from, in the order of `artifact.files`.
    pub sources: Vec<FileSource>,
}

/// Where one file of a model is fetched from: its repository, the commit, the
/// file's path in that repository, and the licence of what it holds.
///
/// A model's files usually all come from the model's own repository, and
/// then every field is the model's. A model made of parts that have no
/// repository in common (the speaker model: a segmentation network from one
/// and an embedding network from another, #168) names the source of each file
/// in `models.json` (`repo`, `revision`, `source_path`, `license`), and the
/// file's `path` is only where it is kept under the model's folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSource {
    /// The file's `path` in the model's folder.
    pub path: String,
    /// The Hugging Face repository, `owner/name`.
    pub repo: String,
    /// The commit of that repository: 40 lowercase hex digits.
    pub revision: String,
    /// The file's path in the repository.
    pub source_path: String,
    /// SPDX id of what the file holds.
    pub license: String,
}

impl FileSource {
    /// The URL a file at this source is fetched from, which `models.json`
    /// must carry: the commit's `resolve` address, never a branch's.
    pub fn url(&self) -> String {
        format!(
            "https://huggingface.co/{}/resolve/{}/{}",
            self.repo, self.revision, self.source_path
        )
    }
}

impl CatalogModel {
    /// Bytes of all the files together.
    pub fn size(&self) -> u64 {
        self.artifact.files.iter().map(|f| f.size).sum()
    }

    /// Where the file kept at `path` comes from.
    pub fn source_of(&self, path: &str) -> Option<&FileSource> {
        self.sources.iter().find(|s| s.path == path)
    }
}

/// The models the app knows how to download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Catalog {
    models: Vec<CatalogModel>,
}

#[derive(Deserialize)]
struct RawCatalog {
    models: Vec<RawModel>,
}

#[derive(Deserialize)]
struct RawModel {
    id: String,
    title: String,
    repo: String,
    revision: String,
    license: String,
    files: Vec<RawFile>,
}

#[derive(Deserialize)]
struct RawFile {
    path: String,
    url: String,
    size: u64,
    sha256: String,
    /// The four below are for a file that does not come from the model's own
    /// repository or is kept under another name (see [`FileSource`]).
    #[serde(default)]
    repo: Option<String>,
    #[serde(default)]
    revision: Option<String>,
    #[serde(default)]
    source_path: Option<String>,
    #[serde(default)]
    license: Option<String>,
}

/// Whether `text` is a commit id: 40 lowercase hex digits.
fn is_commit(text: &str) -> bool {
    text.len() == 40
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Whether `path` is relative, uses `/`, and does not climb out of its root.
fn is_inside(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// Whether `text` is `owner/name` with nothing else in it.
fn is_repo(text: &str) -> bool {
    let mut parts = text.split('/');
    let part_ok = |p: Option<&str>| {
        p.is_some_and(|p| {
            !p.is_empty()
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        })
    };
    part_ok(parts.next()) && part_ok(parts.next()) && parts.next().is_none()
}

impl Catalog {
    /// The shipped `models.json`.
    pub fn built_in() -> &'static Catalog {
        static CATALOG: OnceLock<Catalog> = OnceLock::new();
        CATALOG.get_or_init(|| {
            Catalog::from_json(MANIFEST)
                .expect("models.json is a valid manifest (tests/model_manifest.rs checks it)")
        })
    }

    /// Parse and check a manifest. The same parser reads the shipped file
    /// and the ones the tests serve from a local server.
    ///
    /// Everything [`ModelStore`] checks before it touches a disk is
    /// checked here (ids and paths that cannot leave the store, https
    /// URLs, 64-digit hashes), and a revision must be a commit.
    pub fn from_json(text: &str) -> Result<Self> {
        let raw: RawCatalog = serde_json::from_str(text)
            .map_err(|e| Error::InvalidManifest(format!("not a model manifest: {e}")))?;
        let mut models: Vec<CatalogModel> = Vec::with_capacity(raw.models.len());
        for m in raw.models {
            if !is_commit(&m.revision) {
                return Err(Error::InvalidManifest(format!(
                    "{:?}: revision must be a commit (40 lowercase hex digits), got {:?}",
                    m.id, m.revision
                )));
            }
            let mut files = Vec::with_capacity(m.files.len());
            let mut sources = Vec::with_capacity(m.files.len());
            for f in m.files {
                let source = FileSource {
                    path: f.path.clone(),
                    repo: f.repo.unwrap_or_else(|| m.repo.clone()),
                    revision: f.revision.unwrap_or_else(|| m.revision.clone()),
                    source_path: f.source_path.unwrap_or_else(|| f.path.clone()),
                    license: f.license.unwrap_or_else(|| m.license.clone()),
                };
                let invalid = |what: &str, got: &str| {
                    Error::InvalidManifest(format!(
                        "{:?}: {:?}'s {what} is not valid: {got:?}",
                        m.id, f.path
                    ))
                };
                if !is_repo(&source.repo) {
                    return Err(invalid("repo (owner/name)", &source.repo));
                }
                if !is_commit(&source.revision) {
                    return Err(invalid(
                        "revision (a commit of 40 lowercase hex digits)",
                        &source.revision,
                    ));
                }
                if !is_inside(&source.source_path) {
                    return Err(invalid(
                        "source_path (a relative path inside the repo)",
                        &source.source_path,
                    ));
                }
                sources.push(source);
                files.push(ModelFile {
                    path: f.path,
                    url: f.url,
                    sha256: f.sha256,
                    size: f.size,
                });
            }
            let artifact = ModelArtifact {
                id: m.id.clone(),
                files,
            };
            // The store's own validation: id, paths, urls, digests, sizes.
            ModelStore::new(PathBuf::new()).artifact_dir(&artifact)?;
            if models.iter().any(|other| other.id == m.id) {
                return Err(Error::InvalidManifest(format!(
                    "{:?} is listed twice",
                    m.id
                )));
            }
            models.push(CatalogModel {
                id: m.id,
                title: m.title,
                repo: m.repo,
                revision: m.revision,
                license: m.license,
                artifact,
                sources,
            });
        }
        Ok(Catalog { models })
    }

    pub fn models(&self) -> &[CatalogModel] {
        &self.models
    }

    pub fn get(&self, id: &str) -> Option<&CatalogModel> {
        self.models.iter().find(|m| m.id == id)
    }
}

/// The speech model's files, as pinned in `models.json`: what transcription
/// reads (#384). The `transcribe` tool finds the model with
/// [`cached`]`(WHISPER_BASE_ID)` and, when it is `None`, says the model is not
/// downloaded; it never fetches it (`tests/only_the_user_downloads.rs`
/// keeps the downloader out of every crate but this one).
pub fn whisper_base() -> &'static ModelArtifact {
    &Catalog::built_in()
        .get(WHISPER_BASE_ID)
        .expect("models.json pins whisper-base (tests/model_manifest.rs checks it)")
        .artifact
}

/// The speaker model's files, as pinned in `models.json`: what `diarize` reads
/// (#168 §2). Found with [`cached`]`(SPEAKER_DIARIZATION_ID)`, never fetched
/// by the tool.
pub fn speaker_diarization() -> &'static ModelArtifact {
    &Catalog::built_in()
        .get(SPEAKER_DIARIZATION_ID)
        .expect("models.json pins speaker-diarization (tests/model_manifest.rs checks it)")
        .artifact
}

/// The stem model's files, as pinned in `models.json`: what `separate_stems`
/// reads (#385). Found with [`cached`]`(HTDEMUCS_ID)`, never fetched by the
/// tool.
pub fn htdemucs() -> &'static ModelArtifact {
    &Catalog::built_in()
        .get(HTDEMUCS_ID)
        .expect("models.json pins htdemucs (tests/model_manifest.rs checks it)")
        .artifact
}

/// Where the models folder is, registered once at launch by the app
/// ([`set_models_dir`]) so that code that only *reads* a model can find it
/// without being able to download one.
static MODELS_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Register the models folder (`<app local data>/models`), once. Returns
/// `false` if one was registered already, and keeps the first. Reads no
/// disk and makes no request.
pub fn set_models_dir(dir: PathBuf) -> bool {
    MODELS_DIR.set(dir).is_ok()
}

/// The directory of model `id` if every one of its files is on disk with
/// the pinned size and SHA-256, otherwise `None`: the read-only way for a
/// tool to find a model (#384). It never downloads anything and creates or
/// deletes nothing. It reads and hashes the files, a fraction of a second
/// for the 139 MB speech model, so do not call it per frame.
///
/// `None` also when no models folder was registered ([`set_models_dir`]),
/// when `id` is not in the catalog, and when the folder cannot be read.
pub fn cached(id: &str) -> Option<PathBuf> {
    let dir = MODELS_DIR.get()?;
    let catalog = Catalog::built_in();
    if let Some(found) = remembered(catalog, id) {
        return Some(found);
    }
    let found = cached_in(dir, catalog, id)?;
    remember(catalog, id, &found);
    Some(found)
}

/// The verified answers [`cached`] has given this process: for each model, the
/// folder and what each file looked like (size and modified time) when its
/// SHA-256 was last checked.
///
/// Hashing the speech model's 139 MB took 0.7 to 0.9 s on a release build
/// (6 to 7 s on a debug one), and a tool asks on every call, twice when an
/// edit made mid-run sends it round again. A file that is the size it was and
/// was last modified when it was, is taken to be the file that was verified;
/// anything else is hashed again. Only [`cached`] remembers: the Settings row's
/// status is a check and always reads the files.
static VERIFIED: Mutex<Vec<(String, PathBuf, Vec<FileStamp>)>> = Mutex::new(Vec::new());

/// A file's size and modified time.
type FileStamp = (u64, std::time::SystemTime);

fn stamps_of(catalog: &Catalog, id: &str, folder: &std::path::Path) -> Option<Vec<FileStamp>> {
    let model = catalog.get(id)?;
    model
        .artifact
        .files
        .iter()
        .map(|f| {
            let meta = std::fs::metadata(folder.join(&f.path)).ok()?;
            Some((meta.len(), meta.modified().ok()?))
        })
        .collect()
}

fn remembered(catalog: &Catalog, id: &str) -> Option<PathBuf> {
    let held = VERIFIED.lock().unwrap_or_else(|e| e.into_inner());
    let (_, folder, stamps) = held.iter().find(|(held_id, _, _)| held_id == id)?;
    (stamps_of(catalog, id, folder).as_ref() == Some(stamps)).then(|| folder.clone())
}

fn remember(catalog: &Catalog, id: &str, folder: &std::path::Path) {
    let Some(stamps) = stamps_of(catalog, id, folder) else {
        return;
    };
    let mut held = VERIFIED.lock().unwrap_or_else(|e| e.into_inner());
    held.retain(|(held_id, _, _)| held_id != id);
    held.push((id.to_string(), folder.to_path_buf(), stamps));
}

fn cached_in(dir: &std::path::Path, catalog: &Catalog, id: &str) -> Option<PathBuf> {
    let model = catalog.get(id)?;
    match ModelStore::new(dir).cached(&model.artifact) {
        Ok(found) => found,
        Err(e) => {
            tracing::warn!(model = %id, error = %e, "could not read the models folder");
            None
        }
    }
}

// ---------------------------------------------------------------------
// Status
// ---------------------------------------------------------------------

/// Where a model is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelState {
    /// Not (completely) on disk, and nothing is downloading it.
    NotDownloaded,
    /// A transfer is running. `received` counts bytes of all the model's
    /// files, climbing to `total`.
    Downloading { received: u64, total: u64 },
    /// Every file is on disk and verified.
    Ready,
    /// The last transfer ended in an error.
    Failed { reason: String },
}

/// A model's state, and how much of it is on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelStatus {
    pub model: String,
    pub state: ModelState,
    /// Bytes of this model on disk now: all of it when ready, the partial
    /// files' when a download was cancelled or failed, the bytes received
    /// while downloading.
    pub bytes: u64,
    /// Bytes of the whole model, as pinned.
    pub size: u64,
}

// ---------------------------------------------------------------------
// The manager
// ---------------------------------------------------------------------

type Listener = Box<dyn Fn(&ModelStatus) + Send + Sync>;

// `Running` and `Failed` are set only by a download (the `download` feature).
#[cfg_attr(not(feature = "download"), allow(dead_code))]
enum Phase {
    /// No transfer in this process: the disk says where the model is.
    Idle,
    Running {
        received: u64,
        total: u64,
    },
    Failed(String),
}

struct Slot {
    phase: Phase,
    /// Set by [`ModelDownloads::cancel`]; the running transfer polls it.
    cancel: Arc<AtomicBool>,
}

struct Inner {
    store: ModelStore,
    catalog: Catalog,
    listener: Listener,
    slots: Mutex<HashMap<String, Slot>>,
}

/// Starts, watches, cancels and removes the downloads of a [`Catalog`]'s
/// models, under one models folder. Cheap to clone; clones share state.
#[derive(Clone)]
pub struct ModelDownloads {
    inner: Arc<Inner>,
}

impl Inner {
    fn model(&self, id: &str) -> Result<&CatalogModel> {
        self.catalog
            .get(id)
            .ok_or_else(|| Error::UnknownModel(id.to_string()))
    }

    fn slots(&self) -> std::sync::MutexGuard<'_, HashMap<String, Slot>> {
        self.slots.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn notify(&self, status: &ModelStatus) {
        (self.listener)(status);
    }

    fn status_of(&self, model: &CatalogModel, state: ModelState, bytes: u64) -> ModelStatus {
        ModelStatus {
            model: model.id.clone(),
            state,
            bytes,
            size: model.size(),
        }
    }

    /// Bytes on disk, or 0 if the folder cannot be read (a status is
    /// still worth showing).
    fn bytes_on_disk(&self, model: &CatalogModel) -> u64 {
        self.store
            .on_disk(&model.artifact)
            .map(|d| d.bytes)
            .unwrap_or(0)
    }

    /// The status for what the disk says, with no transfer running.
    fn status_from_disk(&self, model: &CatalogModel) -> Result<ModelStatus> {
        let usage = self.store.on_disk(&model.artifact)?;
        // Hashing reads the files, so it is only done when all of them are
        // there at their pinned sizes.
        if usage.complete && self.store.cached(&model.artifact)?.is_some() {
            return Ok(self.status_of(model, ModelState::Ready, model.size()));
        }
        Ok(self.status_of(model, ModelState::NotDownloaded, usage.bytes))
    }

    fn status(&self, model: &CatalogModel) -> Result<ModelStatus> {
        enum Seen {
            Running(u64, u64),
            Failed(String),
            Idle,
        }
        let seen = match self.slots().get(&model.id).map(|s| &s.phase) {
            Some(Phase::Running { received, total }) => Seen::Running(*received, *total),
            Some(Phase::Failed(reason)) => Seen::Failed(reason.clone()),
            Some(Phase::Idle) | None => Seen::Idle,
        };
        match seen {
            Seen::Running(received, total) => {
                Ok(self.status_of(model, ModelState::Downloading { received, total }, received))
            }
            Seen::Failed(reason) => {
                let bytes = self.bytes_on_disk(model);
                Ok(self.status_of(model, ModelState::Failed { reason }, bytes))
            }
            Seen::Idle => self.status_from_disk(model),
        }
    }

    /// The worker's last act: record how the transfer ended, then tell the
    /// listener.
    #[cfg(feature = "download")]
    fn finish(&self, model: &CatalogModel, result: std::thread::Result<Result<PathBuf>>) {
        let (phase, status) = match result {
            Ok(Ok(_)) => (
                Phase::Idle,
                self.status_of(model, ModelState::Ready, model.size()),
            ),
            Ok(Err(Error::Cancelled)) => (
                Phase::Idle,
                self.status_of(model, ModelState::NotDownloaded, self.bytes_on_disk(model)),
            ),
            Ok(Err(e)) => {
                let reason = e.to_string();
                tracing::warn!(model = %model.id, %reason, "model download failed");
                (
                    Phase::Failed(reason.clone()),
                    self.status_of(
                        model,
                        ModelState::Failed { reason },
                        self.bytes_on_disk(model),
                    ),
                )
            }
            // The transfer panicked (see the `catch_unwind` in
            // `start_download`); release builds unwind too (#908).
            Err(_) => {
                let reason = "the download stopped unexpectedly".to_string();
                tracing::error!(model = %model.id, "the model download thread panicked");
                (
                    Phase::Failed(reason.clone()),
                    self.status_of(
                        model,
                        ModelState::Failed { reason },
                        self.bytes_on_disk(model),
                    ),
                )
            }
        };
        if let Some(slot) = self.slots().get_mut(&model.id) {
            slot.phase = phase;
        }
        self.notify(&status);
    }
}

/// What [`ModelStore::fetch`] reports to: it writes the state table and
/// tells the listener, and stops when the user cancelled.
#[cfg(feature = "download")]
struct Reporter {
    inner: Arc<Inner>,
    model: CatalogModel,
    cancel: Arc<AtomicBool>,
    last_report: Option<Instant>,
}

#[cfg(feature = "download")]
impl FetchObserver for Reporter {
    fn on_progress(&mut self, p: &FetchProgress<'_>) {
        let (received, total) = (p.bytes_done, p.bytes_total);
        {
            let mut slots = self.inner.slots();
            if let Some(slot) = slots.get_mut(&self.model.id) {
                if matches!(slot.phase, Phase::Running { .. }) {
                    slot.phase = Phase::Running { received, total };
                }
            }
        }
        let due = self
            .last_report
            .is_none_or(|at| at.elapsed() >= REPORT_EVERY)
            || received >= total;
        if due {
            self.last_report = Some(Instant::now());
            let status = self.inner.status_of(
                &self.model,
                ModelState::Downloading { received, total },
                received,
            );
            self.inner.notify(&status);
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}

impl ModelDownloads {
    /// Downloads of `catalog`'s models into `<root>/<model id>/`.
    ///
    /// `on_change` hears every change of state: the start, progress (at
    /// most every 100 ms), and each way a transfer ends. It runs on the
    /// thread that made the change and must not block.
    pub fn new(
        root: impl Into<PathBuf>,
        catalog: Catalog,
        on_change: impl Fn(&ModelStatus) + Send + Sync + 'static,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                store: ModelStore::new(root),
                catalog,
                listener: Box::new(on_change),
                slots: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// The catalog this manager serves.
    pub fn catalog(&self) -> &Catalog {
        &self.inner.catalog
    }

    /// The directory of `id` if all its files are on disk and verified, as
    /// the free function [`cached`] answers for the registered folder. Reads
    /// and hashes the files; no request, nothing created.
    pub fn cached(&self, id: &str) -> Result<Option<PathBuf>> {
        let model = self.inner.model(id)?;
        self.inner.store.cached(&model.artifact)
    }

    /// Where `id` is. Reads the disk, and hashes the files when they are
    /// all there, so a caller on an async runtime should run it on the
    /// blocking pool. Makes no request and creates nothing.
    pub fn status(&self, id: &str) -> Result<ModelStatus> {
        let model = self.inner.model(id)?;
        self.inner.status(model)
    }

    /// Begin downloading `id` on a thread of its own and return at once
    /// with the state it started in. A download already running is left
    /// alone (the answer is its state). A partial file from an earlier
    /// attempt is resumed; a complete model is verified, not fetched.
    ///
    /// **Called from one place, the `download_ml_model` command**, which
    /// the user's click reaches; see the module doc.
    #[cfg(feature = "download")]
    pub fn start_download(&self, id: &str) -> Result<ModelStatus> {
        let model = self.inner.model(id)?.clone();
        let total = model.size();
        let cancel = {
            let mut slots = self.inner.slots();
            let slot = slots.entry(model.id.clone()).or_insert_with(|| Slot {
                phase: Phase::Idle,
                cancel: Arc::new(AtomicBool::new(false)),
            });
            if let Phase::Running { received, total } = slot.phase {
                let status = self.inner.status_of(
                    &model,
                    ModelState::Downloading { received, total },
                    received,
                );
                return Ok(status);
            }
            slot.cancel = Arc::new(AtomicBool::new(false));
            slot.phase = Phase::Running { received: 0, total };
            Arc::clone(&slot.cancel)
        };

        let started =
            self.inner
                .status_of(&model, ModelState::Downloading { received: 0, total }, 0);
        self.inner.notify(&started);

        let inner = Arc::clone(&self.inner);
        let worker_model = model.clone();
        let spawned = std::thread::Builder::new()
            .name("model-download-worker".into())
            .spawn(move || {
                let mut reporter = Reporter {
                    inner: Arc::clone(&inner),
                    model: worker_model.clone(),
                    cancel,
                    last_report: None,
                };
                // A panic in the transfer is caught and shown as a failure,
                // in a shipped build too: the release profile unwinds
                // (#908), which this crate checks at compile time.
                let result = catch_unwind(AssertUnwindSafe(|| {
                    inner.store.fetch(&worker_model.artifact, &mut reporter)
                }));
                inner.finish(&worker_model, result);
            });
        if let Err(e) = spawned {
            let reason = format!("could not start the download thread: {e}");
            let status = self.inner.status_of(
                &model,
                ModelState::Failed {
                    reason: reason.clone(),
                },
                self.inner.bytes_on_disk(&model),
            );
            if let Some(slot) = self.inner.slots().get_mut(&model.id) {
                slot.phase = Phase::Failed(reason);
            }
            self.inner.notify(&status);
            return Ok(status);
        }
        Ok(started)
    }

    /// Ask a running download to stop. It stops at its next chunk and keeps
    /// its partial file; the listener is told when it has. Does nothing when
    /// nothing is running. Answers with the state at the time of the call.
    pub fn cancel(&self, id: &str) -> Result<ModelStatus> {
        let model = self.inner.model(id)?;
        if let Some(slot) = self.inner.slots().get(&model.id) {
            if matches!(slot.phase, Phase::Running { .. }) {
                slot.cancel.store(true, Ordering::SeqCst);
            }
        }
        self.inner.status(model)
    }

    /// Delete `id`'s files from the models folder: the files the manifest
    /// lists, their partial files, and the folders that leave empty.
    /// Anything else in the folder stays, and so does every other model.
    ///
    /// Refused ([`Error::Busy`]) while a download of it runs here or in
    /// another process; cancel it first. Clears a recorded failure.
    pub fn remove(&self, id: &str) -> Result<ModelStatus> {
        let model = self.inner.model(id)?;
        {
            // Held across the deletion, so a start cannot begin between the
            // check and the unlink. The deletion is a few `unlink` calls.
            let mut slots = self.inner.slots();
            if let Some(slot) = slots.get(&model.id) {
                if matches!(slot.phase, Phase::Running { .. }) {
                    return Err(Error::Busy {
                        artifact: model.id.clone(),
                    });
                }
            }
            self.inner.store.remove(&model.artifact)?;
            if let Some(slot) = slots.get_mut(&model.id) {
                slot.phase = Phase::Idle;
            }
        }
        let status = self.inner.status_of(model, ModelState::NotDownloaded, 0);
        self.inner.notify(&status);
        Ok(status)
    }
}

impl std::fmt::Debug for ModelDownloads {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModelDownloads")
            .field("root", &self.inner.store.root())
            .field("models", &self.inner.catalog.models().len())
            .finish()
    }
}

#[cfg(test)]
mod verified_tests {
    //! What [`cached`] remembers of a model it has verified.
    use super::*;

    fn catalog(id: &str) -> Catalog {
        Catalog::from_json(&format!(
            r#"{{ "models": [ {{
                "id": "{id}", "title": "x", "repo": "a/b",
                "revision": "0123456789abcdef0123456789abcdef01234567", "license": "MIT",
                "files": [
                  {{ "path": "a.onnx", "url": "https://example.com/a", "size": 3,
                     "sha256": "0000000000000000000000000000000000000000000000000000000000000000" }},
                  {{ "path": "sub/b.json", "url": "https://example.com/b", "size": 2,
                     "sha256": "1111111111111111111111111111111111111111111111111111111111111111" }}
                ] }} ] }}"#
        ))
        .expect("test catalog")
    }

    fn folder_with(a: &[u8], b: &[u8]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("a.onnx"), a).unwrap();
        std::fs::write(dir.path().join("sub/b.json"), b).unwrap();
        dir
    }

    #[test]
    fn a_verified_folder_is_remembered_until_a_file_changes() {
        let catalog = catalog("remember-me");
        let dir = folder_with(b"abc", b"de");
        assert_eq!(remembered(&catalog, "remember-me"), None, "nothing yet");

        remember(&catalog, "remember-me", dir.path());
        assert_eq!(
            remembered(&catalog, "remember-me").as_deref(),
            Some(dir.path())
        );

        // A file that has the size it had and was modified when it was is the
        // file that was verified. A different size is not.
        std::fs::write(dir.path().join("a.onnx"), b"abcd").unwrap();
        assert_eq!(remembered(&catalog, "remember-me"), None);

        // Verified again, remembered again; then a file that goes is not.
        remember(&catalog, "remember-me", dir.path());
        assert!(remembered(&catalog, "remember-me").is_some());
        std::fs::remove_file(dir.path().join("sub/b.json")).unwrap();
        assert_eq!(remembered(&catalog, "remember-me"), None);
    }

    #[test]
    fn a_new_modified_time_is_hashed_again() {
        let catalog = catalog("touched");
        let dir = folder_with(b"abc", b"de");
        remember(&catalog, "touched", dir.path());
        let file = std::fs::File::options()
            .write(true)
            .open(dir.path().join("a.onnx"))
            .unwrap();
        file.set_modified(std::time::SystemTime::now() + Duration::from_secs(60))
            .unwrap();
        assert_eq!(remembered(&catalog, "touched"), None);
    }

    #[test]
    fn a_model_is_remembered_by_its_id_and_a_missing_folder_remembers_nothing() {
        let catalog = catalog("by-id");
        let dir = folder_with(b"abc", b"de");
        remember(&catalog, "by-id", dir.path());
        assert_eq!(remembered(&catalog, "someone-else"), None);
        let gone = tempfile::tempdir().unwrap().path().join("gone");
        remember(&catalog, "by-id", &gone);
        assert!(
            remembered(&catalog, "by-id").is_some(),
            "nothing was forgotten for a folder that could not be read"
        );
    }
}

#[cfg(test)]
mod source_tests {
    //! Where each file of a model comes from (#168 §2).
    use super::*;

    const REV_A: &str = "0123456789abcdef0123456789abcdef01234567";
    const REV_B: &str = "fedcba9876543210fedcba9876543210fedcba98";
    const ZEROS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

    fn catalog(files: &str) -> Result<Catalog> {
        Catalog::from_json(&format!(
            r#"{{ "models": [ {{
                "id": "two-repos", "title": "x", "repo": "a/b",
                "revision": "{REV_A}", "license": "MIT AND CC-BY-4.0",
                "files": [ {files} ] }} ] }}"#
        ))
    }

    #[test]
    fn a_file_without_a_source_comes_from_the_models_repository_at_its_own_path() {
        let c = catalog(&format!(
            r#"{{ "path": "a.onnx", "url": "https://example.com/a", "size": 3, "sha256": "{ZEROS}" }}"#
        ))
        .unwrap();
        let m = c.get("two-repos").unwrap();
        let s = m.source_of("a.onnx").expect("a source for every file");
        assert_eq!(s.repo, "a/b");
        assert_eq!(s.revision, REV_A);
        assert_eq!(s.source_path, "a.onnx");
        assert_eq!(s.license, "MIT AND CC-BY-4.0");
    }

    #[test]
    fn a_file_may_name_its_own_repository_commit_path_and_licence() {
        let c = catalog(&format!(
            r#"{{ "path": "seg/model.onnx", "repo": "c/d", "revision": "{REV_B}",
                  "source_path": "onnx/model.onnx", "license": "MIT",
                  "url": "https://example.com/a", "size": 3, "sha256": "{ZEROS}" }}"#
        ))
        .unwrap();
        let s = c
            .get("two-repos")
            .unwrap()
            .source_of("seg/model.onnx")
            .unwrap();
        assert_eq!(
            (s.repo.as_str(), s.revision.as_str(), s.source_path.as_str()),
            ("c/d", REV_B, "onnx/model.onnx")
        );
        assert_eq!(s.license, "MIT");
        assert!(c.get("two-repos").unwrap().source_of("nope").is_none());
    }

    #[test]
    fn a_files_own_revision_must_be_a_commit_and_its_source_path_must_stay_inside_the_repo() {
        for (field, value) in [
            ("revision", "main"),
            ("revision", "0123456789ABCDEF0123456789abcdef01234567"),
            ("source_path", "../x"),
            ("source_path", "/x"),
            ("source_path", "a\\\\b"),
            ("repo", "no-owner"),
        ] {
            let files = format!(
                r#"{{ "path": "a.onnx", "{field}": "{value}", "url": "https://example.com/a",
                      "size": 3, "sha256": "{ZEROS}" }}"#
            );
            assert!(
                matches!(catalog(&files), Err(Error::InvalidManifest(_))),
                "{field} = {value:?} must be refused"
            );
        }
    }
}
