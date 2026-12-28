//! A whole project as one ZIP, written as a stream (#1389).
//!
//! The hosted version keeps a project on the server, so this is how a
//! person takes all of it away: its history, its audio, its exports and a
//! short `README.txt`, in one top folder that opens in the desktop app
//! (clip paths are rebound by file name: `session::relocate`).
//!
//! It is made in two steps, as Save As makes its copy ([`crate::project::copy_project`]):
//!
//! 1. [`plan_archive`]: under the store's lock, the store's small state
//!    files (`project.json`, the files directly in `.audiograph/`) are read
//!    into memory, the node files in `nodes/` are listed (they are named by
//!    content and never rewritten, so they are read later, never held whole
//!    in memory), and a handle on the store is staged
//!    ([`session::Store::stage`]), which every deleter of the project's
//!    files waits on. Then, with no lock held, the rest of the folder is
//!    listed. The plan knows its size before a byte is sent, so a caller
//!    can refuse a download that would not fit what a person has left.
//! 2. [`ArchivePlan::write_to`]: with no lock held, the entries go out one
//!    after another into a writer that need not seek. The staged handle
//!    lives until the plan is dropped. The plan holds no registry lease
//!    and no lock, so nothing else waits on a slow reader.
//!
//! What goes in, and what never does:
//!
//! - A link is never followed, and never archived: entries are listed with
//!   `symlink_metadata`, and every file's canonical path must still be
//!   inside the project's.
//! - Staging files are left out by one check ([`is_staging`]): the audio
//!   store's (`.cas-`, `.repair-`, `.take-`), an export's
//!   (`.edytlab-export-*.partial`) and any other hidden `.partial`.
//! - The caches Save As leaves behind are left behind here too.
//! - Every entry's name is made of characters every platform accepts
//!   ([`safe_component`]), and two names that map to one get a suffix.
//!
//! Audio is stored, not compressed: deflate saves about 4% on audio at a
//! tenth of the speed (measured for #1389).

use std::cell::Cell;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::Mutex;

use session::Store;
use zip::result::ZipError;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::project::{needed_by_head, part_of, Part, PROJECT_FILE};

/// The top folder's name when the project's name has no safe character.
pub const FALLBACK_TOP: &str = "project";

/// The longest a mapped name is, in bytes (every character kept is ASCII).
const MAX_COMPONENT: usize = 100;

/// What a reader finds first in the archive.
const README: &str = "This is an edytlab project, downloaded from the hosted version.\n\
\n\
Open this folder in the edytlab desktop app (File > Open Project). The\n\
project's history is in .audiograph/, its audio beside it, and anything\n\
you exported in exports/. Caches are left out; the app rebuilds them.\n";

/// What a download is about to send, made by [`plan_archive`].
pub struct ArchivePlan {
    /// The top folder every entry is in.
    top: String,
    /// The store's small state files, read under the lock: (path in the
    /// project, bytes).
    state: Vec<(PathBuf, Vec<u8>)>,
    /// The history's node files, listed under the lock, then everything
    /// else: (path in the project, its size when listed). Read as they are
    /// sent.
    rest: Vec<(PathBuf, u64)>,
    /// The canonical project folder, which every file read must be inside.
    root: PathBuf,
    /// Keeps the deleters away until the plan is dropped.
    _reading: Store,
    /// About how many bytes the archive will be.
    bytes: u64,
    /// Files in caches, left out.
    skipped_cache_files: usize,
}

/// What a download sent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArchiveReport {
    pub files: usize,
    /// Bytes written to the writer, the ZIP's own records included.
    pub bytes: u64,
    pub skipped_cache_files: usize,
}

