//! ML pipeline (Phase 2, M17).
//!
//! Generic ONNX Runtime hosting plus a content-hashed inference cache.
//! Downstream ML crates (`ml-whisper`, `ml-demucs`, `audio-analysis`) all
//! share this single ORT setup so the workspace doesn't pull two ONNX
//! Runtime configurations and so the inference cache can deduplicate
//! across tools.
//!
//! ## Design
//!
//! - [`ModelRegistry`] keeps one [`SharedSession`] (`Arc<Mutex<ort::Session>>`;
//!   `ort`'s `run` needs `&mut`) per `model_id`.
//!   Loading the same model twice returns the same `Arc`. Registry
//!   creation does not touch the runtime; sessions are built lazily by
//!   [`ModelRegistry::load`].
//! - [`onnx_session::build`] is the shared entry point for constructing a
//!   session from a model file. It applies [`SessionOptions`] and checks the
//!   runtime before calling ONNX Runtime; the registry and Demucs use it.
//! - [`InferenceCache`] is an on-disk content-addressed store rooted at
//!   `<project>/.audiograph/inference-cache/`. Keys are blake3 hashes
//!   (callers fold the model file's hash into the key so cache entries
//!   are invalidated when the model changes — see
//!   [`ContentHash::from_bytes`]). Values are JSON-serialized via
//!   `serde_json` and atomically written via `tempfile::NamedTempFile::persist`.
//! - [`ExecProvider`] picks the ORT execution provider. CoreML on Mac,
//!   CUDA where the user opts in, CPU otherwise. Non-supported EPs fall
//!   back to CPU with a `tracing::warn!` rather than panicking, which
//!   keeps the dev sandbox (Linux, no GPU) building cleanly.
//! - [`ModelStore`] downloads a pinned [`ModelArtifact`] (URL, size and
//!   SHA-256 per file) into a local directory, resumably, and never
//!   gives a file its final name until it verifies; see the `download`
//!   module. [`models`] pins the speech model (`models.json`) and drives
//!   the store for the Settings row ([`ModelDownloads`]): the app
//!   downloads it only when the user presses Download, and the
//!   `transcribe` tool runs it from there when asked (#383, #384).
//!
//! ## Runtime requirements
//!
//! `ort` is configured with `load-dynamic`, so the process needs an ONNX
//! Runtime library to load: the file `ORT_DYLIB_PATH` names, then
//! `libonnxruntime.{so,dylib}` / `onnxruntime.dll` in the directory the app
//! registers for its installer's layout ([`runtime::set_bundle_dir`]:
//! `Contents/Frameworks` on macOS, Tauri's resource directory on Linux),
//! then next to the executable (where the Windows installer puts it).
//! The app finds the library there. Every release installer since v0.7.0
//! carries it; a build from source has none (#383).
//! [`runtime::info`] reports which file loaded and its version.
//!
//! Left alone, `ort` **panics** when it cannot load the library (and, with
//! no path given, searches the system for it by bare name); in 2.0.0-rc.12
//! it deadlocked instead. [`onnx_session::build`] checks through
//! [`runtime::ensure`] before calling ORT, returning a missing or unloadable
//! library as [`Error::MissingRuntime`] / [`Error::RuntimeLoad`], and, on a
//! macOS older than the runtime's minimum, as [`Error::RuntimeUnsupported`]
//! before the library is opened. Whisper keeps an earlier check before
//! inspecting its model folder. See the [`runtime`] module for why that
//! matters. Tests that build real sessions are `#[ignore]`d — see
//! `tests/cache_smoke.rs`.

use std::io;
use std::path::PathBuf;

mod cache;
mod download;
pub mod models;
pub mod onnx_session;
pub mod runtime;

pub use cache::{ContentHash, InferenceCache};

/// Whether the text of a failure says the computer ran out of memory.
///
/// Text is all there is: `ort::Error` is opaque, and each backend words it
/// its own way (ONNX Runtime's arena, C++ and MSVC `bad_alloc`, CUDA,
/// Windows). `OOM` counts only as a word of its own, so a path such as
/// `bloom/model.onnx` is not read as running out.
pub fn is_out_of_memory(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    [
        "out of memory",
        "failed to allocate memory",
        "memory allocation",
        "not enough memory",
        "bad_alloc",
        "bad allocation",
    ]
    .iter()
    .any(|said| lower.contains(said))
        || lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| word == "oom")
}
#[cfg(feature = "download")]
pub use download::fetched_model_path;
pub use download::{FetchObserver, FetchProgress, ModelArtifact, ModelFile, ModelStore, OnDisk};
pub use models::{Catalog, CatalogModel, ModelDownloads, ModelState, ModelStatus};
pub use onnx_session::{
    ExecProvider, GraphOptimizationLevel, ModelRegistry, SessionOptions, SharedSession,
};

