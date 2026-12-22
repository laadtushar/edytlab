//! The server's master keys: the key file that wraps every user's data key
//! (#1185; the owner chose a key file on the server, outside the data volume
//! and its backups, 2026-12-21).
//!
//! The file is text, one key per line, `<key-id> <base64 of 32 random
//! bytes>`; blank lines and lines starting with `#` are skipped. The **first**
//! key is the primary: every data key wrapped from now on is wrapped with it.
//! The others only unwrap, so a key is rotated by putting a new line first,
//! restarting, running `edytlab-server --rewrap-secrets`, and then deleting
//! the old line. A wrapped data key names the key id it was wrapped with
//! (Tink's key-id prefix does the same job: <https://developers.google.com/tink/wire-format>).
//!
//! [`MasterKeys::load`] refuses, and so the server refuses to start, when the
//! file is missing, is not a regular file, can be read or written by anyone
//! but its owner (OpenSSH's rule for private keys, `sshkey_perm_ok` in
//! `authfile.c`: `(st_mode & 077) != 0` is "too open"), sits inside the data
//! root (so it would ride along in the volume's backups), or holds no valid
//! key. Nothing it reports carries key bytes.

use std::collections::HashSet;
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};

use base64::Engine;
use ring::aead::{LessSafeKey, UnboundKey, AES_256_GCM};
use zeroize::Zeroizing;

/// The longest key file read; a real one is a few lines.
const MAX_KEY_FILE_BYTES: u64 = 64 * 1024;

/// Bytes in one master key (AES-256).
pub const KEY_BYTES: usize = 32;

/// Why the key file was refused. Names the file and the line, never a key.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeyFileError {
    /// It could not be opened or read.
    #[error("the secrets key file {path} could not be read: {reason}")]
    Unreadable { path: PathBuf, reason: String },
    /// It is a directory, a device or another non-file.
    #[error("the secrets key file {path} is not a regular file")]
    NotAFile { path: PathBuf },
    /// Its group or other bits are set.
    #[error(
        "the secrets key file {path} has permissions {mode:04o}, which let other users read or \
         change it; run `chmod 600` on it"
    )]
    TooOpen { path: PathBuf, mode: u32 },
    /// It lives under the data root, so the volume's backups would carry it.
    #[error(
        "the secrets key file {path} is inside the data root {data_root}; keep it outside the \
         data volume so its backups never hold the key beside what it protects"
    )]
    InsideDataRoot { path: PathBuf, data_root: PathBuf },
    /// It is longer than any key file.
    #[error("the secrets key file {path} is larger than {MAX_KEY_FILE_BYTES} bytes")]
    TooLarge { path: PathBuf },
    /// A line is not `<key-id> <base64 key>`.
    #[error("the secrets key file {path}, line {line}: {reason}")]
    BadLine {
        path: PathBuf,
        line: usize,
        reason: String,
    },
    /// No key at all.
    #[error("the secrets key file {path} holds no key")]
    Empty { path: PathBuf },
}

/// One master key and its id.
struct MasterKey {
    id: String,
    key: LessSafeKey,
}

/// Every key the key file holds, the first one primary.
pub struct MasterKeys {
    keys: Vec<MasterKey>,
}

/// Only the ids: a key's bytes never reach a log.
impl fmt::Debug for MasterKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MasterKeys")
            .field("ids", &self.ids())
            .finish()
    }
}

impl MasterKeys {
    /// Reads and checks the key file at `path`. `data_root`, when given, is
    /// the folder the file must not be inside.
    pub fn load(path: &Path, data_root: Option<&Path>) -> Result<Self, KeyFileError> {
        let unreadable = |e: std::io::Error| KeyFileError::Unreadable {
            path: path.to_owned(),
            reason: e.to_string(),
        };
        let mut file = match std::fs::File::open(path) {
            Ok(file) => file,
            // Windows refuses to open a directory as a file ("Access is
            // denied"); name it for what it is, as Unix does below.
            Err(_) if path.is_dir() => {
                return Err(KeyFileError::NotAFile {
                    path: path.to_owned(),
                })
            }
            Err(e) => return Err(unreadable(e)),
        };
        // The checks read the opened file, not the path again, so the file
        // checked is the file read.
        let meta = file.metadata().map_err(unreadable)?;
        if !meta.is_file() {
            return Err(KeyFileError::NotAFile {
                path: path.to_owned(),
            });
        }
        check_owner_only(path, &meta)?;
        if let Some(root) = data_root {
            check_outside(path, root)?;
        }
        if meta.len() > MAX_KEY_FILE_BYTES {
            return Err(KeyFileError::TooLarge {
                path: path.to_owned(),
            });
        }
        let mut text = Zeroizing::new(String::new());
        file.by_ref()
            .take(MAX_KEY_FILE_BYTES + 1)
            .read_to_string(&mut text)
            .map_err(unreadable)?;
        if text.len() as u64 > MAX_KEY_FILE_BYTES {
            return Err(KeyFileError::TooLarge {
                path: path.to_owned(),
            });
        }
        Self::parse(path, &text)
    }

