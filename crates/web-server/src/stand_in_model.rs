//! A stand-in for the model, so the browser suite can drive a whole chat
//! turn against the real server with no provider and no network (ADR 0013
//! §9 row 7). Only a build with the `stand-in-model` feature has it, and
//! only `--stand-in-model` turns it on; the shipped server has neither.
//!
//! It does what the person's message says, one line at a time:
//!
//! * `/tool <name> <json args>` calls that tool, then reports what came back
//!   (`tool ok: …` or `tool refused: …`);
//! * `/sleep <ms>` waits that long, then says `slept`, so a test can send a
//!   second message while a turn is running;
//! * anything else is said back as `echo: …`.
//!
//! The classifier and the plan get no answer (a one-shot fails as a
//! provider that is down does), so a turn is classified `general` and Plan
//! first stays unavailable.

use std::sync::Arc;
use std::time::Duration;

use ai::anthropic::MessagesRequest;
use ai::exchange::{EventSink, ExchangeFuture, Exchanged, ModelExchange, Refusal, Step};
use ai::one_shot::{OneShotError, OneShotFuture, OneShotRequest};
use ai::provider::Adaptation;
use ai::{AgentEvent, Error};
use serde_json::Value;

/// Whether `--stand-in-model` turned it on for this process.
static ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Makes every workspace made from now on talk to the stand-in.
pub fn turn_on() {
    ON.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Points `ws`'s agents at the stand-in, if it is on.
pub fn equip(ws: &app_core::state::Workspace) {
    if ON.load(std::sync::atomic::Ordering::SeqCst) {
        ws.set_model_exchange(Arc::new(StandInModel));
    }
}

/// The longest `/sleep` a message may ask for.
const MAX_SLEEP: Duration = Duration::from_secs(30);

/// The stand-in model. It keeps no state: each step reads the request.
pub struct StandInModel;

/// What the model answers to the request `body`.
enum Answer {
    Say(String),
    Call { name: String, args: Value },
    Sleep(Duration),
}

/// Reads the last message of `body`: a tool's result is reported, and the
/// person's text is obeyed.
fn answer(body: &Value) -> Answer {
    let Some(last) = body["messages"].as_array().and_then(|m| m.last()) else {
        return Answer::Say("echo: (nothing)".into());
    };
    let blocks = last["content"].as_array().cloned().unwrap_or_default();
    if let Some(result) = blocks.iter().find(|b| b["type"] == "tool_result") {
        let refused = result["is_error"].as_bool().unwrap_or(false);
        let content = result["content"].as_str().unwrap_or_default();
        let word = if refused { "refused" } else { "ok" };
        return Answer::Say(format!("tool {word}: {content}"));
    }
    let text: String = blocks
        .iter()
        .filter(|b| b["type"] == "text")
        .filter_map(|b| b["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    // The person's own words are the last lines; any context the turn adds
    // comes before them.
    for line in text.lines().rev() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("/tool ") {
            let (name, args) = rest.split_once(' ').unwrap_or((rest, "{}"));
            return match serde_json::from_str(args) {
                Ok(args) => Answer::Call {
                    name: name.to_string(),
                    args,
                },
                Err(e) => Answer::Say(format!("echo: arguments that do not parse: {e}")),
            };
        }
        if let Some(ms) = line.strip_prefix("/sleep ") {
            let ms = ms.trim().parse().unwrap_or(0);
            return Answer::Sleep(Duration::from_millis(ms).min(MAX_SLEEP));
        }
    }
    let said = text.lines().last().unwrap_or_default().trim();
    Answer::Say(format!("echo: {said}"))
}

impl ModelExchange for StandInModel {
    fn request_body(&self, request: &MessagesRequest<'_>) -> Value {
        serde_json::to_value(request).unwrap_or(Value::Null)
    }

    fn step<'a>(&'a self, body: &'a Value, events: EventSink) -> ExchangeFuture<'a> {
        let answer = answer(body);
        Box::pin(async move {
            let step = match answer {
                Answer::Say(text) => Step::say(&text),
                Answer::Sleep(wait) => {
                    tokio::time::sleep(wait).await;
                    Step::say("slept")
                }
                Answer::Call { name, args } => Step::call("stand_in_call", &name, &args),
            };
            // What a streamed step would have sent.
            match &step {
                s if s.stop_reason.as_deref() == Some("tool_use") => {
                    if let Some(ai::exchange::StepBlock::ToolUse { id, name, .. }) =
                        s.blocks.first()
                    {
                        let _ = events.send(AgentEvent::ToolCallStart {
                            name: name.clone(),
                            id: id.clone(),
                        });
                    }
                }
                s => {
                    let _ = events.send(AgentEvent::TextDelta(s.text.clone()));
                }
            }
            Ok(Exchanged::Step(step))
        })
    }

    fn one_shot<'a>(&'a self, _request: &'a OneShotRequest) -> OneShotFuture<'a> {
        Box::pin(async {
            Err(OneShotError::Transport(
                "the stand-in model answers no one-shot request".into(),
            ))
        })
    }

    fn adapt(&self, _refusal: &Refusal) -> Option<Adaptation> {
        None
    }

    fn refusal_error(&self, refusal: &Refusal) -> Error {
        Error::Protocol(format!(
            "the stand-in model was refused: {}",
            refusal.status
        ))
    }

    fn replays_thinking(&self) -> bool {
        false
    }

    fn retry_delay(&self) -> Duration {
        Duration::ZERO
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn user(text: &str) -> Value {
        json!({"messages": [{"role": "user", "content": [{"type": "text", "text": text}]}]})
    }

    #[test]
    fn a_tool_line_calls_the_tool() {
        match answer(&user(
            "/tool insert_silence {\"track\":0,\"at\":0,\"duration\":2}",
        )) {
            Answer::Call { name, args } => {
                assert_eq!(name, "insert_silence");
                assert_eq!(args["duration"], 2);
            }
            _ => panic!("not a call"),
        }
    }

    #[test]
    fn a_tool_result_is_reported_with_whether_it_was_refused() {
        let body = json!({"messages": [{"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": "x", "content": "busy", "is_error": true}
        ]}]});
        match answer(&body) {
            Answer::Say(text) => assert_eq!(text, "tool refused: busy"),
            _ => panic!("not said"),
        }
    }

    #[test]
    fn a_sleep_is_capped_and_other_text_is_echoed() {
        assert!(matches!(answer(&user("/sleep 999999")), Answer::Sleep(d) if d == MAX_SLEEP));
        assert!(matches!(answer(&user("hello")), Answer::Say(t) if t == "echo: hello"));
    }
}
