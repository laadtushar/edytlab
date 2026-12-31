//! Session crate (Phase 1, M05).
//!
//! Provides the DAG data model for an edytlab session and a JSON-backed
//! content-addressable store. Phase 1 only exercises the linear subset
//! (`append` always parents to `head`); the branching primitives in
//! [`diff`] are Phase 2 stubs but live here so the on-disk schema is
//! forward-compatible from day one.

pub mod annotation;
pub mod audio_store;
pub mod diff;
pub mod live;
pub mod meta;
pub mod node;
pub mod relocate;
pub mod state;
pub mod store;
pub mod trail;

pub use annotation::{
    check_marker_time, check_region, Annotation, AnnotationEdit, AnnotationId, AnnotationKind,
    MAX_NAME_CHARS,
};
pub use audio_store::RENDER_GENERATION;
pub use diff::{
    diff as diff_nodes, diff_states, fork as fork_node, merge as merge_nodes,
    revert_to as revert_to_node, BusMeta, DiffOp, DiffTarget, EffectScope, SessionDiff,
};
pub use live::{FolderId, LiveStore, Opened, Registry};
pub use node::{NodeHeader, NodeId, NodeOp, SessionNode};
pub use state::{
    Bus, BusGraph, Clip, EffectInstance, EnvelopeFrames, EnvelopePoint, KeyMap, KeySegment, Send,
    SessionState, TempoMap, TempoSegment, Track, TrackId, Transcript, TranscriptSource,
    TranscriptWord,
};
pub use store::{Commit, Store, STORE_DIR};

/// Unified error type for the session crate.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),

    #[error("json (de)serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("tempfile persist error: {0}")]
    Persist(#[from] tempfile::PersistError),

    #[error("invalid hex in head file: {0}")]
    InvalidHeadHex(String),

    #[error("hex decode error: {0}")]
    HexDecode(String),

    #[error("node not found: {0}")]
    NodeNotFound(String),

    /// The state would not read back after it was written, almost always
    /// because a number in it is NaN or infinite (JSON has no such value,
    /// so it would be stored as `null`). Nothing was written.
    #[error(
        "the edit was refused because the project could not read it back: a value in it is \
         probably not a finite number ({0})"
    )]
    Unreadable(String),

    /// `merge(a, b)` failed because both branches modified at least one
    /// shared [`DiffTarget`] (e.g. both set `tracks[t].effects[e]`).
    /// `targets` lists every conflicting target as a debug string for
    /// human-readable diagnostics.
    #[error("merge conflict on {} target(s): [{}]", targets.len(), targets.join(", "))]
    MergeConflict { targets: Vec<String> },

    /// A staged store (see [`Store::stage`]) was asked to do something only
    /// the shared store may: rewrite history, move the head, or commit
    /// into the wrong place. The payload names what was asked.
    #[error("{0} is not allowed on a staged store")]
    Staged(&'static str),

    /// A store was asked to write that was opened to read
    /// ([`Store::open_read_only`]). The payload names what was asked.
    #[error("{0} is not allowed on a read-only store")]
    ReadOnly(&'static str),

    /// [`Store::open_private`] (or [`Store::open_shared`], when the holder is
    /// a private writer) found the folder already has a live store, and two
    /// writers on one project folder is what the registry exists to prevent.
    #[error(
        "the project folder {} is already open in this process; another writer on it would \
         overwrite its history",
        path.display()
    )]
    AlreadyOpen { path: std::path::PathBuf },

    /// Another process holds the project folder's cross-process lock (kept in
    /// the user's `edytlab/locks/` folder, named by the folder's identity): the
    /// window has the project open, or an `edytlab-mcp` server does, and two
    /// processes writing one folder would overwrite each other's head. The
    /// holder is named from the note it wrote beside the lock.
    #[error(
        "the project folder {} is open in {holder}; close it there first (a read-only view,          such as `edytlab-mcp --mode read`, can run beside it)",
        path.display()
    )]
    OpenElsewhere {
        path: std::path::PathBuf,
        holder: String,
    },

    /// The folder's lock file could not be locked (a file system without
    /// locks, such as some network shares). The project is refused rather
    /// than opened with no protection against a second writer.
    #[error("the project folder {} cannot be locked against a second writer: {reason}", path.display())]
    CannotLock {
        path: std::path::PathBuf,
        reason: String,
    },

    /// The path now names a different folder from the one a live store was
    /// opened on (the project was restored over itself, or trashed and made
    /// again), and that store is still held, so a new one would be a second
    /// writer on the new folder's path. See `crate::live`.
    #[error(
        "the project folder {} was replaced while it was open, and the old one is still in use \
         (the assistant may be working in it); wait for the assistant's turn to end, then open \
         the project again",
        path.display()
    )]
    FolderReplaced { path: std::path::PathBuf },

    /// [`Store::reread`] was given a folder other than the store's own.
    #[error("{} is not the folder this store is on", path.display())]
    OtherFolder { path: std::path::PathBuf },
}

pub type Result<T> = std::result::Result<T, Error>;
