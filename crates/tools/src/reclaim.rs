//! Reclaiming derived audio, safely (#98).
//!
//! Every destructive edit writes a content-addressed WAV and nothing
//! ever deleted one. A five-minute stereo track is roughly 55 MB per
//! edit, so fifty edits is about 2.7 GB of files nobody will open
//! again, and a long project grows until the disk does.
//!
//! ## Why the obvious sweep frees nothing
//!
//! Mark-and-sweep over the DAG recovers zero bytes, because undo means
//! *every node is reachable by design*. That is the entire point of the
//! graph. Reachability is the wrong question here.
//!
//! ## The question that does work
//!
//! Not "is this file reachable?" but **"if I delete this, can I get it
//! back?"**
//!
//! The CAS name is a hash of the post-edit samples (with their rate and
//! channel count) and the edits are deterministic, so a file whose whole
//! ancestor chain records a reproducible op can be regenerated
//! byte-identically from its parent.
//! That property does not hold in most caches, and it is what makes a
//! cap safe rather than lossy: sweeping such a file costs a re-render
//! on undo and nothing else.
//!
//! ## The rules
//!
//! 0. **Nothing is deleted while a tool runs off the lock** (#421). Such a
//!    tool writes its output before the node that names it is committed,
//!    so for that stretch the output is an orphan, and rule 3 would take
//!    it. The audio it is reading may also stop being the head's if the
//!    user edits meanwhile. Every delete here goes through the audio store's
//!    `AudioDeleter` (`session::Store::audio_deleter`, #719), which is handed
//!    out only while `Store::staged_in_flight` is zero, read under the
//!    store's lock where it cannot change for runs staged from that store,
//!    and asked again at each delete: [`apply_sweep`] and [`sweep_orphans`]
//!    do nothing without one, and [`apply_compaction`] refuses, and changes
//!    nothing. Save As holds
//!    a staged handle too, writing nothing, while it copies the project's
//!    audio with no lock held, so that nothing the copied nodes name is
//!    deleted under the copy (#571), and so does the copy of a project's
//!    audio into it from the project it was copied from, as it opens
//!    ([`crate::repair`], #612). The count is the project's, shared by
//!    every `Store` opened on the directory in this process, so a sweep
//!    through a freshly opened handle (a project opened again, the
//!    reclaimer's reader) sees a run staged from another. The sweep runs
//!    again every minute, so this defers it; it does not lose it.
//!
//!    And only a file the store owns is deleted: a regular file directly in
//!    its `derived/` (`AudioStore::owns`), never one a node names from
//!    anywhere else (#589).
//! 1. **Never touch a file the current head names.** Whatever the
//!    policy, the session you are looking at keeps working.
//! 2. **Never touch a file no op can rebuild.** A node written before
//!    provenance existed, or one whose chain has a non-reproducible
//!    link (an ML model's weights are not part of the session), records
//!    no way back. Absent provenance reads as "not rebuildable", which
//!    is the safe direction.
//! 3. **Orphans go first.** A file in `derived/` that *no* node names
//!    is unreachable for good: node states are immutable and
//!    content-addressed, so nothing can come to reference it later. It
//!    is the one category that is pure garbage rather than a cache,
//!    and it is freed before anything regenerable is touched. Audacity
//!    reaches the same conclusion from the other direction — its
//!    project check finds orphaned block files and offers to remove
//!    them.
//! 4. **Then oldest first.** Least-recently-used by mtime among the
//!    rebuildable, because the edit you undid five minutes ago is the
//!    one you are most likely to want back.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use session::audio_store::{AudioDeleter, AudioFolder, OwnedFile};

