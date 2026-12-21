//! What `transcribe_cost_probe` and `diarize_cost_probe` share: a long
//! recording made by repeating a committed fixture, and the one run they time.
//!
//! The question is what one audio-minute costs a server (ADR 0013 §6 and §9
//! row 0), so each probe:
//!
//! 1. runs the tool once on the fixture itself, which loads the model (the
//!    tools keep a loaded model for the process), and reports that time as the
//!    cold start;
//! 2. runs it again on the long recording, a different file, so the inference
//!    cache cannot answer, and reports seconds per audio-minute from that run
//!    alone;
//! 3. reports resident memory before, the process's peak, and after.
//!
//! Each probe is its own test binary, so the peak is that tool's alone. It
//! asserts no threshold: the numbers depend on the machine.
#![allow(dead_code)]

use std::path::Path;
use std::time::Instant;

use serde_json::{json, Value};

use crate::harness::Session;
use crate::memory::memory_mib;

/// `src` repeated, with a second of silence after each copy, until the file
/// holds at least `seconds` of audio. Returns the seconds written.
pub fn tile_wav(src: &Path, dst: &Path, seconds: usize) -> f64 {
    let mut reader = hound::WavReader::open(src).expect("the fixture");
    let spec = reader.spec();
    assert_eq!(
        spec.sample_format,
        hound::SampleFormat::Int,
        "the fixture is integer PCM"
    );
    assert_eq!(spec.bits_per_sample, 16, "the fixture is 16-bit");
    let samples: Vec<i16> = reader.samples::<i16>().map(Result::unwrap).collect();
    let gap = spec.sample_rate as usize * spec.channels as usize;
    let want = seconds * gap;
    let mut writer = hound::WavWriter::create(dst, spec).expect("the tiled file");
    let mut written = 0;
    while written < want {
        for s in &samples {
            writer.write_sample(*s).unwrap();
        }
        for _ in 0..gap {
            writer.write_sample(0i16).unwrap();
        }
        written += samples.len() + gap;
    }
    writer.finalize().unwrap();
    written as f64 / gap as f64
}

/// The seconds a WAV file holds.
pub fn wav_seconds(path: &Path) -> f64 {
    let reader = hound::WavReader::open(path).expect("a WAV file");
    let spec = reader.spec();
    f64::from(reader.duration()) / f64::from(spec.sample_rate)
}

/// The probe's audio length: `var` if set, else `default`.
pub fn probe_seconds(var: &str, default: usize) -> usize {
    let seconds: usize = std::env::var(var)
        .unwrap_or_else(|_| default.to_string())
        .parse()
        .unwrap_or_else(|_| panic!("{var} must be a positive integer"));
    assert!(seconds > 0, "{var} must be positive");
    seconds
}

/// Steps 1 to 3 above for `tool`, called with `args` plus the track. Prints one
/// `<tool> cost (<os>): ...` line, which `ml.yml` copies into the job summary,
/// and returns the long run's answer.
pub fn measure(tool: &str, args: Value, fixture: &Path, seconds: usize) -> Value {
    let mut s = Session::empty();
    let long = s.dir.path().join("long.wav");
    let long_s = tile_wav(fixture, &long, seconds);
    let fixture_s = wav_seconds(fixture);
    s.ok("load", json!({ "path": fixture.to_string_lossy() }));
    s.ok("load", json!({ "path": long.to_string_lossy() }));

    let call = |s: &mut Session, track: usize| {
        let mut a = args.clone();
        a["track"] = json!(track);
        let began = Instant::now();
        let answer = s.ok(tool, a);
        assert_eq!(answer["cached"], false, "{tool} answered from the cache");
        (began.elapsed().as_secs_f64(), answer)
    };

    let before = memory_mib();
    let (cold_s, _) = call(&mut s, 0);
    let (run_s, answer) = call(&mut s, 1);
    let after = memory_mib();
    let threads = std::thread::available_parallelism().map_or(0, |n| n.get());
    eprintln!(
        "{tool} cost ({os}): audio_s={long_s:.1}, elapsed_s={run_s:.2}, \
         s_per_audio_min={per_min:.2}, realtime_factor={rtf:.1}x; \
         cold_start_s={cold_s:.2} (model load + {fixture_s:.1} s fixture); \
         rss_mib before={b:.1}, peak={p:.1}, after={a:.1}; threads={threads}",
        os = std::env::consts::OS,
        per_min = run_s / long_s * 60.0,
        rtf = long_s / run_s,
        b = before.0,
        p = after.1,
        a = after.0,
    );
    answer
}
