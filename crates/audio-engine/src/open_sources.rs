//! How many source files a streaming render holds open at once.
//!
//! A render reads each clip through its own [`WavStreamReader`], and each
//! reader is an open file. Opening every clip's reader for the whole
//! render made the number of open files equal to the number of clips. A
//! project with more clips than the process's open-file limit then failed
//! to render ("Too many open files"). Worse, while the render held those
//! files, anything else in the same process that opened a file failed too:
//! on the hosted server that is every other user's request. The usual soft
//! limit is 1,024 on Linux services and 256 for a macOS app.
//!
//! A [`Source`] is a clip's reader that may be closed ("parked") between
//! reads and opened again at the frame where it stopped. The render parks a
//! clip that has not started yet or has finished, and parks any clip after
//! its read while more than [`MAX_OPEN_SOURCES`] are open. So the files a
//! render holds stay at most that many, plus the one being read, whatever
//! the project holds. A reopened reader yields the same samples from the
//! same frame, so the output is identical.
//!
//! Only a file the reader can seek in is ever parked: reopening one is a
//! seek to the frame it stopped on. A WAV the reader can only read from the
//! start (one whose data chunk runs past the end of the file, as a copy
//! cut short does) would have to be read from its start again at
//! every reopen, a cost that grows with the square of its length; such a
//! source stays open for the whole render and is counted. On the hosted
//! server ([`refuse_unseekable_past_budget`]) a render that needs more of
//! them open at once than the budget is refused; uploads of one are
//! transcoded, so the server never stores one. On the desktop,
//! where a project may reference such files where they lie, they stay open
//! as every source did before the budget, so those projects render as they
//! did. A FIFO is never parked either: it cannot be opened twice. A render
//! that writes onto one of its own sources keeps every reader open for the
//! whole render, as before, because reopening would read what the render is
//! writing.
//!
//! A reopened file must be the same file: the same identity (device and
//! inode, or the Windows file id) and the same header, or the read fails.
//!
//! Anything else that reads many clips' files at once uses the same type:
//! the tools' track timeline writer (`flatten_track_file`, behind lane
//! drawing and the editing tools) does.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use audio_decoder::{DecodeError, WavStreamReader};
use session::live::FolderId;

/// Readers one render keeps open between reads. Far below the 256 that a
/// macOS app gets by default, and enough that a project with fewer clips
/// playing at once than this never reopens a file mid-render.
pub const MAX_OPEN_SOURCES: usize = 64;

/// What [`Error::TooManySources`](crate::Error::TooManySources) asks of the
/// person, the words a caller that gets the refusal as text knows it by
/// (the hosted server answers it 422, the project's to fix).
pub const IMPORT_AGAIN: &str = "import those files again and the copies can be read in parts";

static REFUSE_UNSEEKABLE: AtomicBool = AtomicBool::new(false);

static REOPENS: AtomicU64 = AtomicU64::new(0);

/// Parked sources this process has opened again, ever: what the budget
/// costs in reopened files, and the check that a source is never reopened
/// by reading from its start.
pub fn reopens() -> u64 {
    REOPENS.load(Ordering::Relaxed)
}

/// From now on, in this process, a render or a flatten that needs more
/// sources it cannot park open at once than [`MAX_OPEN_SOURCES`] is refused
/// ([`crate::Error::TooManySources`]) instead of holding them all. The
/// hosted server calls this at start; the desktop never does.
pub fn refuse_unseekable_past_budget() {
    REFUSE_UNSEEKABLE.store(true, Ordering::Relaxed);
}

/// The open readers of one render, counted.
pub struct OpenSources {
    open: AtomicUsize,
    /// Of `open`, the readers that cannot be parked.
    held: AtomicUsize,
    max: usize,
    refuse: bool,
}

impl OpenSources {
    /// A budget of `max` open readers, refusing past it only where
    /// [`refuse_unseekable_past_budget`] was called.
    pub fn new(max: usize) -> Arc<Self> {
        Self::with(max, REFUSE_UNSEEKABLE.load(Ordering::Relaxed))
    }

