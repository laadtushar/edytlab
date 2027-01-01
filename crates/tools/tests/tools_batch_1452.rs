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

#[test]
fn a_destructive_effect_keeps_each_clips_own_volume() {
    // Split a 4 s take at 2 s and turn the second half down 12 dB: after a
    // high-pass the first half must still be at 0 dB.
    let mut s = Session::with_take(4.0);
    ok(s.call(
        "split_clip",
        json!({ "track": 0, "clip_index": 0, "at_sec": 2.0 }),
    ));
    ok(s.call(
        "set_clip_envelope",
        json!({ "track_index": 0, "clip_index": 1, "points": [{ "time_sec": 0.0, "gain_db": -12.0 }] }),
    ));
    ok(s.call("high_pass_filter", json!({ "track": 0, "cutoff_hz": 40.0 })));
    let clips = &s.state().tracks[0].clips;
    assert_eq!(clips.len(), 1);
    let env = &clips[0].volume_envelope;
    let first = env.first().expect("the second half's curve is kept");
    assert_eq!(first.time_samples, 0, "{env:?}");
    assert!(
        first.gain_db.abs() < 1e-9,
        "the first half took the second's gain: {env:?}"
    );
    let last = env.last().unwrap();
    assert!((last.gain_db + 12.0).abs() < 1e-9, "{env:?}");
}

fn tone(rate: u32, secs: f64) -> Vec<f32> {
    (0..(rate as f64 * secs) as usize)
        .map(|n| (n as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 0.25)
        .collect()
}

#[test]
fn resampling_one_of_two_tracks_keeps_the_sessions_rate() {
    let mut s = Session::with_tracks(&[(48_000, tone(48_000, 1.0)), (48_000, tone(48_000, 1.0))]);
    ok(s.call(
        "resample_track",
        json!({ "track": 1, "target_sample_rate": 8_000 }),
    ));
    assert_eq!(
        s.state().sample_rate,
        48_000,
        "one voice track set the export rate"
    );
    // Resampling the other one too leaves every track at the new rate.
    ok(s.call(
        "resample_track",
        json!({ "track": 0, "target_sample_rate": 8_000 }),
    ));
    assert_eq!(s.state().sample_rate, 8_000);
}

#[test]
fn resampling_the_only_track_still_moves_the_sessions_rate() {
    let mut s = Session::with_sine(48_000, 1);
    ok(s.call(
        "resample_track",
        json!({ "track": 0, "target_sample_rate": 44_100 }),
    ));
    assert_eq!(s.state().sample_rate, 44_100);
}

fn recipe_from_a_fresh_session() -> (harness::Session, std::path::PathBuf) {
    let mut a = Session::with_take(1.0);
    ok(a.call("gain", json!({ "track": 0, "db": -6.0 })));
    let path = a.dir.path().join("chain.json");
    ok(a.call(
        "export_recipe",
        json!({ "out_path": path.to_string_lossy() }),
    ));
    (a, path)
}

#[test]
fn a_recipe_that_loads_is_refused_on_a_session_that_has_tracks() {
    let (_a, recipe) = recipe_from_a_fresh_session();
    let mut s = Session::with_take(2.0);
    let (head, nodes, state) = (s.head(), s.node_count(), s.state());
    let msg = err(s.call("apply_recipe", json!({ "path": recipe.to_string_lossy() })));
    assert!(msg.contains("already has 1 track"), "{msg}");
    s.assert_history_unchanged(head, nodes, &state);

    // On an empty session it replays as before.
    let mut fresh = Session::empty();
    ok(fresh.call("apply_recipe", json!({ "path": recipe.to_string_lossy() })));
    assert_eq!(fresh.state().tracks.len(), 1);
}

#[test]
fn a_batch_run_again_leaves_the_files_it_already_did() {
    let (_a, recipe) = recipe_from_a_fresh_session();
    let mut s = Session::empty();
    let takes = s.dir.path().join("takes");
    std::fs::create_dir_all(&takes).unwrap();
    for i in 0..2 {
        write_secs(&takes.join(format!("take-{i}.wav")), 1.0, 220.0);
    }
    let out = s.dir.path().join("out");
    let args = json!({
        "recipe_path": recipe.to_string_lossy(),
        "input_dir": takes.to_string_lossy(),
        "output_dir": out.to_string_lossy(),
    });
    let first = ok(s.call("batch_apply", args.clone()));
    assert_eq!(first["succeeded"], json!(2), "{first}");
    let again = ok(s.call("batch_apply", args));
    assert_eq!(again["succeeded"], json!(0), "{again}");
    assert_eq!(again["refused"], json!(2), "{again}");
    for i in 0..2 {
        let store = session::Store::open(&out.join(format!("take-{i}"))).expect("open");
        assert_eq!(
            store.list_nodes().expect("nodes").len(),
            2,
            "take-{i} was edited again"
        );
    }
}
