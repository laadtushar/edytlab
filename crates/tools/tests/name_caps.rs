//! Track, bus and label names are kept to one short line (#1264): a name
//! rides every later answer and event back to the window, so a tool refuses
//! one over the cap or with a control character, and adds no node.

use serde_json::json;

#[path = "support/harness.rs"]
mod harness;
use harness::{write_sine, Session};

use tools::names::MAX_NAME_CHARS;

fn one_track() -> Session {
    Session::with_tones(8_000, 800, &[(220.0, 0.5)])
}

fn too_long() -> String {
    "x".repeat(MAX_NAME_CHARS + 1)
}

#[test]
fn rename_track_refuses_a_long_or_multi_line_name_and_adds_no_node() {
    let mut s = one_track();
    let head = s.store.head().unwrap();
    for bad in [too_long(), "a\u{0}b".into(), "two\nlines".into()] {
        let err = s.err("rename_track", json!({ "track": 0, "name": bad }));
        assert!(err.starts_with("the track name "), "{bad:?}: {err}");
    }
    assert!(s
        .err("rename_track", json!({ "track": 0, "name": "   " }))
        .contains("cannot be empty"));
    assert_eq!(s.store.head().unwrap(), head, "a refusal adds no node");
}

#[test]
fn rename_track_keeps_a_unicode_name_at_the_cap_trimmed() {
    let mut s = one_track();
    let name = "é".repeat(MAX_NAME_CHARS);
    s.ok(
        "rename_track",
        json!({ "track": 0, "name": format!("  {name}  ") }),
    );
    assert_eq!(s.state().tracks[0].name, name);
}

#[test]
fn load_refuses_a_bad_name_before_it_reads_the_file() {
    let mut s = Session::empty();
    // No file at this path: the name is refused first, so nothing is read.
    let missing = s.dir.path().join("not-here.wav");
    let err = s.err(
        "load",
        json!({ "path": missing.to_str().unwrap(), "name": too_long() }),
    );
    assert_eq!(err, "the track name is longer than 120 characters");
    assert!(s.store.head().is_none(), "nothing loaded");
}

#[test]
fn load_keeps_a_given_name_trimmed_and_records_it_for_replay() {
    let mut s = Session::empty();
    let src = write_sine(&s.dir.path().join("tone.wav"), 8_000, 220.0, 0.5, 800);
    s.ok(
        "load",
        json!({ "path": src.to_str().unwrap(), "name": "  Lead vocal  " }),
    );
    assert_eq!(s.state().tracks[0].name, "Lead vocal");
    let node = s.store.get(s.store.head().unwrap()).unwrap();
    let params = &node.op.as_ref().expect("an op").params;
    assert_eq!(params["name"], "Lead vocal");
}

#[test]
fn a_file_with_a_long_name_still_loads_under_a_shortened_one() {
    let mut s = Session::empty();
    // A file name is not refused: the person did not type it here.
    let stem = "y".repeat(200);
    let src = write_sine(
        &s.dir.path().join(format!("{stem}.wav")),
        8_000,
        220.0,
        0.5,
        800,
    );
    s.ok("load", json!({ "path": src.to_str().unwrap() }));
    assert_eq!(s.state().tracks[0].name, "y".repeat(MAX_NAME_CHARS));
}

#[cfg(unix)]
#[test]
fn a_file_name_with_a_line_break_loads_without_it() {
    let mut s = Session::empty();
    let src = write_sine(&s.dir.path().join("take\none.wav"), 8_000, 220.0, 0.5, 800);
    s.ok("load", json!({ "path": src.to_str().unwrap() }));
    assert_eq!(s.state().tracks[0].name, "takeone");
}

#[test]
fn create_bus_refuses_a_bad_name_and_trims_a_good_one() {
    let mut s = one_track();
    let head = s.store.head().unwrap();
    assert!(s
        .err("create_bus", json!({ "name": too_long() }))
        .starts_with("the bus name is longer"));
    assert!(s
        .err("create_bus", json!({ "name": "Re\tverb" }))
        .contains("control characters"));
    assert_eq!(s.store.head().unwrap(), head);
    s.ok("create_bus", json!({ "name": " Reverb " }));
    assert_eq!(s.state().bus_routing.buses[0].name, "Reverb");
}

#[test]
fn label_holds_a_name_to_the_marker_cap() {
    let mut s = one_track();
    let head = s.store.head().unwrap();
    let long = "m".repeat(session::MAX_NAME_CHARS + 1);
    assert!(s
        .err("label", json!({ "name": long, "time": 0.01 }))
        .contains("a marker name is at most"));
    assert_eq!(s.store.head().unwrap(), head);
    s.ok("label", json!({ "name": "Chorus", "time": 0.01 }));
}
