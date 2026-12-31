//! Gemini's thought signatures on the chat-completions wire (#1450).
//!
//! Gemini 3 and later put an opaque `extra_content.google.thought_signature`
//! on every tool call and answer 400 "Function call is missing a
//! thought_signature" when the next request of the same turn replays the
//! call without it. Google checks only the current turn's calls
//! (https://ai.google.dev/gemini-api/docs/thought-signatures, "Signatures
//! for OpenAI compatibility").

mod common;

use std::sync::Arc;

use ai::anthropic::{ContentBlockDelta, ContentBlockStart, StreamEvent};
use ai::provider::GeminiProvider;
use ai::{stream_codec_for, LlmConfig};
use common::{chat_reply_json, chat_sse_text, ok, Edit};
use serde_json::{json, Value};
use tools::ToolDispatcher;

fn extra(sig: &str) -> Value {
    json!({ "google": { "thought_signature": sig } })
}

fn chunk(delta: Value, finish: Value) -> String {
    let c = json!({
        "id": "chatcmpl-g",
        "object": "chat.completion.chunk",
        "choices": [{ "index": 0, "delta": delta, "finish_reason": finish }]
    });
    format!("data: {c}\n\n")
}

/// One step calling `edit`, its signature on the first chunk the way Gemini
/// sends it.
fn signed_call(id: &str, sig: &str) -> String {
    let mut out = chunk(
        json!({ "role": "assistant", "tool_calls": [{
            "index": 0, "id": id, "type": "function",
            "function": { "name": "edit", "arguments": "{\"track\":" },
            "extra_content": extra(sig),
        }] }),
        Value::Null,
    );
    out.push_str(&chunk(
        json!({ "tool_calls": [{ "index": 0, "function": { "arguments": "0}" } }] }),
        Value::Null,
    ));
    out.push_str(&chunk(json!({}), json!("tool_calls")));
    out.push_str("data: [DONE]\n\n");
    out
}

fn assistant_calls(body: &Value) -> Vec<Value> {
    body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "assistant")
        .flat_map(|m| m["tool_calls"].as_array().cloned().unwrap_or_default())
        .collect()
}

#[tokio::test]
async fn a_signed_call_goes_back_with_its_signature_within_the_turn_only() {
    let server = common::serve(
        "/chat/completions",
        vec![
            ok(chat_reply_json("general")),
            ok(signed_call("call_1", "SIG-A")),
            ok(chat_sse_text("Done.")),
            ok(chat_reply_json("general")),
            ok(chat_sse_text("Hello again.")),
        ],
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let mut dispatcher = ToolDispatcher::new();
    dispatcher.register(Box::new(Edit {
        log: Arc::default(),
    }));
    let mut agent = common::agent_over(
        LlmConfig::new(Arc::new(GeminiProvider), "k").with_base_url(server.uri()),
        dispatcher,
        common::store_in(dir.path()),
        ai::PlanGate::new(),
    );
    agent
        .turn("turn track 0 down".into(), |_| {})
        .await
        .expect("turn 1");
    agent.turn("thanks".into(), |_| {}).await.expect("turn 2");

    let bodies = common::request_bodies(&server).await;
    let steps: Vec<&Value> = bodies.iter().filter(|b| b.get("tools").is_some()).collect();
    assert_eq!(steps.len(), 3, "two steps in turn 1, one in turn 2");
    let replayed = assistant_calls(steps[1]);
    assert_eq!(replayed.len(), 1, "{}", steps[1]);
    assert_eq!(
        replayed[0]["extra_content"],
        extra("SIG-A"),
        "the signature was dropped"
    );
    // The next turn: Google no longer checks it, and it is not kept.
    let later = assistant_calls(steps[2]);
    assert_eq!(later.len(), 1);
    assert!(later[0].get("extra_content").is_none(), "{}", later[0]);
}

#[test]
fn parallel_calls_without_an_index_stay_two_calls() {
    let provider = GeminiProvider;
    let codec = stream_codec_for(&provider);
    let whole = |id: &str, sig: &str| {
        json!({
            "id": "c", "model": "gemini",
            "choices": [{ "index": 0, "delta": { "tool_calls": [{
                "id": id, "type": "function",
                "function": { "name": "edit", "arguments": "{\"track\":0}" },
                "extra_content": extra(sig),
            }] } }]
        })
        .to_string()
    };
    let mut events = Vec::new();
    for c in [
        whole("call_a", "A"),
        whole("call_b", "B"),
        json!({"id":"c","model":"gemini","choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}).to_string(),
    ] {
        events.extend(codec.parse_stream_chunk(&provider, &c).unwrap());
    }
    let starts: Vec<(u32, String)> = events
        .iter()
        .filter_map(|e| match e {
            StreamEvent::ContentBlockStart {
                index,
                content_block: ContentBlockStart::ToolUse { id, .. },
            } => Some((*index, id.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(starts.len(), 2, "{events:?}");
    assert_ne!(starts[0].0, starts[1].0);
    for (index, sig) in [(starts[0].0, "A"), (starts[1].0, "B")] {
        let args: String = events
            .iter()
            .filter_map(|e| match e {
                StreamEvent::ContentBlockDelta {
                    index: i,
                    delta: ContentBlockDelta::InputJsonDelta { partial_json },
                } if *i == index => Some(partial_json.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(args, "{\"track\":0}", "call {sig} got another's arguments");
        assert!(events.iter().any(|e| matches!(e,
            StreamEvent::ContentBlockDelta { index: i, delta: ContentBlockDelta::ExtraContent { extra_content } }
                if *i == index && *extra_content == extra(sig))));
    }
}
