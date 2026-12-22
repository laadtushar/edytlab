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
fn create_bus_refuses_a_bad_name_and_keeps_a_good_one_as_given() {
    let mut s = one_track();
    let head = s.store.head().unwrap();
    assert!(s
        .err("create_bus", json!({ "name": too_long() }))
        .starts_with("the bus name is longer"));
    assert!(s
        .err("create_bus", json!({ "name": "Re\tverb" }))
        .contains("control characters"));
    assert_eq!(s.store.head().unwrap(), head);
    assert!(s
        .err("create_bus", json!({ "name": "   " }))
        .contains("cannot be empty"));
    s.ok("create_bus", json!({ "name": "Reverb" }));
    assert_eq!(s.state().bus_routing.buses[0].name, "Reverb");
}

#[test]
fn add_track_and_mix_to_new_track_refuse_a_bad_name_and_add_no_node() {
    let mut s = Session::with_tones(8_000, 800, &[(220.0, 0.5), (330.0, 0.5)]);
    let head = s.store.head().unwrap();
    assert!(s
        .err("add_track", json!({ "name": too_long() }))
        .starts_with("the track name is longer"));
    assert!(s
        .err(
            "mix_to_new_track",
            json!({ "track_indices": [0, 1], "name": "a\nb" })
        )
        .contains("control characters"));
    assert_eq!(s.store.head().unwrap(), head, "a refusal adds no node");
    s.ok("add_track", json!({ "name": " Pads " }));
    assert_eq!(s.state().tracks.last().unwrap().name, "Pads");
}

#[test]
fn copies_of_copies_stay_within_the_cap() {
    let mut s = one_track();
    s.ok(
        "rename_track",
        json!({ "track": 0, "name": "z".repeat(MAX_NAME_CHARS) }),
    );
    s.ok("duplicate_track", json!({ "track": 0 }));
    s.ok("duplicate_track", json!({ "track": 1 }));
    let names: Vec<String> = s.state().tracks.iter().map(|t| t.name.clone()).collect();
    for n in &names[1..] {
        assert!(n.ends_with(" (copy)"), "{n}");
        assert_eq!(n.chars().count(), MAX_NAME_CHARS, "{n}");
    }
    s.ok("rename_track", json!({ "track": 0, "name": "Bass" }));
    s.ok("duplicate_track", json!({ "track": 0 }));
    assert_eq!(s.state().tracks.last().unwrap().name, "Bass (copy)");
}

#[test]
fn a_bus_named_with_spaces_is_still_found_by_that_spelling() {
    // A recipe recorded before #1264 created " Reverb " and addressed it so.
    let mut s = one_track();
    s.ok("create_bus", json!({ "name": " Reverb " }));
    s.ok(
        "add_effect",
        json!({ "scope": "bus", "bus": " Reverb ", "kind": "gain", "params": { "db": -3.0 } }),
    );
    let bus = &s.state().bus_routing.buses[0];
    assert_eq!(bus.name, " Reverb ", "a bus name is kept as given");
    assert_eq!(bus.effects.len(), 1);
}

#[test]
fn split_by_speaker_holds_every_new_track_name_to_the_rule() {
    let mut s = one_track();
    let head = s.store.head().unwrap();
    let seg = |speaker: &str| json!([{ "start_sec": 0.0, "end_sec": 0.2, "speaker": speaker }]);
    assert!(s
        .err(
            "split_by_speaker",
            json!({ "track": 0, "segments": seg("A\nB") })
        )
        .contains("control characters"));
    assert!(s
        .err(
            "split_by_speaker",
            json!({ "track": 0, "segments": seg(&too_long()) })
        )
        .starts_with("a speaker name is longer"));
    assert!(s
        .err(
            "split_by_speaker",
            json!({ "track": 0, "segments": seg("A"), "unassigned_name": too_long() })
        )
        .starts_with("unassigned_name is longer"));
    assert_eq!(s.store.head().unwrap(), head, "a refusal adds no node");
    s.ok(
        "split_by_speaker",
        json!({ "track": 0, "segments": seg(" Host ") }),
    );
    assert!(s.state().tracks.iter().any(|t| t.name == " Host "));
}

#[test]
fn a_padded_or_multi_line_bus_name_is_refused_even_though_it_is_kept_as_given() {
    let mut s = one_track();
    let padded = format!("x{}", " ".repeat(MAX_NAME_CHARS));
    assert!(s
        .err("create_bus", json!({ "name": padded }))
        .starts_with("the bus name is longer"));
    assert!(s
        .err("create_bus", json!({ "name": "Reverb\n" }))
        .contains("control characters"));
}

#[test]
fn a_blank_name_still_means_the_default() {
    let mut s = one_track();
    s.ok("add_track", json!({ "name": "  " }));
    assert_eq!(s.state().tracks.last().unwrap().name, "track 1");
}
