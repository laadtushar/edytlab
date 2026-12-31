//! The tools-batch issue #1452: each item a tool that did the wrong thing
//! and reported success.

#[path = "support/harness.rs"]
mod harness;

use harness::{err, ok, write_secs, Session};
use serde_json::json;
use session::EffectInstance;

/// Largest absolute sample of a WAV, as a fraction of full scale.
fn peak(path: &std::path::Path) -> f32 {
    let mut r = hound::WavReader::open(path).expect("open wav");
    let spec = r.spec();
    match spec.sample_format {
        hound::SampleFormat::Float => r
            .samples::<f32>()
            .map(|s| s.unwrap().abs())
            .fold(0.0, f32::max),
        hound::SampleFormat::Int => {
            let full = (1i64 << (spec.bits_per_sample - 1)) as f32;
            r.samples::<i32>()
                .map(|s| s.unwrap().abs() as f32 / full)
                .fold(0.0, f32::max)
        }
    }
}

#[test]
fn truncate_silence_refuses_a_threshold_at_or_above_full_scale() {
    let mut s = Session::with_sine(48_000, 1);
    let (head, nodes, state) = (s.head(), s.node_count(), s.state());
    for t in [40.0, 0.0] {
        let msg = err(s.call("truncate_silence", json!({ "track": 0, "threshold_db": t })));
        assert!(msg.contains("below 0 dBFS"), "{t}: {msg}");
    }
    s.assert_history_unchanged(head, nodes, &state);
}

#[test]
fn truncate_silence_refuses_to_remove_the_whole_track() {
    // A quarter-scale sine is about -12 dBFS: everything is under -1.
    let mut s = Session::with_sine(48_000, 1);
    let (head, nodes, state) = (s.head(), s.node_count(), s.state());
    let msg = err(s.call(
        "truncate_silence",
        json!({ "track": 0, "threshold_db": -1.0, "min_silence_ms": 10 }),
    ));
    assert!(msg.contains("no audio"), "{msg}");
    s.assert_history_unchanged(head, nodes, &state);
}

#[test]
fn mix_to_new_track_leaves_the_master_chain_to_the_export() {
    let mut s = Session::with_sine(48_000, 1);
    let source = s.state().tracks[0].clips[0].source_path.clone();
    let before = peak(&source);
    s.plant_master(EffectInstance {
        kind: "gain".into(),
        params: json!({ "db": 6.0 }),
        bypassed: false,
    });
    ok(s.call("mix_to_new_track", json!({ "track_indices": [0] })));
    let mixed = s.state().tracks.last().unwrap().clips[0]
        .source_path
        .clone();
    let after = peak(&s.dir.path().join(&mixed));
    assert!(
        (after / before - 1.0).abs() < 0.02,
        "the bounce should hold the track as it is before the master (+6 dB would be x2): \
         {before} -> {after}"
    );
}

#[test]
fn render_final_and_export_recipe_put_a_relative_path_in_the_project() {
    let mut s = Session::with_sine(48_000, 1);
    let head = s.head_hex();
    ok(s.call(
        "render_final",
        json!({ "node_id": head, "format": "wav", "out_path": "mix.wav" }),
    ));
    assert!(s.dir.path().join("mix.wav").is_file(), "not in the project");
    ok(s.call("export_recipe", json!({ "out_path": "recipes/r.json" })));
    assert!(
        s.dir.path().join("recipes/r.json").is_file(),
        "not in the project"
    );
}

#[test]
fn punch_in_past_the_end_is_cut_to_the_end_and_says_how_much_was_trimmed() {
    let mut s = Session::with_take(10.0);
    let take = write_secs(&s.dir.path().join("retake.wav"), 6.0, 220.0);
    let v = ok(s.call(
        "punch_in",
        json!({ "track": 0, "start_sec": 9.0, "end_sec": 15.0, "take_path": take.to_string_lossy() }),
    ));
    assert!(
        (v["region_sec"].as_f64().unwrap() - 1.0).abs() < 1e-6,
        "{v}"
    );
    assert!(
        (v["trimmed_sec"].as_f64().unwrap() - 5.0).abs() < 1e-6,
        "{v}"
    );
    assert_eq!(v["region_cut_to_track_end"], true, "{v}");
}

#[test]
fn an_edit_wholly_past_the_end_changes_nothing_and_says_so() {
    let mut s = Session::with_take(10.0);
    let take = write_secs(&s.dir.path().join("retake.wav"), 3.0, 220.0);
    let (head, nodes, state) = (s.head(), s.node_count(), s.state());
    let calls = [
        (
            "punch_in",
            json!({ "track": 0, "start_sec": 12.0, "end_sec": 15.0, "take_path": take.to_string_lossy() }),
        ),
        (
            "silence_region",
            json!({ "track": 0, "start_sec": 12.0, "end_sec": 15.0 }),
        ),
        (
            "fade",
            json!({ "track": 0, "range": { "start_sec": 12.0, "end_sec": 15.0 } }),
        ),
        (
            "reverse",
            json!({ "track": 0, "range": { "start_sec": 12.0, "end_sec": 15.0 } }),
        ),
        (
            "invert",
            json!({ "track": 0, "start_sec": 12.0, "end_sec": 15.0 }),
        ),
    ];
    for (tool, args) in calls {
        let msg = err(s.call(tool, args));
        assert!(msg.contains("past the end"), "{tool}: {msg}");
    }
    s.assert_history_unchanged(head, nodes, &state);
}