/// Plan the archive of the project `store` holds, named after `name`.
///
/// Fails if the head's node, or audio it plays from the project's store,
/// is missing from the plan: an archive that could not open is never sent.
pub fn plan_archive(store: &Mutex<Store>, name: &str) -> io::Result<ArchivePlan> {
    let (root, state, nodes, reading, needed) = {
        let live = store
            .lock()
            .map_err(|_| io::Error::other("the project's store lock is poisoned"))?;
        let root = std::fs::canonicalize(live.project_dir())?;
        let mut state = Vec::new();
        let mut nodes = Vec::new();
        read_state(&root, &mut state, &mut nodes)?;
        let reading = live.stage().map_err(|e| io::Error::other(e.to_string()))?;
        (root, state, nodes, reading, needed_by_head(&live))
    };

    // The history first, then everything else.
    let mut rest = nodes;
    let mut skipped_cache_files = 0;
    list_rest(&root, Path::new(""), &mut rest, &mut skipped_cache_files)?;

    let have: HashSet<&Path> = state
        .iter()
        .map(|(p, _)| p.as_path())
        .chain(rest.iter().map(|(p, _)| p.as_path()))
        .collect();
    if let Some(missing) = needed.iter().find(|p| !have.contains(p.as_path())) {
        return Err(io::Error::other(format!(
            "the project has no {}, which its head needs",
            missing.display()
        )));
    }

    let top = safe_top(name);
    let entries = state.len() + rest.len() + 1;
    let names: u64 = state
        .iter()
        .map(|(p, _)| p)
        .chain(rest.iter().map(|(p, _)| p))
        .map(|p| (top.len() + 1 + p.as_os_str().len()) as u64)
        .sum();
    let content: u64 = state.iter().map(|(_, b)| b.len() as u64).sum::<u64>()
        + rest.iter().map(|(_, n)| n).sum::<u64>()
        + README.len() as u64;
    // A local header, a data descriptor and a central record per entry, each
    // with ZIP64 fields, and the end records: generous on purpose.
    let bytes = content + 2 * names + 200 * entries as u64 + 200;

    Ok(ArchivePlan {
        top,
        state,
        rest,
        root,
        _reading: reading,
        bytes,
        skipped_cache_files,
    })
}

impl ArchivePlan {
    /// About how many bytes [`ArchivePlan::write_to`] will send: never fewer.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// The top folder's name, for the download's file name.
    pub fn top(&self) -> &str {
        &self.top
    }

    /// Write the archive to `out`. `on_sent` is told each time bytes have
    /// gone into `out`, with how many; an error from it stops the archive
    /// there (a cancel, a time cap, an allowance spent), and is returned.
    pub fn write_to<W: Write>(
        self,
        out: W,
        on_sent: impl FnMut(u64) -> io::Result<()>,
    ) -> io::Result<ArchiveReport> {
        let stopped = Rc::new(Cell::new(false));
        let mut zip = ZipWriter::new_stream(Counted {
            inner: out,
            on_sent,
            sent: 0,
            stopped: Rc::clone(&stopped),
        });
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Stored)
            .large_file(true);
        let mut names = Names::default();
        let mut report = ArchiveReport {
            skipped_cache_files: self.skipped_cache_files,
            ..ArchiveReport::default()
        };

        let mut entries = || -> io::Result<()> {
            let readme = format!("{}/README.txt", self.top);
            names.claim(&readme);
            zip.start_file(readme, options).map_err(zip_io)?;
            zip.write_all(README.as_bytes())?;

            for (rel, bytes) in &self.state {
                zip.start_file(names.entry(&self.top, rel), options)
                    .map_err(zip_io)?;
                zip.write_all(bytes)?;
                report.files += 1;
            }

            let mut chunk = vec![0u8; 1 << 16];
            for (rel, _) in &self.rest {
                // Opened before its entry starts, so a file gone since it was
                // listed (renamed into place, or swept) leaves no empty entry.
                let Some(mut file) = open_inside(&self.root, rel)? else {
                    continue;
                };
                zip.start_file(names.entry(&self.top, rel), options)
                    .map_err(zip_io)?;
                loop {
                    let n = file.read(&mut chunk)?;
                    if n == 0 {
                        break;
                    }
                    zip.write_all(&chunk[..n])?;
                }
                report.files += 1;
            }
            Ok(())
        };
        if let Err(e) = entries() {
            // Stopped part way: finish into a sink that takes nothing more, so
            // the ZIP writer has nothing left to do when it drops (it would
            // otherwise try to finish then, and print its failure to stderr,
            // past the log scrubber). The first error is the answer.
            stopped.set(true);
            let _ = zip.finish();
            return Err(e);
        }

        let mut counted = zip.finish().map_err(zip_io)?.into_inner();
        counted.flush()?;
        report.bytes = counted.sent;
        Ok(report)
    }
}

