//! The history a turn leaves, and the thinking it replays, against a
//! scripted model (ADR 0007).
//!
//! The policy halves of `no_orphan_tool_use.rs` (#486: a turn that ends in an
//! error never leaves a `tool_use` unanswered) and `prior_turn_thinking.rs`
//! (#468: thinking goes back only under the prefix that signed it).
//!
//! `no_orphan_tool_use.rs` puts a strict provider in front of the agent that
//! answers 400 to a history with an unanswered call. Here that rule is a
//! check over every request the scripted model was sent, in Anthropic's
//! terms, which is the shape the scripted model records. What stays over HTTP
//! is the other wire format (chat completions' `tool_calls` and `role: tool`
//! messages) and the classifier of a model that thinks by default.

mod common;

use std::collections::BTreeSet;

use ai::anthropic::{ContentBlock, Message, Role};
use ai::exchange::{ScriptedExchange, Step, StepBlock};
use ai::SessionContext;
use common::scripted::{assert_every_badge_resolves, Ev, Fixture};
use serde_json::{json, Value};

// ---------------------------------------------------------------------
// The provider's rule for a history with tool calls
// ---------------------------------------------------------------------

/// The ids of `message`'s content blocks of `kind`, read from `key`.
fn block_ids(message: &Value, kind: &str, key: &str) -> Vec<String> {
    message["content"]
        .as_array()
        .map(|blocks| {
            blocks
                .iter()
                .filter(|b| b["type"] == kind)
                .filter_map(|b| b[key].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// What `request` gets wrong about tool calls and their answers, by the rules
/// of Anthropic's API. Empty when the history is one it would accept.
fn unanswered_calls(request: &Value) -> Vec<String> {
    let messages = request["messages"].as_array().cloned().unwrap_or_default();
    let mut found = Vec::new();
    for (i, message) in messages.iter().enumerate() {
        let used = block_ids(message, "tool_use", "id");
        if message["role"] == "assistant" && !used.is_empty() {
            // Every call is answered in the very next message, which is the
            // user's.
            let answered = messages
                .get(i + 1)
                .filter(|next| next["role"] == "user")
                .map(|next| block_ids(next, "tool_result", "tool_use_id"))
                .unwrap_or_default();
            found.extend(used.into_iter().filter(|id| !answered.contains(id)));
        }
        // And the other way round: an answer needs its call just before it,
        // and comes ahead of any text in its message.
        let answers = block_ids(message, "tool_result", "tool_use_id");
        if message["role"] == "user" && !answers.is_empty() {
            let called = i
                .checked_sub(1)
                .map(|p| block_ids(&messages[p], "tool_use", "id"))
                .unwrap_or_default();
            found.extend(
                answers
                    .into_iter()
                    .filter(|id| !called.contains(id))
                    .map(|id| format!("{id} (a tool_result with no tool_use)")),
            );
            let blocks = message["content"].as_array().unwrap();
            let first_text = blocks.iter().position(|b| b["type"] == "text");
            let last_result = blocks.iter().rposition(|b| b["type"] == "tool_result");
            if let (Some(text), Some(result)) = (first_text, last_result) {
                if text < result {
                    found.push("text ahead of a tool_result".to_string());
                }
            }
        }
    }
    found
}

/// Every request the model was sent is one the provider accepts.
fn assert_every_request_is_accepted(fx: &Fixture) {
    for (i, request) in fx.model.requests().iter().enumerate() {
        assert_eq!(
            unanswered_calls(request),
            Vec::<String>::new(),
            "the provider would refuse request {i}: {}",
            request["messages"]
        );
    }
}

/// How `request` answers the call `id`: its text, and whether it is an error.
fn answer_to(request: &Value, id: &str) -> Option<(String, bool)> {
    request["messages"]
        .as_array()?
        .iter()
        .filter_map(|m| m["content"].as_array())
        .flatten()
        .find(|b| b["type"] == "tool_result" && b["tool_use_id"] == id)
        .map(|b| {
            (
                b["content"].as_str().unwrap_or_default().to_string(),
                b["is_error"] == true,
            )
        })
}

/// The text of the last user message in `request`.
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

/// The `tool_result` blocks of the last stored message, in order.
fn last_results(history: &[Message]) -> Vec<(&str, &str, Option<bool>)> {
    let last = history.last().expect("a message");
    assert_eq!(last.role, Role::User);
    last.content
        .iter()
        .filter_map(|b| match b {
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => Some((tool_use_id.as_str(), content.as_str(), *is_error)),
            _ => None,
        })
        .collect()
}

// ---------------------------------------------------------------------
// Steps
// ---------------------------------------------------------------------

/// Valid JSON that is cut off, as a stream that stops mid-argument is.
const TRUNCATED: &str = r#"{"track":"#;
/// Valid JSON that fails the schema: the required `track` is missing.
const INCOMPLETE: &str = "{}";
/// Arguments that pass.
const FINE: &str = r#"{"track":0}"#;

fn tool_use(id: &str, name: &str, args_json: &str) -> StepBlock {
    StepBlock::ToolUse {
        extra_content: None,
        id: id.into(),
        name: name.into(),
        args_json: args_json.into(),
    }
}

/// A step that makes the given `(id, name, arguments as JSON text)` calls,
/// whose arguments may not parse.
fn raw_calls(calls: &[(&str, &str, &str)]) -> Step {
    Step {
        blocks: calls
            .iter()
            .map(|(id, name, args)| tool_use(id, name, args))
            .collect(),
        stop_reason: Some("tool_use".into()),
        text: String::new(),
    }
}

/// A step on a model that thinks by default, ending in one call: a thinking
/// block signed `signature`, a redacted one carrying `redacted`, a sentence,
/// the call.
fn thinking_call(signature: &str, redacted: &str, call: (&str, &str, &str)) -> Step {
    Step {
        blocks: vec![
            StepBlock::Thinking {
                thinking: "Reasoning before the call.".into(),
                signature: signature.into(),
            },
            StepBlock::RedactedThinking(redacted.into()),
            StepBlock::Text("Working on it.".into()),
            tool_use(call.0, call.1, call.2),
        ],
        stop_reason: Some("tool_use".into()),
        text: "Working on it.".into(),
    }
}

/// A step on a model that thinks by default, ending the turn.
fn thinking_say(signature: &str, text: &str) -> Step {
    Step {
        blocks: vec![
            StepBlock::Thinking {
                thinking: "Reasoning before the answer.".into(),
                signature: signature.into(),
            },
            StepBlock::Text(text.into()),
        ],
        stop_reason: Some("end_turn".into()),
        text: text.into(),
    }
}

// ---------------------------------------------------------------------
// A turn that ends in an error leaves no call unanswered (#486)
// ---------------------------------------------------------------------

impl Fixture {
    /// The turn that follows the failed one succeeds, says what the script
    /// has, and the request it made is one the provider accepts and still
    /// carries the user's words. `before` is how many model requests the
    /// failed turn made.
    async fn the_next_message_works(&mut self, before: usize, answer: &str) {
        let (result, events) = self.approved_turn("ok, carry on").await;
        let result = result
            .unwrap_or_else(|e| panic!("the next message was refused, so the chat is stuck: {e}"));
        assert_eq!(result.text, answer);
        assert_eq!(events.last(), Some(&Ev::Done), "{events:#?}");

        let requests = self.model.requests();
        assert_eq!(
            requests.len(),
            before + 1,
            "the next turn is one model step"
        );
        let step = requests.last().unwrap();
        assert_eq!(step["stream"], true, "{step}");
        assert_eq!(last_user_text(step), "ok, carry on");
        assert_every_request_is_accepted(self);
    }
}

/// The model sends arguments that are not JSON, is told, and does it again.
#[tokio::test]
async fn two_malformed_calls() {
    let mut fx = Fixture::new(ScriptedExchange::of_steps([
        raw_calls(&[("bad1", "edit", TRUNCATED)]),
        raw_calls(&[("bad2", "edit", TRUNCATED)]),
        Step::say("Sorry about that. What next?"),
    ]));

    let (result, events) = fx.approved_turn("tidy the vocals").await;

    // The turn still ends in the error it always did.
    match result {
        Err(ai::Error::ToolValidation(message)) => {
            assert!(message.contains("malformed twice"), "{message}")
        }
        other => panic!("expected the validation error, got {other:?}"),
    }
    assert!(fx.edits_run().is_empty(), "a call with no arguments ran");

    // What the issue is about: the user's next message is accepted.
    let failed = fx.agent.conversation().to_vec();
    fx.the_next_message_works(2, "Sorry about that. What next?")
        .await;

    // The history the failed turn left is one a provider takes: the second
    // call has its answer, as an error that says why, and its badge is
    // resolved.
    common::assert_history_is_valid(&failed, true);
    assert_eq!(
        last_results(&failed)
            .iter()
            .map(|(id, _, err)| (*id, *err))
            .collect::<Vec<_>>(),
        vec![("bad2", Some(true))]
    );
    assert_every_badge_resolves(&events);
    assert!(!events.contains(&Ev::Done), "{events:#?}");

    // What the model reads for that second call: an error that names the
    // failure and says the turn was stopped.
    let requests = fx.model.requests();
    let (said, is_error) = answer_to(requests.last().unwrap(), "bad2")
        .expect("the second call is answered in the request that follows");
    assert!(is_error, "{said}");
    assert!(said.contains("not valid JSON"), "{said}");
    assert!(said.contains("stopped"), "{said}");
}

/// The model sends arguments that parse and fail the tool's schema, is told,
/// and does it again.
#[tokio::test]
async fn two_invalid_calls() {
    let mut fx = Fixture::new(ScriptedExchange::of_steps([
        raw_calls(&[("bad1", "edit", INCOMPLETE)]),
        raw_calls(&[("bad2", "edit", INCOMPLETE)]),
        Step::say("Sorry about that. What next?"),
    ]));

    let (result, events) = fx.approved_turn("tidy the vocals").await;

    match result {
        Err(ai::Error::ToolValidation(message)) => {
            assert!(message.contains("failed validation twice"), "{message}")
        }
        other => panic!("expected the validation error, got {other:?}"),
    }
    assert!(fx.edits_run().is_empty(), "an invalid call ran");

    let failed = fx.agent.conversation().to_vec();
    fx.the_next_message_works(2, "Sorry about that. What next?")
        .await;

    common::assert_history_is_valid(&failed, true);
    assert_eq!(
        last_results(&failed)
            .iter()
            .map(|(id, _, err)| (*id, *err))
            .collect::<Vec<_>>(),
        vec![("bad2", Some(true))]
    );
    assert_every_badge_resolves(&events);
    assert!(!events.contains(&Ev::Done), "{events:#?}");

    // The answer carries the validator's own words, as it did for the first
    // failure, so the model can see what was wrong.
    let requests = fx.model.requests();
    let (first, _) = answer_to(&requests[1], "bad1").expect("answered");
    let (second, is_error) = answer_to(requests.last().unwrap(), "bad2")
        .expect("the second call is answered in the request that follows");
    assert!(is_error, "{second}");
    assert!(
        second.contains(&first),
        "{second:?} does not carry {first:?}"
    );
    assert!(second.contains("stopped"), "{second}");
}

/// Unknown tools must be answered too, including after a completed edit and
/// before calls that the validation limit prevents from ever running.
#[tokio::test]
async fn unknown_tools_leave_the_next_turn_usable() {
    let mut fx = Fixture::new(ScriptedExchange::of_steps([
        raw_calls(&[
            ("fine", "edit", FINE),
            ("unknown1", "not_a_tool", "{}"),
            ("unknown2", "not_a_tool", "{}"),
            ("unreached", "edit", r#"{"track":3}"#),
        ]),
        Step::say("Ready again."),
    ]));
    let (result, events) = fx.approved_turn("tidy the vocals").await;
    assert!(
        matches!(result, Err(ai::Error::ToolValidation(_))),
        "{result:?}"
    );
    assert_eq!(fx.edits_run(), vec![json!({"track": 0})]);
    common::assert_history_is_valid(fx.agent.conversation(), true);
    let results = last_results(fx.agent.conversation());
    assert_eq!(
        results
            .iter()
            .map(|(id, _, error)| (*id, *error))
            .collect::<Vec<_>>(),
        [
            ("fine", None),
            ("unknown1", Some(true)),
            ("unknown2", Some(true)),
            ("unreached", Some(true))
        ]
    );
    assert!(results[0].1.contains("true"));
    assert!(results[1].1.contains("not_a_tool"));
    assert!(results[2].1.contains("not_a_tool") && results[2].1.contains("stopped"));
    assert!(results[3].1.starts_with("Not run"));
    assert_every_badge_resolves(&events);
    fx.the_next_message_works(1, "Ready again.").await;
}

// ---------------------------------------------------------------------
// Giving up in the middle of a step
// ---------------------------------------------------------------------

/// One step of four calls. The first is fine and runs. The second and third
/// both fail, which is the second failure in a row and ends the turn on the
/// third. The fourth is never reached.
///
/// Every call in the stored assistant message needs an answer, and each gets
/// the true one: the first its real result (it ran, and its edit is in the
/// session), the failures their errors, the fourth "not run".
async fn a_step_cut_short(second: &str, third: &str, expected: &str) {
    let mut fx = Fixture::new(ScriptedExchange::of_steps([
        raw_calls(&[
            ("fine", "edit", FINE),
            ("bad1", "edit", second),
            ("bad2", "edit", third),
            ("unreached", "edit", r#"{"track":3}"#),
        ]),
        Step::say("Sorry about that. What next?"),
    ]));

    let (result, events) = fx.approved_turn("tidy the vocals").await;

    match result {
        Err(ai::Error::ToolValidation(message)) => {
            assert!(message.contains(expected), "{message}")
        }
        other => panic!("expected the validation error, got {other:?}"),
    }

    // The fourth call did not run; the first did, once.
    assert_eq!(fx.edits_run(), vec![json!({"track": 0})]);

    let failed = fx.agent.conversation().to_vec();
    fx.the_next_message_works(1, "Sorry about that. What next?")
        .await;

    // Four calls, four badges, each resolved once and as what happened.
    assert_every_badge_resolves(&events);
    assert_eq!(
        events
            .iter()
            .filter(|e| !matches!(e, Ev::ToolStart(_) | Ev::Text(_)))
            .collect::<Vec<_>>(),
        vec![
            &Ev::ToolEnd("fine".into(), true),
            &Ev::ToolEnd("bad1".into(), false),
            &Ev::ToolEnd("bad2".into(), false),
            &Ev::NotRun("unreached".into()),
        ]
    );

    // All four are answered, in the order they were called, in one message.
    common::assert_history_is_valid(&failed, true);
    let results = last_results(&failed);
    assert_eq!(
        results.iter().map(|(id, _, _)| *id).collect::<Vec<_>>(),
        vec!["fine", "bad1", "bad2", "unreached"]
    );
    assert_eq!(results[0].2, None, "the call that ran is not an error");
    assert!(results[0].1.contains("true"), "{:?}", results[0]);
    assert_eq!(results[1].2, Some(true));
    assert_eq!(results[2].2, Some(true));
    assert!(results[2].1.contains("stopped"), "{:?}", results[2]);
    assert_eq!(results[3].2, Some(true));
    assert!(results[3].1.starts_with("Not run"), "{:?}", results[3]);

    // And in the next request, the model reads the same four answers.
    let requests = fx.model.requests();
    let sent = requests.last().unwrap();
    for (id, error, starts) in [
        ("fine", false, ""),
        ("bad1", true, ""),
        ("bad2", true, ""),
        ("unreached", true, "Not run"),
    ] {
        let (said, is_error) = answer_to(sent, id).unwrap_or_else(|| panic!("{id}"));
        assert_eq!(is_error, error, "{id}: {said}");
        assert!(said.starts_with(starts), "{id}: {said}");
    }
}

#[tokio::test]
async fn a_step_cut_short_by_a_malformed_call() {
    // Unparseable, then invalid: the turn ends in the schema check.
    a_step_cut_short(TRUNCATED, INCOMPLETE, "failed validation twice").await
}

#[tokio::test]
async fn a_step_cut_short_by_an_invalid_call() {
    // Invalid, then unparseable: the turn ends in the JSON parse.
    a_step_cut_short(INCOMPLETE, TRUNCATED, "malformed twice").await
}

// ---------------------------------------------------------------------
// A model that thinks by default (#484)
// ---------------------------------------------------------------------

/// Anthropic's 5.x models think by default and sign each thinking block with
/// the prefix that produced it. Closing the failed step must not disturb
/// that: the history stays append-only within the turn, so the thinking of
/// the step that failed is still on it, unmodified, and goes away at the
/// start of the next turn with no message left empty.
#[tokio::test]
async fn thinking_models_keep_a_valid_history_through_a_failed_turn() {
    let mut fx = Fixture::new(
        ScriptedExchange::of_steps([
            thinking_call("sig-1", "redacted-1", ("bad1", "edit", TRUNCATED)),
            thinking_call("sig-2", "redacted-2", ("bad2", "edit", TRUNCATED)),
            Step::say("Sorry about that. What next?"),
        ])
        .replaying_thinking(),
    );

    let (result, _) = fx.approved_turn("tidy the vocals").await;
    assert!(
        matches!(result, Err(ai::Error::ToolValidation(_))),
        "{result:?}"
    );

    // A copy of what the failed turn left, taken before the next turn strips
    // its thinking.
    let failed = fx.agent.conversation().to_vec();
    fx.the_next_message_works(2, "Sorry about that. What next?")
        .await;

    // Appended to, never rewritten: both steps keep their signed thinking,
    // and the history is whole (five messages, none empty, every call
    // answered).
    let signatures: Vec<&str> = failed
        .iter()
        .flat_map(|m| m.content.iter())
        .filter_map(|b| match b {
            ContentBlock::Thinking { signature, .. } => Some(signature.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(signatures, vec!["sig-1", "sig-2"]);
    common::assert_history_is_valid(&failed, true);
    assert_eq!(failed.len(), 5, "{failed:#?}");

    // In the turn, the second step replayed the first's thinking as it was
    // streamed (the prefix is fixed inside a turn).
    let requests = fx.model.requests();
    assert_eq!(
        requests[1]["messages"][1]["content"][0]["signature"], "sig-1",
        "{}",
        requests[1]["messages"]
    );

    // The next turn starts by stripping thinking, and what is left is whole:
    // nothing empty, every call still answered.
    let sent = requests.last().unwrap();
    let everything = sent["messages"].to_string();
    assert!(
        !everything.contains("thinking"),
        "thinking was replayed under a new prefix: {everything}"
    );
    for (i, message) in sent["messages"].as_array().unwrap().iter().enumerate() {
        assert!(
            message["content"].as_array().is_some_and(|c| !c.is_empty()),
            "message {i} is empty: {message}"
        );
    }
    let kinds: BTreeSet<String> = sent["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["content"].as_array().unwrap())
        .map(|b| b["type"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        kinds,
        BTreeSet::from(["text", "tool_result", "tool_use"].map(String::from))
    );
}

// ---------------------------------------------------------------------
// Thinking and the prefix it was produced under (#468)
// ---------------------------------------------------------------------

/// Two turns, each: a step that thinks and calls `edit`, a step that thinks
/// and answers. Every block is signed with a name that says which step made
/// it, so a replayed block can be traced.
fn two_turns() -> ScriptedExchange {
    ScriptedExchange::of_steps([
        thinking_call(
            "SIG-T1-A",
            "RED-T1-A",
            ("toolu_1", "edit", r#"{"track":1}"#),
        ),
        thinking_say("SIG-T1-B", "Track 1 is fine."),
        thinking_call(
            "SIG-T2-A",
            "RED-T2-A",
            ("toolu_2", "edit", r#"{"track":2}"#),
        ),
        thinking_say("SIG-T2-B", "Track 2 is fine."),
    ])
    .replaying_thinking()
}

fn context_at(head: &str) -> SessionContext {
    SessionContext {
        head: Some(head.to_string()),
        ..SessionContext::default()
    }
}

/// `role:type,type` for every message, so a conversation's shape reads as
/// one comparable value.
fn shape(messages: &Value) -> Vec<String> {
    messages
        .as_array()
        .expect("messages")
        .iter()
        .map(|m| {
            let types: Vec<&str> = m["content"]
                .as_array()
                .expect("content array")
                .iter()
                .map(|b| b["type"].as_str().expect("typed block"))
                .collect();
            format!("{}:{}", m["role"].as_str().expect("role"), types.join(","))
        })
        .collect()
}

fn has_thinking(messages: &Value) -> bool {
    messages
        .as_array()
        .expect("messages")
        .iter()
        .flat_map(|m| m["content"].as_array().expect("content array").iter())
        .any(|b| b["type"] == "thinking" || b["type"] == "redacted_thinking")
}

/// The pair of requests the whole fix is about. `system` changes between
/// turns (the head moved), and turn 2's first request must carry none of
/// turn 1's thinking.
#[tokio::test]
async fn a_new_turn_replays_no_thinking_when_the_system_prompt_changed() {
    let mut fx = Fixture::new(two_turns());

    fx.agent
        .turn_with_context("read track 1".into(), Some(&context_at("aaaa")), |_| {})
        .await
        .expect("turn 1");
    fx.agent
        .turn_with_context("read track 2".into(), Some(&context_at("bbbb")), |_| {})
        .await
        .expect("turn 2");

    let r = fx.model.requests();
    // Two steps, two steps.
    assert_eq!(r.len(), 4, "{r:#?}");
    let (t1_step1, t1_step2) = (&r[0], &r[1]);
    let (t2_step1, t2_step2) = (&r[2], &r[3]);

    // The premise: the session context is in `system`, and it moved.
    assert_ne!(
        t1_step1["system"], t2_step1["system"],
        "turn 2 was meant to send a different system prompt"
    );

    // Inside turn 1 nothing is rebuilt, which is what makes replaying a
    // step's thinking with its tool result valid.
    assert_eq!(t1_step1["system"], t1_step2["system"]);
    assert_eq!(t1_step1["tools"], t1_step2["tools"]);
    // ...and it is replayed there, first, exactly as received.
    assert_eq!(
        shape(&t1_step2["messages"]),
        [
            "user:text",
            "assistant:thinking,redacted_thinking,text,tool_use",
            "user:tool_result"
        ]
    );
    let replayed = &t1_step2["messages"][1]["content"];
    assert_eq!(replayed[0]["signature"], "SIG-T1-A");
    assert_eq!(replayed[1]["data"], "RED-T1-A");

    // Turn 2 starts: none of turn 1's thinking, in any message.
    assert!(
        !has_thinking(&t2_step1["messages"]),
        "an earlier turn's thinking was replayed under a new system prompt: {}",
        t2_step1["messages"]
    );
    // Everything else survived, in order, with the call and its result still
    // paired.
    assert_eq!(
        shape(&t2_step1["messages"]),
        [
            "user:text",
            "assistant:text,tool_use",
            "user:tool_result",
            "assistant:text",
            "user:text"
        ]
    );
    let messages = &t2_step1["messages"];
    assert_eq!(messages[0]["content"][0]["text"], "read track 1");
    assert_eq!(messages[1]["content"][0]["text"], "Working on it.");
    assert_eq!(messages[1]["content"][1]["id"], "toolu_1");
    assert_eq!(messages[1]["content"][1]["input"], json!({ "track": 1 }));
    assert_eq!(messages[2]["content"][0]["tool_use_id"], "toolu_1");
    assert_eq!(messages[3]["content"][0]["text"], "Track 1 is fine.");
    assert_eq!(messages[4]["content"][0]["text"], "read track 2");

    // Turn 2's own thinking is replayed within turn 2, first, and only that:
    // the earlier turn's is still gone.
    assert_eq!(t2_step1["system"], t2_step2["system"]);
    assert_eq!(t2_step1["tools"], t2_step2["tools"]);
    assert_eq!(
        shape(&t2_step2["messages"]),
        [
            "user:text",
            "assistant:text,tool_use",
            "user:tool_result",
            "assistant:text",
            "user:text",
            "assistant:thinking,redacted_thinking,text,tool_use",
            "user:tool_result"
        ]
    );
    let own = &t2_step2["messages"][5]["content"];
    assert_eq!(own[0]["signature"], "SIG-T2-A");
    assert_eq!(own[1]["data"], "RED-T2-A");

    // Every message sent had something in it: stripping left none empty.
    for body in &r {
        for m in body["messages"].as_array().unwrap() {
            assert!(!m["content"].as_array().unwrap().is_empty(), "{body}");
        }
    }

    // The history after turn 2 holds turn 2's thinking and not turn 1's.
    let history = fx.agent.conversation();
    let thinking_signatures: Vec<&str> = history
        .iter()
        .flat_map(|m| m.content.iter())
        .filter_map(|b| match b {
            ContentBlock::Thinking { signature, .. } => Some(signature.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(thinking_signatures, ["SIG-T2-A", "SIG-T2-B"]);
    assert_eq!(
        history.last().expect("a last message").role,
        Role::Assistant
    );
}

/// The other half of the prefix: a different tool set, with the very same
/// system prompt, is just as much a new prefix.
#[tokio::test]
async fn a_new_turn_replays_no_thinking_when_only_the_tools_changed() {
    let mut fx = Fixture::new(two_turns());
    let ctx = context_at("aaaa");

    fx.agent
        .turn_with_context("read track 1".into(), Some(&ctx), |_| {})
        .await
        .expect("turn 1");
    // The per-turn disabled-tools list does exactly this.
    fx.agent.swap_tool_whitelist(Some(vec!["edit".to_string()]));
    fx.agent
        .turn_with_context("read track 2".into(), Some(&ctx), |_| {})
        .await
        .expect("turn 2");

    let r = fx.model.requests();
    assert_eq!(r.len(), 4, "{r:#?}");
    let (t1_step1, t2_step1) = (&r[0], &r[2]);

    assert_eq!(
        t1_step1["system"], t2_step1["system"],
        "the premise is that only the tools differ"
    );
    assert_ne!(t1_step1["tools"], t2_step1["tools"]);
    assert!(
        !has_thinking(&t2_step1["messages"]),
        "thinking was replayed under a different tool set: {}",
        t2_step1["messages"]
    );
    assert_eq!(
        shape(&t2_step1["messages"]),
        [
            "user:text",
            "assistant:text,tool_use",
            "user:tool_result",
            "assistant:text",
            "user:text"
        ]
    );
}
