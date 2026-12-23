//! An edit's audio memory is counted to the user its dispatcher serves
//! (`ToolDispatcher::set_audio_user`, #1309), so while another user holds
//! memory it may not grow past that user's share of the budget, and alone it
//! may use all of it. Its own test binary, because the budget is set once
//! per process.

use std::sync::Arc;

use serde_json::json;

#[path = "support/harness.rs"]
mod harness;
use harness::Session;

const MIB: u64 = 1024 * 1024;

fn normalize() -> serde_json::Value {
    json!({"track": 0, "target_dbfs": -1.0})
}

#[test]
fn an_edit_counts_to_its_user_and_stops_at_the_share_only_while_another_user_holds() {
    let _ = tools::audio_budget::configure_shared(16 * MIB, 50);
    let budget = tools::audio_budget::configured().unwrap();
    assert_eq!(budget.user_share(), 8 * MIB);

    // 25 s of 48 kHz mono is 4.6 MiB decoded; normalizing it holds the
    // source and the result, past the 8 MiB share.
    let mut s = Session::with_sine(48_000, 25);
    s.dispatcher.set_audio_user(Arc::from("a"));

    // Alone, the edit may use the whole budget.
    s.ok("normalize", normalize());
    assert_eq!(budget.used(), 0);

    // Another user holding memory: the same edit stops at the share, busy.
    let mut b = budget.hold_for(Some(Arc::from("b")));
    assert!(b.grow_to(MIB));
    b.shrink_to(MIB);
    let (head, count) = (s.head(), s.node_count());
    let msg = s.err("normalize", normalize());
    assert!(msg.contains("short of memory"), "{msg}");
    assert_eq!(
        (s.head(), s.node_count()),
        (head, count),
        "nothing appended"
    );
    assert_eq!(budget.used(), MIB, "the refused edit kept nothing");
    assert_eq!(budget.used_by("a"), 0);

    // Work no user started does not count as another user.
    drop(b);
    let mut nobody = budget.hold_for(None);
    assert!(nobody.grow_to(MIB));
    nobody.shrink_to(MIB);
    s.ok("normalize", normalize());
    drop(nobody);
    assert_eq!(budget.used(), 0);
}