/// How much derived audio a project keeps before the history sweep runs:
/// 2 GiB, about 36 five-minute stereo edits of undo history kept on disk,
/// with anything older rebuilt when the user goes back to it (#98).
pub const DEFAULT_DERIVED_CAP_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// What a sweep did, in the terms the caller has to be able to report.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SweepReport {
    pub removed_files: usize,
    pub freed_bytes: u64,
    /// Bytes still in `derived/` afterwards.
    pub remaining_bytes: u64,
    /// Orphans freed — in `derived/` and named by no node at all.
    /// Counted separately because this is the only category that is
    /// genuinely gone rather than regenerable.
    pub removed_orphans: usize,
    /// Files that were over the cap but could not be touched, because
    /// the head names them or nothing records how to rebuild them.
    pub kept_unrebuildable: usize,
    /// Files whose history says they can be rebuilt, kept because a
    /// replay did not actually rebuild them (#356). Anything counted here
    /// is a gap between what provenance records and what replay does.
    pub kept_unverified: usize,
    /// Flattened lane copies (`track-<hash>.wav`) of clip lists only
    /// history holds. A cache: `list_tracks` writes one again from its
    /// clips' sources whenever the timeline shows that clip list.
    pub removed_lane_copies: usize,
    /// A writer's staging files (`.cas-*.wav.part`) left in `clipboard/` or
    /// `generated/` by a writer killed mid-write, a day old or more, removed
    /// by the orphan sweep (`AudioDeleter::remove_stale_put_leftovers`). Not
    /// in `removed_files` or the byte counts, which are `derived/`'s.
    pub removed_stale_staging: usize,
}

fn key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Paths the current head needs — never swept, under any policy: the
/// audio its clips name, and the flattened lane copies the timeline is
/// showing for its tracks.
///
/// `None` when there is a head that cannot be read. Then nothing is
/// known to be safe, and the caller must not sweep at all.
fn head_refs(store: &session::Store) -> Option<BTreeSet<PathBuf>> {
    let mut out = BTreeSet::new();
    let Some(head) = store.head() else {
        return Some(out);
    };
    let node = store.get(head).ok()?;
    out.extend(all_refs(std::slice::from_ref(&node)));
    out.extend(lane_copies(
        store.project_dir(),
        std::slice::from_ref(&node),
    ));
    Some(out)
}

/// The flattened lane copy (`track-<hash>.wav`) of every non-empty clip
/// list these nodes hold.
///
/// No node names these files — they are a cache keyed by a track's clip
/// list — so a sweep that asked only which files nodes name would take
/// every one for an orphan, including the one the timeline is showing.
pub(crate) fn lane_copies(project_dir: &Path, nodes: &[session::SessionNode]) -> BTreeSet<PathBuf> {
    let mut out = BTreeSet::new();
    for node in nodes {
        for track in &node.state.tracks {
            if !track.clips.is_empty() {
                out.insert(key(&crate::flattened_track_path(project_dir, &track.clips)));
            }
        }
    }
    out
}

/// Paths named by any node at all.
///
/// The complement of this within `derived/` is orphans: unreachable for
/// good, since node states are immutable and content-addressed.
fn all_refs(nodes: &[session::SessionNode]) -> BTreeSet<PathBuf> {
    let mut out = BTreeSet::new();
    for node in nodes {
        for track in &node.state.tracks {
            for clip in &track.clips {
                out.insert(key(&clip.source_path));
            }
        }
    }
    out
}

/// Paths a replay could put back.
///
/// A rebuild replays one step on its parent's audio (`rederive`), so a
/// file is rebuildable when the node that *introduced* it — named it while
/// its parent did not — records a reproducible step. What came before that
/// step does not matter: its parent's audio is on disk, or was removed
/// only once it could come back the same way, or it records no way back
/// and is never removed. So an edit made after an ML step, whose weights a
/// replay cannot carry, rebuilds from that step's audio (#377).
///
/// A node that merely passes its parent's file along — a gain change, a
/// rename — vouches for nothing: replaying it writes no audio.
///
/// This is the sweep's pre-filter. The proof is the replay in `Verifier`.
pub fn rebuildable_paths(nodes: &[session::SessionNode]) -> BTreeSet<PathBuf> {
    let by_id: HashMap<_, _> = nodes.iter().map(|n| (n.id, n)).collect();
    let mut out = BTreeSet::new();

    for node in nodes {
        if !node.op.as_ref().is_some_and(|op| op.reproducible) {
            continue;
        }
        let inherited = node
            .parent
            .and_then(|p| by_id.get(&p))
            .map(|parent| all_refs(std::slice::from_ref(*parent)))
            .unwrap_or_default();
        for track in &node.state.tracks {
            for clip in &track.clips {
                let k = key(&clip.source_path);
                if !inherited.contains(&k) {
                    out.insert(k);
                }
            }
        }
    }
    out
}