    fn with(max: usize, refuse: bool) -> Arc<Self> {
        Arc::new(Self {
            open: AtomicUsize::new(0),
            held: AtomicUsize::new(0),
            max,
            refuse,
        })
    }

    /// Readers open now.
    pub fn open(&self) -> usize {
        self.open.load(Ordering::Relaxed)
    }

    fn opened(&self) {
        self.open.fetch_add(1, Ordering::Relaxed);
    }

    fn closed(&self) {
        self.open.fetch_sub(1, Ordering::Relaxed);
    }

    fn over(&self) -> bool {
        self.open() > self.max
    }

    /// Count one more reader that cannot be parked, or refuse it.
    fn hold(&self) -> Result<(), crate::Error> {
        let held = self.held.fetch_add(1, Ordering::Relaxed) + 1;
        if self.refuse && held > self.max {
            self.held.fetch_sub(1, Ordering::Relaxed);
            return Err(crate::Error::TooManySources { max: self.max });
        }
        self.opened();
        Ok(())
    }

    fn released(&self) {
        self.held.fetch_sub(1, Ordering::Relaxed);
        self.closed();
    }
}

/// What a reopened file must still say, or it is not the file that was
/// planned.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Header {
    channels: u16,
    sample_rate: u32,
    total_frames: u64,
}

impl Header {
    fn of(reader: &WavStreamReader) -> Self {
        Self {
            channels: reader.channels(),
            sample_rate: reader.sample_rate(),
            total_frames: reader.total_frames(),
        }
    }
}

/// How a source is held.
enum Hold {
    /// Open until dropped, not counted: no budget, or not a regular file.
    Free,
    /// Open until dropped and counted: a file the reader cannot seek in.
    Held(Arc<OpenSources>),
    /// Counted while open, and parked between reads when the budget asks:
    /// a file the reader can seek in, which is this file.
    Parkable(Arc<OpenSources>, FolderId),
}

/// One clip's reader, open or parked.
pub struct Source {
    reader: Option<WavStreamReader>,
    path: PathBuf,
    header: Header,
    /// Frames read when the reader was parked.
    position: u64,
    hold: Hold,
}

impl Source {
    /// A reader that `budget` counts. One the reader can seek in may be
    /// parked; one it cannot stays open and counted, and past the budget is
    /// refused where the process refuses ([`refuse_unseekable_past_budget`]).
    /// One that is not a regular file, or with no budget, is held open,
    /// uncounted, until it is dropped.
    pub fn new(
        reader: WavStreamReader,
        path: &Path,
        budget: Option<&Arc<OpenSources>>,
    ) -> Result<Self, crate::Error> {
        let hold = match budget.filter(|_| is_regular_file(path)) {
            None => Hold::Free,
            Some(budget) => match parkable(&reader, path) {
                Some(id) => {
                    budget.opened();
                    Hold::Parkable(budget.clone(), id)
                }
                None => {
                    budget.hold()?;
                    Hold::Held(budget.clone())
                }
            },
        };
        Ok(Self {
            header: Header::of(&reader),
            reader: Some(reader),
            path: path.to_path_buf(),
            position: 0,
            hold,
        })
    }

    /// The reader, opened again at the frame it stopped on if parked.
    pub fn reader(&mut self) -> Result<&mut WavStreamReader, DecodeError> {
        if self.reader.is_none() {
            // Only a parkable source is ever parked.
            let Hold::Parkable(budget, id) = &self.hold else {
                return Err(DecodeError::Corrupt);
            };
            let reader = reopen(&self.path, self.position)?;
            if Header::of(&reader) != self.header || identity(&self.path) != Some(*id) {
                return Err(DecodeError::Corrupt);
            }
            budget.opened();
            REOPENS.fetch_add(1, Ordering::Relaxed);
            self.reader = Some(reader);
        }
        // Set just above when it was not.
        Ok(self.reader.as_mut().expect("the reader was just opened"))
    }

