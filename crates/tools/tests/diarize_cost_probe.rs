//! Opt-in cost probe for the real `diarize` tool (ADR 0013 §6, §9 row 0):
//! seconds per audio-minute and peak resident memory of the speaker pipeline,
//! for sizing a server. `support/cost_probe.rs` says what is measured and how.
//!
//! The audio is `ml-diarize`'s 40 s AMI excerpt (two people talking, CC BY
//! 4.0) repeated to `DIARIZE_PROBE_SECONDS` (default 300). No speaker count is
//! given, so clustering runs as it does when the agent does not know one.
//!
//! Run in a fresh process with `ORT_DYLIB_PATH` and `DIARIZE_MODEL_PATH` set:
//! `cargo test -p tools --release --test diarize_cost_probe -- --ignored --nocapture`

#[path = "support/cost_probe.rs"]
mod cost_probe;
#[path = "support/harness.rs"]
mod harness;
#[path = "support/memory.rs"]
mod memory;
#[path = "support/real_model.rs"]
mod real_model;

use std::path::Path;

use serde_json::json;

#[test]
#[ignore = "needs ORT_DYLIB_PATH and DIARIZE_MODEL_PATH (the model folder); measures real time and RSS"]
fn speaker_pipeline_seconds_per_audio_minute_and_peak_rss() {
    real_model::watchdog("diarize_cost_probe", 1500);
    real_model::required(
        "ORT_DYLIB_PATH",
        "scripts/fetch-ml-runtime.sh <platform> <dir> prints the library to point it at.",
        false,
    );
    real_model::required(
        "DIARIZE_MODEL_PATH",
        "It names the folder scripts/fetch-ml-model.sh speaker-diarization <dir> makes.",
        true,
    );
    let seconds = cost_probe::probe_seconds("DIARIZE_PROBE_SECONDS", 300);
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ml-diarize/tests/fixtures/ami_es2004a_640_680s.wav");
    let answer = cost_probe::measure("diarize", json!({}), &fixture, seconds);
    assert!(
        answer["turn_count"].as_u64().unwrap_or(0) > 0,
        "no turns: {answer}"
    );
}