/// Bring `derived/` under `cap_bytes`, deleting only what can be put
/// back: [`plan_sweep`], then [`apply_sweep`] on the same store.
///
/// Returns without touching anything when already under the cap, so
/// calling this often is cheap.
///
/// A file that older history names is deleted only once a replay has
/// rebuilt it (the `Verifier` below). Provenance alone said five kinds of
/// history could be rebuilt when they could not (#356); a sweep that
/// trusted it deleted audio for good. Every path that reads a node's
/// audio or moves the head to it rebuilds what this removed first
/// ([`crate::rederive::materialize`]), so a swept node still plays,
/// renders and exports.
pub fn sweep(store: &session::Store, cap_bytes: u64) -> std::io::Result<SweepReport> {
    let plan = plan_sweep(store, cap_bytes)?;
    apply_sweep(store, &plan)
}

/// What a sweep would delete, decided without deleting anything.
///
/// Deciding is the slow half — verifying history takes replays — and it
/// only reads. Deleting is quick, and is the half that has to agree with
/// the store as it is at that moment. Split, an app can plan on a store
/// handle of its own while edits go on, and apply under the lock its
/// edits take ([`apply_sweep`]), so no edit waits on a replay.
#[derive(Debug, Clone, Default)]
pub struct SweepPlan {
    project_dir: PathBuf,
    cap_bytes: u64,
    /// In the order to delete them.
    candidates: Vec<(PathBuf, Kind)>,
    kept_unrebuildable: usize,
    kept_unverified: usize,
}

impl SweepPlan {
    /// Nothing to delete: under the cap, or nothing over it may go.
    pub fn is_empty(&self) -> bool {
        self.candidates.is_empty()
    }

    /// The project this plan was made for.
    pub fn project_dir(&self) -> &Path {
        &self.project_dir
    }
}

/// Why a file may go, which decides what must still hold when it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Named by no node, and no lane copy of any clip list.
    Orphan,
    /// A lane copy of a clip list only history holds.
    LaneCopy,
    /// Named only by history, and a replay has rebuilt it.
    History,
}

/// Decide what to delete to bring `derived/` under `cap_bytes`, deleting
/// nothing. Orphans first, then lane copies of history's clip lists, then
/// history's audio a replay has rebuilt; oldest first within each.
pub fn plan_sweep(store: &session::Store, cap_bytes: u64) -> std::io::Result<SweepPlan> {
    let mut plan = SweepPlan {
        project_dir: store.project_dir().to_path_buf(),
        cap_bytes,
        ..Default::default()
    };
    // Under the cap costs one directory listing, and nothing else: this
    // runs every minute an app is open.
    let mut files = store.audio_store().files(AudioFolder::Derived)?;
    let total = total_bytes(&files);
    if total <= cap_bytes {
        return Ok(plan);
    }

    // What names what is the whole basis for deleting anything. A store
    // whose nodes cannot all be read names nothing, and sweeping it would
    // take every file for an orphan — so it is left alone.
    let Ok(nodes) = store.list_nodes() else {
        return Ok(plan);
    };
    let Some(protected) = head_refs(store) else {
        return Ok(plan);
    };
    let referenced = all_refs(&nodes);
    let lanes = lane_copies(store.project_dir(), &nodes);
    let rebuildable = rebuildable_paths(&nodes);
    // Which nodes name each file, to replay one when the file's turn
    // comes.
    let mut naming: HashMap<PathBuf, Vec<session::NodeId>> = HashMap::new();
    for node in &nodes {
        for track in &node.state.tracks {
            for clip in &track.clips {
                naming
                    .entry(key(&clip.source_path))
                    .or_default()
                    .push(node.id);
            }
        }
    }
    let mut verifier = Verifier::default();

    // Pure garbage goes before anything somebody might want, and a lane
    // copy — rebuilt from its sources in one pass — before audio that
    // takes a replay to rebuild.
    let kind_of = |k: &PathBuf| {
        if referenced.contains(k) {
            Kind::History
        } else if lanes.contains(k) {
            Kind::LaneCopy
        } else {
            Kind::Orphan
        }
    };
    let rank = |kind: Kind| match kind {
        Kind::Orphan => 0,
        Kind::LaneCopy => 1,
        Kind::History => 2,
    };
    files.sort_by_key(|f| (rank(kind_of(&key(f.path()))), f.modified()));

    let mut remaining = total;
    for file in files {
        if remaining <= cap_bytes {
            break;
        }
        let k = key(file.path());
        if protected.contains(&k) {
            continue;
        }
        let kind = kind_of(&k);
        if kind == Kind::History {
            if !rebuildable.contains(&k) {
                // A node names it but nothing records how to make it
                // again. Deleting this is the one thing that would lose
                // work, so it stays however far over the cap the
                // directory is — and it is counted, because a sweep that
                // cannot reach its target should say why rather than
                // look ineffective.
                plan.kept_unrebuildable += 1;
                continue;
            }
            if !verifier.rebuilds(store, file.name(), naming.get(&k).map(Vec::as_slice)) {
                // The record says it can come back; a replay says
                // otherwise. The replay is what `materialize` will run,
                // so it is the one to believe (#356).
                plan.kept_unverified += 1;
                continue;
            }
        }
        remaining -= file.bytes();
        plan.candidates.push((file.path().to_path_buf(), kind));
    }
    Ok(plan)
}