    /// Close the file until the next read. Does nothing to a source that
    /// cannot be parked.
    pub fn park(&mut self) {
        let Hold::Parkable(budget, _) = &self.hold else {
            return;
        };
        if let Some(reader) = self.reader.take() {
            self.position = reader.total_frames() - reader.frames_remaining();
            budget.closed();
        }
    }

    /// Park after a read while the render holds more readers than its
    /// budget allows.
    pub fn park_if_over(&mut self) {
        if let Hold::Parkable(budget, _) = &self.hold {
            if budget.over() {
                self.park();
            }
        }
    }

    /// Whether the file is open now.
    pub fn is_open(&self) -> bool {
        self.reader.is_some()
    }

    /// Whether the source may be parked between reads.
    pub fn is_parkable(&self) -> bool {
        matches!(self.hold, Hold::Parkable(..))
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        match &self.hold {
            Hold::Free => {}
            Hold::Held(budget) => budget.released(),
            Hold::Parkable(budget, _) => {
                if self.reader.is_some() {
                    budget.closed();
                }
            }
        }
    }
}

fn is_regular_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file())
}

/// The file's identity, when a reopen could find it again by seeking:
/// decided once, when the source is made.
fn parkable(reader: &WavStreamReader, path: &Path) -> Option<FolderId> {
    let seekable = reader.is_seekable() || WavStreamReader::open_seekable(path).is_some();
    seekable.then(|| identity(path)).flatten()
}

/// Which file `path` names now, on any platform; the open file the lookup
/// makes is closed before this returns.
fn identity(path: &Path) -> Option<FolderId> {
    session::live::identify(path).ok().map(|i| i.id())
}

