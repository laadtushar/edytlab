//! A model stream that starts with a byte order mark is read, not a panic
//! (RUSTSEC-2026-0733). The event stream format allows a leading mark, and
//! `eventsource-stream` 0.2.3 panics on one, so the turn would have crashed.

mod common;

use ai::LlmConfig;
use common::{classifier_json, ok, sse_text};
use tools::ToolDispatcher;

#[tokio::test]
async fn a_streamed_answer_that_starts_with_a_bom_reaches_the_turn() {
    let server = common::serve_messages(vec![
        ok(classifier_json("general")),
        ok(format!("\u{feff}{}", sse_text("Read despite the mark."))),
    ])
    .await;
    let dir = tempfile::tempdir().expect("tempdir");
    let mut agent = common::agent_over(
        LlmConfig::new_anthropic("k").with_base_url(server.uri()),
        ToolDispatcher::new(),
        common::store_in(dir.path()),
        ai::PlanGate::new(),
    );
    let result = agent
        .turn("hi".into(), |_| {})
        .await
        .expect("the turn reads the stream");
    assert_eq!(result.text, "Read despite the mark.");
}
