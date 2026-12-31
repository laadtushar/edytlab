//! With Plan first on, no edit runs without approval (#415), against a
//! scripted model (ADR 0007).
//!
//! The policy half of `plan_first_gate.rs`: what is held, what is shown on
//! the card, what a decline, a revision or a silence does, and what the model
//! and the history are left with. The model's steps are `Step`s and the
//! classifier and the plan are `answering_one_shots` replies, so nothing here
//! is SSE or a mock server. `plan_first_gate.rs` keeps the same turns over
//! HTTP; see the table in `docs/adr/README.md`.

mod common;

use ai::anthropic::{ContentBlock, Role};
use ai::exchange::{ScriptedExchange, Step, StepBlock};
use ai::one_shot::{OneShotError, OneShotReply};
use ai::plan_gate::Answer as GateAnswer;
use ai::AgentEvent;
use common::scripted::{cards, position, Answer, Ev, Fixture};
use serde_json::{json, Value};

fn say(text: &str) -> OneShotReply {
    Ok(Some(text.to_string()))
}

fn edit(id: &str, track: u32) -> Step {
    Step::call(id, "edit", &json!({ "track": track }))
}

fn peek(id: &str, track: u32) -> Step {
    Step::call(id, "peek", &json!({ "track": track }))
}

/// A model that answers the classifier `general`, writes no plan, then says
/// `steps`.
fn without_a_plan(steps: impl IntoIterator<Item = Step>) -> ScriptedExchange {
    ScriptedExchange::of_steps(steps).answering_one_shots([say("general"), say("Sure.")])
}

fn with_a_plan(plan: &str, steps: impl IntoIterator<Item = Step>) -> ScriptedExchange {
    ScriptedExchange::of_steps(steps).answering_one_shots([say("general"), say(plan)])
}

/// A step that says a sentence, then thinks (signed and redacted) and calls
/// `edit` on track 0, as a model that thinks by default does.
fn thinking_edit(id: &str, signature: &str, redacted: &str) -> Step {
    Step {
        blocks: vec![
            StepBlock::Thinking {
                thinking: "Reasoning before the call.".into(),
                signature: signature.into(),
            },
            StepBlock::RedactedThinking(redacted.into()),
            StepBlock::Text("Working on it.".into()),
            StepBlock::ToolUse {
                extra_content: None,
                id: id.into(),
                name: "edit".into(),
                args_json: json!({ "track": 0 }).to_string(),
            },
        ],
        stop_reason: Some("tool_use".into()),
        text: "Working on it.".into(),
    }
}

fn plan_first(model: ScriptedExchange) -> Fixture {
    Fixture::with(model, true, None)
}

/// Roles alternate, and every retained call is answered once, in order, in
/// the next message: the history a provider accepts.
fn assert_sendable(messages: &[Value]) {
    for pair in messages.windows(2) {
        assert_ne!(pair[0]["role"], pair[1]["role"], "{messages:#?}");
        let calls: Vec<_> = pair[0]["content"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|block| block["type"] == "tool_use")
            .map(|block| block["id"].clone())
            .collect();
        if !calls.is_empty() {
            let answers: Vec<_> = pair[1]["content"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|block| block["type"] == "tool_result")
                .map(|block| block["tool_use_id"].clone())
                .collect();
            assert_eq!(
                answers, calls,
                "every retained call is answered once in order"
            );
        }
    }
}

