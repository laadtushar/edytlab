//! The tools `edit_slot::LIGHT` lets run without an edit slot (#1340) must
//! never read samples: each is run here on a real track with the server's
//! audio budget set to one byte, so any decode, outline or render it made
//! would be refused, and must still succeed. A tool listed by mistake fails
//! here. Its own test binary, because the budget is set once per process.

use serde_json::{json, Value};

#[path = "support/harness.rs"]
mod harness;
use harness::Session;

#[test]
fn every_light_tool_runs_with_no_room_for_any_audio() {
    // The project is made, and its track loaded, before the budget exists.
    let mut s = Session::with_sine(48_000, 5);
    assert!(tools::audio_budget::configure(1));

    let mut ran: Vec<&str> = Vec::new();
    let mut ok = |s: &mut Session, tool: &'static str, args: Value| -> Value {
        ran.push(tool);
        s.ok(tool, args)
    };
    ok(
        &mut s,
        "add_effect",
        json!({"track": 0, "kind": "gain", "params": {"db": -1.0}}),
    );
    ok(
        &mut s,
        "set_effect_params",
        json!({"track": 0, "effect_index": 0, "params": {"db": -2.0}}),
    );
    ok(
        &mut s,
        "set_effect_bypassed",
        json!({"track": 0, "effect_index": 0, "bypassed": true}),
    );
    ok(&mut s, "reorder_effects", json!({"track": 0, "order": [0]}));
    ok(
        &mut s,
        "remove_effect",
        json!({"track": 0, "effect_index": 0}),
    );
    let bus = ok(&mut s, "create_bus", json!({"name": "Verb"}))["bus_id"]
        .as_str()
        .unwrap()
        .to_string();
    ok(
        &mut s,
        "set_send",
        json!({"track": 0, "bus_id": bus, "level_db": -12.0}),
    );
    ok(&mut s, "remove_send", json!({"track": 0, "bus_id": bus}));
    ok(&mut s, "add_markers", json!({"every": 1.0, "to": 3.0}));
    ok(&mut s, "label", json!({"name": "Intro", "time": 0.5}));
    ok(&mut s, "find_markers", json!({}));
    ok(&mut s, "delete_markers", json!({"name": "Intro"}));
    ok(&mut s, "export_labels", json!({}));
    ok(&mut s, "list_session", json!({"what": "tracks"}));
    ok(&mut s, "rename_track", json!({"track": 0, "name": "Voice"}));
    ok(&mut s, "set_pan", json!({"track": 0, "pan": -0.5}));
    ok(&mut s, "set_track_gain", json!({"track": 0, "db": -3.0}));
    ok(&mut s, "gain", json!({"track": 0, "db": 1.0}));
    ok(&mut s, "mute_track", json!({"track": 0, "muted": true}));
    ok(&mut s, "mute_all_tracks", json!({"muted": false}));
    ok(&mut s, "solo_track", json!({"track": 0, "solo": true}));
    ok(&mut s, "set_sync_lock", json!({"enabled": true}));
    ok(&mut s, "time_shift", json!({"track": 0, "offset_sec": 1.0}));
    ok(
        &mut s,
        "move_clip",
        json!({"track": 0, "clip_index": 0, "start_sec": 2.0}),
    );
    ok(
        &mut s,
        "set_clip_envelope",
        json!({"track_index": 0, "clip_index": 0, "points": [{"time_sec": 0.0, "gain_db": 0.0}]}),
    );
    ok(&mut s, "add_track", json!({}));
    ok(&mut s, "duplicate_track", json!({"track": 0}));
    ok(
        &mut s,
        "reorder_tracks",
        json!({"track": 0, "new_index": 1}),
    );
    let head = s.head_hex();
    ok(
        &mut s,
        "name_node",
        json!({"node_id": head, "label": "light"}),
    );
    ok(&mut s, "remove_clip", json!({"track": 2, "clip_index": 0}));
    ok(&mut s, "remove_track", json!({"track": 2}));

    // The control: a tool that does read samples is refused under the same
    // budget (track 1 is the loaded one since reorder_tracks),
    // so the runs above proved something.
    let refused = s.err("normalize", json!({"track": 1, "target_dbfs": -1.0}));
    assert!(refused.contains("more memory for audio"), "{refused}");

    let budget = tools::audio_budget::configured().unwrap();
    assert_eq!(budget.used(), 0);
    ran.sort_unstable();
    ran.dedup();
    assert_eq!(
        ran,
        tools::edit_slot::LIGHT.to_vec(),
        "LIGHT and this test must name the same tools"
    );
}
