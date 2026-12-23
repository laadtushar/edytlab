//! Work that needs more than the server's whole audio budget is refused as
//! too large for this server, never as busy (#1309): no wait makes room for
//! it, so its answer says what to change instead of "try again". Work that
//! fits the budget alone but finds it full is still busy. Its own test
//! binary, because the budget is set once per process.

use serde_json::json;

#[path = "support/harness.rs"]
mod harness;
use harness::Session;

use tools::audio_budget::{BUSY, TOO_LARGE};

const MIB: u64 = 1024 * 1024;

/// The budget is the process's: the tests take turns with it.
static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn budget() -> std::sync::Arc<tools::audio_budget::Budget> {
    let _ = tools::audio_budget::configure(16 * MIB);
    tools::audio_budget::configured().unwrap()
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
fn an_edit_past_the_whole_budget_is_too_large_and_changes_nothing() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let budget = budget();
    // 50 s of 48 kHz mono loads (9 MiB decoded), but normalizing it holds
    // the source and the result: more than the whole 16 MiB.
    let mut s = Session::with_sine(48_000, 50);
    // A server counts each request's holds together under its user.
    s.dispatcher.set_audio_user(std::sync::Arc::from("a"));
    let (head, count) = (s.head(), s.node_count());
    let msg = s.err("normalize", json!({"track": 0, "target_dbfs": -1.0}));
    assert!(msg.contains(TOO_LARGE), "{msg}");
    assert!(!msg.contains("try again"), "{msg}");
    assert_eq!(
        (s.head(), s.node_count()),
        (head, count),
        "nothing appended"
    );
    assert_eq!(budget.used(), 0, "the refused edit kept nothing");
}

#[test]
fn an_edit_that_fits_alone_but_finds_the_budget_full_is_busy() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let budget = budget();
    // 10 s is 1.8 MiB decoded: it fits the budget, not the room left.
    let mut s = Session::with_sine(48_000, 10);
    s.dispatcher.set_audio_user(std::sync::Arc::from("a"));
    let job = all_but(&budget, MIB);
    let msg = s.err("normalize", json!({"track": 0, "target_dbfs": -1.0}));
    assert!(msg.contains("short of memory"), "{msg}");
    assert!(!msg.contains(TOO_LARGE), "{msg}");
    drop(job);
    s.ok("normalize", json!({"track": 0, "target_dbfs": -1.0}));
    assert_eq!(budget.used(), 0);
}

/// `n` one-second tracks of 48 kHz mono: a streaming render keeps about
/// 1 MiB for each (its reader, chunk and accumulator).
fn tracks(n: usize) -> Session {
    let tone: Vec<f32> = (0..48_000).map(|i| (i as f32 * 0.05).sin() * 0.1).collect();
    let all: Vec<(u32, Vec<f32>)> = (0..n).map(|_| (48_000, tone.clone())).collect();
    Session::with_tracks(&all)
}

#[test]
fn a_render_past_the_whole_budget_is_too_large_and_one_that_waits_is_busy() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let budget = budget();
    let out = tempfile::tempdir().unwrap();

    let many = tracks(32);
    let err = audio_engine::render_state_to_wav(&many.state(), &out.path().join("a.wav"), None)
        .unwrap_err();
    assert!(matches!(err, audio_engine::Error::TooLarge), "{err:?}");
    assert_eq!(err.to_string(), TOO_LARGE);
    assert_eq!(budget.used(), 0, "the refused render kept nothing");

    let few = tracks(4);
    let job = all_but(&budget, MIB);
    let err = audio_engine::render_state_to_wav(&few.state(), &out.path().join("b.wav"), None)
        .unwrap_err();
    assert!(matches!(err, audio_engine::Error::NoRoom), "{err:?}");
    assert_eq!(err.to_string(), BUSY);
    drop(job);
    audio_engine::render_state_to_wav(&few.state(), &out.path().join("c.wav"), None)
        .expect("fits once the budget is free");
    assert_eq!(budget.used(), 0);
}