/// Delete what `plan` chose, as far as the store still agrees.
///
/// Run under the lock the store's edits take, so nothing changes while it
/// runs. Between planning and now the store may have: moved its head onto
/// a planned file, or come to name a file that was an orphan (an edit
/// whose output matched one byte for byte). Each file is checked against
/// the store as it is now, and one the head needs, or that has stopped
/// being what the plan took it for, stays. A plan for another project
/// deletes nothing.
pub fn apply_sweep(store: &session::Store, plan: &SweepPlan) -> std::io::Result<SweepReport> {
    let mut report = SweepReport {
        kept_unrebuildable: plan.kept_unrebuildable,
        kept_unverified: plan.kept_unverified,
        ..Default::default()
    };
    // Not while a tool is running without the lock (rule 0): the output it
    // has written so far is named by no node, and this would take it for
    // an orphan. The next check, a minute on, plans again.
    let Some(deleter) = store.audio_deleter() else {
        return Ok(report);
    };
    if key(store.project_dir()) != key(&plan.project_dir) {
        return Ok(report);
    }
    let files = deleter.audio().files(AudioFolder::Derived)?;
    if files.is_empty() {
        return Ok(report);
    }
    let total = total_bytes(&files);
    report.remaining_bytes = total;
    if plan.candidates.is_empty() || total <= plan.cap_bytes {
        return Ok(report);
    }

    let Ok(nodes) = store.list_nodes() else {
        return Ok(report);
    };
    let Some(protected) = head_refs(store) else {
        return Ok(report);
    };
    let referenced = all_refs(&nodes);
    let lanes = lane_copies(store.project_dir(), &nodes);

    for (path, kind) in &plan.candidates {
        if report.remaining_bytes <= plan.cap_bytes {
            break;
        }
        let k = key(path);
        if protected.contains(&k) {
            continue;
        }
        let still = match kind {
            Kind::Orphan => !referenced.contains(&k) && !lanes.contains(&k),
            // A clip naming it now would make it audio a replay has not
            // verified.
            Kind::LaneCopy => !referenced.contains(&k),
            // Verified by a replay; what names it since cannot change that.
            Kind::History => true,
        };
        if !still {
            continue;
        }
        let Some(file) = owned_derived(&deleter, path) else {
            continue;
        };
        if deleter.remove(&file) {
            report.removed_files += 1;
            match kind {
                Kind::Orphan => report.removed_orphans += 1,
                Kind::LaneCopy => report.removed_lane_copies += 1,
                Kind::History => {}
            }
            report.freed_bytes += file.bytes();
            report.remaining_bytes = report.remaining_bytes.saturating_sub(file.bytes());
        }
    }
    Ok(report)
}

/// The size of `files` together.
fn total_bytes(files: &[OwnedFile]) -> u64 {
    files.iter().map(OwnedFile::bytes).sum()
}

/// `path` as a file the store owns in `derived/`, the one folder the sweeps
/// and compaction delete from; `None` for anything else, including a file
/// the store owns in another of its folders.
fn owned_derived(deleter: &AudioDeleter<'_>, path: &Path) -> Option<OwnedFile> {
    deleter
        .audio()
        .owns(path)
        .filter(|f| f.folder() == AudioFolder::Derived)
}