#[tokio::test]
async fn dropping_a_held_turn_keeps_the_agent_ready_for_the_next_request() {
    let mut fx = plan_first(without_a_plan([
        peek("read", 0),
        Step::calls(&[
            ("held-1", "edit", &json!({ "track": 0 })),
            ("held-2", "edit", &json!({ "track": 1 })),
        ]),
        // The next request's turn.
        Step::say("Okay."),
    ]));
    let (shown, card) = tokio::sync::oneshot::channel();
    {
        let mut shown = Some(shown);
        let turn = fx.agent.turn("make it louder".into(), |event| {
            if let AgentEvent::Plan { steps } = event {
                shown.take().expect("one held card").send(steps).unwrap();
            }
        });
        tokio::pin!(turn);
        tokio::select! {
            steps = card => assert_eq!(steps.expect("held card").len(), 2),
            result = &mut turn => panic!("turn ended before waiting for approval: {result:?}"),
        }
        assert!(
            fx.gate.is_waiting(),
            "the future reached the actual approval wait"
        );
        // Drop only the in-flight future. The Agent, store and model survive.
    }
    assert!(!fx.gate.is_waiting(), "dropping the wait closes its gate");
    assert!(fx.edits_run().is_empty(), "held edits must never run");
    assert_eq!(fx.peeks_run(), 1);
    let history = fx.agent.conversation();
    assert_eq!(
        history.len(),
        5,
        "keep the user, completed read and held step: {history:?}"
    );
    assert!(matches!(
        history[2].content.as_slice(),
        [ContentBlock::ToolResult { tool_use_id, is_error: None, .. }] if tool_use_id == "read"
    ));
    assert_eq!(history[3].role, Role::Assistant);
    for (block, expected) in history[4].content.iter().zip(["held-1", "held-2"]) {
        assert!(
            matches!(
                block,
                ContentBlock::ToolResult { tool_use_id, content, is_error: Some(true) }
                    if tool_use_id == expected && content.contains("interrupted")
            ),
            "{block:?}"
        );
    }
    assert_eq!(history[4].content.len(), 2);

    fx.agent.set_plan_first(false);
    fx.approved_turn("next request").await.0.expect("next turn");
    let requests = fx.model.requests();
    let messages = requests.last().unwrap()["messages"].as_array().unwrap();
    assert_sendable(messages);
    assert_eq!(
        messages.last().unwrap()["content"][2]["text"],
        "next request"
    );
}

// ---------------------------------------------------------------------
// The path that was already there
// ---------------------------------------------------------------------

#[tokio::test]
async fn a_written_plan_is_approved_exactly_as_before() {
    let plan = r#"<plan>[{"step":1,"tool":"edit","description":"Edit track 0"}]</plan>"#;
    let mut fx = plan_first(with_a_plan(plan, [edit("t1", 0), Step::say("Done.")]));

    let (result, events) = fx.approved_turn("make it louder").await;
    result.expect("turn");

    let cards = cards(&events);
    assert_eq!(cards.len(), 1, "{events:#?}");
    assert!(
        matches!(
            cards[0],
            Ev::Plan { steps, .. }
                if *steps == vec![json!({"step":1,"tool":"edit","description":"Edit track 0"})]
        ),
        "the model's own steps, verbatim: {cards:?}"
    );
    assert!(
        !events.iter().any(|e| matches!(e, Ev::Unavailable { .. })),
        "a plan was produced: {events:#?}"
    );
    assert_eq!(fx.edits_run(), vec![json!({"track": 0})]);
    assert_eq!(events.last(), Some(&Ev::Done));
    // The classifier and the plan, then the model's two steps.
    assert_eq!(fx.model.one_shot_requests().len(), 2);
    assert_eq!(fx.model.requests().len(), 2);
}

// ---------------------------------------------------------------------
// No plan: the first edit is held
// ---------------------------------------------------------------------

#[tokio::test]
async fn no_plan_block_holds_the_first_edit_until_approved() {
    let mut fx = plan_first(without_a_plan([edit("t1", 0), Step::say("Done.")]));

    let (result, events) = fx.approved_turn("make it louder").await;
    result.expect("turn");

    let unavailable = position(&events, |e| matches!(e, Ev::Unavailable { .. }));
    let card = position(&events, |e| matches!(e, Ev::Plan { .. }));
    assert!(unavailable < card, "{events:#?}");
    assert!(
        matches!(&events[unavailable], Ev::Unavailable { held: true, .. }),
        "Plan first is on, so the first edit is held: {:?}",
        events[unavailable]
    );

    match &events[card] {
        Ev::Plan {
            steps,
            edits_run,
            peeks_run,
        } => {
            assert_eq!(
                *steps,
                vec![json!({"step": 1, "tool": "edit", "description": "track: 0"})]
            );
            assert_eq!(*edits_run, 0, "the edit ran before it was approved");
            assert_eq!(*peeks_run, 0);
        }
        other => panic!("not a card: {other:?}"),
    }

    // The call was announced as it streamed, before the card.
    assert!(position(&events, |e| *e == Ev::ToolStart("t1".into())) < card);

    assert_eq!(fx.edits_run(), vec![json!({"track": 0})]);
    assert_eq!(events.last(), Some(&Ev::Done));
    assert_eq!(fx.model.one_shot_requests().len(), 2);
    assert_eq!(fx.model.requests().len(), 2);
}

