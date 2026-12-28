//! The project's own audio files: where they live, what they are named, and
//! the one way they are written (#719, ADR 0008, stage 1).
//!
//! A project keeps audio under names made from the audio itself. This module
//! is the single home of the three things that make that so:
//!
//! * **The folders** ([`AudioFolder`]): `derived/` and `clipboard/` under
//!   `.audiograph/`, and `generated/` at the project's root.
//! * **The names** ([`audio_hash`], and the older [`legacy_sample_hash`] that
//!   only recognises names written before #620).
//! * **The write** ([`AudioStore::put_with`]): a file is put under its name
//!   whole or not at all, and a name already there is kept.
//!
//! Stage 1 moved the definitions here and changed nothing on disk. Stage 2
//! sends every writer through the store: names are [`AudioName`]s, which
//! only this module makes, and every file is put whole through
//! [`AudioStore::put_with`] (or, for a clipboard blob that can be checked
//! against its name, [`AudioStore::put_verified`], and for a mix-down named
//! by its bytes, [`AudioStore::put_named_by_content`]). Names and folders are
//! still what they were.
//!
//! Stage 3a sends every deleter through the store: the orphan sweep, the
//! history sweep, compaction and the removal of a killed repair's staging
//! files ask [`AudioStore::owns`] (or list a folder with
//! [`AudioStore::files`]) whether a file is the store's, and delete it only
//! through an [`AudioDeleter`], which [`Store::audio_deleter`] hands out only
//! while no handle on the project is staged. Which folder each of them works
//! in is still its own choice (the sweeps `derived/`, compaction `derived/`,
//! the leftovers `clipboard/` and `generated/`).
//!
//! Stage 3b sends the copiers and resolvers through the store:
//!
//! * **A replay's put-back** (`tools::rederive`): what a replay wrote is read
//!   as a [`Rebuilt`] ([`AudioStore::rebuilt`]), which answers to every name a
//!   node may record for a file, the one the file has and, for a node written
//!   before #620, the name its samples had then. [`Rebuilt::put_back`] puts
//!   the file into this project's `derived/` under the name the node records,
//!   through [`AudioStore::put_with`].
//! * **Repair's copies** (`tools::repair`): a clip naming another project's
//!   file is resolved to a [`Counterpart`] (`Store::counterpart`), this
//!   project's place for that name, and [`Counterpart::copy_in`] copies it
//!   there without ever replacing a file.
//! * **Save As's check** (the desktop's `project.rs`): which of the head's
//!   files the copy needs is [`AudioStore::owns`] in any folder, and where it
//!   is in the copy is [`OwnedFile::in_project`].
//! * **Which folder a path is in** ([`AudioStore::folder_of`]), for a rebuild
//!   that asks about a file that is not there.
//!
//! Stage 4 removes what a writer left behind: a put's staging file
//! (`.cas-*.wav.part`) in `clipboard/` or `generated/` whose writer was killed
//! mid-write goes once it is a day old, while nothing is staged
//! ([`AudioDeleter::remove_stale_put_leftovers`], run with the orphan sweep).
//! The store's cases are tested once, here; `tools`' `tests/audio_store/`
//! holds what only its callers (the sweeps, compaction, a rebuild, the repair)
//! can show.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::node::SessionNode;
use crate::state::Clip;
use crate::store::{Store, STORE_DIR};

/// Directory under `.audiograph/` holding derived audio.
pub const DERIVED_DIR: &str = "derived";

/// Directory under `.audiograph/` where clipboard blobs are kept.
pub const CLIPBOARD_DIR: &str = "clipboard";

/// Directory at a project's root, beside `.audiograph/`, where
/// `generate_tone`, `generate_noise` and `mix_to_new_track` write.
pub const GENERATED_DIR: &str = "generated";

/// Where derived audio lives: `<project>/.audiograph/derived/`.
///
/// Inside the project rather than beside the source the user opened, so
/// that a project folder is something you can copy, move or back up
/// (#190).
pub fn derived_dir(project_dir: &Path) -> PathBuf {
    project_dir.join(STORE_DIR).join(DERIVED_DIR)
}

/// Where clipboard blobs live for a project.
pub fn clipboard_dir(project_dir: &Path) -> PathBuf {
    project_dir.join(STORE_DIR).join(CLIPBOARD_DIR)
}

/// Where generated audio lives for a project: `<project>/generated/`.
pub fn generated_dir(project_dir: &Path) -> PathBuf {
    project_dir.join(GENERATED_DIR)
}

/// Whether `path` names a file directly inside one of `project_dir`'s three
/// store folders (`.audiograph/derived/`, `.audiograph/clipboard/`,
/// `generated/`) by plain components, and is not a symlink.
///
/// On the web no clip may name anything else (ADR 0013 §4 point 1): the
/// project open refuses a project with such a clip, and a command that reads
/// a clip's source checks it again before reading (#1245), since a later
/// edit could record a path the open never saw. A link counts as outside, as
/// it could point anywhere; a missing file does not (replays rebuild it).
pub fn in_store(project_dir: &Path, path: &Path) -> bool {
    let plain = path.components().all(|c| {
        matches!(
            c,
            std::path::Component::Normal(_)
                | std::path::Component::RootDir
                | std::path::Component::Prefix(_)
        )
    });
    let link = std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
    let allowed = [
        derived_dir(project_dir),
        clipboard_dir(project_dir),
        generated_dir(project_dir),
    ];
    plain
        && !link
        && path
            .parent()
            .is_some_and(|parent| allowed.iter().any(|a| a == parent))
}

/// The file `path` would be in this project's store: the same name in the
/// folder of the same kind (`generated/`, or `derived/` or `clipboard/` under
/// a store folder), worked out from the spelling alone. The other folder is
/// never read, so the answer says nothing about what is there. `None` when
/// `path` is not in such a folder.
pub fn counterpart_in(project_dir: &Path, path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?;
    let folder = path.parent()?;
    let kind = folder.file_name()?;
    let under_store = folder
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|d| d == crate::STORE_DIR);
    let dir = if kind == GENERATED_DIR {
        generated_dir(project_dir)
    } else if kind == DERIVED_DIR && under_store {
        derived_dir(project_dir)
    } else if kind == CLIPBOARD_DIR && under_store {
        clipboard_dir(project_dir)
    } else {
        return None;
    };
    Some(dir.join(name))
}

/// One of the folders whose files are named by their content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioFolder {
    /// `<project>/.audiograph/derived/`: an edit's output and a `load` copy.
    Derived,
    /// `<project>/.audiograph/clipboard/`: clipboard blobs.
    Clipboard,
    /// `<project>/generated/`: generated tones, noise and mixed-down tracks.
    Generated,
}

impl AudioFolder {
    /// Every folder.
    pub const ALL: [AudioFolder; 3] = [
        AudioFolder::Derived,
        AudioFolder::Clipboard,
        AudioFolder::Generated,
    ];

    /// The folder's name, as written on disk.
    pub fn name(self) -> &'static str {
        match self {
            AudioFolder::Derived => DERIVED_DIR,
            AudioFolder::Clipboard => CLIPBOARD_DIR,
            AudioFolder::Generated => GENERATED_DIR,
        }
    }

    /// This folder of the project at `project_dir`.
    pub fn dir(self, project_dir: &Path) -> PathBuf {
        match self {
            AudioFolder::Derived => derived_dir(project_dir),
            AudioFolder::Clipboard => clipboard_dir(project_dir),
            AudioFolder::Generated => generated_dir(project_dir),
        }
    }
}

/// Content hash of decoded audio: rate, channels, then samples as
/// little-endian bytes.
///
/// Two files whose samples, rate and channel count all match *are* the
/// same audio for every purpose this store has, so they hash the same
/// (#160) — and two genuinely different ones cannot collide without
/// colliding blake3 itself.
///
/// **The name of every audio file the project writes from its samples**
/// (`<hash>.wav`), reached by writers as [`AudioName::of_samples`]: a writer
/// that hashed on its own could leave the rate or channel count out again
/// (#620), and `crates/tools/tests/audio_names_cover_layout.rs` fails a tool
/// or desktop source that calls blake3 itself.
pub fn audio_hash(samples: &[f32], sample_rate: u32, channels: u16) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&sample_rate.to_le_bytes());
    hasher.update(&(channels as u32).to_le_bytes());
    update_with_samples(&mut hasher, samples);
    hasher.finalize().to_hex().to_string()
}

/// Feed `samples` to `hasher` as little-endian bytes, a slice at a time so
/// that hashing a track's worth does not first copy it.
fn update_with_samples(hasher: &mut blake3::Hasher, samples: &[f32]) {
    let mut chunk = [0u8; 4 * 4096];
    for block in samples.chunks(4096) {
        for (bytes, s) in chunk.chunks_exact_mut(4).zip(block) {
            bytes.copy_from_slice(&s.to_le_bytes());
        }
        hasher.update(&chunk[..block.len() * 4]);
    }
}

/// The hash that named an edit's output and a generated tone or noise
/// before #620: blake3 of the interleaved samples, little-endian, and
/// nothing else — not the rate, not the channel count.
///
/// **Exists only to recognise names written before that change.** Files
/// already on disk and the nodes that name them keep those names (nothing
/// is renamed), and a replay of such a node now writes the new name
/// ([`audio_hash`]), so `rederive` and the history sweep ask whether this
/// would have been the recorded one. Nothing may name a new file with it:
/// two buffers of a different layout and the same samples share it, which
/// is the bug.
///
/// A writer stores it as the clip's `content_hash`, as the edits have
/// always done (the blake3 of the samples), which is how a replay finds it
/// again without recomputing anything from a file: the file holds the
/// samples as 16-bit PCM, not as they were hashed.
pub fn legacy_sample_hash(samples: &[f32]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    update_with_samples(&mut hasher, samples);
    *hasher.finalize().as_bytes()
}

/// [`legacy_sample_hash`] as the file stem it named, hex. Like it, only for
/// recognising a name written before #620.
pub fn legacy_sample_hash_name(samples: &[f32]) -> String {
    legacy_stem(&legacy_sample_hash(samples))
}

/// The file stem a [`legacy_sample_hash`] named, hex.
pub fn legacy_stem(hash: &[u8; 32]) -> String {
    blake3::Hash::from_bytes(*hash).to_hex().to_string()
}

/// Which reading of source files a render uses. Bump it when what a render
/// reads from an unchanged source changes, so the caches of rendered audio
/// stop answering with the old reading: lane copies ([`AudioName::of_lane`]),
/// and previews and auditions (`tools::PreviewCache`), whose names carry it.
///
/// 2: valid bits narrower than their container are read from its top, as
/// the WAV format places them; 24 valid bits in 4-byte samples used to
/// render as noise (#1379).
pub const RENDER_GENERATION: u32 = 2;

/// A name in the project's audio store, made only here, from what it names
/// (#719 stage 2). [`AudioStore::put_with`] and [`AudioStore::put_verified`]
/// take one, so no writer can put a file under a name it made up: the rate
/// and channel count cannot be left out of an audio name again (#620), and a
/// writer cannot invent a fourth way of naming.
///
/// Reading is not restricted: a clip's file is found by the path its node
/// records, and [`AudioStore::path`] takes a plain stem for that.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AudioName(String);

impl AudioName {
    /// The name of audio made from its samples: [`audio_hash`] (rate,
    /// channel count, then the samples). A destructive edit's output, a
    /// `load` copy, a generated tone or noise, a clipboard blob.
    pub fn of_samples(samples: &[f32], sample_rate: u32, channels: u16) -> Self {
        Self(audio_hash(samples, sample_rate, channels))
    }

    /// The name of a file by its bytes, header included: a mixed-down track,
    /// whose WAV header holds the rate and channel count the samples alone
    /// would not. Private: only [`AudioStore::put_named_by_content`] names a
    /// file this way, from the file it has just written, so no writer can
    /// hand it bytes that leave the layout out. Read in pieces: a recorded
    /// take can be gigabytes (#1201), and reading it whole to name it would
    /// hold a second copy of it in memory.
    fn of_file(path: &Path) -> io::Result<Self> {
        let mut hasher = blake3::Hasher::new();
        hasher.update_reader(std::fs::File::open(path)?)?;
        Ok(Self(hasher.finalize().to_hex().to_string()))
    }

    /// The name of a lane copy: the audio a track's clips lay out on the
    /// timeline, keyed by the clips (`track-<hash>`), not their samples, so a
    /// listing finds it without decoding anything. No node names these
    /// files; they are a cache the timeline draws.
    ///
    /// The key also names [`RENDER_GENERATION`], so a copy laid out with an
    /// older reading of its sources is not found again.
    pub fn of_lane(clips: &[Clip]) -> Self {
        let mut hasher = blake3::Hasher::new();
        hasher.update(&RENDER_GENERATION.to_le_bytes());
        for c in clips {
            hasher.update(c.source_path.to_string_lossy().as_bytes());
            hasher.update(&c.start_in_track.to_le_bytes());
            hasher.update(&c.source_offset.to_le_bytes());
            hasher.update(&c.length.to_le_bytes());
        }
        Self(format!("track-{}", hasher.finalize().to_hex()))
    }

    /// The name a node records as the file name `recorded` (`<stem>.wav`).
    /// Private: only a [`Rebuilt`] adopts a recorded name, and only once a
    /// file it wrote answers to it, so a put-back writes under the name the
    /// node reads and under no name the store did not give.
    fn of_recorded(recorded: &OsStr) -> Option<Self> {
        let stem = recorded.to_str()?.strip_suffix(".wav")?;
        (!stem.is_empty()).then(|| Self(stem.to_string()))
    }

    /// The file stem: the name without `.wav`.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// [`of_file`](Self::of_file) of bytes in memory, for the tests.
    #[cfg(test)]
    fn of_file_bytes(bytes: &[u8]) -> Self {
        Self(blake3::hash(bytes).to_hex().to_string())
    }