    /// The keys in `text`, the key file's contents; `path` names it in errors.
    pub fn parse(path: &Path, text: &str) -> Result<Self, KeyFileError> {
        let mut keys = Vec::new();
        let mut seen = HashSet::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let bad = |reason: &str| KeyFileError::BadLine {
                path: path.to_owned(),
                line: n + 1,
                reason: reason.to_owned(),
            };
            let mut parts = line.split_whitespace();
            let (Some(id), Some(encoded), None) = (parts.next(), parts.next(), parts.next()) else {
                return Err(bad("expected `<key-id> <base64 key>`"));
            };
            if !is_key_id(id) {
                return Err(bad(
                    "a key id is 1 to 32 letters, digits, `-` or `_` (it is stored beside every \
                     wrapped key)",
                ));
            }
            if !seen.insert(id.to_owned()) {
                return Err(bad("this key id is listed twice"));
            }
            let bytes = Zeroizing::new(
                base64::engine::general_purpose::STANDARD
                    .decode(encoded)
                    .map_err(|_| bad("the key is not base64"))?,
            );
            if bytes.len() != KEY_BYTES {
                return Err(bad("a key is 32 bytes (44 base64 characters)"));
            }
            let key = UnboundKey::new(&AES_256_GCM, &bytes)
                .map_err(|_| bad("the key could not be used"))?;
            keys.push(MasterKey {
                id: id.to_owned(),
                key: LessSafeKey::new(key),
            });
        }
        if keys.is_empty() {
            return Err(KeyFileError::Empty {
                path: path.to_owned(),
            });
        }
        Ok(Self { keys })
    }

    /// The primary key's id: the one new wraps use.
    pub fn primary_id(&self) -> &str {
        &self.keys[0].id
    }

    /// The primary key.
    pub(super) fn primary(&self) -> &LessSafeKey {
        &self.keys[0].key
    }

    /// The key with `id`, if the file still holds it.
    pub(super) fn get(&self, id: &str) -> Option<&LessSafeKey> {
        self.keys.iter().find(|k| k.id == id).map(|k| &k.key)
    }

    /// Every key id, primary first.
    pub fn ids(&self) -> Vec<&str> {
        self.keys.iter().map(|k| k.id.as_str()).collect()
    }
}

