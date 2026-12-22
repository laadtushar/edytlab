//! The [`Host`] a workspace's commands run against on the server (ADR 0013
//! §3).
//!
//! An event goes into the host's [`EventHub`], which numbers it, keeps it for
//! a reconnecting browser and sends it to every stream open on
//! `GET /api/events` (row 4). One host per workspace, so one hub per
//! workspace. Read grants are kept: they are the roots the file route of
//! row 5 will serve from.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use app_core::host::{Host, HostError};

use crate::events::EventHub;

/// One user's host.
#[derive(Default)]
pub struct ServerHost {
    granted: Mutex<Vec<PathBuf>>,
    events: EventHub,
}

impl ServerHost {
    /// The workspace's event ring and broadcast.
    pub fn events(&self) -> &EventHub {
        &self.events
    }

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
    fn emit(&self, event: &str, payload: serde_json::Value) {
        self.events.publish(event, &payload);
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