    /// The 32 bytes of a name that is one hash ([`of_samples`](Self::of_samples),
    /// [`of_file`](Self::of_file)), for a clip's `content_hash`;
    /// `None` for a lane copy's, which is not one hash.
    pub fn digest(&self) -> Option<[u8; 32]> {
        blake3::Hash::from_hex(&self.0).ok().map(|h| *h.as_bytes())
    }
}

impl std::fmt::Display for AudioName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Where a file under a store name is ([`AudioStore::path_of`]): shown in a
/// message, or read. It is deliberately not an `AsRef<Path>`, so it cannot be
/// handed to `std::fs::write`, `File::create` or a WAV writer by accident: a
/// write straight onto a trusted name could be cut short and stay there.
/// [`as_path`](Self::as_path) is for a reader that needs the path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorePath(PathBuf);

impl StorePath {
    /// The path, for a read (a listing, a lookup by path). Never write to it:
    /// put a file through [`AudioStore::put_with`].
    pub fn as_path(&self) -> &Path {
        &self.0
    }
}

impl std::fmt::Display for StorePath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.display().fmt(f)
    }
}

/// The audio files of one project.
#[derive(Debug, Clone)]
pub struct AudioStore {
    project_dir: PathBuf,
}

impl AudioStore {
    /// The audio store of the project at `project_dir`.
    pub fn new(project_dir: impl Into<PathBuf>) -> Self {
        Self {
            project_dir: project_dir.into(),
        }
    }

    /// Where the file named `stem` lives in `folder`: `<folder>/<stem>.wav`.
    /// Whether it exists is not asked. Crate-private: outside `session` a
    /// path is asked for by an [`AudioName`] ([`path_of`](Self::path_of)),
    /// so no caller can spell one for a name the store did not make.
    pub(crate) fn path(&self, folder: AudioFolder, stem: &str) -> PathBuf {
        folder.dir(&self.project_dir).join(format!("{stem}.wav"))
    }

    /// Where the file named `name` lives in `folder`, to name it in a
    /// message ([`StorePath`] is `Display`) or to read it
    /// ([`StorePath::as_path`]). Not a path to write to: a file under a store
    /// name is trusted on sight, so it is written only by the store's puts,
    /// which stage it and rename it into place.
    pub fn path_of(&self, folder: AudioFolder, name: &AudioName) -> StorePath {
        StorePath(self.path(folder, name.as_str()))
    }

    /// Put the file `fill` writes under `name` in `folder`, whole or not at
    /// all, unless a file is already there. Returns the file's path.
    ///
    /// The name is trusted on sight: an existing file under it is kept
    /// without a look (`fill` is not called), and a node names it as audio
    /// that exists. So a write cut short — a crash, a full disk, a `fill`
    /// that fails — must never be left under it, and neither may one that
    /// another writer is half-way through. `fill` is handed a temporary
    /// file in the same folder (`.cas-*.wav.part`, made if the folder is
    /// not there yet), and it is renamed into place once whole.
    ///
    /// A writer that loses a race to another writer of the same name is
    /// not an error: the name is the hash of the content, so what is there
    /// is what this would have put there, and on Windows replacing a file
    /// somebody has open fails.
    pub fn put_with(
        &self,
        folder: AudioFolder,
        name: &AudioName,
        fill: impl FnOnce(&Path) -> Result<(), String>,
    ) -> Result<PathBuf, String> {
        let path = self.path(folder, name.as_str());
        if path.exists() {
            return Ok(path);
        }
        let tmp = self.temp_in(folder)?;
        fill(&tmp)?;
        match tmp.persist(&path) {
            Ok(()) => Ok(path),
            // Another writer of the same name got there first.
            Err(_) if path.is_file() => Ok(path),
            Err(e) => Err(format!("could not put the file in place: {}", e.error)),
        }
    }

    /// [`put_with`](Self::put_with) for a folder whose files can be checked
    /// against their name: an existing file is kept only if `verify` says it
    /// holds what `name` names, and is otherwise replaced, whole, by what
    /// `fill` writes (a temporary file renamed over it).
    ///
    /// An import of an upload into `derived/` checks only that a render can
    /// seek in the file under the name (`tools::tool::load`), so a copy an
    /// earlier version made of a file it cannot seek in is replaced.
    ///
    /// Only the clipboard can be checked against its name: a blob is float and reads
    /// back to exactly the samples its name hashes, while a `derived/` file
    /// is 16-bit PCM and its name is never recomputed from it (#620). Blobs
    /// written as 16-bit before #377 are still on disk; a replay pastes what
    /// the blob holds, so one that does not read back is replaced.
    ///
    /// The replace is a rename over the old file, so the name is never
    /// missing or half written. On Windows a rename over a file another
    /// process has open fails; that is an error here (the old blob stays),
    /// where writing over it in place used to succeed.
    pub fn put_verified(
        &self,
        folder: AudioFolder,
        name: &AudioName,
        verify: impl FnOnce(&Path) -> bool,
        fill: impl FnOnce(&Path) -> Result<(), String>,
    ) -> Result<PathBuf, String> {
        let path = self.path(folder, name.as_str());
        if path.is_file() && verify(&path) {
            return Ok(path);
        }
        let tmp = self.temp_in(folder)?;
        fill(&tmp)?;
        tmp.persist(&path)
            .map_err(|e| format!("could not put the file in place: {}", e.error))?;
        Ok(path)
    }

    /// Put a file whose name is known only once it is written, named by its
    /// bytes, header included ([`AudioName::of_file`]): a mixed-down
    /// track, whose WAV header holds the rate and channel count. `fill`
    /// writes a temporary file in `folder`; it is read, named and renamed
    /// into place, unless a file is already under that name, which is kept
    /// (the name is the content's). Nothing is left under any name if a step
    /// fails.
    pub fn put_named_by_content(
        &self,
        folder: AudioFolder,
        fill: impl FnOnce(&Path) -> Result<(), String>,
    ) -> Result<(AudioName, PathBuf), String> {
        let staged = self.stage_named_by_content(folder)?;
        fill(staged.path())?;
        staged.commit()
    }

    /// [`put_named_by_content`](Self::put_named_by_content) for a writer that
    /// fills its file over a long time and cannot hand the store a closure (a
    /// recording, which streams its take into the file while it runs, #1203,
    /// stages with [`stage_take`](Self::stage_take)).
    /// The answer holds a staging file in `folder` (`.cas-*.wav.part`); write
    /// it at [`StagedPut::path`], then [`StagedPut::commit`] names it by its
    /// bytes and renames it into place. Dropped uncommitted, the staging file
    /// is removed.
    ///
    /// A staging file younger than [`STALE_PUT_AGE`] is never swept, by its
    /// modification time, so a writer that holds one for longer than that
    /// keeps it young by writing to it (a recording flushes every second or
    /// so).
    pub fn stage_named_by_content(&self, folder: AudioFolder) -> Result<StagedPut, String> {
        Ok(StagedPut {
            store: self.clone(),
            folder,
            tmp: self.temp_in(folder)?,
        })
    }

    /// [`stage_named_by_content`](Self::stage_named_by_content) for a
    /// recording's take (#1240): its staging file in `clipboard/` has its own
    /// prefix (`.take-*.wav.part`), so the sweep that removes a killed
    /// writer's day-old staging files never takes it, and one a crash leaves
    /// behind is found again ([`interrupted_takes`](Self::interrupted_takes))
    /// and offered back to the person instead.
    pub fn stage_take(&self) -> Result<StagedPut, String> {
        let folder = AudioFolder::Clipboard;
        Ok(StagedPut {
            store: self.clone(),
            folder,
            tmp: self.temp_in_as(folder, TAKE_STAGING_PREFIX)?,
        })
    }

    /// The takes a recording left in `clipboard/` when the app stopped
    /// mid-take (a crash, a kill, a power cut) and that hold audio, oldest
    /// first (#1240). A staging file written in the last
    /// [`QUIET_TAKE_AGE`] at `now` is left out: a recording flushes its take
    /// about every second, so it may be one being recorded now. The caller
    /// leaves out the take it is recording itself.
    ///
    /// Each one's length is read from the file's size, not its header: the
    /// header is rewritten only once a second, so a take cut short holds up
    /// to a second more than its header says.
    pub fn interrupted_takes(&self, now: SystemTime) -> Vec<InterruptedTake> {
        let Ok(files) = self.files(AudioFolder::Clipboard) else {
            return Vec::new();
        };
        let mut takes: Vec<InterruptedTake> = files
            .into_iter()
            .filter(|f| is_take_staging(f.name()))
            .filter(|f| quiet(f, now))
            .filter_map(|f| {
                let shape = match TakeShape::read(f.path()) {
                    Ok(shape) => shape,
                    Err(e) => {
                        // Kept, and never swept with audio in it, but not
                        // offered: its header cannot be read.
                        tracing::warn!(file = %f.path().display(), error = %e,
                            "an interrupted recording could not be read");
                        return None;
                    }
                };
                let frames = shape.frames();
                (frames > 0).then(|| InterruptedTake {
                    file: f.name().to_string_lossy().into_owned(),
                    modified: f.modified(),
                    sample_rate: shape.sample_rate,
                    channels: shape.channels,
                    frames,
                })
            })
            .collect();
        takes.sort_by(|a, b| a.modified.cmp(&b.modified).then(a.file.cmp(&b.file)));
        takes
    }

    /// Put the interrupted take `file` (a name [`interrupted_takes`] gave)
    /// in place, as a finished recording is put: its header made to say how
    /// much audio the file holds (whole frames; a frame cut short at the end
    /// is dropped), then named by its bytes and renamed into place in
    /// `clipboard/`. Answers the name and the path.
    ///
    /// If a step fails the staging file stays where it is, so it is offered
    /// again. `file` must be the name of a take's staging file directly in
    /// `clipboard/`; anything else is refused.
    ///
    /// [`interrupted_takes`]: Self::interrupted_takes
    pub fn recover_take(&self, file: &str) -> Result<(AudioName, PathBuf), String> {
        let found = self.take_staging_file(file)?;
        if !quiet(&found, SystemTime::now()) {
            return Err(format!("{file:?} is still being written"));
        }
        TakeShape::repair(found.path())
            .map_err(|e| format!("could not read the interrupted recording: {e}"))?;
        let staged = StagedPut {
            store: self.clone(),
            folder: AudioFolder::Clipboard,
            tmp: tempfile::TempPath::try_from_path(found.path())
                .map_err(|e| format!("could not take up the interrupted recording: {e}"))?,
        };
        staged.commit_or_keep().map_err(|(e, _)| e)
    }

    /// The take's staging file named `file`, directly in `clipboard/`.
    fn take_staging_file(&self, file: &str) -> Result<OwnedFile, String> {
        if !is_take_staging(OsStr::new(file)) || file.contains(['/', '\\']) {
            return Err(format!("{file:?} is not an interrupted recording"));
        }
        self.files(AudioFolder::Clipboard)
            .map_err(|e| format!("could not read the project's recordings: {e}"))?
            .into_iter()
            .find(|f| f.name() == OsStr::new(file))
            .ok_or_else(|| format!("no interrupted recording {file:?} in this project"))
    }

    /// The file at `path`, if it is one the store may delete: a regular file
    /// (not a link, not a folder) **directly** in one of the store's folders
    /// of this project. `None` for anything else.
    ///
    /// The folder is the store's own ([`AudioFolder::dir`] of this project),
    /// and `path`'s parent is compared with each folder **by identity**
    /// ([`crate::live::identify`]: device and inode, or volume serial number
    /// and file id), never by spelling, so a path that only reads as one of
    /// them (`derived/../../take.wav`) is not in it, and one spelled another
    /// way (a link to the project, a case-folded name, the copy of a project
    /// read through [`crate::relocate`]) is. Identity needs no canonical
    /// path, which some volumes cannot give (ImDisk, vboxsf, WebDAV); the
    /// path returned is the canonical one where there is one, and the path as
    /// spelled where canonicalising fails for any reason but the file not
    /// being there ([`resolved_or_spelled`]). The file itself is not
    /// followed: a link in `derived/` is not the store's, whether it points
    /// into the folder or out of it (a caller that resolves a path before it
    /// asks, as compaction does, asks about the link's target), and neither
    /// is a file in a folder below one of them. A node can name any file
    /// (`load` references the user's own recording in place), and this is
    /// what keeps a deleter from taking one (#589).
    ///
    /// The answer says which folder: a deleter that works in one (compaction
    /// in `derived/`) checks it.
    ///
    /// A caller asking about many paths at once takes the folders' identities
    /// once with [`folders`](Self::folders) and asks [`Folders::owns`].
    pub fn owns(&self, path: &Path) -> Option<OwnedFile> {
        self.folders().owns(path)
    }