/// Read the store's state under the lock: `project.json` and the files
/// directly in `.audiograph/` (`head`, `trail.json`, `view.json`), which
/// are small and rewritten in place. `nodes/` is only listed, into `nodes`:
/// a node file is named by its content and never rewritten, and the staged
/// handle keeps compaction from removing one, so it is read later with no
/// lock held, and never held in memory whole (a history can be gigabytes).
/// No link is followed.
fn read_state(
    root: &Path,
    state: &mut Vec<(PathBuf, Vec<u8>)>,
    nodes: &mut Vec<(PathBuf, u64)>,
) -> io::Result<()> {
    let meta = Path::new(PROJECT_FILE);
    if let Some(bytes) = read_if_file(root, meta)? {
        state.push((meta.to_path_buf(), bytes));
    }
    let store = Path::new(session::STORE_DIR);
    for (rel, kind) in list(root, store)? {
        match (part_of(&rel, kind == Kind::Dir), kind) {
            (Part::State, Kind::File) if !is_staging(rel.file_name().unwrap_or_default()) => {
                if let Some(bytes) = read_if_file(root, &rel)? {
                    state.push((rel, bytes));
                }
            }
            (Part::State, Kind::Dir) => list_tree(root, &rel, nodes)?,
            _ => {}
        }
    }
    Ok(())
}

/// List every plain file under `rel` (`nodes/` and its shard folders), at
/// any depth, with its size, but staging files. No link is followed.
fn list_tree(root: &Path, rel: &Path, out: &mut Vec<(PathBuf, u64)>) -> io::Result<()> {
    for (rel, kind) in list(root, rel)? {
        if is_staging(rel.file_name().unwrap_or_default()) {
            continue;
        }
        match kind {
            Kind::Dir => list_tree(root, &rel, out)?,
            Kind::File => {
                if let Ok(meta) = std::fs::symlink_metadata(root.join(&rel)) {
                    out.push((rel, meta.len()));
                }
            }
        }
    }
    Ok(())
}