/// A key id: short, and safe to store and log.
pub(super) fn is_key_id(id: &str) -> bool {
    (1..=32).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[cfg(unix)]
fn check_owner_only(path: &Path, meta: &std::fs::Metadata) -> Result<(), KeyFileError> {
    use std::os::unix::fs::PermissionsExt;
    let mode = meta.permissions().mode() & 0o7777;
    if mode & 0o077 != 0 {
        return Err(KeyFileError::TooOpen {
            path: path.to_owned(),
            mode,
        });
    }
    Ok(())
}

/// The hosted server runs on Linux; elsewhere (a developer's Windows build)
/// there are no mode bits to read.
#[cfg(not(unix))]
fn check_owner_only(_: &Path, _: &std::fs::Metadata) -> Result<(), KeyFileError> {
    Ok(())
}

/// Refuses a key file whose real path is inside the data root's real path.
fn check_outside(path: &Path, data_root: &Path) -> Result<(), KeyFileError> {
    let unreadable = |e: std::io::Error| KeyFileError::Unreadable {
        path: path.to_owned(),
        reason: e.to_string(),
    };
    let real = path.canonicalize().map_err(unreadable)?;
    // A data root that does not exist yet holds nothing.
    let Ok(root) = data_root.canonicalize() else {
        return Ok(());
    };
    if real.starts_with(&root) {
        return Err(KeyFileError::InsideDataRoot {
            path: path.to_owned(),
            data_root: data_root.to_owned(),
        });
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A key line with `id` and 32 bytes of `fill`.
    pub(crate) fn key_line(id: &str, fill: u8) -> String {
        format!(
            "{id} {}",
            base64::engine::general_purpose::STANDARD.encode([fill; KEY_BYTES])
        )
    }

    /// Writes `text` to `dir/name` with `mode` (owner-only unless a test says
    /// otherwise).
    pub(crate) fn write_key_file(dir: &Path, name: &str, text: &str, mode: u32) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        #[cfg(not(unix))]
        let _ = mode;
        path
    }

    #[test]
    fn the_first_key_is_primary_and_comments_are_skipped() {
        let text = format!(
            "# rotated 2027-01\n\n{}\n{}\n",
            key_line("k2", 2),
            key_line("k1", 1)
        );
        let keys = MasterKeys::parse(Path::new("keys"), &text).unwrap();
        assert_eq!(keys.primary_id(), "k2");
        assert_eq!(keys.ids(), ["k2", "k1"]);
        assert!(keys.get("k1").is_some());
        assert!(keys.get("k3").is_none());
    }

    #[test]
    fn a_bad_line_is_refused_with_its_number_and_no_key() {
        let cases = [
            ("k1", "expected"),
            ("k1 AAAA extra", "expected"),
            ("k/1 AAAA", "key id"),
            ("k1 not-base64!", "not base64"),
            ("k1 AAAA", "32 bytes"),
        ];
        for (line, why) in cases {
            let text = format!("# a comment\n{line}\n");
            let err = MasterKeys::parse(Path::new("keys"), &text).unwrap_err();
            let shown = err.to_string();
            assert!(shown.contains("line 2"), "{shown}");
            assert!(shown.contains(why), "{line}: {shown}");
        }
        let twice = format!("{}\n{}\n", key_line("k1", 1), key_line("k1", 2));
        let err = MasterKeys::parse(Path::new("keys"), &twice).unwrap_err();
        assert!(err.to_string().contains("listed twice"), "{err}");
        // A refusal never repeats a key's text.
        let line = key_line("k1", 7);
        let encoded = line.split_whitespace().nth(1).unwrap();
        let err = MasterKeys::parse(Path::new("keys"), &format!("{line}\n{line}\n")).unwrap_err();
        assert!(!err.to_string().contains(encoded), "{err}");
        assert!(!format!("{err:?}").contains(encoded), "{err:?}");
    }

    #[test]
    fn a_file_with_no_key_is_refused() {
        let err = MasterKeys::parse(Path::new("keys"), "# nothing yet\n\n").unwrap_err();
        assert!(matches!(err, KeyFileError::Empty { .. }), "{err}");
    }

    #[test]
    fn debug_shows_ids_only() {
        let line = key_line("k1", 9);
        let encoded = line.split_whitespace().nth(1).unwrap().to_owned();
        let keys = MasterKeys::parse(Path::new("keys"), &line).unwrap();
        let shown = format!("{keys:?}");
        assert!(shown.contains("k1"), "{shown}");
        assert!(!shown.contains(&encoded), "{shown}");
    }

    #[test]
    fn a_missing_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let err = MasterKeys::load(&dir.path().join("absent"), None).unwrap_err();
        assert!(matches!(err, KeyFileError::Unreadable { .. }), "{err}");
    }

    #[test]
    fn a_directory_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let err = MasterKeys::load(dir.path(), None).unwrap_err();
        assert!(matches!(err, KeyFileError::NotAFile { .. }), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn a_file_others_can_read_or_write_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        for mode in [0o644, 0o640, 0o604, 0o620, 0o602, 0o660] {
            let path = write_key_file(dir.path(), "keys", &key_line("k1", 1), mode);
            let err = MasterKeys::load(&path, None).unwrap_err();
            assert_eq!(
                err,
                KeyFileError::TooOpen {
                    path: path.clone(),
                    mode
                },
                "{mode:o}"
            );
            assert!(err.to_string().contains("chmod 600"), "{err}");
        }
        for mode in [0o600, 0o400] {
            let path = write_key_file(dir.path(), "keys", &key_line("k1", 1), mode);
            assert!(MasterKeys::load(&path, None).is_ok(), "{mode:o}");
        }
    }

    #[test]
    fn a_file_inside_the_data_root_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        std::fs::create_dir_all(root.join("etc")).unwrap();
        let inside = write_key_file(&root.join("etc"), "keys", &key_line("k1", 1), 0o600);
        let err = MasterKeys::load(&inside, Some(&root)).unwrap_err();
        assert!(matches!(err, KeyFileError::InsideDataRoot { .. }), "{err}");
        let outside = write_key_file(dir.path(), "keys", &key_line("k1", 1), 0o600);
        assert!(MasterKeys::load(&outside, Some(&root)).is_ok());
    }

    /// A link from outside into the data root is the file inside it.
    #[cfg(unix)]
    #[test]
    fn a_link_to_a_file_inside_the_data_root_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        std::fs::create_dir_all(&root).unwrap();
        let inside = write_key_file(&root, "keys", &key_line("k1", 1), 0o600);
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&inside, &link).unwrap();
        let err = MasterKeys::load(&link, Some(&root)).unwrap_err();
        assert!(matches!(err, KeyFileError::InsideDataRoot { .. }), "{err}");
    }

    #[test]
    fn an_oversized_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let text = "#".repeat(MAX_KEY_FILE_BYTES as usize + 1);
        let path = write_key_file(dir.path(), "keys", &text, 0o600);
        let err = MasterKeys::load(&path, None).unwrap_err();
        assert!(matches!(err, KeyFileError::TooLarge { .. }), "{err}");
    }
}