    /// The store's folders as they are now, identified once, for a caller
    /// that asks [`Folders::owns`] or [`Folders::folder_of`] about many
    /// paths in one go (the head's clips, a node's missing files). A folder
    /// made or removed after this is taken is not seen; take it again.
    pub fn folders(&self) -> Folders<'_> {
        Folders {
            store: self,
            ids: AudioFolder::ALL.map(|f| identity(&f.dir(&self.project_dir))),
        }
    }

    /// Every file the store may delete in `folder` ([`owns`](Self::owns)):
    /// the regular files directly in it, in no particular order. Empty when
    /// the folder is not there. A file that goes while it is listed is left
    /// out.
    pub fn files(&self, folder: AudioFolder) -> std::io::Result<Vec<OwnedFile>> {
        let spelled = folder.dir(&self.project_dir);
        let Some(real) = resolved_or_spelled(&spelled, std::fs::canonicalize(&spelled)) else {
            return Ok(Vec::new());
        };
        if !real.is_dir() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for entry in std::fs::read_dir(&real)? {
            if let Some(file) = owned_entry(folder, real.join(entry?.file_name())) {
                out.push(file);
            }
        }
        Ok(out)
    }

    /// Which of the store's folders `path` is directly in, whether or not a
    /// file is there. `path`'s parent is compared with each folder by
    /// identity ([`crate::live::identify`]), as [`owns`](Self::owns)
    /// compares, and by spelling only when neither of the two can be
    /// identified (a folder not made yet, or removed: there, the same
    /// spelling is the same place). It asks nothing about the file, so it is
    /// for a rebuild asking where a gone file belongs; a delete asks
    /// [`owns`](Self::owns).
    pub fn folder_of(&self, path: &Path) -> Option<AudioFolder> {
        self.folders().folder_of(path)
    }

    /// Which of the store's folders the folder `dir` is, by identity; `None`
    /// for any other folder, and for one that cannot be read. Save As asks it
    /// once per folder it copies.
    pub fn folder_at(&self, dir: &Path) -> Option<AudioFolder> {
        let id = identity(dir)?;
        AudioFolder::ALL
            .into_iter()
            .find(|f| identity(&f.dir(&self.project_dir)) == Some(id))
    }

    /// What a replay wrote into this store's `derived/` (a scratch project's),
    /// by every name a node may record for each file ([`Rebuilt`]). `nodes`
    /// are the scratch project's own: a clip of one that names a file this
    /// store wrote in `derived/` says, by its `content_hash`, what that file
    /// was called before #620. A folder that cannot be listed wrote nothing.
    pub fn rebuilt(&self, nodes: &[SessionNode]) -> Rebuilt {
        let produced: BTreeSet<OsString> = self
            .files(AudioFolder::Derived)
            .unwrap_or_default()
            .iter()
            .map(|f| f.name().to_os_string())
            .collect();
        let folders = self.folders();
        let mut legacy = BTreeMap::new();
        for clip in nodes
            .iter()
            .flat_map(|n| &n.state.tracks)
            .flat_map(|t| &t.clips)
        {
            let (Some(hash), Some(written)) = (clip.content_hash, clip.source_path.file_name())
            else {
                continue;
            };
            // Only what this store wrote: the step read the real project's
            // audio, and a clip naming that is not what the replay made.
            if !produced.contains(written)
                || folders.folder_of(&clip.source_path) != Some(AudioFolder::Derived)
            {
                continue;
            }
            let older = OsString::from(format!("{}.wav", legacy_stem(&hash)));
            if older != written {
                legacy.insert(older, written.to_os_string());
            }
        }
        Rebuilt {
            dir: AudioFolder::Derived.dir(&self.project_dir),
            produced,
            legacy,
        }
    }

    /// A temporary file in `folder` (`.cas-*.wav.part`), making the folder if
    /// it is not there yet, removed on drop unless it is persisted.
    fn temp_in(&self, folder: AudioFolder) -> Result<tempfile::TempPath, String> {
        self.temp_in_as(folder, PUT_STAGING_PREFIX)
    }

    /// [`temp_in`](Self::temp_in), its name starting with `prefix`.
    fn temp_in_as(&self, folder: AudioFolder, prefix: &str) -> Result<tempfile::TempPath, String> {
        let dir = folder.dir(&self.project_dir);
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("failed to create {}: {e}", dir.display()))?;
        Ok(tempfile::Builder::new()
            .prefix(prefix)
            .suffix(STAGING_SUFFIX)
            .tempfile_in(&dir)
            .map_err(|e| format!("failed to create a file in {}: {e}", dir.display()))?
            .into_temp_path())
    }
}

/// A file being written into a store folder, to be named by its bytes once it
/// is whole ([`AudioStore::stage_named_by_content`]).
#[derive(Debug)]
pub struct StagedPut {
    store: AudioStore,
    folder: AudioFolder,
    tmp: tempfile::TempPath,
}

impl StagedPut {
    /// Where to write the file: a staging file in the folder, which exists
    /// (empty) from the start.
    pub fn path(&self) -> &Path {
        &self.tmp
    }

    /// Name the file by its bytes ([`AudioName::of_file`]) and rename it into
    /// place, unless a file is already under that name, which is kept (the
    /// name is the content's). Answers the name and the path. Nothing is left
    /// under any name if a step fails.
    pub fn commit(self) -> Result<(AudioName, PathBuf), String> {
        self.commit_or_keep().map_err(|(e, _)| e)
    }

    /// [`commit`](Self::commit) for a file that cannot be made again (a
    /// recording): if a step fails, the staging file is kept where it is,
    /// under its staging name, and answered with the error, instead of being
    /// removed. A take's ([`AudioStore::stage_take`]) is then offered back
    /// when the project next opens; any other is removed by the orphan sweep
    /// once it is [`STALE_PUT_AGE`] old.
    pub fn commit_or_keep(self) -> Result<(AudioName, PathBuf), (String, Option<PathBuf>)> {
        let name = match AudioName::of_file(&self.tmp) {
            Ok(name) => name,
            Err(e) => {
                let kept = self.tmp.keep().ok();
                return Err((format!("could not read what was written: {e}"), kept));
            }
        };
        let path = self.store.path(self.folder, name.as_str());
        if path.is_file() {
            return Ok((name, path));
        }
        match self.tmp.persist(&path) {
            Ok(()) => Ok((name, path)),
            Err(_) if path.is_file() => Ok((name, path)),
            Err(e) => {
                let why = format!("could not put the file in place: {}", e.error);
                Err((why, e.path.keep().ok()))
            }
        }
    }
}

/// The identity of the folder `dir`, if it can be read.
fn identity(dir: &Path) -> Option<crate::live::FolderId> {
    crate::live::identify(dir).ok().map(|i| i.id())
}

/// `path`'s folder, `.` for a bare file name.
fn parent_of(path: &Path) -> &Path {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    }
}

/// A store's folders with their identities, read once
/// ([`AudioStore::folders`]).
#[derive(Debug)]
pub struct Folders<'a> {
    store: &'a AudioStore,
    /// Each of [`AudioFolder::ALL`]'s identity, `None` where it cannot be
    /// read (not made yet).
    ids: [Option<crate::live::FolderId>; 3],
}

impl Folders<'_> {
    /// [`AudioStore::owns`], against these identities.
    pub fn owns(&self, path: &Path) -> Option<OwnedFile> {
        let name = path.file_name()?;
        let parent = parent_of(path);
        let parent_id = identity(parent)?;
        let folder = AudioFolder::ALL
            .into_iter()
            .zip(self.ids)
            .find(|(_, id)| *id == Some(parent_id))?
            .0;
        let dir = resolved_or_spelled(parent, std::fs::canonicalize(parent))?;
        owned_entry(folder, dir.join(name))
    }

    /// [`AudioStore::folder_of`], against these identities.
    pub fn folder_of(&self, path: &Path) -> Option<AudioFolder> {
        path.file_name()?;
        let parent = parent_of(path);
        let parent_id = identity(parent);
        AudioFolder::ALL
            .into_iter()
            .zip(self.ids)
            .find(|(f, id)| match (parent_id, id) {
                (Some(a), Some(b)) => a == *b,
                (None, None) => parent == f.dir(&self.store.project_dir),
                _ => false,
            })
            .map(|(f, _)| f)
    }
}

/// What a path to delete is spelled as, from what canonicalising `spelled`
/// gave: the canonical path; `None` when nothing is there; and `spelled`
/// itself for any other failure, because some volumes cannot give a
/// canonical path for a file that is there (ImDisk, vboxsf and WebDAV, where
/// `realpath` or `GetFinalPathNameByHandleW` fails). Which folder a file is in
/// is decided by identity ([`AudioStore::owns`]), not by this path.
fn resolved_or_spelled(spelled: &Path, canonical: std::io::Result<PathBuf>) -> Option<PathBuf> {
    match canonical {
        Ok(path) => Some(path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => Some(spelled.to_path_buf()),
    }
}

/// What a replay wrote into its scratch project's `derived/`, answering to
/// every name a node may record for each file (#620), made by
/// [`AudioStore::rebuilt`].
///
/// A file answers to the name it has, and, when the clip that names it
/// records the blake3 of its samples alone as its `content_hash` (what every
/// edit has always stored there), to the name those samples had before #620,
/// which is the name a node written then records. Names are compared, never
/// worked out from a file: a `derived/` file holds 16-bit PCM, not the
/// samples as they were hashed. Nothing on disk is renamed and no stored op
/// says which scheme named a file, so this older name is recognised for as
/// long as a project written before #620 can be opened.
#[derive(Debug, Clone, Default)]
pub struct Rebuilt {
    /// The scratch project's `derived/`.
    dir: PathBuf,
    /// The files the replay wrote, by the names it gave them.
    produced: BTreeSet<OsString>,
    /// For a file in `produced` that an older build would have called
    /// something else: that older name, to the file's name.
    legacy: BTreeMap<OsString, OsString>,
}

impl Rebuilt {
    /// The files the replay wrote, by the names it gave them.
    pub fn produced(&self) -> &BTreeSet<OsString> {
        &self.produced
    }

    /// Every name a node may record for what the replay wrote: the names it
    /// gave the files, and the names an older build would have given them.
    /// A recorded name in this list is a name the replay rebuilt.
    pub fn names(&self) -> impl Iterator<Item = &OsString> {
        self.produced.iter().chain(self.legacy.keys())
    }

    /// The file that answers to the recorded file name `recorded`, if one
    /// does: the file of that name, or the one an older build would have
    /// called that.
    fn answering(&self, recorded: &OsStr) -> Option<PathBuf> {
        let written = if self.produced.contains(recorded) {
            recorded
        } else {
            self.legacy.get(recorded)?.as_os_str()
        };
        Some(self.dir.join(written))
    }

    /// Put the file that answers to `recorded` (a file name a node records)
    /// into `into`'s `derived/` under that recorded name, through
    /// [`AudioStore::put_with`]: whole or not at all, and a file already
    /// there is kept. The recorded name is the one the node reads, so a node
    /// written before #620 has its file back under its older name. `Ok(None)`
    /// when no file the replay wrote answers to it: the replay did not
    /// reproduce what the node names.
    pub fn put_back(&self, recorded: &OsStr, into: &AudioStore) -> Result<Option<PathBuf>, String> {
        let (Some(from), Some(name)) = (self.answering(recorded), AudioName::of_recorded(recorded))
        else {
            return Ok(None);
        };
        let place = into.path(AudioFolder::Derived, name.as_str());
        // `put_with` keeps whatever is under the name; something there that
        // is not a file (a folder, a link to one) would be kept too, and the
        // rebuild would then report an edit that is not deterministic.
        if place.exists() && !place.is_file() {
            return Err(format!(
                "cannot put {} back: something that is not a file is there",
                place.display()
            ));
        }
        into.put_with(AudioFolder::Derived, &name, |tmp| {
            copy_whole(&from, tmp)
                .map(drop)
                .map_err(|e| format!("could not put {} back: {e}", place.display()))
        })
        .map(Some)
    }
}

/// Copy `from` onto `to`, whole and synced to the disk; how many bytes.
fn copy_whole(from: &Path, to: &Path) -> io::Result<u64> {
    let mut src = std::fs::File::open(from)?;
    let mut dst = std::fs::File::create(to)?;
    let bytes = io::copy(&mut src, &mut dst)?;
    dst.sync_all()?;
    Ok(bytes)
}

/// How a copy into the project ([`Counterpart::copy_in`]) names its staging
/// file: `.repair-*.wav.part`. Its own prefix, because a killed copy's
/// staging files in `clipboard/` and `generated/` are removed by that prefix
/// ([`AudioDeleter::remove_copy_leftovers`]), which a writer's `.cas-` one
/// is not: a writer may hold no handle on the project (a punch-in's take).
const COPY_STAGING_PREFIX: &str = ".repair-";
const STAGING_SUFFIX: &str = ".wav.part";

/// How a put ([`AudioStore::put_with`] and the others) names its staging file:
/// `.cas-*.wav.part`, removed on drop unless it is renamed into place, so one
/// is left only by a writer that was killed mid-write.
const PUT_STAGING_PREFIX: &str = ".cas-";

/// How old a put's staging file in `clipboard/` or `generated/` must be before
/// it counts as left behind ([`AudioDeleter::remove_stale_put_leftovers`]): a
/// day. A writer there may hold no handle on the project (a punch-in stores its
/// take with `store_clipboard_blob` while holding none), so the staged check
/// cannot tell a file being written from a leftover; age can, since a writer
/// there either finishes in minutes (a punch-in's region is at most 300 s, with
/// at most 30 s each side) or keeps its file's modification time fresh (a
/// recording flushes its take about every second, #1203).
pub const STALE_PUT_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// How a recording names its take's staging file in `clipboard/`
/// ([`AudioStore::stage_take`]): `.take-*.wav.part`. Its own prefix, so no
/// sweep that removes a put's leftovers by age takes one with audio in it: a
/// take cannot be recorded again, so one a crash leaves is offered back
/// ([`AudioStore::interrupted_takes`]) and goes only when the person says
/// ([`AudioDeleter::discard_take`]), or once it is a day old if it holds no
/// audio at all.
const TAKE_STAGING_PREFIX: &str = ".take-";

/// How long a take's staging file must have gone unwritten before it counts
/// as interrupted ([`AudioStore::interrupted_takes`]): a recording rewrites
/// its take about every second (#1203), so ten seconds of quiet is a take no
/// recorder is writing.
pub const QUIET_TAKE_AGE: Duration = Duration::from_secs(10);

/// Whether the take's staging file `file` has gone unwritten for
/// [`QUIET_TAKE_AGE`] at `now`, or is dated after `now` (a clock set back: no
/// recorder is writing it now).
fn quiet(file: &OwnedFile, now: SystemTime) -> bool {
    !matches!(now.duration_since(file.modified()), Ok(age) if age < QUIET_TAKE_AGE)
}

/// Whether `name` is a take's staging file ([`TAKE_STAGING_PREFIX`]). Save
/// As leaves these behind: a take in progress, or one a crash left, belongs
/// to the project it was recorded in, where it is offered back.
pub fn is_take_staging(name: &OsStr) -> bool {
    let name = name.to_string_lossy();
    name.starts_with(TAKE_STAGING_PREFIX) && name.ends_with(STAGING_SUFFIX)
}

/// Whether `name` is any staging file the audio store makes: a put's
/// (`.cas-`), a copy's (`.repair-`) or a take's (`.take-`), each ending in
/// `.wav.part`. None of them is audio a node names yet, so a project
/// archive leaves them all out (`app_core::archive`).
pub fn is_staging_file(name: &OsStr) -> bool {
    let name = name.to_string_lossy();
    name.ends_with(STAGING_SUFFIX)
        && [PUT_STAGING_PREFIX, COPY_STAGING_PREFIX, TAKE_STAGING_PREFIX]
            .iter()
            .any(|prefix| name.starts_with(prefix))
}

/// A take a recording left behind when the app stopped mid-take
/// ([`AudioStore::interrupted_takes`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterruptedTake {
    /// Its staging file's name in `clipboard/`, which
    /// [`AudioStore::recover_take`] and [`AudioDeleter::discard_take`] take.
    pub file: String,
    /// When it was last written: about when the recording stopped.
    pub modified: SystemTime,
    pub sample_rate: u32,
    pub channels: u16,
    /// How many whole frames the file holds.
    pub frames: u64,
}