/// Crate-wide error type. One enum, lives at the crate root so callers
/// only ever match against a single shape.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Filesystem error from cache I/O or model loading.
    #[error("io error: {0}")]
    Io(#[from] io::Error),

    /// ONNX Runtime error wrapped as a string. `ort::Error` is not
    /// `Clone`, and we want this enum to be cheaply convertible across
    /// thread boundaries; stringifying at the boundary is fine.
    #[error("onnxruntime error: {0}")]
    Ort(String),

    /// Inference-cache I/O / serialization issue distinct from a raw
    /// `io::Error` (e.g. atomic-rename or persist failure).
    #[error("inference cache: {0}")]
    Cache(String),

    /// JSON serialization or deserialization failure for cache values.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    /// No ONNX Runtime library exists at any of the places
    /// [`runtime::ensure`] looks. `searched` lists them all, so the
    /// message says where a copy would be picked up.
    ///
    /// Distinct from [`Error::Ort`] so callers can tell "this machine
    /// has no runtime" from "the runtime rejected the model".
    ///
    /// The message states the fact and offers no remedy, and the tools
    /// that show it do not forward it as it is (it lists paths): the
    /// `transcribe` tool says what the user does, which for a build from
    /// source is to point `ORT_DYLIB_PATH` at a copy of ONNX Runtime 1.23.2
    /// (docs/development-guide.md). The library is not a model: each tool that
    /// runs one still needs the user to have downloaded it (#385).
    #[error(
        "ONNX Runtime library not found; looked in: {}. The release installers include it (#383); a build from source does not",
        list_paths(.searched)
    )]
    MissingRuntime { searched: Vec<PathBuf> },

    /// A library file exists where [`runtime::ensure`] looked, but it
    /// could not be loaded: not an ONNX Runtime, the wrong architecture,
    /// or older than the version `ort` needs. An explicit path that
    /// fails is reported, never skipped in favour of another one.
    #[error("ONNX Runtime at {} could not be loaded: {reason}", .path.display())]
    RuntimeLoad { path: PathBuf, reason: String },

    /// A library file was found, but this macOS is older than the
    /// runtime's minimum, so it was not opened. dyld reports that only
    /// late, as a symbol error that happens to mention the minimum; the
    /// check is made before the file is opened (see "The macOS minimum" in
    /// the [`runtime`] module). `needs` is the manifest's `min_macos`
    /// (`13.4`) and `running` what `kern.osproductversion` reports.
    ///
    /// The message states the fact and offers no remedy, as
    /// [`Error::MissingRuntime`]'s does.
    #[error("ONNX Runtime needs macOS {needs} or newer; this Mac is running macOS {running}")]
    RuntimeUnsupported { needs: String, running: String },

    /// A model file could not be downloaded: the network failed, the
    /// connection closed early, or the server answered with an error
    /// status (`status`). Whatever had arrived is kept for a resume.
    #[error("downloading {url} failed{}: {reason}", http_status(.status))]
    Download {
        url: String,
        status: Option<u16>,
        reason: String,
    },

    /// A model file's bytes are not the ones its manifest pins: the
    /// wrong SHA-256, or more bytes than the pinned size. Nothing that
    /// fails this is ever given its final name.
    #[error("model file {file} failed verification: {reason}")]
    Integrity { file: String, reason: String },

    /// The fetch was cancelled through its
    /// [`FetchObserver`](crate::FetchObserver). A partial file is kept
    /// for a resume.
    #[error("model download cancelled")]
    Cancelled,

    /// A model manifest that is malformed, or that would write outside
    /// the model store. Reported before any file or network access.
    #[error("invalid model manifest: {0}")]
    InvalidManifest(String),

    /// A model id the catalog (`models.json`) does not list. The ids come
    /// from the window, so one that is not listed is refused before it is
    /// made into a path.
    #[error("unknown model {0:?}")]
    UnknownModel(String),

    /// The model is being downloaded (or removed) right now, here or in
    /// another edytlab process, so its files cannot be removed.
    #[error("model {artifact} is being downloaded right now; cancel the download first")]
    Busy { artifact: String },
}

/// " (HTTP 404)" for [`Error::Download`]'s message, or nothing.
fn http_status(status: &Option<u16>) -> String {
    status.map(|s| format!(" (HTTP {s})")).unwrap_or_default()
}

/// Comma-separated paths for [`Error::MissingRuntime`]'s message.
fn list_paths(paths: &[PathBuf]) -> String {
    if paths.is_empty() {
        return "nowhere (the executable's directory is unknown, and ORT_DYLIB_PATH is unset or \
                relative)"
            .to_string();
    }
    paths
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

impl From<ort::Error> for Error {
    fn from(value: ort::Error) -> Self {
        Error::Ort(value.to_string())
    }
}

/// Crate-local `Result` alias.
pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod out_of_memory_tests {
    use super::is_out_of_memory;

    #[test]
    fn the_runtimes_own_messages_are_out_of_memory_and_paths_are_not() {
        for said in [
            "Failed to allocate memory for requested buffer of size 268435456",
            "bad allocation",
            "std::bad_alloc",
            "CUDA out of memory",
            "memory allocation of 4 GB failed",
            "Not enough memory resources are available",
            "BFCArena: OOM",
        ] {
            assert!(is_out_of_memory(said), "{said}");
        }
        for said in [
            "Load model from /home/a/bloom/model.onnx failed",
            "the zoom node has no kernel",
            "invalid protobuf",
        ] {
            assert!(!is_out_of_memory(said), "{said}");
        }
    }
}
