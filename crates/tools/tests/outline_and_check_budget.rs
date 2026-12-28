//! A lane's outline and a provenance check take their memory from the
//! server's shared audio budget (#1309), and a full budget makes each say
//! the server is busy rather than draw nothing or call a file broken. Its
//! own test binary, because the budget is set once per process.

use std::path::Path;

#[path = "support/harness.rs"]
mod harness;
use harness::{write_take, Session};

const MIB: u64 = 1024 * 1024;

/// The budget is the process's: the tests take turns with it.
static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn budget() -> std::sync::Arc<tools::audio_budget::Budget> {
    let _ = tools::audio_budget::configure(16 * MIB);
    tools::audio_budget::configured().unwrap()
}

/// Ten seconds of 1 kHz stereo: at 1,000 buckets a second its outline is
/// 2 × 10,000 buckets, 80,000 bytes.
fn wav(path: &Path) {
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 1000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for i in 0..10_000 {
        w.write_sample((i % 100) as i16).unwrap();
        w.write_sample(-((i % 100) as i16)).unwrap();
    }
    w.finalize().unwrap();
}

/// A job holding all of the budget but `room` bytes.
fn all_but(
    budget: &std::sync::Arc<tools::audio_budget::Budget>,
    room: u64,
) -> tools::audio_budget::Held {
    let mut job = budget.hold();
    assert!(job.grow_to(budget.limit() - room));
    job.shrink_to(budget.limit() - room);
    job
}

#[test]
fn an_outline_is_held_on_the_budget_and_one_that_does_not_fit_is_busy() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let budget = budget();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.wav");
    wav(&path);

    let out = tools::lane_peaks_wav_only(&path, 1000).expect("drawn");
    assert_eq!(out.peaks.len(), 2);
    assert_eq!(out.peaks[0].len(), 10_000);
    assert_eq!(budget.used(), 0, "given back once the outline is returned");

    // Room for less than its 80,000 bytes of buckets: busy, and nothing kept.
    let job = all_but(&budget, 40_000);
    for read in [tools::lane_peaks_wav_only, tools::lane_peaks] {
        let err = read(&path, 1000).unwrap_err();
        assert_eq!(err, tools::audio_budget::BUSY);
    }
    assert_eq!(budget.used(), budget.limit() - 40_000);
    // With room for it, the same call draws.
    drop(job);
    let _job = all_but(&budget, 100_000);
    assert!(tools::lane_peaks_wav_only(&path, 1000).is_ok());
}

#[test]
fn a_source_the_full_budget_cannot_check_is_busy_not_broken() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let budget = budget();
    let mut s = Session::empty();
    let input = s.dir.path().join("in.wav");
    write_take(&input, 440.0);
    s.load(&input);
    let head = s.store.head().expect("head");
    assert!(
        tools::verify_chain(&s.store, head).is_empty(),
        "verifies with room"
    );

    let _job = all_but(&budget, 1024);
    let problems = tools::verify_chain(&s.store, head);
    assert!(
        problems
            .iter()
            .any(|p| p.reason.contains("could not be checked now")
                && p.reason.contains(tools::audio_budget::BUSY)
                && p.reason.contains("in.wav")),
        "{problems:?}"
    );
    assert!(
        problems
            .iter()
            .all(|p| !p.reason.contains("can no longer be decoded")),
        "{problems:?}"
    );
}