/// Proof, before a delete, that a file can be put back (#356).
///
/// Provenance says a chain can be replayed; five kinds of history proved
/// that claim wrong — after compaction, after a paste, with a range taken
/// from the chat message, after `apply_diff`, and once the original source
/// has moved. Each looked rebuildable and was not. Rather than chase every
/// such gap in the record, the sweep asks the replay itself: it runs the
/// node's own step on its parent's audio in a scratch project — exactly
/// the step a rebuild runs (`rederive`) — and a file is verified only if
/// the replay wrote a file of the same name in `derived/`: the same bytes,
/// since names are content hashes. Every file the sweep asks about is in
/// `derived/` (it lists that folder), so a name is all it compares. A node written before #620 records the name its
/// samples had without their rate and channel count, so the name a replay
/// would have given the file then counts as well (`rederive`).
///
/// Each node is replayed at most once, and each replay is one step, so a
/// sweep costs about one edit's work per file it verifies. That is why
/// this runs only when the directory is over its cap.
#[derive(Default)]
struct Verifier {
    /// Names of `derived/` files a replay has rebuilt.
    verified: BTreeSet<OsString>,
    replayed: HashSet<session::NodeId>,
}

impl Verifier {
    /// Whether a replay of one of `nodes` rebuilds the `derived/` file
    /// called `name`.
    fn rebuilds(
        &mut self,
        store: &session::Store,
        name: &OsStr,
        nodes: Option<&[session::NodeId]>,
    ) -> bool {
        for &id in nodes.unwrap_or_default() {
            if self.verified.contains(name) {
                break;
            }
            if !self.replayed.insert(id) {
                continue;
            }
            if let Ok(replay) = crate::rederive::replay(store, id) {
                // The names it wrote and, for a node written before #620,
                // the names its samples had then: either is a file the
                // replay rebuilds, and a rebuild writes it under the one
                // that is recorded (`rederive`).
                self.verified.extend(replay.names().cloned());
            }
        }
        self.verified.contains(name)
    }
}

/// Remove every file in `derived/` that no node names — and nothing else.
///
/// The one reclamation that is safe without a replay: node states are
/// immutable and content-addressed, so a file no node names now can never
/// come to be named later. They come from edits that failed after writing
/// their output, from compaction, and from flattened track copies of clip
/// lists that no node has any more.
///
/// Flattened copies (`track-<hash>.wav`) are named by no node directly —
/// they are a cache keyed by a track's clip list — so every node's clip
/// lists count as naming theirs. Otherwise every flattened copy would be
/// taken for an orphan, including the one the timeline is showing.
///
/// What a node names is what the store reads back. In a copy of a project
/// (Save As, or a folder copied by hand) the node files name the
/// original's files, and the store reads them as the copy's own files of
/// the same names (`session::relocate`), so the copy's audio is named, and
/// kept, while the original is still there (#612). The same goes for every
/// sweep here and for compaction, which list nodes through the store too.
///
/// Not the history sweep. [`sweep`] also removes audio only older nodes
/// name, once a replay has rebuilt it; review of #98 proved that record
/// alone was not enough for five kinds of history (after
/// `compact_session`, after a paste, a range taken from the chat message,
/// `apply_diff`, and a moved source file), which is why [`sweep`] now
/// verifies each file by replaying it before deleting it.
///
/// It also removes a writer's staging files (`.cas-*.wav.part`) left in
/// `clipboard/` and `generated/` once they are a day old
/// ([`SweepReport::removed_stale_staging`]); those in `derived/` are orphans
/// like any other file no node names.
pub fn sweep_orphans(store: &session::Store) -> std::io::Result<SweepReport> {
    // Rule 0: not while a tool runs without the lock.
    let Some(deleter) = store.audio_deleter() else {
        return Ok(SweepReport::default());
    };
    let stale = remove_stale_staging(&deleter);
    let files = deleter.audio().files(AudioFolder::Derived)?;
    let report = if files.is_empty() {
        SweepReport::default()
    } else {
        // A store whose nodes could not be read names nothing, and sweeping
        // it would empty the directory.
        match store.list_nodes() {
            Ok(nodes) => remove_unnamed(store, &deleter, files, &nodes),
            Err(_) => SweepReport::default(),
        }
    };
    Ok(SweepReport {
        removed_stale_staging: stale,
        ..report
    })
}

/// [`sweep_orphans`] for the nodes the caller has listed from `store`,
/// under the same lock: opening a project lists them once, for this and
/// for planning the repair of a copy (`crate::repair`). A caller whose
/// listing failed does not call this: a store whose nodes could not be
/// read names nothing, and sweeping it would empty the directory.
pub fn sweep_orphans_listed(
    store: &session::Store,
    nodes: &[session::SessionNode],
) -> std::io::Result<SweepReport> {
    // Rule 0: not while a tool runs without the lock.
    let Some(deleter) = store.audio_deleter() else {
        return Ok(SweepReport::default());
    };
    let stale = remove_stale_staging(&deleter);
    let files = deleter.audio().files(AudioFolder::Derived)?;
    Ok(SweepReport {
        removed_stale_staging: stale,
        ..remove_unnamed(store, &deleter, files, nodes)
    })
}

