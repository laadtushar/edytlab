//! A render holds a bounded number of files open, whatever the project
//! holds (`open_sources`).
//!
//! Each clip used to keep its source file open for the whole render, so a
//! project with more clips than the process's open-file limit could not be
//! rendered, and while it tried, nothing else in the process could open a
//! file. These tests run the render in a child process whose soft limit is
//! lowered to 128, well under the clip counts used.

#![cfg(unix)]

use std::path::Path;

use session::{EffectInstance, SessionState};
use tempfile::TempDir;

mod support;
use support::{plain_track, session_of, unity_clip, write_wav_i16};

const RATE: u32 = 8_000;
const CHILD_ENV: &str = "EDYTLAB_OPEN_FILE_LIMIT_CHILD";
const LIMIT: u32 = 128;
/// Well past `LIMIT`, so holding one file per clip cannot fit.
const CLIPS: usize = 400;

fn sample(n: usize) -> i16 {
    ((n * 37 % 2000) as i16) - 1000
}

/// A track of `CLIPS` clips all playing at once, and a second track of
/// `CLIPS` short clips end to end: the two shapes that held one file per
/// clip. A gain on each keeps the render on its streaming path.
fn project(dir: &Path) -> SessionState {
    let len = RATE as u64 * 3;
    let source = write_wav_i16(dir, "source.wav", RATE, 1, len as usize, sample);
    let short = RATE as u64 / 100;
    let gain = || {
        vec![EffectInstance {
            kind: "gain".into(),
            params: serde_json::json!({ "gain_db": -40.0 }),
            bypassed: false,
        }]
    };
    let mut stacked = plain_track(
        "stacked",
        (0..CLIPS).map(|_| unity_clip(&source, 0, 0, len)).collect(),
    );
    stacked.effects = gain();
    let mut laid = plain_track(
        "end to end",
        (0..CLIPS as u64)
            .map(|i| unity_clip(&source, i * short, (i * 7) % len, short))
            .collect(),
    );
    laid.effects = gain();
    session_of(vec![stacked, laid], RATE, CLIPS as u64 * short)
}

/// Runs `test` in a child process with the soft open-file limit at `LIMIT`.
fn run_in_child_with_low_limit(test: &str, out: &Path) {
    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!(
            "ulimit -Sn {LIMIT} && exec \"$0\" --exact \"$1\" --nocapture"
        ))
        .arg(std::env::current_exe().unwrap())
        .arg(test)
        .env(CHILD_ENV, out)
        .status()
        .unwrap();
    assert!(
        status.success(),
        "{test} failed under an open-file limit of {LIMIT}: {status}"
    );
}

#[test]
fn more_clips_than_the_open_file_limit_render_the_same() {
    if let Some(out) = std::env::var_os(CHILD_ENV) {
        let dir = TempDir::new().unwrap();
        audio_engine::render_state_to_wav(&project(dir.path()), Path::new(&out), None).unwrap();
        return;
    }
    let dir = TempDir::new().unwrap();
    let low = dir.path().join("low-limit.wav");
    run_in_child_with_low_limit("more_clips_than_the_open_file_limit_render_the_same", &low);

    // The same project with no limit in the way: the bytes must match.
    let fixtures = TempDir::new().unwrap();
    let high = dir.path().join("high-limit.wav");
    audio_engine::render_state_to_wav(&project(fixtures.path()), &high, None).unwrap();
    assert_eq!(std::fs::read(&low).unwrap(), std::fs::read(&high).unwrap());
}

#[test]
fn other_files_still_open_while_such_a_render_runs() {
    if let Some(out) = std::env::var_os(CHILD_ENV) {
        let dir = TempDir::new().unwrap();
        let state = project(dir.path());
        let probe = dir.path().join("source.wav");
        let opened = std::sync::atomic::AtomicUsize::new(0);
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|s| {
            // Another request in the same process, opening a file over and
            // over while the render runs: none of its opens may fail.
            let other = s.spawn(|| {
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    let held: Vec<_> = (0..16)
                        .map(|_| std::fs::File::open(&probe).expect("an open failed mid-render"))
                        .collect();
                    opened.fetch_add(held.len(), std::sync::atomic::Ordering::Relaxed);
                }
            });
            let checks = std::cell::Cell::new(0u32);
            let rendered = audio_engine::render_state_range_to_wav_cancellable(
                &state,
                Path::new(&out),
                audio_engine::TimeRange {
                    start_frame: 0,
                    end_frame: state.length_samples,
                },
                &|| {
                    checks.set(checks.get() + 1);
                    false
                },
            );
            done.store(true, std::sync::atomic::Ordering::Relaxed);
            other.join().unwrap();
            rendered.unwrap();
        });
        assert!(opened.load(std::sync::atomic::Ordering::Relaxed) > 0);
        return;
    }
    let dir = TempDir::new().unwrap();
    run_in_child_with_low_limit(
        "other_files_still_open_while_such_a_render_runs",
        &dir.path().join("out.wav"),
    );
}
