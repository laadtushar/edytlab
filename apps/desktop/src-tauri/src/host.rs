//! The desktop's [`Host`]: the window's `AppHandle` (ADR 0013, §3).
//!
//! It keeps the behaviour the commands had before the core took a host:
//! events go to every window, read grants go to the app's read scope, a URL
//! opens in the system browser, and the shared folders are Tauri's.

use std::path::{Path, PathBuf};

use app_core::host::{Host, HostDirs, HostError};
use tauri::scope::fs::Scope;
use tauri::utils::config::FsScope;
use tauri::{AppHandle, Emitter, Manager, Runtime};

/// The files the window may read, through the loopback media server
/// (`commands::media`) and nothing else (#1370). Opening a project, a track's
/// source and a compare render grant theirs here.
///
/// It is Tauri's own file scope, made from code: the same glob matching the
/// asset protocol's scope used, so a grant reaches exactly what it did there.
/// On Linux and macOS a `**` does not reach through a hidden folder, which is
/// why a project's `.audiograph` caches are granted by name.
struct ReadScope(Scope);

/// What the window could read before any grant, as the `assetProtocol` scope
/// in `tauri.conf.json` said.
const STARTING_SCOPE: &str = "$APPDATA/**";

/// The app's read scope, made on first use. Lazily, so a test app built with
/// `tauri::test::mock_builder` has one too.
pub fn read_scope<R: Runtime, M: Manager<R>>(app: &M) -> Scope {
    if let Some(scope) = app.try_state::<ReadScope>() {
        return scope.0.clone();
    }
    let start = FsScope::AllowedPaths(vec![PathBuf::from(STARTING_SCOPE)]);
    let scope = Scope::new(app, &start).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "could not make the starting read scope; starting empty");
        Scope::new(app, &FsScope::AllowedPaths(Vec::new()))
            .expect("an empty scope has no pattern to fail")
    });
    // A second caller racing here loses `manage` and both use the winner.
    app.manage(ReadScope(scope));
    app.state::<ReadScope>().0.clone()
}

/// The desktop's host. Cheap to make: it holds a clone of the `AppHandle`.
pub struct TauriHost<R: Runtime> {
    app: AppHandle<R>,
}

impl<R: Runtime> TauriHost<R> {
    /// A host that emits to, and grants reads on, `app`.
    pub fn new(app: AppHandle<R>) -> Self {
        Self { app }
    }
}

impl<R: Runtime> Host for TauriHost<R> {
    /// A failed emit usually means the window was closed; it is logged and
    /// dropped, so a turn carries on and its history stays consistent.
    fn emit(&self, event: &str, payload: serde_json::Value) {
        if let Err(e) = self.app.emit(event, payload) {
            tracing::warn!(event, error = %e, "failed to emit an event");
        }
    }

    fn grant_read_dir(&self, dir: &Path) {
        if let Err(e) = read_scope(&self.app).allow_directory(dir, true) {
            tracing::warn!(dir = %dir.display(), error = %e, "could not allow a project in the read scope");
        }
    }

    fn grant_read_file(&self, file: &Path) {
        if let Err(e) = read_scope(&self.app).allow_file(file) {
            tracing::warn!(file = %file.display(), error = %e, "could not allow a file in the read scope");
        }
    }

    /// The URL is never logged or put in the error: the reason is a fixed
    /// sentence.
    fn open_url(&self, url: &str) -> Result<(), HostError> {
        tauri_plugin_opener::open_url(url, None::<&str>)
            .map_err(|_| HostError::Failed("no browser could be opened"))
    }

    /// The resource directory the installer fills from `bundle.resources`,
    /// and the models folder in the local (not roaming) data folder, as
    /// `lib.rs` hands it to the model downloads.
    fn dirs(&self) -> HostDirs {
        let path = self.app.path();
        HostDirs {
            resources: path.resource_dir().ok(),
            models: path.app_local_data_dir().ok().map(|dir| dir.join("models")),
        }
    }
}