/// The orphan sweep's removal of a writer's day-old staging files in
/// `clipboard/` and `generated/` (#719 stage 4): a writer there may hold no
/// staged handle (a punch-in's take, `store_clipboard_blob`), so a file is
/// taken for a killed writer's only by its age, and the delete still asks
/// that nothing is staged and that the file is the store's.
fn remove_stale_staging(deleter: &AudioDeleter<'_>) -> usize {
    deleter.remove_stale_put_leftovers(std::time::SystemTime::now())
}

/// Remove the `files` of `derived/` that none of `nodes` names, nor any of
/// their clip lists' lane copies.
fn remove_unnamed(
    store: &session::Store,
    deleter: &AudioDeleter<'_>,
    files: Vec<OwnedFile>,
    nodes: &[session::SessionNode],
) -> SweepReport {
    let mut report = SweepReport::default();
    if files.is_empty() {
        return report;
    }
    // Only a store that really has no history may have everything in
    // `derived/` counted as unnamed — and a head with no nodes behind it is
    // not that.
    if nodes.is_empty() && store.head().is_some() {
        return report;
    }
    let mut named = all_refs(nodes);
    named.extend(lane_copies(store.project_dir(), nodes));

    for file in files {
        if !named.contains(&key(file.path())) && deleter.remove(&file) {
            report.removed_files += 1;
            report.removed_orphans += 1;
            report.freed_bytes += file.bytes();
        } else {
            report.remaining_bytes += file.bytes();
        }
    }
    report
}

// =============================================================================
// Compaction — trading history for disk, deliberately (#98 option b)
// =============================================================================

/// What a compaction would remove, computed before anything is touched
/// so the tool can describe it and then do exactly that.
#[derive(Debug, Clone, Default)]
pub struct CompactionPlan {
    /// Nodes to delete, in an order safe to apply: never a node that
    /// something still kept parents off.
    pub nodes: Vec<session::NodeId>,
    /// The oldest node that survives on the head's chain. Its parent
    /// link is cut when the plan is applied, so the kept history ends
    /// cleanly instead of pointing at something deleted.
    pub new_root: Option<session::NodeId>,
    /// Files only those nodes reference *that the project owns* — inside
    /// its `.audiograph/derived/` — and their total size. A file the
    /// pruned nodes name from anywhere else (the user's own recording
    /// that `load` referenced in place, a clipboard blob, a cached
    /// preview) is not here: it was never the project's to delete (#589).
    /// This is exactly what [`apply_compaction`] removes.
    pub files: Vec<PathBuf>,
    pub bytes: u64,
    pub total_nodes: usize,
}

/// What a compaction actually did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompactionReport {
    pub removed_nodes: usize,
    pub removed_files: usize,
    pub freed_bytes: u64,
    /// Files in the plan that were left alone: files that are not this
    /// project's in `derived/` (#589), which a plan from [`plan_compaction`]
    /// never lists, so for such a plan this is nonzero only when a handle on
    /// the project was staged between the removal of the nodes and the
    /// removal of their audio (from another `Store` on the folder). Then
    /// every file of the plan still there is kept and counted here, and the
    /// orphan sweep takes them later, since no node names them any more.
    pub kept_files: usize,
}

/// The head's chain, newest first.
fn chain_from(store: &session::Store, head: session::NodeId) -> Vec<session::NodeId> {
    let mut out = Vec::new();
    let mut cursor = Some(head);
    while let Some(id) = cursor {
        let Ok(node) = store.get(id) else { break };
        out.push(id);
        cursor = node.parent;
    }
    out
}

