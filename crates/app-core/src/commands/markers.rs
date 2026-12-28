//! The label lane: add, move, rename, remove and list markers and regions.

use crate::error::CommandError;
use crate::host::{self, Host};
use crate::open_project;
use crate::state::Workspace;

/// The event the waveform listens for to redraw its labels without polling.
pub const MARKER_CHANGED: &str = "marker-changed";

/// Add a point marker at `time` seconds with `name`. Appends a new
/// session node; the returned hex string is the new head.
///
/// Also emits `marker-changed`, once the node is written.
pub fn add_marker(
    ws: &Workspace,
    host: &dyn Host,
    time: f64,
    name: String,
) -> Result<String, CommandError> {
    let head = open_project::add_marker(ws, time, name)?;
    host::emit(host, MARKER_CHANGED, ());
    Ok(head)
}

/// Remove the annotation identified by `id` (a UUID string). Appends a
/// new session node if an annotation with that id was found; returns the
/// head hex unchanged otherwise.
///
/// Also emits `marker-changed`.
pub fn remove_marker(ws: &Workspace, host: &dyn Host, id: String) -> Result<String, CommandError> {
    let head = open_project::remove_marker(ws, id)?;
    host::emit(host, MARKER_CHANGED, ());
    Ok(head)
}

/// Rename and/or move a label. Returns the new session head.
///
/// One command rather than a `rename` and a `move`, because the label
/// lane can do both in one gesture (drag while renaming) and because
/// each would otherwise be a separate undo step for what the user did
/// once. Omitted fields are left alone; a change that changes nothing
/// appends no node.
///
/// `time` moves the label to that time: a marker sits there, a region
/// starts there and keeps its length. `start` and `end` set a region's
/// bounds outright. The two are not mixed in one call.
///
/// Also emits `marker-changed`.
pub fn update_marker(
    ws: &Workspace,
    host: &dyn Host,
    id: String,
    name: Option<String>,
    time: Option<f64>,
    start: Option<f64>,
    end: Option<f64>,
) -> Result<String, CommandError> {
    let head = open_project::update_marker(ws, id, name, time, start, end)?;
    host::emit(host, MARKER_CHANGED, ());
    Ok(head)
}

/// Every annotation (markers and region labels) visible at the current
/// session head. Each entry is the serialised [`session::Annotation`] shape.
pub fn list_markers(
    ws: &Workspace,
    _host: &dyn Host,
) -> Result<Vec<serde_json::Value>, CommandError> {
    let annotations = open_project::head_annotations(ws)?;
    Ok(annotations
        .into_iter()
        .map(|a| serde_json::to_value(a).expect("Annotation always serialises"))
        .collect())
}
