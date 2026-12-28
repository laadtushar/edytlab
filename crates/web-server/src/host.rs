//! The [`Host`] a workspace's commands run against on the server (ADR 0013
//! §3).
//!
//! An event goes into the host's [`EventHub`], which numbers it, keeps it for
//! a reconnecting browser and sends it to every stream open on
//! `GET /api/events` (row 4). One host per workspace, so one hub per
//! workspace. Read grants are kept: they are the roots the file route of
//! row 5 will serve from. The host also keeps the workspace's jobs in flight
//! (commands answered 202), for `workspace_status`; a job leaves the list
//! when its `job://done` goes out.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::SystemTime;

use app_core::host::{Host, HostDirs, HostError};
use serde_json::{json, Value};
use tokio::sync::watch;

use crate::cmd::JOB_DONE;
use crate::events::EventHub;

/// The program's folders, the same for every user: set once at launch from
/// `--resources-dir` and `--models-dir` (see [`set_dirs`]).
static DIRS: OnceLock<HostDirs> = OnceLock::new();

/// Sets the folders every [`ServerHost`] reports from [`Host::dirs`]. Called
/// once, at launch; a later call is ignored and returns `false`.
pub fn set_dirs(dirs: HostDirs) -> bool {
    DIRS.set(dirs).is_ok()
}

/// A command answered 202 and still running.
struct Job {
    command: String,
    since: SystemTime,
    /// Its place in a line, for work that waits in one.
    place: Option<(&'static str, watch::Receiver<usize>)>,
}

/// One user's host.
#[derive(Default)]
pub struct ServerHost {
    granted: Mutex<Vec<PathBuf>>,
    events: EventHub,
    jobs: Mutex<BTreeMap<String, Job>>,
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

    /// Notes that `command` is running as job `id`, waiting in the `kind`
    /// line at `place` if it waits in one.
    pub fn track_job(
        &self,
        id: &str,
        command: &str,
        place: Option<(&'static str, watch::Receiver<usize>)>,
    ) {
        lock(&self.jobs).insert(
            id.to_owned(),
            Job {
                command: command.to_owned(),
                since: SystemTime::now(),
                place,
            },
        );
    }

    /// The jobs in flight, oldest id first: `{job, command, seconds, queue}`,
    /// `queue` being `{kind, position}` (0 = running) or null.
    pub fn jobs(&self) -> Vec<Value> {
        lock(&self.jobs)
            .iter()
            .map(|(id, job)| {
                let seconds = job.since.elapsed().map(|d| d.as_secs()).unwrap_or(0);
                let queue = job
                    .place
                    .as_ref()
                    .map(|(kind, place)| json!({"kind": kind, "position": *place.borrow()}));
                json!({"job": id, "command": job.command, "seconds": seconds, "queue": queue})
            })
            .collect()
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
        if event == JOB_DONE {
            if let Some(id) = payload.get("job").and_then(Value::as_str) {
                lock(&self.jobs).remove(id);
            }
        }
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

    /// The operator's folders, shared by every user and read-only to them.
    /// Without `--resources-dir` there are no templates or notices.
    fn dirs(&self) -> HostDirs {
        DIRS.get().cloned().unwrap_or_default()
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}