/// Work out what a compaction would remove.
///
/// Two things go: the tail of the head's chain beyond `keep_last`, and
/// anything not on the chain at all — branches forked away from and
/// never returned to.
///
/// The tail is kept *contiguous*. Removing a node from the middle of
/// the chain would strand everything below it, because a walk from the
/// head follows parent links and stops at the first gap. So the cut is
/// always "everything older than the Nth", never a set of individually
/// chosen nodes.
///
/// **Only the project's own files are listed** (#589): those inside its
/// `.audiograph/derived/`. A pruned node can name audio that lives
/// anywhere — the user's recording, which `load` references in place —
/// and none of that is touched, however sure it is that no kept node
/// wants it.
pub fn plan_compaction(
    store: &session::Store,
    head: session::NodeId,
    keep_last: usize,
) -> Result<CompactionPlan, String> {
    let all = store
        .list_nodes()
        .map_err(|e| format!("failed to list nodes: {e}"))?;
    let chain = chain_from(store, head);
    let chain_set: HashSet<_> = chain.iter().copied().collect();

    let mut doomed: Vec<session::NodeId> = Vec::new();
    let mut new_root = None;
    // The tail of the chain, oldest first so removal never orphans a
    // node that is still kept.
    if chain.len() > keep_last {
        doomed.extend(chain[keep_last..].iter().rev().copied());
        // The last one kept becomes a root; without this its parent
        // link dangles and walking back reads as a corrupt store.
        new_root = chain.get(keep_last - 1).copied();
    }
    // Everything off the chain entirely.
    for node in &all {
        if !chain_set.contains(&node.id) {
            doomed.push(node.id);
        }
    }

    let doomed_set: HashSet<_> = doomed.iter().copied().collect();
    let (files, bytes) = reclaimable_files(store, &all, &doomed_set);

    Ok(CompactionPlan {
        nodes: doomed,
        new_root,
        files,
        bytes,
        total_nodes: all.len(),
    })
}

/// The project's own files only `doomed` nodes name, with their total
/// size: what removing those nodes lets a compaction delete.
fn reclaimable_files(
    store: &session::Store,
    all: &[session::SessionNode],
    doomed_set: &HashSet<session::NodeId>,
) -> (Vec<PathBuf>, u64) {
    // Which files survive: named by any node that is *not* being
    // removed. A file is only reclaimable when nothing kept wants it.
    let mut kept_refs: BTreeSet<PathBuf> = BTreeSet::new();
    let mut doomed_refs: BTreeSet<PathBuf> = BTreeSet::new();
    for node in all {
        let target = if doomed_set.contains(&node.id) {
            &mut doomed_refs
        } else {
            &mut kept_refs
        };
        for track in &node.state.tracks {
            for clip in &track.clips {
                target.insert(key(&clip.source_path));
            }
        }
    }

    // A node can name any file: `load` references the user's own WAV where
    // it lies, a paste names a clipboard blob, a render a cached preview.
    // Only a file the store owns in `derived/` is listed (`AudioStore::owns`:
    // a regular file directly in the folder, so `derived/../../take.wav` is
    // not). The paths here are already resolved (`key`), so a node that names
    // a link in `derived/` lists the link's target if that is a regular file
    // in `derived/`, as before #719; that is safe, because the kept nodes'
    // paths are resolved the same way, so a target a kept node names through
    // a link or directly is in `kept_refs`, and a link out of `derived/`
    // resolves out of it.
    let audio = store.audio_store();
    let mut files = Vec::new();
    let mut bytes = 0u64;
    for path in doomed_refs.difference(&kept_refs) {
        if let Some(file) = audio
            .owns(path)
            .filter(|f| f.folder() == AudioFolder::Derived)
        {
            bytes += file.bytes();
            files.push(file.path().to_path_buf());
        }
    }

    (files, bytes)
}

/// Put back the audio a history sweep took from the nodes a compaction
/// keeps, where the history it is about to remove is the only way back
/// (#1451). Returns whether any kept node was missing audio.
///
/// The new root loses its parent, so a replay of it would start from an
/// empty project: its audio is rebuilt now, while its ancestors are still
/// there. A node above it comes back later by replaying its own step on
/// the kept chain, so its audio stays swept, unless no kept node records
/// a step that writes it ([`rebuildable_paths`] over the kept nodes);
/// then it was proved through a node that is going, and is rebuilt now
/// too.
fn put_back_kept_audio(
    store: &session::Store,
    plan: &CompactionPlan,
    root: session::NodeId,
) -> Result<bool, String> {
    let doomed: HashSet<_> = plan.nodes.iter().copied().collect();
    let kept: Vec<_> = store
        .list_nodes()
        .map_err(|e| format!("failed to list nodes: {e}"))?
        .into_iter()
        .filter(|n| !doomed.contains(&n.id))
        .collect();
    let rebuildable = rebuildable_paths(&kept);
    let order = std::iter::once(root).chain(kept.iter().map(|n| n.id).filter(|id| *id != root));
    let mut any = false;
    for id in order {
        let missing = crate::rederive::missing_paths(store, id);
        if missing.is_empty() {
            continue;
        }
        any = true;
        if id != root && missing.iter().all(|p| rebuildable.contains(&key(p))) {
            continue;
        }
        crate::rederive::materialize(store, id).map_err(|e| {
            format!(
                "nothing was compacted: a step it would keep has audio a history sweep removed, \
                 and it can only be rebuilt from the history this would delete, which failed \
                 ({e}). Put the missing source back and try again"
            )
        })?;
    }
    Ok(any)
}