#[tokio::test]
async fn a_rejected_step_runs_nothing_and_ends_the_turn() {
    let mut fx = plan_first(without_a_plan([edit("t1", 0)]));

    let (result, events) = fx.turn("make it louder", |_, _| Answer::Reject).await;
    result.expect("a declined step is not an error");

    assert!(fx.edits_run().is_empty(), "a declined edit ran");
    // The held call reads "not run", not as a call that failed.
    let tail = &events[events.len() - 2..];
    assert_eq!(
        tail,
        [Ev::NotRun("t1".into()), Ev::PlanRejected],
        "{events:#?}"
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Ev::ToolEnd(id, _) if id == "t1")),
        "a call that never ran was reported as finished: {events:#?}"
    );
    assert!(
        !events.contains(&Ev::Done),
        "a declined turn does not finish"
    );
    assert_eq!(
        fx.model.requests().len(),
        1,
        "no follow-up model call after a decline"
    );

    // The model's tool_use is answered, so the conversation stays valid.
    let last = fx.agent.conversation().last().expect("a message");
    assert_eq!(last.role, Role::User);
    assert!(
        matches!(
            last.content.as_slice(),
            [ContentBlock::ToolResult { tool_use_id, content, is_error: Some(true) }]
                if tool_use_id == "t1" && content.contains("Declined by the user")
        ),
        "{last:?}"
    );
}

#[tokio::test]
async fn the_turn_after_a_rejection_is_well_formed() {
    let mut fx = plan_first(without_a_plan([edit("t1", 0), Step::say("Okay.")]));

    let (first, _) = fx.turn("make it louder", |_, _| Answer::Reject).await;
    first.expect("first turn");

    fx.agent.set_plan_first(false);
    let (second, events) = fx.approved_turn("next request").await;
    second.expect("second turn");
    assert_eq!(events.last(), Some(&Ev::Done));

    let requests = fx.model.requests();
    let main = &requests[1];
    let messages = main["messages"].as_array().expect("messages");
    for pair in messages.windows(2) {
        assert_ne!(
            pair[0]["role"], pair[1]["role"],
            "a role repeats, which providers reject: {messages:#?}"
        );
    }
    let last = messages.last().unwrap();
    assert_eq!(last["role"], "user");
    let blocks = last["content"].as_array().expect("blocks");
    assert_eq!(blocks.len(), 2, "{blocks:#?}");
    assert_eq!(blocks[0]["type"], "tool_result");
    assert_eq!(blocks[0]["tool_use_id"], "t1");
    assert_eq!(blocks[1]["type"], "text");
    assert_eq!(blocks[1]["text"], "next request");
}

