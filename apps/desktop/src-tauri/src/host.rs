//! The desktop's [`Host`]: the window's `AppHandle` (ADR 0013, §3).
//!
//! It keeps the behaviour the commands had before the core took a host:
//! events go to every window, read grants go to the asset protocol's scope,
//! a URL opens in the system browser, and the shared folders are Tauri's.

use std::path::Path;

use app_core::host::{Host, HostDirs, HostError};
use tauri::{AppHandle, Emitter, Manager, Runtime};

/// The desktop's host. Cheap to make: it holds a clone of the `AppHandle`.
pub struct TauriHost<R: Runtime> {
    app: AppHandle<R>,
}

impl<R: Runtime> TauriHost<R> {
    /// A host that emits to, and grants asset access on, `app`.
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
        if let Err(e) = self.app.asset_protocol_scope().allow_directory(dir, true) {
            tracing::warn!(dir = %dir.display(), error = %e, "could not allow a project in the asset scope");
        }
    }

    fn grant_read_file(&self, file: &Path) {
        if let Err(e) = self.app.asset_protocol_scope().allow_file(file) {
            tracing::warn!(file = %file.display(), error = %e, "could not allow a file in the asset scope");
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