/// Carry out a plan.
///
/// The new root's audio first, put back if a history sweep took it, then
/// the root's link cut, then nodes, then audio. A compaction interrupted
/// between nodes and audio leaves a session whose history is shorter and
/// whose audio is intact — which still works. The other order would leave nodes pointing at
/// files that are gone.
///
/// A file in the plan is removed only if the audio store owns it in this
/// project's `.audiograph/derived/` (#589, `AudioStore::owns`). [`plan_compaction`] lists
/// only those, and this checks again, because a plan is plain data that
/// anything can build: a path outside `derived/` is left where it is and
/// counted in [`CompactionReport::kept_files`], and the rest of the plan
/// still runs.
///
/// Refused, with nothing changed, while a staged handle on the project is
/// alive (rule 0): a tool running off the lock may be reading audio this
/// would delete, Save As, which keeps one for the length of its copy, has
/// copied the nodes this removes and is copying the audio they name, and a
/// copy of a project's audio into it as it opens ([`crate::repair`]) is
/// adding files these nodes name.
pub fn apply_compaction(
    store: &mut session::Store,
    plan: &CompactionPlan,
) -> Result<CompactionReport, String> {
    if store.audio_deleter().is_none() {
        return Err(
            "nothing was compacted: the project's files are in use without the \
                    session's lock (an edit still running, Save As copying the project, or \
                    audio being copied in from the project this one was copied from); \
                    try again when it has finished"
                .to_string(),
        );
    }
    let mut report = CompactionReport::default();

    let mut files = plan.files.clone();
    if let Some(root) = plan.new_root {
        // Nothing has changed yet if this fails.
        if put_back_kept_audio(store, plan, root)? {
            // Rebuilding the root replays its ancestors too, and writes
            // their swept audio back. Only the nodes going name it, so it
            // goes with them rather than waiting for the orphan sweep.
            let all = store
                .list_nodes()
                .map_err(|e| format!("failed to list nodes: {e}"))?;
            let doomed: HashSet<_> = plan.nodes.iter().copied().collect();
            for path in reclaimable_files(store, &all, &doomed).0 {
                if !files.contains(&path) {
                    files.push(path);
                }
            }
        }
        // Cut the link before any node goes, so an interruption leaves a
        // walkable chain and the old tail off it, which a second
        // compaction removes as an abandoned branch.
        store
            .detach_parent(root)
            .map_err(|e| format!("failed to make {} a root: {e}", root.to_hex()))?;
    }

    for id in &plan.nodes {
        match store.remove_node(*id) {
            Ok(true) => report.removed_nodes += 1,
            Ok(false) => {}
            Err(e) => return Err(format!("failed to remove node {}: {e}", id.to_hex())),
        }
    }

    // A handle staged since the check above (from another `Store` on the
    // folder) leaves the audio for the orphan sweep: the nodes are gone, so
    // nothing names it any more. Counted as kept, so the report does not
    // read as "nothing to free".
    let Some(deleter) = store.audio_deleter() else {
        report.kept_files = files
            .iter()
            .filter(|path| std::fs::symlink_metadata(path).is_ok())
            .count();
        return Ok(report);
    };
    for path in &files {
        // Already gone: nothing to remove, and nothing refused.
        if std::fs::symlink_metadata(path).is_err() {
            continue;
        }
        let Some(file) = owned_derived(&deleter, path) else {
            report.kept_files += 1;
            continue;
        };
        if deleter.remove(&file) {
            report.removed_files += 1;
            report.freed_bytes += file.bytes();
        }
    }

    Ok(report)
}