impl InterruptedTake {
    /// How long it is, in seconds.
    pub fn duration_sec(&self) -> f64 {
        self.frames as f64 / f64::from(self.sample_rate.max(1))
    }
}

/// Where a take's samples are in its WAV file, read from the header's
/// chunks, and how much audio the file holds by its size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TakeShape {
    sample_rate: u32,
    channels: u16,
    /// Bytes per frame.
    block_align: u16,
    /// Where the `data` chunk's samples start.
    data_start: u64,
    /// The file's size.
    len: u64,
}

impl TakeShape {
    /// The shape of the WAV file at `path`: its `fmt ` chunk, then the start
    /// of its `data` chunk, walking the chunks between.
    fn read(path: &Path) -> io::Result<Self> {
        use std::io::{Read, Seek, SeekFrom};
        let bad = |why: &str| io::Error::new(io::ErrorKind::InvalidData, why.to_string());
        let mut f = std::fs::File::open(path)?;
        let len = f.metadata()?.len();
        let mut riff = [0u8; 12];
        f.read_exact(&mut riff)?;
        if &riff[0..4] != b"RIFF" || &riff[8..12] != b"WAVE" {
            return Err(bad("not a WAV file"));
        }
        let mut fmt: Option<(u16, u32, u16)> = None;
        let mut at: u64 = 12;
        loop {
            let mut head = [0u8; 8];
            f.seek(SeekFrom::Start(at))?;
            f.read_exact(&mut head)?;
            let size = u64::from(u32::from_le_bytes([head[4], head[5], head[6], head[7]]));
            let body = at + 8;
            match &head[0..4] {
                b"fmt " => {
                    let mut b = [0u8; 16];
                    f.read_exact(&mut b)?;
                    let channels = u16::from_le_bytes([b[2], b[3]]);
                    let sample_rate = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
                    let block_align = u16::from_le_bytes([b[12], b[13]]);
                    // The last before the samples, as hound and the
                    // buffered decoder take it.
                    fmt = Some((channels, sample_rate, block_align));
                }
                b"data" => {
                    let (channels, sample_rate, block_align) =
                        fmt.ok_or_else(|| bad("no format before the samples"))?;
                    if channels == 0 || sample_rate == 0 || block_align == 0 {
                        return Err(bad("a format with no frames"));
                    }
                    return Ok(Self {
                        sample_rate,
                        channels,
                        block_align,
                        data_start: body,
                        len,
                    });
                }
                _ => {}
            }
            // A chunk's body is padded to an even length.
            at = body + size + (size & 1);
            if at >= len {
                return Err(bad("no samples"));
            }
        }
    }

    /// The bytes of samples the file holds, whole frames only, within what a
    /// WAV header can count.
    fn data_bytes(&self) -> u64 {
        let held = self.len.saturating_sub(self.data_start);
        let max = u64::from(u32::MAX) - self.data_start;
        let held = held.min(max);
        held - held % u64::from(self.block_align)
    }

    /// The whole frames the file holds.
    fn frames(&self) -> u64 {
        self.data_bytes() / u64::from(self.block_align)
    }

    /// Make the header of the take at `path` say how much audio it holds:
    /// the RIFF and `data` sizes written from the file's size, and a frame
    /// cut short at the end dropped. What was written before the header's
    /// last rewrite is not touched.
    fn repair(path: &Path) -> io::Result<()> {
        use std::io::{Seek, SeekFrom, Write};
        let shape = Self::read(path)?;
        let data = shape.data_bytes();
        if data == 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "no audio in it"));
        }
        // Only a frame cut short may go, never audio past what a header can
        // count (a recording stops well short of that, #1203).
        if shape.len - (shape.data_start + data) >= u64::from(shape.block_align) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "more audio than a WAV header can count",
            ));
        }
        let end = shape.data_start + data;
        let mut f = std::fs::OpenOptions::new().write(true).open(path)?;
        f.set_len(end)?;
        let riff = u32::try_from(end - 8).map_err(io::Error::other)?;
        let data = u32::try_from(data).map_err(io::Error::other)?;
        f.seek(SeekFrom::Start(4))?;
        f.write_all(&riff.to_le_bytes())?;
        f.seek(SeekFrom::Start(shape.data_start - 4))?;
        f.write_all(&data.to_le_bytes())?;
        f.sync_all()
    }
}

/// Copy the WAV at `from`, whose `data` chunk says it holds more than the
/// file does (a copy cut short, a recording a crash stopped), to `to` with a
/// header that counts what it holds: its chunks up to the samples as they
/// are, then the whole frames the file holds, a frame cut short at the end
/// dropped, and the RIFF and `data` sizes written to match (with the pad
/// byte an odd-sized chunk takes). The samples keep their format and depth,
/// and the copy is never bigger than `from` plus that pad byte.
///
/// The same repair a recovered take gets ([`AudioStore::recover_take`]),
/// made on a copy. A file whose `data` chunk fits in it is refused: what
/// follows its samples is other chunks, not audio.
pub fn copy_cut_short_wav(from: &Path, to: &Path) -> io::Result<u64> {
    use std::io::{Read, Seek, SeekFrom, Write};
    let bad = |why: &str| io::Error::new(io::ErrorKind::InvalidData, why.to_string());
    let shape = TakeShape::read(from)?;
    let mut src = std::fs::File::open(from)?;
    let mut said = [0u8; 4];
    src.seek(SeekFrom::Start(shape.data_start - 4))?;
    src.read_exact(&mut said)?;
    if shape.data_start + u64::from(u32::from_le_bytes(said)) <= shape.len {
        return Err(bad("its samples are all there"));
    }
    let data = shape.data_bytes();
    if data == 0 {
        return Err(bad("no audio in it"));
    }
    let pad = data & 1;
    let riff = u32::try_from(shape.data_start + data + pad - 8).map_err(io::Error::other)?;
    let size = u32::try_from(data).map_err(io::Error::other)?;
    src.seek(SeekFrom::Start(0))?;
    let mut out = io::BufWriter::new(std::fs::File::create(to)?);
    io::copy(&mut (&mut src).take(shape.data_start + data), &mut out)?;
    if pad == 1 {
        out.write_all(&[0])?;
    }
    let mut out = out.into_inner().map_err(|e| e.into_error())?;
    out.seek(SeekFrom::Start(4))?;
    out.write_all(&riff.to_le_bytes())?;
    out.seek(SeekFrom::Start(shape.data_start - 4))?;
    out.write_all(&size.to_le_bytes())?;
    out.sync_all()?;
    Ok(shape.data_start + data + pad)
}

/// Put what `fill` writes at `to`, by way of a staging file beside it
/// (`.repair-*.wav.part`) synced and renamed over `to` once whole. Nothing is
/// left at `to`, nor a staging file, when `fill` or the rename fails.
fn put_staged(
    to: &Path,
    fill: impl FnOnce(&mut std::fs::File) -> io::Result<u64>,
) -> io::Result<u64> {
    let parent = to
        .parent()
        .ok_or_else(|| io::Error::other("the destination has no folder"))?;
    std::fs::create_dir_all(parent)?;
    let mut part = tempfile::Builder::new()
        .prefix(COPY_STAGING_PREFIX)
        .suffix(STAGING_SUFFIX)
        .tempfile_in(parent)?;
    let bytes = fill(part.as_file_mut())?;
    part.as_file().sync_all()?;
    part.persist(to).map_err(|e| e.error)?;
    Ok(bytes)
}

/// Where this project keeps a file a clip names in another project's store
/// folder: the same name, in this project's folder of the same kind
/// (`session::relocate`, rule 1), whether or not either file is there. Made
/// only inside `session`, by `Store::counterpart` (the store's `Rebinder`), for
/// the store's own project, so a copy into the project goes to a place the
/// store worked out, never one a caller spelled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counterpart {
    folder: AudioFolder,
    path: PathBuf,
}

impl Counterpart {
    pub(crate) fn new(folder: AudioFolder, path: PathBuf) -> Self {
        Self { folder, path }
    }

    /// The store's folder it is in.
    pub fn folder(&self) -> AudioFolder {
        self.folder
    }

    /// Where it is: this project's folder as the store spells it, and the
    /// name.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Copy `from`, the other project's file of this name, here (#612): by
    /// way of a staging file beside it, renamed into place only when whole
    /// and only if nothing is here by then, keeping `from`'s modification
    /// time (which the history sweep takes the oldest by). How many bytes;
    /// `Ok(None)` when a file was here first, which is kept: the name is the
    /// content's, so it is the file the clip names.
    ///
    /// The rename is `tempfile`'s no-replace rename, and a hard link where
    /// the volume refuses that; on a volume that allows neither (some FAT and
    /// network volumes) it is an error, and nothing is written.
    pub fn copy_in(&self, from: &Path) -> io::Result<Option<u64>> {
        let parent = self
            .path
            .parent()
            .ok_or_else(|| io::Error::other("the destination has no folder"))?;
        std::fs::create_dir_all(parent)?;
        let mut part = tempfile::Builder::new()
            .prefix(COPY_STAGING_PREFIX)
            .suffix(STAGING_SUFFIX)
            .tempfile_in(parent)?;
        let mut src = std::fs::File::open(from)?;
        let bytes = io::copy(&mut src, part.as_file_mut())?;
        if let Ok(mtime) = src.metadata().and_then(|m| m.modified()) {
            let _ = part.as_file().set_modified(mtime);
        }
        part.as_file().sync_all()?;
        match part.persist_noclobber(&self.path) {
            Ok(_) => Ok(Some(bytes)),
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => Ok(None),
            Err(e) => Err(e.error),
        }
    }
}

/// `path` as an [`OwnedFile`] of `folder`, if it is a regular file.
fn owned_entry(folder: AudioFolder, path: PathBuf) -> Option<OwnedFile> {
    let meta = std::fs::symlink_metadata(&path).ok()?;
    meta.file_type().is_file().then(|| OwnedFile {
        folder,
        bytes: meta.len(),
        modified: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        path,
    })
}

/// A file the store may delete, as [`AudioStore::owns`] or
/// [`AudioStore::files`] found it. Only they make one, so
/// [`AudioDeleter::remove`] is never handed a path somebody spelled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedFile {
    folder: AudioFolder,
    path: PathBuf,
    bytes: u64,
    modified: SystemTime,
}

impl OwnedFile {
    /// The store's folder it is in.
    pub fn folder(&self) -> AudioFolder {
        self.folder
    }

    /// Where it is: the folder as the file system resolves it (as spelled on
    /// a volume that cannot resolve it), and the file's name.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Its file name.
    pub fn name(&self) -> &OsStr {
        self.path.file_name().unwrap_or_default()
    }

    /// Where it is relative to its project's folder
    /// (`.audiograph/derived/<name>`, `generated/<name>`, ...): where a copy
    /// of the project holds it.
    pub fn in_project(&self) -> PathBuf {
        self.folder.dir(Path::new("")).join(self.name())
    }

    /// Copy this file into `into`'s folder of the same kind, under the same
    /// name: Save As copying the project's audio into the new folder (#571).
    /// By way of a staging file in that folder (`.repair-*.wav.part`, which
    /// the copy's own sweeps remove if this is cut short), renamed into place
    /// once whole and synced, so a copy that is killed or runs out of disk
    /// never leaves part of a file under a name that is trusted on sight (a
    /// rebuild would take it for the audio and never write it again). The
    /// file's permissions go with it, as `std::fs::copy` takes them. How many
    /// bytes.
    ///
    /// The rename replaces: the destination is a new project that only this
    /// copy writes (Save As refuses a folder that is not empty), and a rename
    /// that replaces works on every volume, where a no-replace one does not.
    pub fn copy_into(&self, into: &AudioStore) -> io::Result<u64> {
        let to = self.folder.dir(&into.project_dir).join(self.name());
        let mut src = std::fs::File::open(&self.path)?;
        let permissions = src.metadata()?.permissions();
        put_staged(&to, |part| {
            let bytes = io::copy(&mut src, part)?;
            part.set_permissions(permissions)?;
            Ok(bytes)
        })
    }

    /// Its size when it was found.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// When it was last written, as it was found; the epoch if the file
    /// system does not say.
    pub fn modified(&self) -> SystemTime {
        self.modified
    }
}

