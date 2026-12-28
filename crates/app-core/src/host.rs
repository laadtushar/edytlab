//! What the application core needs from the program it runs in (ADR 0013, §3).
//!
//! The desktop app answers through `TauriHost` (in the desktop crate), which
//! wraps the window's `AppHandle`; a hosted server will answer per user. The
//! core calls these methods and never names Tauri.
//!
//! This is the first slice of §3's table: events, read grants and opening a
//! URL, the three the desktop's commands call today. Secrets are behind
//! [`crate::secrets::SecretStore`], which the program hands to
//! [`crate::state::Workspace::with_secrets`] when it builds the state (the
//! desktop builds it before its window, and so before any host exists); a
//! `secrets` method joins this trait when something builds the state from a
//! host. [`Host::dirs`] names the folders the program keeps for every user
//! (its bundled files, its downloaded models); a user's own folders are the
//! workspace's. Path policy and capabilities join it in their own changes.

use std::path::{Path, PathBuf};

use serde::Serialize;

/// Why the host could not do what it was asked.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HostError {
    /// This host has no way to do it (a server cannot open a browser on the
    /// user's machine).
    #[error("not supported here")]
    Unsupported,
    /// It tried and failed. The text is fixed by the host and carries no
    /// argument, so a URL never ends up in an error.
    #[error("{0}")]
    Failed(&'static str),
}

/// The folders a program keeps for every user it serves: read-only to the
/// commands, and the same for everyone. A user's own folders (projects,
/// settings, skills) are the workspace's, never these.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostDirs {
    /// The files the program ships with (the project templates, the
    /// third-party notices): the desktop's resource directory, or the folder
    /// a server is started with. `None` when it has none.
    pub resources: Option<PathBuf>,
    /// Where downloaded ML models are kept. `None` when it has none.
    pub models: Option<PathBuf>,
}

/// The program the core runs in.
pub trait Host: Send + Sync {
    /// Sends `payload` to whoever listens for `event` (the window, or the
    /// workspace's subscribers). A host that has nobody to send to drops it:
    /// an event is a notice, and a closed window must not stop a turn.
    fn emit(&self, event: &str, payload: serde_json::Value);

    /// Lets the page read files under `dir` (the desktop's asset scope).
    fn grant_read_dir(&self, dir: &Path);

    /// Lets the page read one file; see [`Host::grant_read_dir`].
    fn grant_read_file(&self, file: &Path);

    /// Opens `url` in the user's browser.
    fn open_url(&self, url: &str) -> Result<(), HostError>;

    /// The folders this program keeps for every user: see [`HostDirs`].
    fn dirs(&self) -> HostDirs;
}

/// Serialises `payload` and sends it through [`Host::emit`]. A payload that
/// does not serialise is a bug in this crate's own types, so it is logged and
/// dropped like any other undeliverable event.
pub fn emit<T: Serialize>(host: &dyn Host, event: &str, payload: T) {
    match serde_json::to_value(payload) {
        Ok(value) => host.emit(event, value),
        Err(e) => tracing::warn!(event, error = %e, "could not serialise an event payload"),
    }
}

/// Grants the page a project folder: the folder itself and, by name, each
/// preview cache under its `.audiograph`.
///
/// Granting the folder is not enough on Linux and macOS: Tauri matches the
/// asset scope with `require_literal_leading_dot` there, so `dir/**` does not
/// reach through `.audiograph`, and the previews the transport plays and the
/// auditions the chat plays live under it (#402). The caches are therefore
/// granted by name, which a literal `.` satisfies; the rest of `.audiograph`
/// stays out of reach. Their names are `tools::preview_cache::CACHE_DIRS`, the
/// list Save As leaves out of a copy too (#576), so a new cache is granted by
/// being added there.
pub fn grant_project_read(host: &dyn Host, dir: &Path) {
    host.grant_read_dir(dir);
    for name in tools::preview_cache::CACHE_DIRS {
        host.grant_read_dir(tools::PreviewCache::in_dir(dir, name).dir());
    }
}

