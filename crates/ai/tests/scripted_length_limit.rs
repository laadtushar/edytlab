//! A reply the provider cut off at its length limit, against a scripted
//! model (ADR 0007, #1454).
//!
//! Anthropic ends such a reply with `stop_reason: "max_tokens"`, and the
//! OpenAI-style providers with `finish_reason: "length"`, which
//! `map_finish_reason` turns into the same. The loop ended the turn on it as
//! it does on `end_turn`, so a reply cut off mid-sentence looked finished.

mod common;

use ai::exchange::{ScriptedExchange, Step, StepBlock};
use common::scripted::{text_of, Ev, Fixture};

fn cut_off(text: &str) -> Step {
    Step {
        blocks: vec![StepBlock::Text(text.to_string())],
        stop_reason: Some("max_tokens".to_string()),
        text: text.to_string(),
    }
}

#[tokio::test]
async fn a_reply_cut_off_at_the_length_limit_says_so() {
    let mut fx = Fixture::new(ScriptedExchange::of_steps([cut_off(
        "Here is the plan: first, we",
    )]));

    let (result, events) = fx.approved_turn("plan the mix").await;
    let result = result.expect("a cut-off reply is not an error");
    assert_eq!(result.stop_reason.as_deref(), Some("max_tokens"));

    let shown = text_of(&events);
    assert!(
        shown.starts_with("Here is the plan: first, we"),
        "{shown:?}"
    );
    assert!(
        shown.contains("length limit"),
        "the user was not told: {shown:?}"
    );
    assert!(shown.contains("continue"), "{shown:?}");
    assert_eq!(events.last(), Some(&Ev::Done), "{events:#?}");

    // What the model wrote is kept; the notice is not stored as its words.
    let stored = format!("{:?}", fx.agent.conversation());
    assert!(stored.contains("first, we"), "{stored}");
    assert!(!stored.contains("length limit"), "{stored}");
}

#[tokio::test]
async fn a_reply_that_ends_normally_has_no_notice() {
    let mut fx = Fixture::new(ScriptedExchange::of_steps([Step::say("All done.")]));
    let (result, events) = fx.approved_turn("plan the mix").await;
    assert_eq!(result.expect("turn").text, "All done.");
    assert!(!text_of(&events).contains("length limit"));
}
