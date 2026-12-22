//! A user's storage quota (ADR 0013 §4, point 6).
//!
//! The server sums the user's folder when their workspace opens and after
//! each command. Over the quota the workspace refuses commands that could
//! write, and an upload is refused in advance when `used + size > quota`, so
//! the overshoot is bounded by one command's output. An upload in flight
//! holds a [`Reservation`] for its size from before its body streams until
//! it is imported and counted, so several at once cannot each pass the
//! check against the same free space.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The text a refused command or upload answers with.
pub const OVER_QUOTA: &str = "your storage is full: delete a project or free space first";

/// One user's quota over their folder.
#[derive(Debug)]
pub struct Quota {
    dir: Option<PathBuf>,
    limit: Option<u64>,
    used: AtomicU64,
    reserved: AtomicU64,
}

/// Why an upload or a command was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{OVER_QUOTA}")]
pub struct OverQuota;

impl Quota {
    /// A quota of `limit` bytes over `dir`; `None` for either means no limit
    /// is enforced. Sums `dir` once.
    pub fn new(dir: Option<PathBuf>, limit: Option<u64>) -> Self {
        let quota = Self {
            dir,
            limit,
            used: AtomicU64::new(0),
            reserved: AtomicU64::new(0),
        };
        quota.recount();
        quota
    }

    /// Bytes in the user's folder at the last count.
    pub fn used(&self) -> u64 {
        self.used.load(Ordering::Relaxed)
    }

    /// The limit, if one is enforced.
    pub fn limit(&self) -> Option<u64> {
        self.limit
    }

    /// Sums the user's folder again. Call it after anything lands there.
    pub fn recount(&self) {
        if let Some(dir) = &self.dir {
            self.used.store(folder_size(dir), Ordering::Relaxed);
        }
    }

    /// Whether the folder is already over the limit, so commands that write
    /// are refused.
    pub fn is_over(&self) -> bool {
        self.limit.is_some_and(|limit| self.used() > limit)
    }

    /// Bytes held by uploads in flight.
    pub fn reserved(&self) -> u64 {
        self.reserved.load(Ordering::SeqCst)
    }

    /// Refuses an upload of `bytes` that would take the folder, with the
    /// uploads already in flight, over the limit.
    pub fn admit(&self, bytes: u64) -> Result<(), OverQuota> {
        match self.limit {
            Some(limit)
                if self
                    .used()
                    .saturating_add(self.reserved())
                    .saturating_add(bytes)
                    > limit =>
            {
                Err(OverQuota)
            }
            _ => Ok(()),
        }
    }

    /// Holds `bytes` of the free space for an upload, or refuses it as
    /// [`Quota::admit`] would. Take it before the body streams, with the
    /// declared length (else the largest upload allowed), and keep it until
    /// the file is imported and [`Quota::recount`] has run; dropping it gives
    /// the space back. Two uploads racing cannot both take the last space.
    pub fn reserve(&self, bytes: u64) -> Result<Reservation<'_>, OverQuota> {
        let mut held = self.reserved.load(Ordering::SeqCst);
        loop {
            if let Some(limit) = self.limit {
                if self.used().saturating_add(held).saturating_add(bytes) > limit {
                    return Err(OverQuota);
                }
            }
            match self.reserved.compare_exchange(
                held,
                held.saturating_add(bytes),
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return Ok(Reservation { quota: self, bytes }),
                Err(now) => held = now,
            }
        }
    }
}

/// Free space an upload holds until dropped ([`Quota::reserve`]).
#[derive(Debug)]
#[must_use = "dropping it gives the space back at once"]
pub struct Reservation<'a> {
    quota: &'a Quota,
    bytes: u64,
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        self.quota.reserved.fetch_sub(self.bytes, Ordering::SeqCst);
    }
}

