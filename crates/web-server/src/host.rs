//! The [`Host`] a workspace's commands run against on the server (ADR 0013
//! §3).
//!
//! Row 3 has no event stream yet, so an event is logged and dropped, which is
//! what a host with nobody listening does (row 4 sends them to the
//! workspace's subscribers). Read grants are kept: they are the roots the
//! file route of row 5 will serve from.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use app_core::host::{Host, HostError};

/// One user's host.
#[derive(Default)]
pub struct ServerHost {
    granted: Mutex<Vec<PathBuf>>,
}

impl ServerHost {
    /// The folders and files the page has been granted, in the order granted.
    pub fn granted(&self) -> Vec<PathBuf> {
        self.granted
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn grant(&self, path: &Path) {
        let mut granted = self
            .granted
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !granted.iter().any(|p| p == path) {
            granted.push(path.to_path_buf());
        }
    }
}

impl Host for ServerHost {
    fn emit(&self, event: &str, _payload: serde_json::Value) {
        tracing::debug!(event, "no event stream yet; event dropped");
    }

    fn grant_read_dir(&self, dir: &Path) {
        self.grant(dir);
    }

    fn grant_read_file(&self, file: &Path) {
        self.grant(file);
    }

    /// A server cannot open a browser on the user's machine; the page shows a
    /// link instead.
    fn open_url(&self, _url: &str) -> Result<(), HostError> {
        Err(HostError::Unsupported)
    }
}