/// The same on a model that thinks by default (#468): a held step that is
/// declined and then a new message. The declined step's thinking was produced
/// under the first turn's `system` and `tools`, and the new turn rebuilds
/// both, so it must not go back. What must be there is the declined call's
/// answer, so the history is one the provider accepts.
#[tokio::test]
async fn a_new_message_after_a_declined_step_replays_none_of_its_thinking() {
    let mut fx = plan_first(
        ScriptedExchange::of_steps([
            thinking_edit("t1", "SIG-DECLINED", "RED-DECLINED"),
            Step::say("Okay."),
        ])
        .answering_one_shots([say("general"), say("Sure.")])
        .replaying_thinking(),
    );

    let (first, events) = fx.turn("make it louder", |_, _| Answer::Reject).await;
    first.expect("a declined step is not an error");
    assert!(events.contains(&Ev::PlanRejected), "{events:#?}");
    assert!(fx.edits_run().is_empty(), "a declined edit ran");

    fx.agent.set_plan_first(false);
    let (second, events) = fx.approved_turn("next request").await;
    second.expect("second turn");
    assert_eq!(events.last(), Some(&Ev::Done));

    let requests = fx.model.requests();
    let main = requests.last().expect("the second turn's step");
    assert_eq!(main["stream"], true, "{main}");
    let messages = main["messages"].as_array().expect("messages");

    // None of the declined step's thinking, whatever its kind.
    let wire = serde_json::to_string(messages).unwrap();
    for banned in [
        "\"thinking\"",
        "redacted_thinking",
        "SIG-DECLINED",
        "RED-DECLINED",
    ] {
        assert!(!wire.contains(banned), "{banned} was replayed: {wire}");
    }

    // The history is well formed: roles alternate, the call is still there
    // with its answer ahead of the new message.
    for pair in messages.windows(2) {
        assert_ne!(pair[0]["role"], pair[1]["role"], "{messages:#?}");
    }
    let assistant = messages
        .iter()
        .find(|m| m["role"] == "assistant")
        .expect("the declined step's message is kept");
    let kinds: Vec<&str> = assistant["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|b| b["type"].as_str())
        .collect();
    assert_eq!(kinds, ["text", "tool_use"], "{assistant}");
    let last = messages.last().unwrap();
    let blocks = last["content"].as_array().expect("blocks");
    assert_eq!(blocks[0]["type"], "tool_result");
    assert_eq!(blocks[0]["tool_use_id"], "t1");
    assert_eq!(blocks[0]["is_error"], true);
    assert_eq!(blocks[1]["text"], "next request");
}

#[tokio::test]
async fn an_unanswered_step_times_out_and_runs_nothing() {
    let mut fx = plan_first(without_a_plan([edit("t1", 0), Step::say("Okay.")]));

    let (result, events) = fx.turn("make it louder", |_, _| Answer::Ignore).await;

    assert!(
        matches!(result, Err(ai::Error::PlanTimeout)),
        "an unanswered card ends the turn with a timeout: {result:?}"
    );
    assert!(fx.edits_run().is_empty(), "an unanswered edit ran");
    match cards(&events).as_slice() {
        [Ev::Plan { edits_run, .. }] => assert_eq!(*edits_run, 0),
        other => panic!("expected one card, got {other:?}"),
    }
    // The held call's badge is resolved as not run, and nothing follows
    // it: the turn neither finished nor was declined.
    assert_eq!(events.last(), Some(&Ev::NotRun("t1".into())), "{events:#?}");
    assert!(!events.contains(&Ev::Done), "{events:#?}");
    assert!(!events.contains(&Ev::PlanRejected), "{events:#?}");
    assert_eq!(
        fx.model.requests().len(),
        1,
        "no follow-up model call after a timeout"
    );

    // The model's tool_use is answered, so the conversation stays valid.
    let last = fx.agent.conversation().last().expect("a message");
    assert_eq!(last.role, Role::User);
    assert!(
        matches!(
            last.content.as_slice(),
            [ContentBlock::ToolResult { tool_use_id, content, is_error: Some(true) }]
                if tool_use_id == "t1"
                    && content.contains("did not answer the approval request")
        ),
        "{last:?}"
    );

    // The next turn builds on that: roles alternate, and the user's words
    // join the tool_result message instead of starting a second one.
    tokio::time::resume();
    fx.agent.set_plan_first(false);
    let (second, events) = fx.approved_turn("next request").await;
    second.expect("second turn");
    assert_eq!(events.last(), Some(&Ev::Done));

    let requests = fx.model.requests();
    let messages = requests[1]["messages"].as_array().expect("messages");
    for pair in messages.windows(2) {
        assert_ne!(
            pair[0]["role"], pair[1]["role"],
            "a role repeats, which providers reject: {messages:#?}"
        );
    }
    let blocks = messages.last().unwrap()["content"]
        .as_array()
        .expect("blocks");
    assert_eq!(blocks.len(), 2, "{blocks:#?}");
    assert_eq!(blocks[0]["type"], "tool_result");
    assert_eq!(blocks[0]["tool_use_id"], "t1");
    assert_eq!(blocks[1]["type"], "text");
    assert_eq!(blocks[1]["text"], "next request");
}

// ---------------------------------------------------------------------
// What is and is not held
// ---------------------------------------------------------------------

#[tokio::test]
async fn a_read_only_step_is_never_held() {
    let mut fx = plan_first(without_a_plan([peek("p1", 0), Step::say("Done.")]));

    let (result, events) = fx.approved_turn("what tempo is this?").await;
    result.expect("turn");

    assert!(cards(&events).is_empty(), "a read was held: {events:#?}");
    assert_eq!(fx.peeks_run(), 1);
    assert_eq!(events.last(), Some(&Ev::Done));
}

#[tokio::test]
async fn a_step_mixing_reads_and_edits_is_held_whole() {
    let mut fx = plan_first(without_a_plan([
        Step::calls(&[
            ("p1", "peek", &json!({ "track": 0 })),
            ("e1", "edit", &json!({ "track": 1 })),
        ]),
        Step::say("Done."),
    ]));

    let (result, events) = fx.approved_turn("check it and fix it").await;
    result.expect("turn");

    let cards = cards(&events);
    assert_eq!(cards.len(), 1, "{events:#?}");
    match cards[0] {
        Ev::Plan {
            steps,
            edits_run,
            peeks_run,
        } => {
            assert_eq!(
                *steps,
                vec![
                    json!({"step": 1, "tool": "peek", "description": "track: 0"}),
                    json!({"step": 2, "tool": "edit", "description": "track: 1"}),
                ]
            );
            assert_eq!((*edits_run, *peeks_run), (0, 0), "something ran first");
        }
        other => panic!("not a card: {other:?}"),
    }
    assert_eq!(fx.edits_run(), vec![json!({"track": 1})]);
    assert_eq!(fx.peeks_run(), 1);
}

#[tokio::test]
async fn only_the_first_edit_is_held() {
    let mut fx = plan_first(without_a_plan([
        edit("t1", 0),
        edit("t2", 1),
        Step::say("Done."),
    ]));

    let (result, events) = fx.approved_turn("do two things").await;
    result.expect("turn");

    assert_eq!(cards(&events).len(), 1, "{events:#?}");
    assert_eq!(
        fx.edits_run(),
        vec![json!({"track": 0}), json!({"track": 1})]
    );
}

// ---------------------------------------------------------------------
// Every way of getting no plan
// ---------------------------------------------------------------------

#[tokio::test]
async fn a_planning_fault_also_holds_the_first_edit() {
    let faults: [(OneShotError, &str); 2] = [
        (OneShotError::Status(503), "503"),
        (
            OneShotError::Body("this is not json".into()),
            "could not be read",
        ),
    ];
    for (fault, names) in faults {
        let mut fx = plan_first(
            ScriptedExchange::of_steps([edit("t1", 0), Step::say("Done.")])
                .answering_one_shots([say("general"), Err(fault.clone())]),
        );

        let (result, events) = fx.approved_turn("make it louder").await;
        result.unwrap_or_else(|e| panic!("{fault:?}: {e}"));

        let notice = position(&events, |e| matches!(e, Ev::Unavailable { .. }));
        match &events[notice] {
            Ev::Unavailable { reason, held } => {
                assert!(reason.contains(names), "{fault:?}: {reason}");
                assert!(*held, "{fault:?}: Plan first is on");
            }
            other => panic!("{other:?}"),
        }
        match cards(&events).as_slice() {
            [Ev::Plan { edits_run, .. }] => {
                assert_eq!(*edits_run, 0, "{fault:?}: ran before approval")
            }
            other => panic!("{fault:?}: expected one card, got {other:?}"),
        }
        assert_eq!(fx.edits_run(), vec![json!({"track": 0})], "{fault:?}");
    }
}

#[tokio::test]
async fn an_empty_plan_is_treated_as_no_plan() {
    let mut fx = plan_first(with_a_plan(
        "<plan>[]</plan>",
        [edit("t1", 0), Step::say("Done.")],
    ));

    let (result, events) = fx.approved_turn("make it louder").await;
    result.expect("turn");

    let notice = position(&events, |e| matches!(e, Ev::Unavailable { .. }));
    match &events[notice] {
        Ev::Unavailable { reason, held } => {
            assert!(reason.contains("no steps"), "{reason}");
            assert!(*held);
        }
        other => panic!("{other:?}"),
    }
    // One card, and it is the held edit rather than a zero-step plan.
    match cards(&events).as_slice() {
        [Ev::Plan {
            steps, edits_run, ..
        }] => {
            assert_eq!(steps.len(), 1);
            assert_eq!(*edits_run, 0);
        }
        other => panic!("expected one card, got {other:?}"),
    }
}

/// A plan is checked against the tools this turn may call (#482). `edit` is
/// registered, but the turn's whitelist leaves it out, so a plan that names
/// it is a plan for something that would be refused. It is no plan: the
/// notice, and the held first edit in its place.
#[tokio::test]
async fn a_plan_naming_a_tool_the_turn_may_not_call_is_no_plan() {
    let plan = r#"<plan>[{"step":1,"tool":"edit","description":"Edit track 0"}]</plan>"#;
    let mut fx = Fixture::with(
        with_a_plan(plan, [Step::say("I can only look at the session.")]),
        true,
        Some(vec!["peek".to_string()]),
    );

    let (result, events) = fx.approved_turn("make it louder").await;
    result.expect("turn");

    let notice = position(&events, |e| matches!(e, Ev::Unavailable { .. }));
    match &events[notice] {
        Ev::Unavailable { reason, held } => {
            assert!(reason.contains("no steps"), "{reason}");
            assert!(*held, "Plan first is on");
        }
        other => panic!("{other:?}"),
    }
    assert!(
        cards(&events).is_empty(),
        "a plan for a tool the turn cannot call was shown: {events:#?}"
    );
    assert!(fx.edits_run().is_empty());
}

/// Checking a plan must not change one that is right: the card gets the
/// model's steps as written, in order (#482).
#[tokio::test]
async fn a_valid_plan_reaches_the_card_unchanged() {
    let plan = r#"<plan>[{"step":1,"tool":"peek","description":"Look at track 0"},{"step":2,"tool":"edit","description":"Edit track 0"}]</plan>"#;
    let mut fx = plan_first(with_a_plan(plan, [edit("t1", 0), Step::say("Done.")]));

    let (result, events) = fx.approved_turn("make it louder").await;
    result.expect("turn");

    match cards(&events).as_slice() {
        [Ev::Plan { steps, .. }] => assert_eq!(
            *steps,
            vec![
                json!({"step":1,"tool":"peek","description":"Look at track 0"}),
                json!({"step":2,"tool":"edit","description":"Edit track 0"}),
            ]
        ),
        other => panic!("expected one card, got {other:?}"),
    }
}

#[tokio::test]
async fn mashup_without_plan_first_keeps_the_notice_only() {
    let mut fx = Fixture::new(
        ScriptedExchange::of_steps([edit("t1", 0), Step::say("Done.")])
            .answering_one_shots([say("mashup"), say("Sure.")]),
    );

    let (result, events) = fx.approved_turn("mash these two up").await;
    result.expect("turn");

    assert!(
        events
            .iter()
            .any(|e| matches!(e, Ev::Unavailable { held: false, .. })),
        "{events:#?}"
    );
    assert!(cards(&events).is_empty(), "no gate without Plan first");
    assert_eq!(fx.edits_run(), vec![json!({"track": 0})]);
    assert_eq!(events.last(), Some(&Ev::Done));
}

/// #494: with Plan first off, only a request the classifier calls a mashup
/// is planned, and a plan is held at a card. The classifier answered a plain
/// question with "general" and then a sentence naming the other labels, and
/// the old `contains` parse read that as a mashup.
#[tokio::test]
async fn a_question_whose_classifier_answer_names_the_labels_is_not_planned() {
    let mut fx = Fixture::new(
        ScriptedExchange::of_steps([Step::say("Trims, fades, EQ and tempo changes.")])
            .answering_one_shots([say(
                "general\n\nThe user asks about mashup, mix and voice edits.",
            )]),
    );

    let (result, events) = fx
        .approved_turn(
            "In one sentence, what kinds of edits can you make for me? Don't change anything.",
        )
        .await;
    result.expect("turn");

    assert!(cards(&events).is_empty(), "a question opened a gate");
    assert!(
        !events.iter().any(|e| matches!(e, Ev::Unavailable { .. })),
        "a plan was asked for: {events:#?}"
    );
    assert_eq!(events.last(), Some(&Ev::Done));
    // The classifier, then the answer. A plan request would be a second
    // one-shot call.
    assert_eq!(fx.model.one_shot_requests().len(), 1);
    assert_eq!(fx.model.requests().len(), 1);
}

// ---------------------------------------------------------------------
// Revising the held step
// ---------------------------------------------------------------------

#[tokio::test]
async fn a_revised_step_runs_nothing_and_is_held_again() {
    let revision =
        "I've updated the plan. Please follow these revised steps instead:\n1. edit — track: 1";
    let mut fx = plan_first(without_a_plan([
        edit("t1", 0),
        edit("t2", 1),
        Step::say("Done."),
    ]));

    let (result, events) = fx
        .turn("make it louder", |n, _| match n {
            0 => Answer::Revise(revision.to_string()),
            _ => Answer::Approve,
        })
        .await;
    result.expect("turn");

    let shown = cards(&events);
    assert_eq!(shown.len(), 2, "{events:#?}");
    for card in &shown {
        match card {
            Ev::Plan { edits_run, .. } => {
                assert_eq!(*edits_run, 0, "an edit ran before its card was approved")
            }
            other => panic!("{other:?}"),
        }
    }
    assert!(
        matches!(
            shown[1],
            Ev::Plan { steps, .. }
                if *steps == vec![json!({"step": 1, "tool": "edit", "description": "track: 1"})]
        ),
        "the second card shows the model's new proposal: {:?}",
        shown[1]
    );
    // The first card's call was resolved, not left "running".
    let first_card = position(&events, |e| matches!(e, Ev::Plan { .. }));
    let resolved = position(&events, |e| *e == Ev::NotRun("t1".into()));
    assert!(first_card < resolved, "{events:#?}");

    // Only what the user approved as shown ran.
    assert_eq!(fx.edits_run(), vec![json!({"track": 1})]);
    assert_eq!(events.last(), Some(&Ev::Done));

    // The model was told, and given the user's words, in one message.
    let requests = fx.model.requests();
    let after_revision = &requests[1]["messages"];
    let answer = after_revision
        .as_array()
        .and_then(|m| m.last())
        .expect("a last message");
    assert_eq!(answer["role"], "user");
    let blocks = answer["content"].as_array().expect("blocks");
    assert_eq!(blocks[0]["type"], "tool_result");
    assert_eq!(blocks[0]["tool_use_id"], "t1");
    assert!(
        blocks[0]["content"]
            .as_str()
            .unwrap()
            .contains("Not run: the user changed this step"),
        "{blocks:#?}"
    );
    assert_eq!(blocks[1]["type"], "text");
    assert_eq!(blocks[1]["text"], revision);
}

// ---------------------------------------------------------------------
// Calls that would be refused are not held
// ---------------------------------------------------------------------

#[tokio::test]
async fn a_call_that_would_be_refused_is_not_held() {
    // (a) A tool turned off for the turn, named anyway.
    let mut fx = Fixture::with(
        without_a_plan([edit("t1", 0), Step::say("Okay.")]),
        true,
        Some(vec!["peek".to_string()]),
    );
    let (result, events) = fx.approved_turn("make it louder").await;
    result.expect("turn");
    assert!(cards(&events).is_empty(), "{events:#?}");
    assert!(fx.edits_run().is_empty(), "a turned-off tool ran");
    let requests = fx.model.requests();
    assert!(
        requests[1].to_string().contains("turned off"),
        "the model was not told the tool is off"
    );

    // (b) Arguments that fail the tool's schema.
    let mut fx = plan_first(without_a_plan([
        Step::call("t1", "edit", &json!({ "track": "zero" })),
        Step::say("Okay."),
    ]));
    let (result, events) = fx.approved_turn("make it louder").await;
    result.expect("turn");
    assert!(cards(&events).is_empty(), "{events:#?}");
    assert!(fx.edits_run().is_empty());
}

// ---------------------------------------------------------------------
// A leftover answer cannot answer a new card
// ---------------------------------------------------------------------

#[tokio::test]
async fn a_stale_rejection_flag_cannot_decline_a_new_gate() {
    let mut fx = plan_first(without_a_plan([edit("t1", 0), Step::say("Done.")]));
    // A rejection that came when no card was open, from a stray click. It
    // is dropped: there is no question for it to answer.
    assert!(!fx.gate.answer(GateAnswer::Reject));

    let (result, events) = fx.approved_turn("make it louder").await;
    result.expect("turn");

    assert!(!events.contains(&Ev::PlanRejected), "{events:#?}");
    assert_eq!(fx.edits_run(), vec![json!({"track": 0})]);
    assert_eq!(events.last(), Some(&Ev::Done));
}
