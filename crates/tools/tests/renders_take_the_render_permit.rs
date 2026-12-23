//! Every tool that renders the session waits for the render permit
//! (`tools::render::RenderPermit`, ADR 0011), so renders run one at a time
//! however they are reached. `export_multiple` takes no edit slot on a
//! server (#1340), and its per-track loop called the renderer directly, so
//! nothing bounded it; `measure` and `mix_to_new_track` called it directly
//! too (#1357).
//!
//! Its own test binary: the permit is process-wide, and another test
//! rendering in parallel would hold it.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

#[path = "support/harness.rs"]
mod harness;
use harness::{ok, write_take, Session};

/// How long another render holds the permit while `tool` is called.
const HELD: Duration = Duration::from_millis(400);

/// Calls `tool` while another thread holds the render permit for `HELD`,
/// and asserts it finished only after the permit was given back.
fn waits_for_the_permit(tool: &str, args: Value) {
    let mut s = Session::empty();
    let take = write_take(&s.store.project_dir().join("take.wav"), 440.0);
    s.load(&take);

    let (taken, is_taken) = mpsc::channel();
    let holder = std::thread::spawn(move || {
        let permit = tools::render::RenderPermit::acquire();
        taken.send(()).unwrap();
        std::thread::sleep(HELD);
        let released = Instant::now();
        drop(permit);
        released
    });
    is_taken.recv().unwrap();
    ok(s.call(tool, args));
    let finished = Instant::now();
    let released = holder.join().unwrap();
    assert!(
        finished >= released,
        "{tool} rendered while another render held the permit"
    );
}

#[test]
fn export_multiple_waits_for_the_render_permit() {
    waits_for_the_permit(
        "export_multiple",
        json!({ "track_indices": [0], "output_dir": "stems" }),
    );
}

#[test]
fn mix_to_new_track_waits_for_the_render_permit() {
    waits_for_the_permit("mix_to_new_track", json!({ "track_indices": [0] }));
}

#[test]
fn measure_waits_for_the_render_permit() {
    waits_for_the_permit("measure", json!({ "track": 0 }));
}