/// Leave to delete the project's audio (#719 stage 3a, #421, #566): handed
/// out by [`Store::audio_deleter`] only while no handle on the project is
/// staged, and asked again at every delete.
///
/// A staged handle is an edit running off the store's lock (it has written
/// its output and no node names it yet, so a sweep would take it for an
/// orphan), Save As copying the project's audio (#571), or a repair copying
/// audio in from the project this one was copied from (#612). The count is
/// the folder's, shared by every `Store` on it ([`Store::staged_in_flight`]),
/// and it cannot go up from the store this was made from while its lock is
/// held; asking again before each delete also covers a stage begun from
/// another `Store` on the folder meanwhile.
pub struct AudioDeleter<'a> {
    store: &'a Store,
    audio: AudioStore,
}

impl std::fmt::Debug for AudioDeleter<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioDeleter")
            .field("audio", &self.audio)
            .finish_non_exhaustive()
    }
}

impl AudioDeleter<'_> {
    /// The store whose files this deletes.
    pub fn audio(&self) -> &AudioStore {
        &self.audio
    }

    /// Delete `file`, if it is still this project's
    /// ([`AudioStore::owns`], in the same folder) and no handle on the
    /// project has been staged since. Whether it was deleted; a file that is
    /// not, for any reason, is left as it is.
    pub fn remove(&self, file: &OwnedFile) -> bool {
        self.remove_if(file, |_| true)
    }

    /// [`remove`](Self::remove), when `still` holds for the file as it is at
    /// the delete (its size and time read again, not as `file` found them).
    fn remove_if(&self, file: &OwnedFile, still: impl FnOnce(&OwnedFile) -> bool) -> bool {
        if self.store.staged_in_flight() > 0 {
            return false;
        }
        match self.audio.owns(&file.path) {
            Some(now) if now.folder == file.folder && still(&now) => {
                std::fs::remove_file(&now.path).is_ok()
            }
            _ => false,
        }
    }

    /// Remove the staging files a copy into the project
    /// ([`Counterpart::copy_in`]) left in `clipboard/` and `generated/` when
    /// the app was killed mid-copy (the orphan sweep removes those in
    /// `derived/`); how many went. A copy running now holds a staged handle,
    /// so while it runs this deleter is not handed out, or refuses at the
    /// delete. A file that cannot be removed is left for the next open.
    pub fn remove_copy_leftovers(&self) -> usize {
        let mut removed = 0;
        for folder in [AudioFolder::Clipboard, AudioFolder::Generated] {
            let Ok(files) = self.audio.files(folder) else {
                continue;
            };
            for file in files {
                let name = file.name().to_string_lossy();
                if name.starts_with(COPY_STAGING_PREFIX)
                    && name.ends_with(STAGING_SUFFIX)
                    && self.remove(&file)
                {
                    removed += 1;
                }
            }
        }
        removed
    }

    /// Remove the staging files a put ([`AudioStore::put_with`],
    /// `.cas-*.wav.part`) left in `clipboard/` and `generated/` when its writer
    /// was killed mid-write, once they are [`STALE_PUT_AGE`] old at `now`; how
    /// many went. Run with the orphan sweep as a project opens (which removes
    /// those in `derived/`, at any age, since no node names them).
    ///
    /// Age is the test because a writer there may hold no staged handle (a
    /// punch-in's take), so a young file may be one being written now. Each
    /// delete is [`remove`](Self::remove)'s, with the age read again from the
    /// file at the delete: nothing goes while a handle is staged, and nothing
    /// that is not this project's file in that folder. A file whose time is
    /// after `now` (a clock set back) is not old, and is kept.
    pub fn remove_stale_put_leftovers(&self, now: SystemTime) -> usize {
        let stale = |file: &OwnedFile| {
            now.duration_since(file.modified())
                .is_ok_and(|age| age >= STALE_PUT_AGE)
        };
        // A take's staging file goes by age only when it holds no audio (the
        // app stopped before the first samples reached the disk): one with
        // audio is offered back, and goes only when the person says (#1240).
        let empty_take = |file: &OwnedFile| {
            is_take_staging(file.name())
                && (file.bytes() == 0
                    || TakeShape::read(file.path()).is_ok_and(|shape| shape.frames() == 0))
        };
        let mut removed = 0;
        for folder in [AudioFolder::Clipboard, AudioFolder::Generated] {
            let Ok(files) = self.audio.files(folder) else {
                continue;
            };
            for file in files {
                let name = file.name().to_string_lossy();
                let put = name.starts_with(PUT_STAGING_PREFIX) && name.ends_with(STAGING_SUFFIX);
                if (put || empty_take(&file))
                    && stale(&file)
                    && self.remove_if(&file, |now| stale(now) && (put || empty_take(now)))
                {
                    removed += 1;
                }
            }
        }
        removed
    }

    /// Delete the interrupted take `file` (a name
    /// [`AudioStore::interrupted_takes`] gave) because the person chose to
    /// discard it (#1240). Whether it was deleted: not while a handle on the
    /// project is staged, not for a name that is not a take's staging file
    /// directly in `clipboard/`, and not for one written in the last
    /// [`QUIET_TAKE_AGE`] (read again at the delete).
    pub fn discard_take(&self, file: &str) -> bool {
        let still_quiet = |f: &OwnedFile| quiet(f, SystemTime::now());
        self.audio
            .take_staging_file(file)
            .is_ok_and(|found| still_quiet(&found) && self.remove_if(&found, still_quiet))
    }
}

impl Store {
    /// This project's audio store.
    pub fn audio_store(&self) -> AudioStore {
        AudioStore::new(self.project_dir())
    }

    /// Leave to delete this project's audio, or `None` while a handle on the
    /// project is staged ([`AudioDeleter`]), and always `None` for a store
    /// that only reads ([`Store::open_read_only`]): a reader works beside the
    /// live store and does not hold its lock, so nothing it read is known to
    /// still hold. Every deleter of the project's audio starts here: the
    /// sweeps and compaction in `tools::reclaim`, and a repair's leftovers.
    pub fn audio_deleter(&self) -> Option<AudioDeleter<'_>> {
        (!self.is_read_only() && self.staged_in_flight() == 0).then(|| AudioDeleter {
            store: self,
            audio: self.audio_store(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::EnvelopeFrames;

    /// 4,800 samples of `sin(i * 0.01)`, the buffer the golden names below
    /// were taken from on main before this module existed.
    fn samples() -> Vec<f32> {
        // Exact IEEE arithmetic, so every platform builds the same bits
        // (`f32::sin` goes to the platform's libm, which rounds differently).
        (0..4800u32)
            .map(|i| ((i * 37) % 20_000) as f32 / 10_000.0 - 1.0)
            .collect()
    }

    /// A name for the store's own tests, which put files that are not audio.
    fn x() -> AudioName {
        AudioName("x".to_string())
    }

    const MONO_48K: &str = "ccbf40d3cc7e60382546ede040961f2320fd34a66db88b5b8e836723d6eb20f5";
    const STEREO_24K: &str = "2294fd7465418a3893b8c08bb357ca25296aeca43b67a5d86e34515792ddd553";
    const LEGACY: &str = "40dd2e135154bdb28cfa008dea44526caf12c5f92cf4f7e1ba88098c99372efe";

    #[test]
    fn audio_hash_names_are_unchanged() {
        let s = samples();
        assert_eq!(audio_hash(&s, 48_000, 1), MONO_48K);
        assert_eq!(audio_hash(&s, 24_000, 2), STEREO_24K);
        assert_ne!(MONO_48K, STEREO_24K, "the layout is part of the name");
    }

    #[test]
    fn legacy_names_are_unchanged() {
        let s = samples();
        assert_eq!(legacy_sample_hash_name(&s), LEGACY);
        assert_eq!(legacy_stem(&legacy_sample_hash(&s)), LEGACY);
    }

    #[test]
    fn legacy_name_ignores_layout() {
        let s = samples();
        // The same samples at two layouts get two names now; the older name
        // takes the samples alone (no rate, no channel count), so both
        // layouts shared it: the bug #620 fixed, and the reason nothing may
        // write one.
        assert_ne!(audio_hash(&s, 48_000, 1), audio_hash(&s, 24_000, 2));
        assert_ne!(legacy_sample_hash_name(&s), audio_hash(&s, 48_000, 1));
        assert_ne!(legacy_sample_hash_name(&s), audio_hash(&s, 24_000, 2));
    }

    #[test]
    fn folders_are_where_they_were() {
        let project = Path::new("proj");
        assert_eq!(
            AudioFolder::Derived.dir(project),
            project.join(".audiograph").join("derived")
        );
        assert_eq!(
            AudioFolder::Clipboard.dir(project),
            project.join(".audiograph").join("clipboard")
        );
        assert_eq!(
            AudioFolder::Generated.dir(project),
            project.join("generated")
        );
        let names: Vec<_> = AudioFolder::ALL.iter().map(|f| f.name()).collect();
        assert_eq!(names, ["derived", "clipboard", "generated"]);
        let store = AudioStore::new(project);
        assert_eq!(
            store.path(AudioFolder::Derived, "abc"),
            project.join(".audiograph").join("derived").join("abc.wav")
        );
    }

    #[test]
    fn put_keeps_a_file_already_there() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioStore::new(dir.path());
        let path = store.path(AudioFolder::Derived, "x");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"first").unwrap();
        let got = store
            .put_with(AudioFolder::Derived, &x(), |_| {
                panic!("fill must not run for a name that is there")
            })
            .unwrap();
        assert_eq!(got, path);
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
    }

    #[test]
    fn a_fill_that_fails_leaves_nothing_under_the_name() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioStore::new(dir.path());
        let err = store
            .put_with(AudioFolder::Derived, &x(), |tmp| {
                std::fs::write(tmp, b"half").unwrap();
                Err("disk full".to_string())
            })
            .unwrap_err();
        assert_eq!(err, "disk full");
        assert!(!store.path(AudioFolder::Derived, "x").exists());
        let left: Vec<_> = std::fs::read_dir(AudioFolder::Derived.dir(dir.path()))
            .unwrap()
            .flatten()
            .collect();
        assert!(left.is_empty(), "no .part left behind: {left:?}");
    }

