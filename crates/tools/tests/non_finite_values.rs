//! A NaN or infinite number never reaches the session: JSON stores it as
//! `null`, and a head holding one could not be read again, so every later
//! edit of the project failed with "failed to read head node".

use serde_json::json;

#[path = "support/harness.rs"]
mod harness;
use harness::Session;

#[test]
fn import_labels_refuses_a_time_that_is_not_finite() {
    let mut s = Session::with_tones(8_000, 800, &[(220.0, 0.5)]);
    let head = s.store.head().unwrap();
    for text in ["0\tinf\toutro\n", "nan\tnan\tx\n", "1e999\t2\tx\n"] {
        let msg = s.err("import_labels", json!({ "labels_text": text }));
        assert!(msg.starts_with("label 1: "), "{text:?}: {msg}");
    }
    // Reversed and negative regions are refused too, as `label` refuses them.
    s.err(
        "import_labels",
        json!({ "labels_text": "2\t1\tbackwards\n" }),
    );
    s.err("import_labels", json!({ "labels_text": "-1\t1\tbefore\n" }));
    assert_eq!(s.store.head().unwrap(), head, "a refusal adds no node");
    s.ok("gain", json!({ "track": 0, "db": -3.0 }));
}

#[test]
fn a_float_argument_that_overflows_to_infinity_is_refused_and_the_project_still_edits() {
    let mut s = Session::with_tones(8_000, 800, &[(220.0, 0.5)]);
    let head = s.store.head().unwrap();
    // 1e39 passes the schema as a number and parses to an f32 infinity.
    let msg = s.err(
        "set_clip_envelope",
        json!({ "track_index": 0, "clip_index": 0, "points": [{ "time_sec": 0.0, "gain_db": 1e39 }] }),
    );
    assert!(msg.contains("not a finite number"), "{msg}");
    assert_eq!(s.store.head().unwrap(), head, "a refusal adds no node");
    s.ok("gain", json!({ "track": 0, "db": -3.0 }));
}