/// Whether `command` may run while its user is over quota: it only reads, or
/// it deletes. Judged by name, as the frontend's command names follow these
/// prefixes; a command that writes under another name is refused, and so is
/// one that reads by name but may write ([`WRITES_DESPITE_NAME`]).
pub fn allowed_over_quota(command: &str) -> bool {
    const PREFIXES: &[&str] = &["get_", "list_", "read_", "has_", "delete_"];
    if WRITES_DESPITE_NAME.contains(&command) {
        return false;
    }
    PREFIXES.iter().any(|p| command.starts_with(p))
        || matches!(
            command,
            "chatgpt_status"
                | "ml_model_status"
                | "ml_runtime_status"
                | "third_party_notices"
                | "cancel_long_running_tool"
        )
}

/// Commands named as reads that may write a file into the project:
/// `get_lane_peaks` writes a flattened copy of a track cut into clips the
/// first time its lane is drawn (#1245).
const WRITES_DESPITE_NAME: &[&str] = &["get_lane_peaks"];

/// The bytes of every file under `dir`, not following symlinks (a project
/// folder gets files only from the server, §7, so a link counts as itself).
/// A folder that cannot be read counts as empty.
fn folder_size(dir: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uploads_in_flight_hold_their_space_until_dropped() {
        let dir = tempfile::tempdir().expect("tempdir");
        let quota = Quota::new(Some(dir.path().into()), Some(1000));
        let first = quota.reserve(600).expect("room");
        assert_eq!(
            quota.reserve(600).err(),
            Some(OverQuota),
            "the space is held"
        );
        assert_eq!(quota.admit(600), Err(OverQuota));
        let second = quota.reserve(400).expect("what is left");
        assert_eq!(quota.reserved(), 1000);
        drop((first, second));
        assert_eq!(quota.reserved(), 0);
        assert!(quota.reserve(1000).is_ok());
    }

    fn write(dir: &Path, name: &str, bytes: usize) {
        std::fs::write(dir.join(name), vec![0u8; bytes]).expect("write");
    }

    #[test]
    fn the_folder_is_summed_with_its_subfolders() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(dir.path().join("p")).expect("mkdir");
        write(dir.path(), "a", 100);
        write(&dir.path().join("p"), "b", 50);
        let quota = Quota::new(Some(dir.path().into()), Some(1000));
        assert_eq!(quota.used(), 150);
        write(dir.path(), "c", 25);
        assert_eq!(quota.used(), 150, "counted only when asked");
        quota.recount();
        assert_eq!(quota.used(), 175);
    }

    #[test]
    fn an_upload_that_would_pass_the_limit_is_refused_in_advance() {
        let dir = tempfile::tempdir().expect("tempdir");
        write(dir.path(), "a", 600);
        let quota = Quota::new(Some(dir.path().into()), Some(1000));
        assert_eq!(quota.admit(400), Ok(()));
        assert_eq!(quota.admit(401), Err(OverQuota));
        assert!(!quota.is_over());
    }

    #[test]
    fn over_the_limit_the_folder_is_over_until_space_is_freed() {
        let dir = tempfile::tempdir().expect("tempdir");
        write(dir.path(), "a", 1001);
        let quota = Quota::new(Some(dir.path().into()), Some(1000));
        assert!(quota.is_over());
        std::fs::remove_file(dir.path().join("a")).expect("rm");
        quota.recount();
        assert!(!quota.is_over());
    }

    #[test]
    fn no_limit_admits_anything() {
        let quota = Quota::new(None, None);
        assert_eq!(quota.admit(u64::MAX), Ok(()));
        assert!(!quota.is_over());
    }

    #[test]
    fn reads_and_deletes_run_over_quota_and_writes_do_not() {
        for ok in ["get_graph", "list_tracks", "read_skill", "delete_skill"] {
            assert!(allowed_over_quota(ok), "{ok}");
        }
        for refused in [
            "send_message",
            "render_range",
            "batch_load",
            "upsert_skill",
            "get_lane_peaks",
        ] {
            assert!(!allowed_over_quota(refused), "{refused}");
        }
    }
}