    #[test]
    fn a_lost_race_is_ok() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioStore::new(dir.path());
        let path = store.path(AudioFolder::Derived, "x");
        // Another writer puts the same name there while this one fills.
        let got = store
            .put_with(AudioFolder::Derived, &x(), |tmp| {
                std::fs::write(&path, b"whole").unwrap();
                std::fs::write(tmp, b"whole").unwrap();
                Ok(())
            })
            .unwrap();
        assert_eq!(got, path);
        assert_eq!(std::fs::read(&path).unwrap(), b"whole");
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names.len(), 1, "no .part left behind: {names:?}");
    }

    #[test]
    fn put_creates_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioStore::new(dir.path());
        assert!(!AudioFolder::Generated.dir(dir.path()).exists());
        let got = store
            .put_with(AudioFolder::Generated, &x(), |tmp| {
                std::fs::write(tmp, b"audio").map_err(|e| e.to_string())
            })
            .unwrap();
        assert_eq!(got, dir.path().join("generated").join("x.wav"));
        assert_eq!(std::fs::read(&got).unwrap(), b"audio");
    }

    #[test]
    fn names_are_unchanged() {
        let s = samples();
        assert_eq!(AudioName::of_samples(&s, 48_000, 1).as_str(), MONO_48K);
        assert_eq!(AudioName::of_samples(&s, 24_000, 2).as_str(), STEREO_24K);
        // A mixed-down track: the blake3 of the WAV's bytes, header included.
        let bytes = b"RIFF....WAVEfmt the whole file";
        assert_eq!(
            AudioName::of_file_bytes(bytes).as_str(),
            blake3::hash(bytes).to_hex().as_str()
        );
        // A lane copy: `track-` and the blake3 of the render generation and
        // the clip descriptors. No node names a lane copy, so a new
        // generation only makes the lanes draw again (#1379).
        let clip = Clip {
            source_path: PathBuf::from("take.wav"),
            start_in_track: 10,
            source_offset: 20,
            length: 30,
            content_hash: None,
            time_stretch_factor: None,
            pitch_shift_semitones: None,
            beat_grid: None,
            volume_envelope: Vec::new(),
            volume_envelope_frames: EnvelopeFrames::default(),
        };
        let mut hasher = blake3::Hasher::new();
        hasher.update(&RENDER_GENERATION.to_le_bytes());
        hasher.update(b"take.wav");
        hasher.update(&10u64.to_le_bytes());
        hasher.update(&20u64.to_le_bytes());
        hasher.update(&30u64.to_le_bytes());
        assert_eq!(
            AudioName::of_lane(std::slice::from_ref(&clip)).as_str(),
            format!("track-{}", hasher.finalize().to_hex())
        );
    }

    #[test]
    fn put_verified_keeps_a_file_that_checks_out() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioStore::new(dir.path());
        let path = store.path(AudioFolder::Clipboard, "x");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"good").unwrap();
        let got = store
            .put_verified(
                AudioFolder::Clipboard,
                &x(),
                |p| std::fs::read(p).unwrap() == b"good",
                |_| panic!("fill must not run for a file that checks out"),
            )
            .unwrap();
        assert_eq!(got, path);
        assert_eq!(std::fs::read(&path).unwrap(), b"good");
    }

    #[test]
    fn put_verified_replaces_a_file_that_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioStore::new(dir.path());
        let path = store.path(AudioFolder::Clipboard, "x");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"lossy").unwrap();
        store
            .put_verified(
                AudioFolder::Clipboard,
                &x(),
                |p| std::fs::read(p).unwrap() == b"good",
                |tmp| std::fs::write(tmp, b"good").map_err(|e| e.to_string()),
            )
            .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"good");
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names.len(), 1, "no .part left behind: {names:?}");
    }

    #[test]
    fn put_verified_keeps_the_old_file_when_the_new_one_cannot_be_written() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioStore::new(dir.path());
        let path = store.path(AudioFolder::Clipboard, "x");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"lossy").unwrap();
        let err = store
            .put_verified(
                AudioFolder::Clipboard,
                &x(),
                |_| false,
                |tmp| {
                    std::fs::write(tmp, b"ha").unwrap();
                    Err("disk full".to_string())
                },
            )
            .unwrap_err();
        assert_eq!(err, "disk full");
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"lossy",
            "never half replaced"
        );
    }

    /// The name read in pieces is the name of the whole: a file larger than
    /// one read, so the pieces join (#1201: a take is not read whole).
    #[test]
    fn a_file_named_in_pieces_has_the_name_of_its_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.wav");
        let bytes: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();

        assert_eq!(
            AudioName::of_file(&path).unwrap(),
            AudioName::of_file_bytes(&bytes)
        );
    }

    #[test]
    fn put_named_by_content_names_the_file_after_it_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioStore::new(dir.path());
        let fill = |tmp: &Path| std::fs::write(tmp, b"mixdown").map_err(|e| e.to_string());
        let (name, path) = store
            .put_named_by_content(AudioFolder::Generated, fill)
            .unwrap();
        assert_eq!(name, AudioName::of_file_bytes(b"mixdown"));
        assert_eq!(path, store.path_of(AudioFolder::Generated, &name).as_path());
        assert_eq!(std::fs::read(&path).unwrap(), b"mixdown");
        // The same content again: the file there is kept, nothing left over.
        let (again, _) = store
            .put_named_by_content(AudioFolder::Generated, fill)
            .unwrap();
        assert_eq!(again, name);
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names.len(), 1, "no .part left behind: {names:?}");
    }

    /// A staged put is written over time at its path, then named by its
    /// bytes; one dropped uncommitted leaves nothing behind (#1203).
    #[test]
    fn a_staged_put_is_named_when_committed_and_gone_when_dropped() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let store = AudioStore::new(dir.path());
        let staged = store
            .stage_named_by_content(AudioFolder::Clipboard)
            .unwrap();
        assert!(
            staged.path().is_file(),
            "the staging file exists from the start"
        );
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(staged.path())
            .unwrap();
        f.write_all(b"take ").unwrap();
        f.write_all(b"one").unwrap();
        drop(f);
        let (name, path) = staged.commit().unwrap();
        assert_eq!(name, AudioName::of_file_bytes(b"take one"));
        assert_eq!(std::fs::read(&path).unwrap(), b"take one");

        let dropped = store
            .stage_named_by_content(AudioFolder::Clipboard)
            .unwrap();
        std::fs::write(dropped.path(), b"cut short").unwrap();
        drop(dropped);
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names.len(), 1, "only the committed take: {names:?}");
    }

    /// A staged recording that cannot be put in place is kept, not removed,
    /// and the error says where (#1203): a take cannot be recorded again.
    #[test]
    fn a_staged_put_that_cannot_be_placed_is_kept_when_asked() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioStore::new(dir.path());
        let staged = store
            .stage_named_by_content(AudioFolder::Clipboard)
            .unwrap();
        std::fs::write(staged.path(), b"one take").unwrap();
        // A folder (not empty) where the file would go: the rename fails.
        let name = AudioName::of_file_bytes(b"one take");
        let blocked = store
            .path_of(AudioFolder::Clipboard, &name)
            .as_path()
            .to_path_buf();
        std::fs::create_dir_all(blocked.join("x")).unwrap();

        let (why, kept) = staged.commit_or_keep().unwrap_err();

        assert!(why.contains("could not put the file in place"), "{why}");
        let kept = kept.expect("the staging file is kept");
        assert_eq!(std::fs::read(&kept).unwrap(), b"one take");
    }

    // ---- Takes a crash interrupted (#1240) ----

    /// A float WAV as a recording writes it (hound, #1203), `frames` long
    /// at 48 kHz in `channels`, its samples counting up from 0.
    fn take_wav(path: &Path, frames: u32, channels: u16) {
        let spec = hound::WavSpec {
            channels,
            sample_rate: 48_000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for i in 0..frames * u32::from(channels) {
            w.write_sample(i as f32).unwrap();
        }
        w.finalize().unwrap();
    }

    /// Make the take at `path` look cut short by a crash: its header says
    /// only `said` frames (the last checkpoint), and `stray` bytes of a frame
    /// that was never finished follow the samples.
    fn cut_short(path: &Path, said: u32, stray: usize) {
        use std::io::{Seek, SeekFrom, Write};
        let shape = TakeShape::read(path).unwrap();
        let data = said * u32::from(shape.block_align);
        let mut f = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        f.seek(SeekFrom::Start(shape.data_start - 4)).unwrap();
        f.write_all(&data.to_le_bytes()).unwrap();
        f.seek(SeekFrom::End(0)).unwrap();
        f.write_all(&vec![7u8; stray]).unwrap();
    }

    /// A take's staging file, as a crash leaves it: written, never committed
    /// nor removed.
    fn crashed_take(store: &AudioStore) -> PathBuf {
        let staged = store.stage_take().unwrap();
        let path = staged.path().to_path_buf();
        std::mem::forget(staged);
        path
    }

    /// A take a crash cut short is offered with everything the file holds,
    /// not only what its last header said, and is put in place whole: named
    /// by its bytes in `clipboard/`, reading back every frame, its staging
    /// file gone (#1240).
    #[test]
    fn a_crashed_take_is_offered_and_recovered_with_all_it_holds() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioStore::new(dir.path());
        let path = crashed_take(&store);
        take_wav(&path, 7_200, 1);
        cut_short(&path, 4_800, 3);
        let now = SystemTime::now();
        aged(path.clone(), now, Duration::from_secs(60));

        let takes = store.interrupted_takes(now);
        assert_eq!(takes.len(), 1, "{takes:?}");
        let take = &takes[0];
        assert_eq!(take.file, path.file_name().unwrap().to_string_lossy());
        assert_eq!(
            (take.sample_rate, take.channels, take.frames),
            (48_000, 1, 7_200)
        );
        assert!((take.duration_sec() - 0.15).abs() < 1e-9);

        let (name, put) = store.recover_take(&take.file).unwrap();
        assert!(!path.exists(), "the staging file is renamed into place");
        assert_eq!(put, store.path(AudioFolder::Clipboard, name.as_str()));
        assert_eq!(name, AudioName::of_file(&put).unwrap());
        let mut r = hound::WavReader::open(&put).unwrap();
        assert_eq!(r.duration(), 7_200);
        let samples: Vec<f32> = r.samples::<f32>().map(Result::unwrap).collect();
        assert_eq!(samples.last(), Some(&7_199.0));
        assert!(store.interrupted_takes(now).is_empty());
    }

    /// The length counts whole frames of every channel.
    #[test]
    fn a_stereo_take_counts_whole_frames() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioStore::new(dir.path());
        let path = crashed_take(&store);
        take_wav(&path, 1_000, 2);
        cut_short(&path, 10, 7);
        let now = SystemTime::now();
        aged(path, now, Duration::from_secs(60));
        let takes = store.interrupted_takes(now);
        assert_eq!((takes[0].channels, takes[0].frames), (2, 1_000));
        let (_, put) = store.recover_take(&takes[0].file).unwrap();
        assert_eq!(hound::WavReader::open(&put).unwrap().duration(), 1_000);
    }

    /// A take written in the last ten seconds may be one being recorded (by
    /// another window on the project), so it is not offered until it has
    /// gone quiet. One dated after `now` (a clock set back) is not being
    /// written now, and is offered.
    #[test]
    fn a_take_written_moments_ago_is_not_offered() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioStore::new(dir.path());
        let path = crashed_take(&store);
        take_wav(&path, 480, 1);
        let now = SystemTime::now();
        aged(path.clone(), now, Duration::from_secs(3));
        assert!(store.interrupted_takes(now).is_empty());
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let why = store.recover_take(&name).unwrap_err();
        assert!(why.contains("still being written"), "{why}");
        assert!(path.is_file());
        aged(path.clone(), now, QUIET_TAKE_AGE);
        assert_eq!(store.interrupted_takes(now).len(), 1);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(now + HOUR)
            .unwrap();
        assert_eq!(store.interrupted_takes(now).len(), 1);
    }

    /// A take holding more than a WAV header can count is refused, not cut
    /// down to what the header can say (a recording stops well short of it).
    #[test]
    fn a_take_past_what_a_header_counts_is_not_cut() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioStore::new(dir.path());
        let path = crashed_take(&store);
        take_wav(&path, 48, 1);
        let big = u64::from(u32::MAX) + 4_096;
        // Sparse: no disk is spent on it.
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(big)
            .unwrap();
        aged(path.clone(), SystemTime::now(), Duration::from_secs(60));
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(store.recover_take(&name).is_err());
        assert_eq!(std::fs::metadata(&path).unwrap().len(), big);
    }

    /// Only a take's staging file with audio in it is offered: not another
    /// writer's staging file, not a finished file, not a take with no frames
    /// or that is not a WAV file.
    #[test]
    fn only_a_take_with_audio_is_offered() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioStore::new(dir.path());
        let clip = clipboard_dir(dir.path());
        let now = SystemTime::now();
        let old = Duration::from_secs(60);
        take_wav(&clip.join(".cas-put.wav.part"), 480, 1);
        take_wav(&clip.join("named.wav"), 480, 1);
        take_wav(&clip.join(".take-empty.wav.part"), 0, 1);
        file_at(&clip, ".take-noise.wav.part", b"not a wav file at all");
        file_at(&clip, ".take-nothing.wav.part", b"");
        take_wav(&clip.join(".take-good.wav.part"), 480, 1);
        for e in std::fs::read_dir(&clip).unwrap() {
            aged(e.unwrap().path(), now, old);
        }
        let offered: Vec<String> = store
            .interrupted_takes(now)
            .into_iter()
            .map(|t| t.file)
            .collect();
        assert_eq!(offered, [".take-good.wav.part"]);
    }

    /// A counted copy is made only of a WAV cut short of what its header
    /// says: one whose samples are all there is refused, since what follows
    /// them is other chunks, not audio.
    #[test]
    fn a_counted_copy_refuses_a_whole_wav() {
        let dir = tempfile::tempdir().unwrap();
        let whole = dir.path().join("whole.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 8_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&whole, spec).unwrap();
        for n in 0..100 {
            w.write_sample(n as i16).unwrap();
        }
        w.finalize().unwrap();
        let to = dir.path().join("copy.wav");
        let refused = copy_cut_short_wav(&whole, &to).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::InvalidData);

        let bytes = std::fs::read(&whole).unwrap();
        let short = dir.path().join("short.wav");
        std::fs::write(&short, &bytes[..bytes.len() - 3]).unwrap();
        let written = copy_cut_short_wav(&short, &to).unwrap();
        let copy = std::fs::read(&to).unwrap();
        assert_eq!(copy.len() as u64, written);
        // 98 whole samples, then the header's sizes say so.
        assert_eq!(copy.len(), bytes.len() - 4);
        assert_eq!(&copy[44..], &bytes[44..bytes.len() - 4]);
        let read = hound::WavReader::open(&to).unwrap();
        assert_eq!(read.len(), 98);
    }

    /// Recovering or discarding takes only the name of a take's staging file
    /// directly in `clipboard/`.
    #[test]
    fn recover_and_discard_take_only_a_takes_staging_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let audio = store.audio_store();
        let clip = clipboard_dir(dir.path());
        take_wav(&clip.join(".cas-put.wav.part"), 480, 1);
        take_wav(&derived_dir(dir.path()).join(".take-d.wav.part"), 480, 1);
        for bad in [
            ".cas-put.wav.part",
            "../derived/.take-d.wav.part",
            ".take-../../x.wav.part",
            ".take-missing.wav.part",
            "named.wav",
        ] {
            assert!(audio.recover_take(bad).is_err(), "{bad}");
            assert!(!store.audio_deleter().unwrap().discard_take(bad), "{bad}");
        }
        assert!(clip.join(".cas-put.wav.part").is_file());
        assert!(derived_dir(dir.path()).join(".take-d.wav.part").is_file());
    }

    /// Discarding deletes that take and nothing else.
    #[test]
    fn a_discarded_take_is_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let audio = store.audio_store();
        let one = crashed_take(&audio);
        let two = crashed_take(&audio);
        take_wav(&one, 480, 1);
        take_wav(&two, 480, 1);
        let name = one.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            !store.audio_deleter().unwrap().discard_take(&name),
            "not while it may still be written"
        );
        let now = SystemTime::now();
        aged(one.clone(), now, Duration::from_secs(60));
        aged(two.clone(), now, Duration::from_secs(60));
        assert!(store.audio_deleter().unwrap().discard_take(&name));
        assert!(!one.exists());
        assert!(two.is_file());
    }

    /// No sweep takes a take with audio in it, however old: only the person
    /// does. A day-old take with no audio (the app stopped before any reached
    /// the disk) goes with the other leftovers; a fresh one stays.
    #[test]
    fn the_sweep_leaves_a_take_with_audio_however_old() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let clip = clipboard_dir(dir.path());
        let now = SystemTime::now();
        take_wav(&clip.join(".take-audio.wav.part"), 480, 1);
        aged(clip.join(".take-audio.wav.part"), now, 400 * 24 * HOUR);
        aged(file_at(&clip, ".take-zero.wav.part", b""), now, 25 * HOUR);
        take_wav(&clip.join(".take-header.wav.part"), 0, 1);
        aged(clip.join(".take-header.wav.part"), now, 25 * HOUR);
        file_at(&clip, ".take-fresh.wav.part", b"");
        aged(
            file_at(&clip, ".take-noise.wav.part", b"not a wav"),
            now,
            25 * HOUR,
        );

        assert_eq!(
            store
                .audio_deleter()
                .unwrap()
                .remove_stale_put_leftovers(now),
            2
        );
        for kept in [
            ".take-audio.wav.part",
            ".take-fresh.wav.part",
            ".take-noise.wav.part",
        ] {
            assert!(clip.join(kept).is_file(), "{kept}");
        }
        for gone in [".take-zero.wav.part", ".take-header.wav.part"] {
            assert!(!clip.join(gone).exists(), "{gone}");
        }
    }

    /// A recording stages under the take prefix in `clipboard/`, and a
    /// committed take is named by its bytes like any put.
    #[test]
    fn a_take_stages_under_its_own_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioStore::new(dir.path());
        let staged = store.stage_take().unwrap();
        let name = staged
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(
            name.starts_with(".take-") && name.ends_with(".wav.part"),
            "{name}"
        );
        assert_eq!(staged.path().parent().unwrap(), clipboard_dir(dir.path()));
        take_wav(staged.path(), 48, 1);
        let (name, path) = staged.commit().unwrap();
        assert_eq!(name, AudioName::of_file(&path).unwrap());
    }

    // ---- What the store may delete (stage 3a) ----

    /// `<dir>/<name>` with `bytes` in it, making the folder.
    fn file_at(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn owns_a_file_directly_in_each_folder() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioStore::new(dir.path());
        for folder in AudioFolder::ALL {
            let path = file_at(&folder.dir(dir.path()), "a.wav", b"four");
            let owned = store.owns(&path).unwrap_or_else(|| panic!("{folder:?}"));
            assert_eq!(owned.folder(), folder);
            assert_eq!(owned.bytes(), 4);
            assert_eq!(owned.name(), "a.wav");
            assert_eq!(
                std::fs::canonicalize(owned.path()).unwrap(),
                std::fs::canonicalize(&path).unwrap()
            );
        }
        // Whatever the file is called: a killed writer's `.part` is the
        // store's too, which is how the orphan sweep removes one.
        let part = file_at(&derived_dir(dir.path()), ".cas-x.wav.part", b"");
        assert!(store.owns(&part).is_some());
    }

    #[test]
    fn owns_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let store = AudioStore::new(&project);
        let derived = derived_dir(&project);
        // Beside the project's folders, in the store folder's own parent,
        // in a folder below one, missing, or a folder.
        let beside = file_at(&project, "take.wav", b"user");
        let store_dir = file_at(&project.join(STORE_DIR), "head", b"id");
        let nested = file_at(&derived.join("sub"), "a.wav", b"deep");
        assert!(store.owns(&beside).is_none());
        assert!(store.owns(&store_dir).is_none());
        assert!(store.owns(&nested).is_none());
        assert!(store.owns(&derived.join("gone.wav")).is_none());
        assert!(store.owns(&derived.join("sub")).is_none());
        // A path that only reads as `derived/`.
        let dotdot = derived.join("..").join("..").join("take.wav");
        assert!(dotdot.is_file(), "the test's own path resolves");
        assert!(store.owns(&dotdot).is_none());
        // Another project's `derived/`.
        let other = file_at(&derived_dir(&dir.path().join("other")), "a.wav", b"x");
        assert!(store.owns(&other).is_none());
        // Nothing for a path with no file name.
        assert!(store.owns(&derived.join("..")).is_none());
    }

    #[test]
    fn a_path_spelled_another_way_is_resolved() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioStore::new(dir.path());
        let path = file_at(&derived_dir(dir.path()), "a.wav", b"x");
        let roundabout = derived_dir(dir.path())
            .join("..")
            .join(DERIVED_DIR)
            .join("a.wav");
        let owned = store.owns(&roundabout).expect("the same file");
        assert_eq!(
            owned.path(),
            std::fs::canonicalize(&path).unwrap().as_path()
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_a_folder_is_not_the_stores() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let store = AudioStore::new(&project);
        let derived = derived_dir(&project);
        let outside = file_at(dir.path(), "take.wav", b"user");
        let inside = file_at(&derived, "a.wav", b"x");
        let out_link = derived.join("out.wav");
        let in_link = derived.join("in.wav");
        std::os::unix::fs::symlink(&outside, &out_link).unwrap();
        std::os::unix::fs::symlink(&inside, &in_link).unwrap();
        assert!(store.owns(&out_link).is_none(), "points out of the folder");
        assert!(store.owns(&in_link).is_none(), "a link, even into it");
        let names: Vec<_> = store
            .files(AudioFolder::Derived)
            .unwrap()
            .into_iter()
            .map(|f| f.name().to_owned())
            .collect();
        assert_eq!(names, ["a.wav"], "files() lists no link either");

        // A project reached through a link is the same project.
        let linked = dir.path().join("linked");
        std::os::unix::fs::symlink(&project, &linked).unwrap();
        let through = AudioStore::new(&linked);
        assert!(through.owns(&inside).is_some());
        assert!(store.owns(&derived_dir(&linked).join("a.wav")).is_some());
    }

    /// Compared by identity: a project reached through a link to its folder,
    /// or through a link to one of its store folders, is the same folders,
    /// whichever spelling the store and the path use.
    #[cfg(unix)]
    #[test]
    fn folders_are_compared_by_identity_not_spelling() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let file = file_at(&derived_dir(&project), "a.wav", b"x");
        let linked = dir.path().join("linked");
        std::os::unix::fs::symlink(&project, &linked).unwrap();
        // A link straight to `derived/`, from outside the project.
        let to_derived = dir.path().join("to-derived");
        std::os::unix::fs::symlink(derived_dir(&project), &to_derived).unwrap();

        for (store_at, path) in [
            (&project, derived_dir(&linked).join("a.wav")),
            (&linked, file.clone()),
            (&linked, to_derived.join("a.wav")),
            (&project, to_derived.join("a.wav")),
        ] {
            let owned = AudioStore::new(store_at)
                .owns(&path)
                .unwrap_or_else(|| panic!("{} through {}", path.display(), store_at.display()));
            assert_eq!(owned.folder(), AudioFolder::Derived);
            assert_eq!(
                std::fs::canonicalize(owned.path()).unwrap(),
                std::fs::canonicalize(&file).unwrap()
            );
        }
        let listed = AudioStore::new(&linked)
            .files(AudioFolder::Derived)
            .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name(), "a.wav");
    }

    #[test]
    fn a_path_that_cannot_be_canonicalised_is_used_as_spelled() {
        let spelled = Path::new("vboxsf").join("derived");
        let canonical = PathBuf::from("/real/derived");
        assert_eq!(
            resolved_or_spelled(&spelled, Ok(canonical.clone())),
            Some(canonical),
            "the canonical path where there is one"
        );
        let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
        assert_eq!(
            resolved_or_spelled(&spelled, Err(missing)),
            None,
            "nothing there"
        );
        for kind in [
            std::io::ErrorKind::Unsupported,
            std::io::ErrorKind::PermissionDenied,
            std::io::ErrorKind::Other,
        ] {
            assert_eq!(
                resolved_or_spelled(&spelled, Err(kind.into())),
                Some(spelled.clone()),
                "{kind:?}: as spelled"
            );
        }
    }

    #[test]
    fn files_lists_the_regular_files_directly_in_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioStore::new(dir.path());
        assert!(
            store.files(AudioFolder::Derived).unwrap().is_empty(),
            "no folder"
        );
        let clipboard = clipboard_dir(dir.path());
        file_at(&clipboard, "a.wav", b"aa");
        file_at(&clipboard, "b.wav", b"bbb");
        file_at(&clipboard.join("sub"), "c.wav", b"c");
        let mut files = store.files(AudioFolder::Clipboard).unwrap();
        files.sort_by(|a, b| a.name().cmp(b.name()));
        let got: Vec<_> = files
            .iter()
            .map(|f| (f.name().to_owned(), f.bytes(), f.folder()))
            .collect();
        assert_eq!(
            got,
            [
                ("a.wav".into(), 2, AudioFolder::Clipboard),
                ("b.wav".into(), 3, AudioFolder::Clipboard)
            ]
        );
        for f in &files {
            assert_eq!(store.owns(f.path()).as_ref(), Some(f));
        }
    }

    // ---- Copiers and resolvers (stage 3b) ----

    /// A copy into the project never replaces a file: one that is there by
    /// the time the copy is whole stays as it was, and no staging file is
    /// left.
    #[test]
    fn a_copy_in_never_replaces_a_file() {
        let tmp = tempfile::tempdir().unwrap();
        let from = file_at(tmp.path(), "from.wav", b"the original's");
        let to = file_at(
            &derived_dir(&tmp.path().join("p")),
            "abc.wav",
            b"already here",
        );
        let here = Counterpart::new(AudioFolder::Derived, to.clone());

        assert_eq!(here.copy_in(&from).unwrap(), None);
        assert_eq!(std::fs::read(&to).unwrap(), b"already here");
        let names: Vec<_> = std::fs::read_dir(to.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names, vec![OsString::from("abc.wav")]);
    }

    /// The copy keeps the source's modification time: the history sweep
    /// takes the oldest first, and a copied file stamped with the time of
    /// the copy would read as the newest history there is.
    #[test]
    fn a_copy_in_keeps_the_sources_time() {
        let tmp = tempfile::tempdir().unwrap();
        let from = file_at(tmp.path(), "from.wav", b"audio");
        let then = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
        std::fs::File::options()
            .write(true)
            .open(&from)
            .unwrap()
            .set_modified(then)
            .unwrap();
        let to = derived_dir(&tmp.path().join("p")).join("abc.wav");
        let here = Counterpart::new(AudioFolder::Derived, to.clone());

        assert_eq!(here.copy_in(&from).unwrap(), Some(5));
        assert_eq!(std::fs::metadata(&to).unwrap().modified().unwrap(), then);
    }

    /// Where another project's file goes: this project's folder of the same
    /// kind, under the same name, for each folder; nothing for this
    /// project's own files or anything else.
    #[test]
    fn a_counterpart_is_the_same_name_in_this_projects_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let (here, there) = (tmp.path().join("here"), tmp.path().join("there"));
        std::fs::create_dir_all(there.join(STORE_DIR)).unwrap();
        for folder in AudioFolder::ALL {
            let theirs = folder.dir(&there).join("a.wav");
            let got = crate::relocate::counterpart(&here, &theirs).expect("theirs");
            assert_eq!(got.folder(), folder);
            assert_eq!(got.path(), folder.dir(&here).join("a.wav"));
            assert!(
                crate::relocate::counterpart(&here, &folder.dir(&here).join("a.wav")).is_none()
            );
        }
        assert!(crate::relocate::counterpart(&here, &there.join("take.wav")).is_none());
    }

    /// A killed copy's staging files go from `clipboard/` and `generated/`;
    /// a writer's `.cas-` staging file and every other file stay, and nothing
    /// goes while a handle is staged.
    #[test]
    fn a_killed_copys_leftovers_go_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        for folder in [AudioFolder::Clipboard, AudioFolder::Generated] {
            let d = folder.dir(dir.path());
            file_at(&d, ".repair-KILLED.wav.part", b"half");
            file_at(&d, ".cas-WRITING.wav.part", b"half");
            file_at(&d, "keep.wav", b"audio");
        }
        file_at(&derived_dir(dir.path()), ".repair-X.wav.part", b"half");

        let deleter = store.audio_deleter().unwrap();
        let staged = store.stage().unwrap();
        assert_eq!(deleter.remove_copy_leftovers(), 0, "not while staged");
        drop(staged);
        assert_eq!(deleter.remove_copy_leftovers(), 2);
        for folder in [AudioFolder::Clipboard, AudioFolder::Generated] {
            let d = folder.dir(dir.path());
            assert!(!d.join(".repair-KILLED.wav.part").exists());
            assert!(d.join(".cas-WRITING.wav.part").is_file());
            assert!(d.join("keep.wav").is_file());
        }
        assert!(
            derived_dir(dir.path()).join(".repair-X.wav.part").is_file(),
            "the orphan sweep's, in `derived/`"
        );
    }

    /// `path`, written `age` before `now`.
    fn aged(path: PathBuf, now: SystemTime, age: Duration) -> PathBuf {
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(now - age).unwrap();
        path
    }

    const HOUR: Duration = Duration::from_secs(60 * 60);

    /// A put's staging file in `clipboard/` or `generated/` goes once it is
    /// a day old (#719 stage 4): a fresh one, which may be a punch-in's take
    /// being written with no handle staged, stays, as does one 23 hours old
    /// and one dated after `now`. Nothing else goes: not a file under a name,
    /// not a copy's staging file (that is `remove_copy_leftovers`'), and not
    /// one in `derived/` (the orphan sweep's).
    #[test]
    fn a_writers_staging_file_goes_once_it_is_a_day_old() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let now = SystemTime::now();
        for folder in [AudioFolder::Clipboard, AudioFolder::Generated] {
            let d = folder.dir(dir.path());
            aged(file_at(&d, ".cas-OLD.wav.part", b"half"), now, 25 * HOUR);
            file_at(&d, ".cas-FRESH.wav.part", b"half");
            aged(file_at(&d, ".cas-DAYISH.wav.part", b"half"), now, 23 * HOUR);
            let ahead = file_at(&d, ".cas-AHEAD.wav.part", b"half");
            std::fs::File::options()
                .write(true)
                .open(&ahead)
                .unwrap()
                .set_modified(now + HOUR)
                .unwrap();
            aged(file_at(&d, "keep.wav", b"audio"), now, 25 * HOUR);
            aged(file_at(&d, ".repair-X.wav.part", b"half"), now, 25 * HOUR);
        }
        let in_derived = aged(
            file_at(&derived_dir(dir.path()), ".cas-OLD.wav.part", b"half"),
            now,
            25 * HOUR,
        );

        let deleter = store.audio_deleter().unwrap();
        assert_eq!(deleter.remove_stale_put_leftovers(now), 2);
        for folder in [AudioFolder::Clipboard, AudioFolder::Generated] {
            let d = folder.dir(dir.path());
            assert!(!d.join(".cas-OLD.wav.part").exists(), "{}", d.display());
            for kept in [
                ".cas-FRESH.wav.part",
                ".cas-DAYISH.wav.part",
                ".cas-AHEAD.wav.part",
                "keep.wav",
                ".repair-X.wav.part",
            ] {
                assert!(d.join(kept).is_file(), "{kept} in {}", d.display());
            }
        }
        assert!(in_derived.is_file(), "the orphan sweep's, in `derived/`");
        assert_eq!(deleter.remove_stale_put_leftovers(now), 0, "already gone");
    }

    /// Nothing goes while a handle on the project is staged, a stage begun
    /// after the deleter was handed out included, since the delete is
    /// `remove`'s.
    #[test]
    fn no_stale_staging_file_goes_while_a_handle_is_staged() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let now = SystemTime::now();
        let old: Vec<PathBuf> = [AudioFolder::Clipboard, AudioFolder::Generated]
            .into_iter()
            .map(|f| {
                aged(
                    file_at(&f.dir(dir.path()), ".cas-OLD.wav.part", b"half"),
                    now,
                    25 * HOUR,
                )
            })
            .collect();

        let staged = store.stage().unwrap();
        assert!(store.audio_deleter().is_none(), "no leave while staged");
        drop(staged);
        let deleter = store.audio_deleter().unwrap();
        let staged = store.stage().unwrap();
        assert_eq!(
            deleter.remove_stale_put_leftovers(now),
            0,
            "not while staged"
        );
        assert!(old.iter().all(|p| p.is_file()));
        drop(staged);
        assert_eq!(deleter.remove_stale_put_leftovers(now), 2);
        assert!(old.iter().all(|p| !p.exists()));
    }

    /// A put's staging file is the one the leftovers rule looks for.
    #[test]
    fn a_put_stages_under_the_prefix_the_leftovers_rule_matches() {
        let dir = tempfile::tempdir().unwrap();
        let audio = AudioStore::new(dir.path());
        audio
            .put_with(AudioFolder::Clipboard, &x(), |tmp| {
                let name = tmp.file_name().unwrap().to_string_lossy().into_owned();
                assert!(name.starts_with(PUT_STAGING_PREFIX), "{name}");
                assert!(name.ends_with(STAGING_SUFFIX), "{name}");
                std::fs::write(tmp, b"whole").map_err(|e| e.to_string())
            })
            .unwrap();
    }

    /// A Save As copy of a store file that fails part-way (a full disk, a
    /// read error) leaves nothing under the name, and no staging file.
    #[test]
    fn a_staged_copy_that_fails_part_way_leaves_nothing_under_the_name() {
        let dir = tempfile::tempdir().unwrap();
        let to = derived_dir(dir.path()).join("abc.wav");
        let err = put_staged(&to, |part| {
            io::Write::write_all(part, b"the first half").unwrap();
            Err(io::Error::from(io::ErrorKind::StorageFull))
        })
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::StorageFull);
        assert!(!to.exists(), "a part under a trusted name");
        let left: Vec<_> = std::fs::read_dir(to.parent().unwrap())
            .unwrap()
            .flatten()
            .collect();
        assert!(left.is_empty(), "no staging file: {left:?}");
    }

    #[test]
    fn copy_into_puts_the_file_in_the_same_folder_of_the_other_project() {
        let dir = tempfile::tempdir().unwrap();
        let (src, dest) = (dir.path().join("src"), dir.path().join("dest"));
        for folder in AudioFolder::ALL {
            let path = file_at(&folder.dir(&src), "a.wav", b"audio");
            let owned = AudioStore::new(&src).owns(&path).unwrap();
            assert_eq!(owned.copy_into(&AudioStore::new(&dest)).unwrap(), 5);
            let copied = folder.dir(&dest).join("a.wav");
            assert_eq!(std::fs::read(&copied).unwrap(), b"audio");
            assert_eq!(
                std::fs::metadata(&copied).unwrap().permissions(),
                std::fs::metadata(&path).unwrap().permissions()
            );
            assert_eq!(std::fs::read_dir(folder.dir(&dest)).unwrap().count(), 1);
        }
    }

    #[test]
    fn folder_at_is_by_identity() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioStore::new(dir.path());
        for folder in AudioFolder::ALL {
            std::fs::create_dir_all(folder.dir(dir.path())).unwrap();
            assert_eq!(store.folder_at(&folder.dir(dir.path())), Some(folder));
        }
        let roundabout = derived_dir(dir.path()).join("..").join(DERIVED_DIR);
        assert_eq!(store.folder_at(&roundabout), Some(AudioFolder::Derived));
        assert_eq!(store.folder_at(dir.path()), None);
        assert_eq!(store.folder_at(&dir.path().join("gone")), None);
    }

    /// Something that is not a file under the name is an error naming it,
    /// not a put that "did not reproduce" the file.
    #[test]
    fn a_put_back_onto_a_folder_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let scratch = AudioStore::new(dir.path().join("scratch"));
        let name = AudioName("x".into());
        scratch
            .put_with(AudioFolder::Derived, &name, |tmp| {
                std::fs::write(tmp, b"rebuilt").map_err(|e| e.to_string())
            })
            .unwrap();
        let rebuilt = scratch.rebuilt(&[]);
        let real = AudioStore::new(dir.path().join("real"));
        let blocking = derived_dir(&dir.path().join("real")).join("x.wav");
        std::fs::create_dir_all(&blocking).unwrap();
        let err = rebuilt.put_back(OsStr::new("x.wav"), &real).unwrap_err();
        assert!(err.contains(&blocking.display().to_string()), "{err}");
        assert!(blocking.is_dir());
    }

    #[test]
    fn folder_of_needs_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let store = AudioStore::new(&project);
        // Before any folder is made: by spelling.
        for folder in AudioFolder::ALL {
            assert_eq!(
                store.folder_of(&folder.dir(&project).join("gone.wav")),
                Some(folder)
            );
        }
        assert_eq!(store.folder_of(&project.join("take.wav")), None);
        // Once made: by identity, so another spelling is the same folder,
        // and a path that only reads as one is not.
        std::fs::create_dir_all(derived_dir(&project)).unwrap();
        let roundabout = derived_dir(&project)
            .join("..")
            .join(DERIVED_DIR)
            .join("gone.wav");
        assert_eq!(store.folder_of(&roundabout), Some(AudioFolder::Derived));
        let other = derived_dir(&dir.path().join("other")).join("gone.wav");
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        assert_eq!(store.folder_of(&other), None, "another project's");
        let nested = derived_dir(&project).join("sub").join("gone.wav");
        assert_eq!(store.folder_of(&nested), None);
        assert_eq!(store.folder_of(&derived_dir(&project).join("..")), None);
    }

    #[test]
    fn an_owned_file_says_where_it_is_in_its_project() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioStore::new(dir.path());
        for folder in AudioFolder::ALL {
            let path = file_at(&folder.dir(dir.path()), "a.wav", b"x");
            let rel = store.owns(&path).unwrap().in_project();
            assert_eq!(rel, folder.dir(Path::new("")).join("a.wav"));
            assert_eq!(dir.path().join(&rel), path);
        }
    }

    /// A clip whose `content_hash` is the blake3 of the samples alone.
    fn clip_of(path: PathBuf, hash: Option<[u8; 32]>) -> Clip {
        Clip {
            source_path: path,
            start_in_track: 0,
            source_offset: 0,
            length: 1,
            content_hash: hash,
            time_stretch_factor: None,
            pitch_shift_semitones: None,
            beat_grid: None,
            volume_envelope: Vec::new(),
            volume_envelope_frames: EnvelopeFrames::default(),
        }
    }

    fn node_with(clips: Vec<Clip>) -> SessionNode {
        use crate::state::{BusGraph, SessionState, TempoMap, Track, TrackId};
        let state = SessionState {
            tracks: vec![Track {
                id: TrackId(uuid::Uuid::nil()),
                name: "Vox".into(),
                clips,
                gain_db: 0.0,
                pan: 0.0,
                muted: false,
                soloed: false,
                effects: Vec::new(),
                sends: Vec::new(),
            }],
            bus_routing: BusGraph::default(),
            master_chain: Vec::new(),
            tempo_map: TempoMap::default(),
            key_map: None,
            transcript: None,
            sample_rate: 48_000,
            length_samples: 1,
            annotations: Vec::new(),
            sync_lock: false,
        };
        SessionNode {
            id: crate::NodeId([0; 32]),
            parent: None,
            created_at: chrono::Utc::now(),
            label: None,
            reasoning: None,
            state,
            op: None,
        }
    }

    /// The names a replay's file answers to (#620): its own, and the name
    /// its samples had before #620 when a clip of the scratch project names
    /// it with that `content_hash`; a clip of another project's audio (what
    /// the step read) teaches it nothing.
    #[test]
    fn a_rebuilt_file_answers_to_its_name_and_the_older_one() {
        let dir = tempfile::tempdir().unwrap();
        let scratch = dir.path().join("scratch");
        let s = samples();
        let name = AudioName::of_samples(&s, 48_000, 1);
        let store = AudioStore::new(&scratch);
        let written = store
            .put_with(AudioFolder::Derived, &name, |tmp| {
                std::fs::write(tmp, b"rebuilt").map_err(|e| e.to_string())
            })
            .unwrap();
        // The step read a file of the real project, which has a hash too.
        let read = file_at(&derived_dir(&dir.path().join("real")), "read.wav", b"r");
        let nodes = [node_with(vec![
            clip_of(written.clone(), Some(legacy_sample_hash(&s))),
            clip_of(read, Some([7; 32])),
        ])];
        let rebuilt = store.rebuilt(&nodes);

        let own = OsString::from(format!("{MONO_48K}.wav"));
        let older = OsString::from(format!("{LEGACY}.wav"));
        assert_eq!(rebuilt.produced().iter().collect::<Vec<_>>(), [&own]);
        let mut names: Vec<_> = rebuilt.names().cloned().collect();
        names.sort();
        let mut want = vec![own.clone(), older.clone()];
        want.sort();
        assert_eq!(names, want, "the step's input is not among them");

        // Put back under each recorded name, into the real project.
        let real = AudioStore::new(dir.path().join("real"));
        for recorded in [&own, &older] {
            let put = rebuilt.put_back(recorded, &real).unwrap().expect("answers");
            assert_eq!(put, derived_dir(&dir.path().join("real")).join(recorded));
            assert_eq!(std::fs::read(&put).unwrap(), b"rebuilt");
        }
        assert_eq!(
            rebuilt.put_back(OsStr::new("other.wav"), &real).unwrap(),
            None,
            "a name nothing answers to"
        );
        // A file already there is kept.
        let kept = derived_dir(&dir.path().join("real")).join(&own);
        std::fs::write(&kept, b"there first").unwrap();
        rebuilt.put_back(&own, &real).unwrap();
        assert_eq!(std::fs::read(&kept).unwrap(), b"there first");
        let left: Vec<_> = std::fs::read_dir(kept.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .filter(|n| n.to_string_lossy().ends_with(".part"))
            .collect();
        assert!(left.is_empty(), "no staging file left: {left:?}");
    }

    /// A clip with no `content_hash`, or one equal to its file's own name,
    /// adds no older name.
    #[test]
    fn a_rebuilt_file_with_no_older_name_answers_to_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioStore::new(dir.path());
        let a = file_at(&derived_dir(dir.path()), "a.wav", b"a");
        let b = file_at(&derived_dir(dir.path()), &format!("{LEGACY}.wav"), b"b");
        let hash = *blake3::Hash::from_hex(LEGACY).unwrap().as_bytes();
        let rebuilt = store.rebuilt(&[node_with(vec![clip_of(a, None), clip_of(b, Some(hash))])]);
        assert_eq!(rebuilt.names().count(), 2);
        assert_eq!(rebuilt.produced().len(), 2);
    }

    #[test]
    fn the_deleter_removes_only_while_nothing_is_staged() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let path = file_at(&derived_dir(dir.path()), "a.wav", b"x");
        let file = store.audio_store().owns(&path).unwrap();

        let staged = store.stage().unwrap();
        assert!(store.audio_deleter().is_none(), "refused while staged");
        assert!(staged.audio_deleter().is_none(), "the staged handle too");
        drop(staged);

        let deleter = store.audio_deleter().expect("nothing staged");
        // A stage begun after the leave was given is seen at the delete.
        let staged = store.stage().unwrap();
        assert!(!deleter.remove(&file));
        assert!(path.is_file(), "kept while staged");
        drop(staged);
        assert!(deleter.remove(&file));
        assert!(!path.exists());
        assert!(!deleter.remove(&file), "already gone");
    }

    #[test]
    fn a_store_that_only_reads_gets_no_deleter() {
        let dir = tempfile::tempdir().unwrap();
        let live = Store::open(dir.path()).unwrap();
        let reader = Store::open_read_only(dir.path()).unwrap();
        assert!(reader.is_read_only());
        assert!(reader.audio_deleter().is_none(), "a reader deletes nothing");
        assert!(live.audio_deleter().is_some(), "the writer may");
    }

    #[test]
    fn the_deleter_removes_only_its_own_projects_files() {
        let dir = tempfile::tempdir().unwrap();
        let a = Store::open(&dir.path().join("a")).unwrap();
        let b = Store::open(&dir.path().join("b")).unwrap();
        let path = file_at(&derived_dir(&dir.path().join("b")), "x.wav", b"x");
        let bs = b.audio_store().owns(&path).unwrap();
        assert!(
            !a.audio_deleter().unwrap().remove(&bs),
            "b's file, a's leave"
        );
        assert!(path.is_file());
        assert!(b.audio_deleter().unwrap().remove(&bs));
    }
}
