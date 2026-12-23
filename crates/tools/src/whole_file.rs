//! A file the user named is written whole or not at all.
//!
//! An export used to be written straight onto the file the user named. A
//! render or an encode that failed partway (a full disk, a render stopped,
//! a decode error in a source) left a truncated file under that name, and
//! one written over an earlier export destroyed the earlier file as well.
//!
//! [`write_whole`] writes to a staging file beside the destination and
//! renames it onto the destination only once the write has succeeded. A
//! failure removes the staging file, so the destination is either the
//! earlier file, untouched, or absent. A rename in one folder replaces the
//! destination in one step on every platform the app runs on.
//!
//! What a user sees of an overwrite is unchanged: the destination ends up
//! holding the new file, with the permissions the old one had. Two things
//! differ, both towards safety. Another hard link to the old file keeps the
//! old content instead of changing with it. A symlink at the destination is
//! followed, so the file it points to is replaced, as before, and the link
//! stays a link.

use std::io;
use std::path::{Path, PathBuf};

/// Run `write` on a staging path beside `destination`, then put the result
/// at `destination`. The staging file exists, empty, when `write` is
/// called; `write` may truncate it or create it afresh. On any failure the
/// staging file is removed and `destination` is left as it was.
pub fn write_whole<T, E>(
    destination: &Path,
    write: impl FnOnce(&Path) -> Result<T, E>,
) -> Result<T, E>
where
    E: From<io::Error>,
{
    let destination = resolve(destination);
    let staging = staging_beside(&destination)?;
    // Closed before `write` opens it by name; the path still removes the
    // file when dropped, so every early return below cleans up.
    let staging = staging.into_temp_path();
    let value = write(&staging)?;
    put(staging, &destination)?;
    Ok(value)
}

/// Rename a finished staging file onto `destination`. `std::fs::rename`,
/// not `tempfile`'s `persist`: on Windows `persist` hands `MoveFileExW` the
/// bare path, which fails for a path past 260 characters (a destination
/// whose own name takes 255), where std passes the long form. A failure
/// leaves the staging path armed, so it is removed when dropped.
fn put(mut staging: tempfile::TempPath, destination: &Path) -> io::Result<()> {
    std::fs::rename(&staging, destination)
        .map_err(|e| unnamed(e, "could not put the finished file at the destination"))?;
    // Its name now belongs to the destination.
    staging.disable_cleanup(true);
    Ok(())
}

/// `tempfile`'s errors name the full path, which must not reach the model
/// or a hosted page; keep the kind and the cause, say what failed.
fn unnamed(e: io::Error, what: &str) -> io::Error {
    let cause = e
        .get_ref()
        .and_then(|inner| inner.source())
        .map(|c| c.to_string())
        .unwrap_or_else(|| io::Error::from(e.kind()).to_string());
    io::Error::new(e.kind(), format!("{what}: {cause}"))
}

/// A symlink at the destination is followed, so the file it names is
/// replaced and the link stays.
fn resolve(destination: &Path) -> PathBuf {
    match std::fs::symlink_metadata(destination) {
        Ok(m) if m.file_type().is_symlink() => {
            std::fs::canonicalize(destination).unwrap_or_else(|_| destination.to_path_buf())
        }
        _ => destination.to_path_buf(),
    }
}

/// What a staging file is named: hidden where the platform hides dot files,
/// and short, so it fits beside a destination whose own name takes the
/// 255 bytes a name may have. It does not carry the destination's name; a
/// staging file a crash left behind is known by this prefix and
/// [`STAGING_SUFFIX`] ([`is_staging_name`]).
pub const STAGING_PREFIX: &str = ".edytlab-export-";
/// See [`STAGING_PREFIX`].
pub const STAGING_SUFFIX: &str = ".partial";

/// Whether `name` is the name of a staging file [`write_whole`] (or a
/// transcript export) makes, which a crash can leave behind.
pub fn is_staging_name(name: &std::ffi::OsStr) -> bool {
    name.to_str().is_some_and(|n| {
        n.len() > STAGING_PREFIX.len() + STAGING_SUFFIX.len()
            && n.starts_with(STAGING_PREFIX)
            && n.ends_with(STAGING_SUFFIX)
    })
}

/// A new, empty staging file beside `destination`, which is in the folder
/// it will be renamed into. It is made as any file the process saves is:
/// readable as the process's umask allows (0644 under a desktop's usual
/// 022, 0600 on the hosted server, which sets 077), or with the mode of the
/// file it will replace.
pub(crate) fn staging_beside(destination: &Path) -> io::Result<tempfile::NamedTempFile> {
    let folder = match destination.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    // Opened by std, as `File::create` opens a file: mode 0666 less the
    // umask on unix, and on Windows a path of any length and no temporary
    // attribute, which `tempfile`'s own opener sets and the renamed export
    // would keep.
    let staging = tempfile::Builder::new()
        .prefix(STAGING_PREFIX)
        .suffix(STAGING_SUFFIX)
        .make_in(folder, |path| {
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(path)
        })
        .map_err(|e| unnamed(e, "could not create a staging file beside the destination"))?;
    keep_mode(staging.as_file(), destination)?;
    Ok(staging)
}

