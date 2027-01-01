//! A step the model refuses, against a scripted model (ADR 0007).
//!
//! The Anthropic API ends a streamed response whose model was stopped by
//! its safety classifiers with `stop_reason: "refusal"`, as an ordinary
//! `message_delta` and often with no content at all. The loop used to end
//! the turn on it as it does on `end_turn`, so the user saw an empty reply
//! and no reason.

mod common;

use ai::exchange::{ScriptedExchange, Step, StepBlock};
use common::scripted::{assert_every_badge_resolves, text_of, Ev, Fixture};
use serde_json::{json, Value};

/// A refusal carrying `blocks`, which may be none.
fn refused(blocks: Vec<StepBlock>) -> Step {
    let text = blocks
        .iter()
        .filter_map(|b| match b {
            StepBlock::Text(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    Step {
        blocks,
        stop_reason: Some("refusal".to_string()),
        text,
    }
}

/// The user text of the last message of `request`.
fn last_user_text(request: &Value) -> String {
    let last = request["messages"]
        .as_array()
        .and_then(|m| m.last())
        .expect("a message");
    assert_eq!(last["role"], "user", "{last}");
    last["content"]
        .as_array()
        .expect("blocks")
        .iter()
        .filter(|b| b["type"] == "text")
        .filter_map(|b| b["text"].as_str())
        .collect()
}

#[tokio::test]
async fn an_empty_refusal_says_why_and_the_next_message_starts_clean() {
    let mut fx = Fixture::new(ScriptedExchange::of_steps([
        refused(vec![]),
        Step::say("Done."),
    ]));

    let (result, events) = fx.approved_turn("do the thing").await;
    let result = result.expect("a refusal is not an error");
    assert_eq!(result.stop_reason.as_deref(), Some("refusal"));

    let shown = text_of(&events);
    assert!(shown.contains("declined"), "the user was shown: {shown:?}");
    assert!(shown.contains("rephras"), "{shown:?}");
    assert!(!shown.contains("undone"), "nothing was edited: {shown:?}");
    assert_eq!(result.text, shown);
    assert_eq!(events.last(), Some(&Ev::Done), "{events:#?}");

    // The refused message is taken back, and the notice is not stored as
    // something the model said.
    assert!(
        fx.agent.conversation().is_empty(),
        "{:#?}",
        fx.agent.conversation()
    );

    let (result, _) = fx.approved_turn("something else").await;
    assert_eq!(result.expect("next turn").text, "Done.");
    let requests = fx.model.requests();
    assert_eq!(
        last_user_text(requests.last().unwrap()),
        "something else",
        "the next message was joined onto the refused one"
    );
}

#[tokio::test]
async fn a_refusal_after_an_edit_keeps_the_edit_and_says_so() {
    let mut fx = Fixture::new(ScriptedExchange::of_steps([
        Step::call("e0", "edit", &json!({ "track": 0 })),
        refused(vec![StepBlock::Text("I can't help with".to_string())]),
    ]));

    let (result, events) = fx.approved_turn("tidy the vocals").await;
    let result = result.expect("a refusal is not an error");

    assert_eq!(fx.edits_run().len(), 1);
    let shown = text_of(&events);
    assert!(shown.starts_with("I can't help with"), "{shown:?}");
    assert!(shown.contains("declined"), "{shown:?}");
    assert!(shown.contains("undone"), "{shown:?}");
    assert_eq!(result.text, shown);
    assert_every_badge_resolves(&events);

    let history = fx.agent.conversation().to_vec();
    common::assert_history_is_valid(&history, true);
    // The model's own words stay; the notice does not.
    let last = serde_json::to_string(history.last().unwrap()).unwrap();
    assert!(last.contains("I can't help with"), "{last}");
    assert!(!last.contains("declined"), "{last}");
}

#[tokio::test]
async fn a_call_cut_off_by_a_refusal_is_not_run() {
    let mut fx = Fixture::new(ScriptedExchange::of_steps([
        refused(vec![StepBlock::ToolUse {
            extra_content: None,
            id: "cut".to_string(),
            name: "edit".to_string(),
            args_json: r#"{"track": 0}"#.to_string(),
        }]),
        Step::say("Done."),
    ]));

    let (result, events) = fx.approved_turn("tidy the vocals").await;
    result.expect("a refusal is not an error");

    assert!(fx.edits_run().is_empty(), "a refused call ran");
    assert!(
        events.contains(&Ev::NotRun("cut".to_string())),
        "{events:#?}"
    );
    assert_every_badge_resolves(&events);
    assert!(
        fx.agent.conversation().is_empty(),
        "{:#?}",
        fx.agent.conversation()
    );

    // And the next message is accepted.
    let (result, _) = fx.approved_turn("something else").await;
    assert_eq!(result.expect("next turn").text, "Done.");
}
