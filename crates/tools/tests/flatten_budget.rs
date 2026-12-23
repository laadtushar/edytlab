//! An edit that rewrites a track decodes its clips' sources on the shared
//! audio budget (`tools::audio_budget`), once per source however many clips
//! read it, and holds the track's memory until the result is written. A track
//! split hundreds of times is edited within the budget, and one that does not
//! fit is refused with a message, not a crash; either way every byte is given
//! back. Its own test binary, because the budget is set once per process.

use serde_json::json;

#[path = "support/harness.rs"]
mod harness;
use harness::Session;

const RATE: u32 = 44_100;

/// The budget is the process's: the tests take turns with it.
static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
const SECONDS: usize = 10;

/// A ten-second mono sine split into `pieces` clips of the one source file,
/// laid end to end as `split_clip` leaves them.
fn split(pieces: u64) -> Session {
    let mut s = Session::with_sine(RATE, SECONDS);
    let mut state = s.state();
    let whole = state.tracks[0].clips[0].clone();
    let step = whole.length / pieces;
    state.tracks[0].clips = (0..pieces)
        .map(|i| {
            let mut c = whole.clone();
            c.start_in_track = i * step;
            c.source_offset = i * step;
            c.length = if i + 1 == pieces {
                whole.length - i * step
            } else {
                step
            };
            c
        })
        .collect();
    s.append_state("split", state);
    s
}

#[test]
fn a_track_split_300_times_is_edited_on_the_budget_and_one_that_does_not_fit_is_refused() {
    // Ten seconds of mono decode to 1.7 MiB of samples. Decoded once per
    // clip, 300 clips would need over 500 MiB; once per source, the source
    // and the window need about 3.5 MiB.
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let _ = tools::audio_budget::configure(16 * 1024 * 1024);
    let budget = tools::audio_budget::configured().unwrap();

    let mut s = split(300);
    s.ok("normalize", json!({"track": 0, "target_dbfs": -1.0}));
    s.ok(
        "fade",
        json!({"track": 0, "range": {"start_sec": 0.0, "end_sec": 1.0}, "kind": "in"}),
    );
    assert_eq!(
        s.state().tracks[0].clips.len(),
        1,
        "the edit joined the clips"
    );
    assert_eq!(budget.used(), 0, "every hold was given back");

    // A job holding all but 2 MiB leaves no room for the source and the
    // window: refused, nothing appended, nothing kept.
    let mut s = split(300);
    let mut job = budget.hold();
    assert!(job.grow_to(budget.limit() - 2 * 1024 * 1024));
    job.shrink_to(budget.limit() - 2 * 1024 * 1024);
    let (head, count) = (s.head(), s.node_count());
    let msg = s.err(
        "fade",
        json!({"track": 0, "range": {"start_sec": 0.0, "end_sec": 1.0}, "kind": "in"}),
    );
    assert!(msg.contains("short of memory"), "{msg}");
    assert_eq!((s.head(), s.node_count()), (head, count));
    assert_eq!(budget.used(), budget.limit() - 2 * 1024 * 1024);
    drop(job);
    assert_eq!(budget.used(), 0);
}

#[test]
fn a_render_whose_clip_buffers_do_not_fit_is_refused_before_it_starts() {
    // Shares the process's budget with the test above; configured by
    // whichever runs first.
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let _ = tools::audio_budget::configure(16 * 1024 * 1024);
    let budget = tools::audio_budget::configured().unwrap();

    // A render keeps a second of audio twice per clip, and a reader: ten
    // clips fit in 16 MiB, three hundred never do, so they are refused as
    // too large for this server, not as busy (#1309).
    let mut s = split(10);
    s.ok("mix_to_new_track", json!({"track_indices": [0]}));

    let mut s = split(300);
    let (head, count) = (s.head(), s.node_count());
    let msg = s.err("mix_to_new_track", json!({"track_indices": [0]}));
    assert!(msg.contains(tools::audio_budget::TOO_LARGE), "{msg}");
    assert_eq!((s.head(), s.node_count()), (head, count));
    assert_eq!(budget.used(), 0, "the refused render holds nothing");
}