/// An overwritten file keeps the mode it had.
#[cfg(unix)]
fn keep_mode(file: &std::fs::File, destination: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(destination) {
        Ok(metadata) => file.set_permissions(std::fs::Permissions::from_mode(
            metadata.permissions().mode() & 0o7777,
        )),
        Err(_) => Ok(()),
    }
}

#[cfg(not(unix))]
fn keep_mode(_file: &std::fs::File, _destination: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leftovers(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".partial"))
            .collect()
    }

    #[test]
    fn a_successful_write_lands_whole() {
        let dir = tempfile::TempDir::new().unwrap();
        let dest = dir.path().join("out.wav");
        write_whole::<_, io::Error>(&dest, |p| std::fs::write(p, b"new")).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"new");
        assert!(leftovers(dir.path()).is_empty());
    }

    #[test]
    fn a_failed_write_leaves_no_file_and_an_earlier_one_untouched() {
        let dir = tempfile::TempDir::new().unwrap();
        let fresh = dir.path().join("fresh.wav");
        let failed = write_whole(&fresh, |p| {
            std::fs::write(p, b"half")?;
            Err::<(), _>(io::Error::other("render failed"))
        });
        assert!(failed.is_err());
        assert!(!fresh.exists(), "a failed export left a file behind");

        let earlier = dir.path().join("earlier.wav");
        std::fs::write(&earlier, b"earlier export").unwrap();
        let _ = write_whole(&earlier, |p| {
            std::fs::write(p, b"half")?;
            Err::<(), _>(io::Error::other("render failed"))
        });
        assert_eq!(std::fs::read(&earlier).unwrap(), b"earlier export");
        assert!(leftovers(dir.path()).is_empty());
    }

    /// A destination whose name takes all 255 bytes still gets a staging
    /// file, and one that does not carry its name.
    #[test]
    fn a_name_of_255_bytes_is_written_and_staged_under_a_short_name() {
        let dir = tempfile::TempDir::new().unwrap();
        let dest = dir.path().join(format!("{}.wav", "a".repeat(251)));
        let mut staged = None;
        write_whole::<_, io::Error>(&dest, |p| {
            staged = Some(p.file_name().unwrap().to_owned());
            std::fs::write(p, b"new")
        })
        .unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"new");
        let staged = staged.unwrap();
        assert!(is_staging_name(&staged), "{staged:?}");
        assert!(!staged.to_string_lossy().contains("aaaa"), "{staged:?}");
        assert!(!is_staging_name(std::ffi::OsStr::new(
            ".edytlab-export-.partial"
        )));
        assert!(!is_staging_name(std::ffi::OsStr::new("take.partial")));
    }

    /// Set in the child processes [`a_new_file_is_made_as_the_umask_allows`]
    /// runs, to the umask the child sets, which stays out of the other tests.
    #[cfg(unix)]
    const UMASK_CHILD: &str = "EDYTLAB_TEST_UMASK_CHILD";

    /// A new export is made as any file the process saves: 0644 under a
    /// desktop's usual umask, 0600 under the 077 the hosted server sets.
    #[cfg(unix)]
    #[test]
    fn a_new_file_is_made_as_the_umask_allows() {
        use std::os::unix::fs::PermissionsExt;
        const NAME: &str = "whole_file::tests::a_new_file_is_made_as_the_umask_allows";
        let Some(umask) = std::env::var_os(UMASK_CHILD) else {
            for umask in ["022", "077"] {
                let out = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", NAME, "--nocapture", "--test-threads=1"])
                    .env(UMASK_CHILD, umask)
                    .output()
                    .unwrap();
                let stdout = String::from_utf8_lossy(&out.stdout);
                assert!(
                    out.status.success() && stdout.contains("1 passed"),
                    "umask {umask}: {stdout}{}",
                    String::from_utf8_lossy(&out.stderr)
                );
            }
            return;
        };
        let umask = u32::from_str_radix(umask.to_str().unwrap(), 8).unwrap();
        // SAFETY: sets this child's file creation mask; nothing else runs.
        unsafe { libc::umask(umask as libc::mode_t) };
        let dir = tempfile::TempDir::new().unwrap();
        let dest = dir.path().join("new.wav");
        write_whole::<_, io::Error>(&dest, |p| std::fs::write(p, b"new")).unwrap();
        let mode = std::fs::metadata(&dest).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode, 0o666 & !umask, "umask {umask:o}");
    }

    #[cfg(unix)]
    #[test]
    fn an_overwrite_keeps_the_mode_and_a_symlink_stays_a_link() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::TempDir::new().unwrap();
        let target = dir.path().join("target.wav");
        std::fs::write(&target, b"old").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o640)).unwrap();
        let link = dir.path().join("link.wav");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        write_whole::<_, io::Error>(&link, |p| std::fs::write(p, b"new")).unwrap();
        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode, 0o640);
    }
}
