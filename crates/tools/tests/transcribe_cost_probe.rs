//! Opt-in cost probe for the real `transcribe` tool (ADR 0013 §6, §9 row 0):
//! seconds per audio-minute and peak resident memory of whisper-base, for
//! sizing a server. `support/cost_probe.rs` says what is measured and how.
//!
//! The audio is `ml-whisper`'s `speech_words.wav` (twelve spoken words, 7.3 s)
//! repeated to `TRANSCRIBE_PROBE_SECONDS` (default 300), so every window holds
//! speech and the decoder runs as it would on talk.
//!
//! Run in a fresh process with `ORT_DYLIB_PATH` and `WHISPER_MODEL_PATH` set:
//! `cargo test -p tools --release --test transcribe_cost_probe -- --ignored --nocapture`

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
#[ignore = "needs ORT_DYLIB_PATH and WHISPER_MODEL_PATH (the model folder); measures real time and RSS"]
fn whisper_seconds_per_audio_minute_and_peak_rss() {
    real_model::watchdog("transcribe_cost_probe", 1500);
    real_model::required(
        "ORT_DYLIB_PATH",
        "scripts/fetch-ml-runtime.sh <platform> <dir> prints the library to point it at.",
        false,
    );
    real_model::required(
        "WHISPER_MODEL_PATH",
        "It names the folder scripts/fetch-ml-model.sh whisper-base <dir> makes.",
        true,
    );
    let seconds = cost_probe::probe_seconds("TRANSCRIBE_PROBE_SECONDS", 300);
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../ml-whisper/tests/fixtures/speech_words.wav");
    let answer = cost_probe::measure("transcribe", json!({}), &fixture, seconds);
    assert!(
        answer["word_count"].as_u64().unwrap_or(0) > 0,
        "no words: {answer}"
    );
}