/// Open `path` positioned `frames` into its data by a direct seek. A file
/// that no longer allows one is not the file that was planned.
fn reopen(path: &Path, frames: u64) -> Result<WavStreamReader, DecodeError> {
    let mut reader = WavStreamReader::open_seekable(path).ok_or(DecodeError::Corrupt)?;
    reader.seek_frame(frames)?;
    Ok(reader)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(dir: &Path, name: &str, frames: u32, packed24: bool) -> PathBuf {
        let path = dir.join(name);
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 8_000,
            bits_per_sample: if packed24 { 24 } else { 16 },
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&path, spec).unwrap();
        for n in 0..frames * 2 {
            w.write_sample((n as i32 * 7) % 3000 - 1500).unwrap();
        }
        w.finalize().unwrap();
        path
    }

    fn read_all(source: &mut Source, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0; frames * 2];
        let got = source.reader().unwrap().read_frames(&mut out).unwrap();
        out.truncate(got * 2);
        out
    }

    #[test]
    fn a_parked_reader_reads_on_from_where_it_stopped() {
        let dir = tempfile::TempDir::new().unwrap();
        for packed24 in [false, true] {
            let path = wav(dir.path(), "s.wav", 1_000, packed24);
            let mut whole =
                Source::new(WavStreamReader::open(&path).unwrap(), &path, None).unwrap();
            let expected = read_all(&mut whole, 1_000);

            let budget = OpenSources::new(8);
            let mut source =
                Source::new(WavStreamReader::open(&path).unwrap(), &path, Some(&budget)).unwrap();
            let mut got = read_all(&mut source, 300);
            source.park();
            assert!(!source.is_open());
            assert_eq!(budget.open(), 0);
            got.extend(read_all(&mut source, 700));
            assert_eq!(budget.open(), 1);
            assert_eq!(got, expected, "24-bit: {packed24}");
        }
    }

    #[test]
    fn readers_past_the_budget_close_after_their_read() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = wav(dir.path(), "s.wav", 100, false);
        let budget = OpenSources::new(2);
        let mut sources: Vec<Source> = (0..5)
            .map(|_| {
                Source::new(WavStreamReader::open(&path).unwrap(), &path, Some(&budget)).unwrap()
            })
            .collect();
        assert_eq!(budget.open(), 5);
        for s in &mut sources {
            s.park_if_over();
        }
        assert_eq!(budget.open(), 2);
        drop(sources);
        assert_eq!(budget.open(), 0);
    }

    #[test]
    fn a_reader_with_no_budget_is_never_parked() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = wav(dir.path(), "s.wav", 100, false);
        let mut source = Source::new(WavStreamReader::open(&path).unwrap(), &path, None).unwrap();
        source.park();
        assert!(source.is_open());
    }

    #[test]
    fn a_file_that_changed_while_parked_is_refused() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = wav(dir.path(), "s.wav", 100, false);
        let budget = OpenSources::new(8);
        let mut source =
            Source::new(WavStreamReader::open(&path).unwrap(), &path, Some(&budget)).unwrap();
        source.park();
        wav(dir.path(), "s.wav", 50, false);
        assert!(matches!(source.reader(), Err(DecodeError::Corrupt)));
    }

    /// A WAV whose data chunk claims one frame more than the file holds, as
    /// a copy cut short does: the streaming reader reads what is there, but
    /// only from its start.
    fn unseekable(dir: &Path, name: &str, frames: u32) -> PathBuf {
        let path = wav(dir, name, frames + 1, false);
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, &bytes[..bytes.len() - 4]).unwrap();
        assert!(WavStreamReader::open(&path).is_ok());
        assert!(WavStreamReader::open_seekable(&path).is_none());
        path
    }

    #[test]
    fn a_file_read_only_from_its_start_stays_open_and_counted() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = unseekable(dir.path(), "u.wav", 100);
        let budget = OpenSources::with(2, false);
        let mut sources: Vec<Source> = (0..3)
            .map(|_| {
                Source::new(WavStreamReader::open(&path).unwrap(), &path, Some(&budget)).unwrap()
            })
            .collect();
        for s in &mut sources {
            assert!(!s.is_parkable());
            s.park();
            s.park_if_over();
            assert!(s.is_open());
        }
        // Past the budget on the desktop: held, as every source was before.
        assert_eq!(budget.open(), 3);
        drop(sources);
        assert_eq!(budget.open(), 0);
    }

    #[test]
    fn past_the_budget_a_refusing_process_refuses_files_it_cannot_park() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = unseekable(dir.path(), "u.wav", 100);
        let seekable = wav(dir.path(), "s.wav", 100, false);
        let budget = OpenSources::with(2, true);
        let held: Vec<Source> = (0..2)
            .map(|_| {
                Source::new(WavStreamReader::open(&path).unwrap(), &path, Some(&budget)).unwrap()
            })
            .collect();
        let refused = Source::new(WavStreamReader::open(&path).unwrap(), &path, Some(&budget));
        assert!(matches!(
            refused,
            Err(crate::Error::TooManySources { max: 2 })
        ));
        assert_eq!(budget.open(), 2);
        // A file it can park is never refused: it parks instead.
        let mut parked = Source::new(
            WavStreamReader::open(&seekable).unwrap(),
            &seekable,
            Some(&budget),
        )
        .unwrap();
        parked.park_if_over();
        assert!(!parked.is_open());
        drop(held);
        assert_eq!(budget.open(), 0);
    }

    #[test]
    fn a_file_replaced_by_the_same_audio_while_parked_is_refused() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = wav(dir.path(), "s.wav", 100, false);
        let budget = OpenSources::new(8);
        let mut source =
            Source::new(WavStreamReader::open(&path).unwrap(), &path, Some(&budget)).unwrap();
        source.park();
        // The same header and samples under the same name: another file.
        let other = wav(dir.path(), "t.wav", 100, false);
        std::fs::rename(&other, &path).unwrap();
        assert!(matches!(source.reader(), Err(DecodeError::Corrupt)));
    }
}
