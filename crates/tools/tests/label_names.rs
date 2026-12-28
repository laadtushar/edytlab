//! #1280: every way the agent names a label holds the name to one line of
//! at most `session::MAX_NAME_CHARS` characters, and a refusal adds no node.

use serde_json::json;

#[path = "support/harness.rs"]
mod harness;
use harness::Session;

fn bad_names() -> [String; 3] {
    [
        "m".repeat(session::MAX_NAME_CHARS + 1),
        "two\nlines".to_string(),
        "a\u{0}b".to_string(),
    ]
}

#[test]
fn label_add_markers_edit_markers_and_import_labels_refuse_a_bad_name() {
    let mut s = Session::with_tones(8_000, 800, &[(220.0, 0.5)]);
    s.ok("label", json!({ "name": "Intro", "time": 0.01 }));
    let id = s.state().annotations[0].id.0.to_string();
    let head = s.store.head().unwrap();
    for bad in bad_names() {
        let label = s.err("label", json!({ "name": bad, "time": 0.02 }));
        let add = s.err(
            "add_markers",
            json!({ "markers": [{ "name": bad, "time": 0.02 }] }),
        );
        let edit = s.err(
            "edit_markers",
            json!({ "edits": [{ "id": id, "name": bad }] }),
        );
        let import = s.err(
            "import_labels",
            json!({ "labels_text": format!("0.0\t0.1\tok\n0.2\t0.3\t{}", bad.replace('\n', "\t")) }),
        );
        for (tool, msg) in [
            ("label", label),
            ("add_markers", add),
            ("edit_markers", edit),
        ] {
            assert!(msg.contains("a label name"), "{tool} {bad:?}: {msg}");
        }
        // A line break ends a label line, so it arrives here as a tab.
        assert!(
            import.starts_with("label 2: a label name"),
            "{bad:?}: {import}"
        );
    }
    assert_eq!(s.store.head().unwrap(), head, "a refusal adds no node");
    s.ok(
        "label",
        json!({ "name": "é".repeat(session::MAX_NAME_CHARS), "time": 0.02 }),
    );
}

#[test]
fn transcript_to_markers_drops_control_characters_from_a_name() {
    let mut s = Session::empty();
    let tone = harness::write_tone(&s.dir.path().join("t.wav"), 8_000, 4);
    s.load(&tone);
    s.with_track_transcript(0, &[("in\u{0}tro", 0.5, 1.0), ("ding\u{7}", 1.5, 2.0)]);
    s.ok("transcript_to_markers", json!({ "mode": "segment" }));
    let names: Vec<String> = s
        .state()
        .annotations
        .iter()
        .map(|a| a.name.clone())
        .collect();
    assert!(!names.is_empty());
    for n in &names {
        assert!(!n.chars().any(char::is_control), "{n:?}");
    }
}
