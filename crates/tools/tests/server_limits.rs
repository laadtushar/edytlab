//! Checks that apply only once a server has set its limits
//! (`output_size::configure`). Its own test binary, because the limits are
//! set once per process.

use serde_json::json;

#[path = "support/harness.rs"]
mod harness;
use harness::Session;

#[test]
fn a_server_refuses_a_track_named_twice_in_a_mix() {
    tools::output_size::configure(3_600.0);
    assert!(tools::output_size::on_server());
    let mut s = Session::with_sine(44_100, 1);
    let (head, count) = (s.head(), s.node_count());
    let msg = s.err("mix_to_new_track", json!({"track_indices": [0, 0]}));
    assert!(msg.contains("duplicate index 0"), "{msg}");
    assert_eq!((s.head(), s.node_count()), (head, count));
    s.ok("mix_to_new_track", json!({"track_indices": [0]}));
}