/// List everything under `rel` that is not the store's state, a cache or a
/// staging file, with its size. No link is followed.
fn list_rest(
    root: &Path,
    rel: &Path,
    rest: &mut Vec<(PathBuf, u64)>,
    skipped_cache_files: &mut usize,
) -> io::Result<()> {
    for (rel, kind) in list(root, rel)? {
        if is_staging(rel.file_name().unwrap_or_default()) {
            continue;
        }
        match (part_of(&rel, kind == Kind::Dir), kind) {
            (Part::State, _) => {}
            (Part::Cache, _) => *skipped_cache_files += count_files(&root.join(&rel)),
            (Part::Rest, Kind::Dir) => list_rest(root, &rel, rest, skipped_cache_files)?,
            (Part::Rest, Kind::File) => {
                if let Ok(meta) = std::fs::symlink_metadata(root.join(&rel)) {
                    rest.push((rel, meta.len()));
                }
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    File,
    Dir,
}

/// What is in the folder `rel` under `root`: plain files and folders only,
/// as paths relative to `root`, sorted. Links and anything else are left
/// out. A folder that has gone is empty.
fn list(root: &Path, rel: &Path) -> io::Result<Vec<(PathBuf, Kind)>> {
    let entries = match std::fs::read_dir(root.join(rel)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut out = Vec::new();
    for entry in entries {
        let entry = entry?;
        // `DirEntry::file_type` does not follow a link.
        let kind = match entry.file_type() {
            Ok(t) if t.is_file() => Kind::File,
            Ok(t) if t.is_dir() => Kind::Dir,
            _ => continue,
        };
        out.push((rel.join(entry.file_name()), kind));
    }
    out.sort();
    Ok(out)
}

/// The file `rel` under `root`, opened only if it is still a plain file whose
/// canonical path is inside `root`. `None` if it has gone or is not one.
fn open_inside(root: &Path, rel: &Path) -> io::Result<Option<std::fs::File>> {
    let path = root.join(rel);
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_file() => {}
        Ok(_) => return Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    }
    match std::fs::canonicalize(&path) {
        Ok(real) if real.starts_with(root) => {}
        Ok(_) => return Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    }
    match std::fs::File::open(&path) {
        Ok(file) => Ok(Some(file)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// [`open_inside`], read whole.
fn read_if_file(root: &Path, rel: &Path) -> io::Result<Option<Vec<u8>>> {
    let Some(mut file) = open_inside(root, rel)? else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

/// Whether `name` is a staging file of any writer in a project: the audio
/// store's, an export's, or any other hidden `.partial`. The one check the
/// archive leaves them all out by.
pub fn is_staging(name: &OsStr) -> bool {
    session::audio_store::is_staging_file(name)
        || tools::whole_file::is_staging_name(name)
        || name
            .to_str()
            .is_some_and(|n| n.starts_with('.') && n.ends_with(".partial"))
}

/// How many plain files are under `dir`, at any depth, not following links.
fn count_files(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.file_type() {
            Ok(t) if t.is_dir() => count_files(&entry.path()),
            Ok(t) => usize::from(t.is_file()),
            Err(_) => 0,
        })
        .sum()
}

/// The top folder's name, made from the safe characters of the project's
/// name, or [`FALLBACK_TOP`].
pub fn safe_top(name: &str) -> String {
    let safe = safe_component(name);
    if safe.is_empty() {
        FALLBACK_TOP.to_string()
    } else {
        safe
    }
}

/// `name` as one path component every platform accepts: ASCII letters,
/// digits, space, `.`, `-` and `_` kept, anything else `_`; no leading or
/// trailing dot or space, except a leading dot on a hidden name such as
/// `.audiograph`; never `.` or `..`; a Windows device name (`CON`, `aux.wav`)
/// prefixed with `_`; at most [`MAX_COMPONENT`] bytes. Empty if nothing
/// is left.
pub fn safe_component(name: &str) -> String {
    let mapped: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let hidden = mapped.starts_with('.');
    let mut out = mapped.trim_matches(|c| c == '.' || c == ' ').to_string();
    if out.is_empty() {
        return out;
    }
    if hidden {
        out.insert(0, '.');
    }
    let stem = out
        .split('.')
        .find(|s| !s.is_empty())
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit());
    if device && !hidden {
        out.insert(0, '_');
    }
    if out.len() > MAX_COMPONENT {
        out.truncate(MAX_COMPONENT);
        out = out.trim_end_matches(['.', ' ']).to_string();
    }
    out
}

/// The entry names already in the archive, so no two entries share one.
#[derive(Default)]
struct Names {
    used: HashSet<String>,
}

impl Names {
    /// Take `name` as it is (it is known not to clash).
    fn claim(&mut self, name: &str) {
        self.used.insert(name.to_ascii_lowercase());
    }

    /// The entry name for `rel` under `top`: each component mapped by
    /// [`safe_component`], and the last given a ` (2)`, ` (3)`… before its
    /// extension if the name is taken. Compared without case, as Windows and
    /// macOS compare names.
    fn entry(&mut self, top: &str, rel: &Path) -> String {
        let mut parts = vec![top.to_string()];
        for c in rel.components() {
            if let Component::Normal(c) = c {
                let safe = safe_component(&c.to_string_lossy());
                parts.push(if safe.is_empty() { "_".into() } else { safe });
            }
        }
        let wanted = parts.join("/");
        if self.used.insert(wanted.to_ascii_lowercase()) {
            return wanted;
        }
        let file = parts.pop().unwrap_or_default();
        let (stem, ext) = match file.rfind('.') {
            Some(i) if i > 0 => file.split_at(i),
            _ => (file.as_str(), ""),
        };
        let folder = parts.join("/");
        (2..)
            .map(|n| format!("{folder}/{stem} ({n}){ext}"))
            .find(|name| self.used.insert(name.to_ascii_lowercase()))
            .unwrap_or(wanted)
    }
}

/// The I/O error under a ZIP error as it is, so a stop from `on_sent` or a
/// client that hung up comes back unchanged.
fn zip_io(e: ZipError) -> io::Error {
    match e {
        ZipError::Io(e) => e,
        other => io::Error::other(other),
    }
}

/// A writer that counts what goes through it and tells `on_sent`.
struct Counted<W, F> {
    inner: W,
    on_sent: F,
    sent: u64,
    /// Set on the first failure, or by `write_to` when it gives up: from
    /// then on everything is taken and dropped, and nothing reaches `inner`.
    stopped: Rc<Cell<bool>>,
}

impl<W: Write, F: FnMut(u64) -> io::Result<()>> Write for Counted<W, F> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // Once stopped, nothing more goes out: not even the records the ZIP
        // writer finishes with. Taken and dropped, so finishing cannot fail.
        if self.stopped.get() {
            return Ok(buf.len());
        }
        let n = match self.inner.write(buf) {
            Ok(n) => n,
            Err(e) => {
                self.stopped.set(true);
                return Err(e);
            }
        };
        self.sent += n as u64;
        if let Err(e) = (self.on_sent)(n as u64) {
            self.stopped.set(true);
            return Err(e);
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.stopped.get() {
            return Ok(());
        }
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::io::Cursor;
    use tempfile::TempDir;

    /// A node playing `audio`, one clip each.
    fn playing(audio: &[PathBuf]) -> session::SessionNode {
        use session::{Clip, SessionNode, SessionState, Track, TrackId};
        SessionNode {
            id: session::NodeId([0u8; 32]),
            parent: None,
            created_at: chrono::Utc::now(),
            label: None,
            reasoning: None,
            state: SessionState {
                tracks: vec![Track {
                    id: TrackId(uuid::Uuid::nil()),
                    name: "Vox".into(),
                    clips: audio
                        .iter()
                        .map(|path| Clip {
                            source_path: path.clone(),
                            start_in_track: 0,
                            source_offset: 0,
                            length: 256,
                            content_hash: None,
                            time_stretch_factor: None,
                            pitch_shift_semitones: None,
                            beat_grid: None,
                            volume_envelope: Vec::new(),
                            volume_envelope_frames: session::EnvelopeFrames::default(),
                        })
                        .collect(),
                    gain_db: 0.0,
                    pan: 0.0,
                    muted: false,
                    soloed: false,
                    effects: Vec::new(),
                    sends: Vec::new(),
                }],
                bus_routing: session::BusGraph::default(),
                master_chain: Vec::new(),
                tempo_map: session::TempoMap::default(),
                key_map: None,
                transcript: None,
                sample_rate: 48_000,
                length_samples: 1,
                annotations: Vec::new(),
                sync_lock: false,
            },
            op: None,
        }
    }

    /// A project in `tmp/name` with one edit playing two files of its store,
    /// and its head's hex.
    fn project(tmp: &Path, name: &str) -> (PathBuf, String) {
        let src = tmp.join(name);
        let store = src.join(session::STORE_DIR);
        std::fs::create_dir_all(store.join("derived")).unwrap();
        std::fs::create_dir_all(store.join("clipboard")).unwrap();
        std::fs::write(src.join(PROJECT_FILE), "{\"name\":\"Episode 12\"}").unwrap();
        let edit = store.join("derived").join("edit.wav");
        let blob = store.join("clipboard").join("c.wav");
        std::fs::write(&edit, vec![7u8; 2048]).unwrap();
        std::fs::write(&blob, vec![9u8; 512]).unwrap();
        let head = session::Store::open(&src)
            .unwrap()
            .append(playing(&[edit, blob]))
            .unwrap()
            .to_hex();
        (src, head)
    }

    /// The archive of the project at `src`, and what it said it would be.
    fn archive_of(src: &Path, name: &str) -> (Vec<u8>, u64, ArchiveReport) {
        let store = Mutex::new(session::Store::open(src).unwrap());
        let plan = plan_archive(&store, name).unwrap();
        let planned = plan.bytes();
        let mut out = Vec::new();
        let report = plan.write_to(&mut out, |_| Ok(())).unwrap();
        (out, planned, report)
    }

    fn entries(zip: &[u8]) -> Vec<String> {
        let archive = zip::ZipArchive::new(Cursor::new(zip)).unwrap();
        archive
            .file_names()
            .map(|n| n.unwrap().to_string())
            .collect()
    }

    #[test]
    fn an_archive_opens_elsewhere_with_its_history_and_audio() {
        let tmp = TempDir::new().unwrap();
        let (src, head) = project(tmp.path(), "server-side");
        std::fs::create_dir_all(src.join("exports")).unwrap();
        std::fs::write(src.join("exports").join("final mix.wav"), b"RIFF").unwrap();

        let (zip, planned, report) = archive_of(&src, "Episode 12");
        assert_eq!(report.bytes, zip.len() as u64);
        assert!(planned >= report.bytes, "{planned} < {}", report.bytes);

        let unpacked = tmp.path().join("desktop");
        zip::ZipArchive::new(Cursor::new(&zip))
            .unwrap()
            .extract(&unpacked)
            .unwrap();
        let dir = unpacked.join("Episode 12");
        assert!(dir.join("README.txt").is_file());
        assert!(dir.join("exports").join("final mix.wav").is_file());
        assert_eq!(
            std::fs::read(dir.join(".audiograph/derived/edit.wav")).unwrap(),
            vec![7u8; 2048]
        );

        // The server's copy is not on the desktop.
        std::fs::remove_dir_all(&src).unwrap();
        let opened = session::Store::open(&dir).unwrap();
        assert_eq!(opened.head().unwrap().to_hex(), head);
        let mut state = opened.get(opened.head().unwrap()).unwrap().state.clone();
        session::relocate::rebind(&mut state, &dir);
        for clip in state.tracks.iter().flat_map(|t| &t.clips) {
            assert!(clip.source_path.starts_with(&dir), "{:?}", clip.source_path);
            assert!(clip.source_path.is_file());
        }
    }

    #[test]
    fn staging_files_and_caches_stay_behind() {
        let tmp = TempDir::new().unwrap();
        let (src, _) = project(tmp.path(), "p");
        let store = src.join(session::STORE_DIR);
        std::fs::write(store.join("derived").join(".cas-x.wav.part"), b"x").unwrap();
        std::fs::write(store.join("clipboard").join(".take-y.wav.part"), b"y").unwrap();
        std::fs::write(store.join("clipboard").join(".repair-z.wav.part"), b"z").unwrap();
        std::fs::create_dir_all(src.join("exports")).unwrap();
        std::fs::write(
            src.join("exports").join(".edytlab-export-AbC.partial"),
            b"e",
        )
        .unwrap();
        let cache = store.join(tools::preview_cache::CACHE_DIR);
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("p1.wav"), b"p").unwrap();

        let (zip, _, report) = archive_of(&src, "p");
        let names = entries(&zip);
        for gone in [".cas-", ".take-", ".repair-", ".edytlab-export-", "p1.wav"] {
            assert!(
                !names.iter().any(|n| n.contains(gone)),
                "{gone} in {names:?}"
            );
        }
        assert_eq!(report.skipped_cache_files, 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_project_is_neither_followed_nor_archived() {
        let tmp = TempDir::new().unwrap();
        let (src, _) = project(tmp.path(), "p");
        let cfg = tmp.path().join("cfg");
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::write(cfg.join("secrets.json"), b"{\"key\":\"server secret\"}").unwrap();
        std::os::unix::fs::symlink(cfg.join("secrets.json"), src.join("secrets.json")).unwrap();
        std::os::unix::fs::symlink(&cfg, src.join("cfg")).unwrap();
        std::os::unix::fs::symlink(
            cfg.join("secrets.json"),
            src.join(session::STORE_DIR)
                .join("derived")
                .join("linked.wav"),
        )
        .unwrap();
        std::os::unix::fs::symlink(
            cfg.join("secrets.json"),
            src.join(session::STORE_DIR).join("trail.json"),
        )
        .unwrap();

        let (zip, _, _) = archive_of(&src, "p");
        let names = entries(&zip);
        assert!(
            !names.iter().any(|n| n.contains("secrets")
                || n.contains("cfg")
                || n.contains("linked")
                || n.ends_with("trail.json")),
            "{names:?}"
        );
        assert!(
            !zip.windows(13).any(|w| w == b"server secret"),
            "a linked file's bytes are in the archive"
        );
    }

    #[test]
    fn an_error_from_on_sent_stops_the_archive() {
        let tmp = TempDir::new().unwrap();
        let (src, _) = project(tmp.path(), "p");
        let store = Mutex::new(session::Store::open(&src).unwrap());
        let plan = plan_archive(&store, "p").unwrap();
        let mut sent = 0u64;
        let mut out = Vec::new();
        let err = plan
            .write_to(&mut out, |n| {
                sent += n;
                if sent > 1000 {
                    Err(io::Error::other("allowance spent"))
                } else {
                    Ok(())
                }
            })
            .unwrap_err();
        assert_eq!(err.to_string(), "allowance spent");
        assert_eq!(out.len() as u64, sent, "bytes went out after the stop");
    }

    /// Takes `room` bytes, then fails every write, counting the tries.
    struct HangsUp {
        room: usize,
        taken: usize,
        tries_after: usize,
    }

    impl Write for HangsUp {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.taken >= self.room {
                self.tries_after += 1;
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "client gone"));
            }
            let n = buf.len().min(self.room - self.taken);
            self.taken += n;
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_client_that_hangs_up_gets_nothing_more_and_its_error_is_returned() {
        let tmp = TempDir::new().unwrap();
        let (src, _) = project(tmp.path(), "p");
        let store = Mutex::new(session::Store::open(&src).unwrap());
        let plan = plan_archive(&store, "p").unwrap();
        let mut out = HangsUp {
            room: 700,
            taken: 0,
            tries_after: 0,
        };
        let err = plan.write_to(&mut out, |_| Ok(())).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
        // One failed write, and none after it: the ZIP writer finished into
        // the dead sink instead, so it has nothing to retry or log on drop.
        assert_eq!(out.tries_after, 1);
    }

    #[test]
    fn the_plan_holds_no_node_in_memory() {
        let tmp = TempDir::new().unwrap();
        let (src, head) = project(tmp.path(), "p");
        let store = Mutex::new(session::Store::open(&src).unwrap());
        let plan = plan_archive(&store, "p").unwrap();
        let nodes = Path::new(session::STORE_DIR).join(session::store::NODES_DIR);
        assert!(
            plan.state.iter().all(|(p, _)| !p.starts_with(&nodes)),
            "a node file is held in memory"
        );
        assert!(
            plan.rest
                .iter()
                .any(|(p, _)| p.starts_with(&nodes) && p.to_string_lossy().contains(&head)),
            "the head's node is listed to be streamed"
        );
    }

    #[test]
    fn the_plan_holds_the_deleters_off_until_it_is_dropped() {
        let tmp = TempDir::new().unwrap();
        let (src, _) = project(tmp.path(), "p");
        let store = Mutex::new(session::Store::open(&src).unwrap());
        let plan = plan_archive(&store, "p").unwrap();
        assert_eq!(store.lock().unwrap().staged_in_flight(), 1);
        drop(plan);
        assert_eq!(store.lock().unwrap().staged_in_flight(), 0);
    }

    #[test]
    fn names_keep_safe_characters_and_map_the_rest() {
        assert_eq!(safe_component("Episode 12"), "Episode 12");
        assert_eq!(safe_component("a/b\\c"), "a_b_c");
        assert_eq!(safe_component(".."), "");
        assert_eq!(safe_component("../../etc"), "._.._etc");
        assert_eq!(safe_component("mix?*.wav"), "mix__.wav");
        assert_eq!(safe_component("trailing. "), "trailing");
        assert_eq!(safe_component(".audiograph"), ".audiograph");
        assert_eq!(safe_component("CON"), "_CON");
        assert_eq!(safe_component("aux.wav"), "_aux.wav");
        assert_eq!(safe_component("com1.txt"), "_com1.txt");
        assert_eq!(safe_component("combo.wav"), "combo.wav");
        assert_eq!(safe_component("Café"), "Caf_");
        assert_eq!(safe_component(&"x".repeat(300)).len(), MAX_COMPONENT);
    }

    #[test]
    fn a_name_with_no_safe_character_falls_back() {
        assert_eq!(safe_top(""), FALLBACK_TOP);
        assert_eq!(safe_top("..."), FALLBACK_TOP);
        assert_eq!(safe_top("  "), FALLBACK_TOP);
        assert_eq!(safe_top("My Show"), "My Show");
    }

    #[test]
    fn two_names_that_map_to_one_get_a_suffix() {
        let mut names = Names::default();
        let a = names.entry("p", Path::new("exports/a*b.wav"));
        let b = names.entry("p", Path::new("exports/a?b.wav"));
        let c = names.entry("p", Path::new("exports/A_B.wav"));
        assert_eq!(a, "p/exports/a_b.wav");
        assert_eq!(b, "p/exports/a_b (2).wav");
        assert_eq!(c, "p/exports/A_B (3).wav");
    }

    #[test]
    fn staging_files_of_every_writer_are_known() {
        for name in [
            ".cas-x.wav.part",
            ".repair-x.wav.part",
            ".take-x.wav.part",
            ".edytlab-export-AbC.partial",
            ".mix.abc-1.partial",
        ] {
            assert!(is_staging(OsStr::new(name)), "{name}");
        }
        for name in ["take.wav", "x.wav.part", "notes.partial", "mix.wav"] {
            assert!(!is_staging(OsStr::new(name)), "{name}");
        }
    }
}
