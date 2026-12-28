//! Every track copy is charged to the render meter in scope (#1284),
//! except a lane drawing's whose edit slot already pays for it (#1369,
//! `tests/edit_slot_drawing.rs`).
//!
//! On the hosted server a user's renders count against a daily budget. A
//! track that is not one whole clip at zero is flattened into a copy before
//! a tool can read it, which costs the server the same CPU and disk a render
//! does. `tools::flatten_track_file` charges the copy the time it takes, once,
//! when it writes it;
//! these tests hold it and the agent tools that make copies to that.

use std::sync::{Arc, Mutex};

use serde_json::json;
use tools::{flatten_track_file, flattened_track_path, FlattenError, ToolResult};

#[path = "support/harness.rs"]
mod harness;
use harness::Session;

/// A budget in seconds and what was charged against it.
#[derive(Default)]
struct Meter {
    left: Mutex<f64>,
    charged: Mutex<Vec<f64>>,
}

impl Meter {
    fn with(secs: f64) -> Arc<Self> {
        let m = Arc::new(Self::default());
        *m.left.lock().unwrap() = secs;
        m
    }
    fn charged(&self) -> Vec<f64> {
        self.charged.lock().unwrap().clone()
    }
    /// One charge, of the time the copy took: under the three seconds of
    /// audio a length charge would have taken.
    fn charged_once(&self) {
        let charged = self.charged();
        assert_eq!(charged.len(), 1, "{charged:?}");
        assert!(charged[0] > 0.0 && charged[0] < 3.0, "{charged:?}");
    }
}

impl audio_engine::meter::RenderMeter for Meter {
    fn check(&self) -> Result<(), String> {
        if *self.left.lock().unwrap() <= 0.0 {
            return Err("render limit reached for today".into());
        }
        Ok(())
    }
    fn left(&self) -> Option<f64> {
        Some(self.left.lock().unwrap().max(0.0))
    }
    fn record(&self, secs: f64) {
        *self.left.lock().unwrap() -= secs;
        self.charged.lock().unwrap().push(secs);
    }
    fn stopped(&self, _left: f64) -> String {
        "render limit reached for today: stopped partway".into()
    }
}

fn metered<R>(meter: &Arc<Meter>, f: impl FnOnce() -> R) -> R {
    let m: Arc<dyn audio_engine::meter::RenderMeter> = meter.clone();
    audio_engine::meter::scoped(Some(&m), f)
}

const RATE: u32 = 8_000;

/// Two seconds of sine with its one clip moved to 1 s: a three-second track
/// that needs a copy.
fn moved_clip_session() -> Session {
    let mut s = Session::with_sine(RATE, 2);
    let mut state = s.state();
    state.tracks[0].clips[0].start_in_track = u64::from(RATE);
    s.append_state("move the clip to 1 s", state);
    s
}

fn copy_path(s: &Session) -> std::path::PathBuf {
    flattened_track_path(s.dir.path(), &s.state().tracks[0].clips)
}

#[test]
fn a_new_copy_is_charged_the_time_it_took_once() {
    let s = moved_clip_session();
    let clips = s.state().tracks[0].clips.clone();
    let meter = Meter::with(60.0);
    metered(&meter, || flatten_track_file(s.dir.path(), &clips)).expect("written");
    meter.charged_once();
    metered(&meter, || flatten_track_file(s.dir.path(), &clips)).expect("found");
    meter.charged_once();
}

#[test]
fn a_refused_copy_is_not_written() {
    let s = moved_clip_session();
    let clips = s.state().tracks[0].clips.clone();
    let meter = Meter::with(0.0);
    let err = metered(&meter, || flatten_track_file(s.dir.path(), &clips)).unwrap_err();
    assert!(
        matches!(&err, FlattenError::OverBudget(t) if t.contains("limit reached")),
        "{err:?}"
    );
    assert!(!copy_path(&s).exists());
    assert!(meter.charged().is_empty());
}

#[test]
fn a_copy_that_fails_to_write_is_charged_the_time_it_spent() {
    let s = moved_clip_session();
    let mut clips = s.state().tracks[0].clips.clone();
    // A second clip of a source with another rate: the write refuses mixed
    // formats after the charge.
    let other = s.dir.path().join("other.wav");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 16_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&other, spec).unwrap();
    for _ in 0..16_000 {
        w.write_sample(0i16).unwrap();
    }
    w.finalize().unwrap();
    let mut second = clips[0].clone();
    second.source_path = other;
    second.start_in_track = 0;
    second.length = 16_000;
    clips.push(second);
    let meter = Meter::with(60.0);
    let err = metered(&meter, || flatten_track_file(s.dir.path(), &clips)).unwrap_err();
    assert!(matches!(err, FlattenError::Failed(_)), "{err:?}");
    meter.charged_once();
}

#[test]
fn with_no_meter_a_copy_is_written_and_nothing_charged() {
    let s = moved_clip_session();
    let clips = s.state().tracks[0].clips.clone();
    flatten_track_file(s.dir.path(), &clips).expect("written");
    assert!(copy_path(&s).exists());
}

/// `analyze_track` reads a track as it sits on the timeline: its copy is
/// charged, and over the budget the tool says why.
#[test]
fn analyze_track_charges_its_copy_and_says_when_refused() {
    let mut s = moved_clip_session();
    let meter = Meter::with(60.0);
    let r = metered(&meter, || s.call("analyze_track", json!({ "track": 0 })));
    assert!(!matches!(r, ToolResult::Error(_)), "{r:?}");
    meter.charged_once();

    let mut s = moved_clip_session();
    let meter = Meter::with(0.0);
    let r = metered(&meter, || s.call("analyze_track", json!({ "track": 0 })));
    match r {
        ToolResult::Error(e) => assert!(e.contains("limit reached"), "{e}"),
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert!(!copy_path(&s).exists());
}

/// `generate_click_track` measures tempo from a track's timeline copy.
#[test]
fn generate_click_track_charges_the_copy_it_measures() {
    let mut s = moved_clip_session();
    let meter = Meter::with(60.0);
    let _ = metered(&meter, || {
        s.call("generate_click_track", json!({ "track": 0, "bars": 1 }))
    });
    meter.charged_once();
}

/// `transcribe` flattens the track before it looks for a model, so its copy
/// is charged even where no model is installed.
#[test]
fn transcribe_charges_the_copy_of_a_track() {
    let mut s = moved_clip_session();
    let meter = Meter::with(60.0);
    let _ = metered(&meter, || s.call("transcribe", json!({ "track": 0 })));
    meter.charged_once();
}

/// The local-model tools (diarize, separate stems, …) take their audio from
/// `resolve_audio_source`, which charges a track's copy the same way.
#[test]
fn the_local_model_tools_charge_the_copy_of_a_track() {
    let mut s = moved_clip_session();
    let meter = Meter::with(60.0);
    let _ = metered(&meter, || s.call("diarize", json!({ "track": 0 })));
    meter.charged_once();
}