/// A host that records what it was asked, for tests in this crate and the
/// desktop crate's.
#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    use super::{Host, HostDirs, HostError};

    /// One thing a [`CollectingHost`] was asked to do.
    #[derive(Debug, Clone, PartialEq)]
    pub enum Call {
        /// [`Host::emit`]: the event name and its payload.
        Emit(String, serde_json::Value),
        /// [`Host::grant_read_dir`].
        GrantDir(PathBuf),
        /// [`Host::grant_read_file`].
        GrantFile(PathBuf),
        /// [`Host::open_url`].
        OpenUrl(String),
    }

    /// Records every call in order; `open_url` answers `Unsupported`, and
    /// `dirs` the folders it was made with (none by default).
    #[derive(Default)]
    pub struct CollectingHost {
        calls: Mutex<Vec<Call>>,
        dirs: HostDirs,
    }

    impl CollectingHost {
        /// A host whose [`Host::dirs`] answers `dirs`.
        pub fn with_dirs(dirs: HostDirs) -> Self {
            Self {
                calls: Mutex::default(),
                dirs,
            }
        }

        /// Every call so far, in order.
        pub fn calls(&self) -> Vec<Call> {
            self.calls.lock().expect("host log").clone()
        }

        /// The events sent, as `(name, payload)`, in order.
        pub fn events(&self) -> Vec<(String, serde_json::Value)> {
            self.calls()
                .into_iter()
                .filter_map(|c| match c {
                    Call::Emit(name, payload) => Some((name, payload)),
                    _ => None,
                })
                .collect()
        }

        fn push(&self, call: Call) {
            self.calls.lock().expect("host log").push(call);
        }
    }

    impl Host for CollectingHost {
        fn emit(&self, event: &str, payload: serde_json::Value) {
            self.push(Call::Emit(event.to_string(), payload));
        }
        fn grant_read_dir(&self, dir: &Path) {
            self.push(Call::GrantDir(dir.to_path_buf()));
        }
        fn grant_read_file(&self, file: &Path) {
            self.push(Call::GrantFile(file.to_path_buf()));
        }
        fn open_url(&self, url: &str) -> Result<(), HostError> {
            self.push(Call::OpenUrl(url.to_string()));
            Err(HostError::Unsupported)
        }
        fn dirs(&self) -> HostDirs {
            self.dirs.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{Call, CollectingHost};
    use super::*;

    #[test]
    fn grant_project_read_grants_the_folder_then_each_cache_by_name() {
        let host = CollectingHost::default();
        let dir = Path::new("/projects/set");
        grant_project_read(&host, dir);
        let calls = host.calls();
        assert_eq!(calls[0], Call::GrantDir(dir.to_path_buf()));
        assert_eq!(calls.len(), 1 + tools::preview_cache::CACHE_DIRS.len());
        for (call, name) in calls[1..].iter().zip(tools::preview_cache::CACHE_DIRS) {
            let Call::GrantDir(granted) = call else {
                panic!("expected a directory grant, got {call:?}");
            };
            assert!(
                granted.starts_with(dir),
                "{granted:?} is outside the project"
            );
            assert!(
                granted.to_string_lossy().contains(name),
                "{granted:?} is not the {name} cache"
            );
        }
    }

    #[test]
    fn collecting_host_records_file_grants_and_refuses_urls() {
        let host = CollectingHost::default();
        host.grant_read_file(Path::new("/projects/set/take.wav"));
        assert!(matches!(
            host.open_url("https://example.com"),
            Err(HostError::Unsupported)
        ));
        assert_eq!(
            host.calls(),
            vec![
                Call::GrantFile("/projects/set/take.wav".into()),
                Call::OpenUrl("https://example.com".into()),
            ]
        );
        assert!(host.events().is_empty());
    }

    #[test]
    fn emit_serialises_the_payload() {
        #[derive(Serialize)]
        struct P {
            text: &'static str,
        }
        let host = CollectingHost::default();
        emit(&host, "agent://text-delta", P { text: "hi" });
        assert_eq!(
            host.events(),
            vec![(
                "agent://text-delta".to_string(),
                serde_json::json!({ "text": "hi" })
            )]
        );
    }
}
