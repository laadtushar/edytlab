//! Opt-in throughput measurement for the SaaS evaluation's phase 0
//! (`docs/saas-evaluation.md`, #389): CPU seconds per minute of audio for
//! the phase-vocoder time-stretch and pitch-shift, single-threaded, as a
//! hosted server would run them per request.
//!
//! Run in a release build, one process:
//! `cargo test -p audio-time --test throughput_measure --release -- --ignored --nocapture`
//!
//! The input is 60 s of 48 kHz stereo: a different chord of tones per
//! channel plus a little deterministic noise, so every FFT bin has energy.
//! Each case runs three times and reports the fastest, which is the least
//! disturbed by other processes on the machine.

use std::time::Instant;

use audio_time::{pitch_shift, time_stretch};

const RATE: u32 = 48_000;
const SECONDS: usize = 60;

fn input() -> Vec<f32> {
    let frames = RATE as usize * SECONDS;
    let mut out = Vec::with_capacity(frames * 2);
    let mut seed: u32 = 0x2545_f491;
    for i in 0..frames {
        let t = i as f32 / RATE as f32;
        let tone = |hz: f32| (std::f32::consts::TAU * hz * t).sin();
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let noise = (seed as f32 / u32::MAX as f32 - 0.5) * 0.02;
        out.push(0.2 * (tone(220.0) + tone(277.2) + tone(329.6)) + noise);
        out.push(0.2 * (tone(196.0) + tone(246.9) + tone(293.7)) - noise);
    }
    out
}

fn fastest(mut run: impl FnMut() -> usize) -> (f64, usize) {
    let mut best = f64::INFINITY;
    let mut len = 0;
    for _ in 0..3 {
        let start = Instant::now();
        len = run();
        best = best.min(start.elapsed().as_secs_f64());
    }
    (best, len)
}

#[test]
#[ignore = "measurement: run in release with --ignored --nocapture"]
fn measure_stretch_and_shift_throughput() {
    let samples = input();
    println!(
        "input: {SECONDS} s, {RATE} Hz, stereo, release={}",
        !cfg!(debug_assertions)
    );
    for (name, factor, formants) in [
        ("time_stretch 0.8x", 0.8_f32, false),
        ("time_stretch 1.25x", 1.25, false),
        ("time_stretch 0.8x formants", 0.8, true),
    ] {
        let (secs, len) = fastest(|| {
            time_stretch(&samples, RATE, 2, factor, formants)
                .expect("stretch")
                .len()
        });
        assert!(len > 0);
        println!("{name}: {secs:.3} s per minute of input ({len} samples out)");
    }
    for (name, semitones, formants) in [
        ("pitch_shift +3", 3.0_f32, false),
        ("pitch_shift -5 formants", -5.0, true),
    ] {
        let (secs, len) = fastest(|| {
            pitch_shift(&samples, RATE, 2, semitones, formants)
                .expect("shift")
                .len()
        });
        assert!(len > 0);
        println!("{name}: {secs:.3} s per minute of input ({len} samples out)");
    }
}
