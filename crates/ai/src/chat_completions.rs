//! The chat-completions wire format: OpenAI's own, which Groq, Gemini and
//! Ollama also speak.
//!
//! The canonical conversation is Anthropic-shaped ([`MessagesRequest`]), and
//! this module is the translation both ways: [`serialize_request`] writes the
//! request as chat-completions JSON, and [`parse_stream_chunk`] reads each
//! streamed `choices[0].delta` chunk back into canonical [`StreamEvent`]s.
//! [`ChatCompletionsWire`](crate::wire::ChatCompletionsWire) is the codec that
//! owns them; the state of the response in flight lives in its instance.
//!
//! # Tool-call id synthesis
//!
//! OpenAI's streamed `tool_calls` deltas use a dense `index` per tool
//! call, but the `id` field is only present on the *first* delta for
//! each index. We track per-stream state keyed by `(message_id, index)` so
//! subsequent deltas land on the same canonical `tool_use` block. When we
//! never see an explicit id (older snapshots, some Azure OpenAI
//! deployments) we synthesise one as `"call_<message_id>_<index>"` so the
//! agent loop's tool dispatch path, which keys off the id, still functions.
//!
//! # Stop reason mapping
//!
//! | OpenAI `finish_reason` | Canonical `stop_reason`        |
//! |------------------------|--------------------------------|
//! | `stop`                 | `end_turn`                     |
//! | `tool_calls`           | `tool_use`                     |
//! | `length`               | `max_tokens`                   |
//! | `function_call`        | `tool_use` (legacy alias)      |
//! | `content_filter`       | `end_turn` (closest analogue)  |
//! | anything else / null   | passes through verbatim        |

use std::sync::Mutex;

use serde_json::{json, Value};

use crate::anthropic::{
    ApiError, ContentBlock, ContentBlockDelta, ContentBlockStart, MessageMeta, MessagesRequest,
    Role, StreamEvent, ToolChoice,
};
use crate::provider::{openai_reasoning_effort, output_limit_field, ProviderError, OPENAI_ID};

/// Per-response streaming state. Cleared by each request
/// ([`ChatCompletionsWire`](crate::wire::ChatCompletionsWire)'s
/// `serialize_request`) and on the first chunk of each response. The `Vec`
/// maps the `tool_calls[idx].index` -> the canonical content-block index we
/// allocated for it, so subsequent argument deltas land on the same block.
#[derive(Debug, Default)]
pub(crate) struct ChatCompletionsStream {
    /// Synthetic message id, set on the first chunk of each response.
    message_id: Option<String>,
    /// Number of canonical content blocks we've emitted so far. The
    /// next text or tool block is allocated at this index.
    next_block_index: u32,
    /// For each OpenAI `tool_calls[i].index`, the canonical block
    /// index we allocated for it (so subsequent deltas with the same
    /// `index` route to the same `tool_use` block).
    tool_block_for_index: Vec<Option<u32>>,
    /// The last tool call seen: its OpenAI index and id. A call that comes
    /// without an `index` is routed by this (#1450).
    last_tool: Option<(usize, Option<String>)>,
    /// Whether we've already started a text block at index 0. OpenAI
    /// streams text via `choices[0].delta.content`; we lazy-allocate
    /// the text block on the first non-empty content delta.
    text_block_index: Option<u32>,
    /// Whether we've already emitted `MessageStart`.
    started: bool,
}

/// The chat-completions body for `req`, for the provider `provider_id`
/// that is serving it: OpenAI itself, or Groq, Gemini or Ollama, which
/// delegate here and say who they are.
///
/// The caller's `max_tokens` is lowered to the output limit of the model
/// if [`crate::models::max_output_tokens`] knows one for that provider.
/// OpenAI is reported to reject a request above a model's limit rather
/// than lower it (see [`crate::prompt::DEFAULT_MAX_TOKENS`]), and the agent
/// asks every provider for the same number. This
/// is the one serializer behind every streamed step and the Settings
/// probe, so no caller has to remember to clamp.
pub(crate) fn serialize_request(provider_id: &str, req: &MessagesRequest<'_>) -> Value {
    let messages = translate_messages(req);
    let tools = translate_tools(req);

    let mut body = json!({
        "model": req.model,
        "messages": messages,
        "stream": req.stream,
    });

    // OpenAI's newer reasoning-class models reject `max_tokens` and
    // require `max_completion_tokens`. We send the latter only —
    // current `gpt-*` models accept it and it's forward-compatible
    // with `o1`/`o3`. Ollama is the exception (see
    // [`output_limit_field`]).
    if let Some(obj) = body.as_object_mut() {
        obj.insert(
            output_limit_field(provider_id).to_string(),
            Value::from(crate::models::clamp_max_tokens(
                provider_id,
                req.model,
                req.max_tokens,
            )),
        );
        // Only OpenAI's own endpoint: Groq, Gemini and Ollama serialize
        // through here too and would not know the field.
        if provider_id == OPENAI_ID {
            if let Some(effort) = openai_reasoning_effort(req.model) {
                obj.insert("reasoning_effort".to_string(), Value::from(effort));
            }
        }
        if let Some(t) = tools {
            obj.insert("tools".to_string(), t);
            // `tool_choice: "auto"` is OpenAI's shape, and so is
            // `"none"`, which the loop asks for on the one request
            // after the tool budget is spent. We only set it when
            // tools are actually present (OpenAI rejects
            // `tool_choice` without a `tools` array).
            let choice = if req.tool_choice == Some(ToolChoice::NONE) {
                "none"
            } else {
                "auto"
            };
            obj.insert("tool_choice".to_string(), Value::from(choice));
        }
    }

    body
}

pub(crate) fn parse_stream_chunk(
    state: &Mutex<ChatCompletionsStream>,
    raw: &str,
) -> Result<Vec<StreamEvent>, ProviderError> {
    // OpenAI's stream terminates with the literal `[DONE]` sentinel
    // outside any JSON envelope. Treat it as MessageStop.
    if raw.trim() == "[DONE]" {
        return Ok(vec![StreamEvent::MessageStop]);
    }

    let v: Value = serde_json::from_str(raw).map_err(|e| ProviderError::Parse(e.to_string()))?;

    // Surface OpenAI errors as canonical `Error` events. OpenAI
    // emits these inside the SSE body (rather than a non-2xx
    // status) for mid-stream failures.
    if let Some(err) = v.get("error") {
        let message = err
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("openai stream error")
            .to_string();
        let kind = err
            .get("type")
            .and_then(|t| t.as_str())
            .unwrap_or("error")
            .to_string();
        return Ok(vec![StreamEvent::Error {
            error: ApiError {
                kind,
                message,
                param: None,
            },
        }]);
    }

    let mut out = Vec::new();
    let mut state = state
        .lock()
        .map_err(|_| ProviderError::Parse("openai state mutex poisoned".into()))?;

    // Emit a synthetic `MessageStart` on the first chunk we see for
    // this stream. The id is the chunk's `id` if present, else a
    // stable placeholder.
    if !state.started {
        let id = v
            .get("id")
            .and_then(|s| s.as_str())
            .unwrap_or("openai-msg")
            .to_string();
        let model = v
            .get("model")
            .and_then(|s| s.as_str())
            .unwrap_or("openai")
            .to_string();
        state.message_id = Some(id.clone());
        state.started = true;
        out.push(StreamEvent::MessageStart {
            message: MessageMeta { id, model },
        });
    }

    let choice = match v
        .get("choices")
        .and_then(|c| c.as_array())
        .and_then(|a| a.first())
    {
        Some(c) => c,
        // No choices array — keepalive or empty; nothing to emit.
        None => return Ok(out),
    };

    if let Some(delta) = choice.get("delta") {
        // Text delta: `delta.content` is a string.
        if let Some(text) = delta.get("content").and_then(|c| c.as_str()) {
            if !text.is_empty() {
                let idx = match state.text_block_index {
                    Some(i) => i,
                    None => {
                        let i = state.next_block_index;
                        state.next_block_index += 1;
                        state.text_block_index = Some(i);
                        out.push(StreamEvent::ContentBlockStart {
                            index: i,
                            content_block: ContentBlockStart::Text {
                                text: String::new(),
                            },
                        });
                        i
                    }
                };
                out.push(StreamEvent::ContentBlockDelta {
                    index: idx,
                    delta: ContentBlockDelta::TextDelta {
                        text: text.to_string(),
                    },
                });
            }
        }

        // Tool call deltas: `delta.tool_calls` is an array of
        // partial calls keyed by `index`.
        if let Some(calls) = delta.get("tool_calls").and_then(|c| c.as_array()) {
            for call in calls {
                let call_id = call.get("id").and_then(|s| s.as_str());
                let oai_idx = match call.get("index").and_then(|i| i.as_u64()) {
                    Some(i) => i as usize,
                    // No `index` (#1450): Gemini's endpoint can send
                    // parallel calls whole, each without one. A new id is
                    // a new call; a chunk with no id carries on the last.
                    None => match (&state.last_tool, call_id) {
                        (None, _) => 0,
                        (Some((i, Some(last))), Some(id)) if last == id => *i,
                        (Some((i, _)), None) => *i,
                        (Some(_), Some(_)) => state.tool_block_for_index.len(),
                    },
                };
                let known_id = match (call_id, &state.last_tool) {
                    (Some(id), _) => Some(id.to_string()),
                    (None, Some((i, id))) if *i == oai_idx => id.clone(),
                    (None, _) => None,
                };
                state.last_tool = Some((oai_idx, known_id));

                // Allocate a canonical block index for this OpenAI
                // tool-call index, the first time we see it.
                while state.tool_block_for_index.len() <= oai_idx {
                    state.tool_block_for_index.push(None);
                }
                let block_idx = match state.tool_block_for_index[oai_idx] {
                    Some(i) => i,
                    None => {
                        let i = state.next_block_index;
                        state.next_block_index += 1;
                        state.tool_block_for_index[oai_idx] = Some(i);

                        let id = call
                            .get("id")
                            .and_then(|s| s.as_str())
                            .map(str::to_string)
                            .unwrap_or_else(|| {
                                // Synthesise a stable id when OpenAI
                                // doesn't supply one.
                                let m = state.message_id.as_deref().unwrap_or("msg");
                                format!("call_{m}_{oai_idx}")
                            });
                        let name = call
                            .get("function")
                            .and_then(|f| f.get("name"))
                            .and_then(|s| s.as_str())
                            .unwrap_or("")
                            .to_string();

                        out.push(StreamEvent::ContentBlockStart {
                            index: i,
                            content_block: ContentBlockStart::ToolUse {
                                id,
                                name,
                                input: json!({}),
                            },
                        });
                        i
                    }
                };

                // Argument fragments stream incrementally on
                // `function.arguments` as opaque JSON-stringified
                // text, identical in spirit to Anthropic's
                // `input_json_delta`.
                if let Some(args_chunk) = call
                    .get("function")
                    .and_then(|f| f.get("arguments"))
                    .and_then(|s| s.as_str())
                {
                    if !args_chunk.is_empty() {
                        out.push(StreamEvent::ContentBlockDelta {
                            index: block_idx,
                            delta: ContentBlockDelta::InputJsonDelta {
                                partial_json: args_chunk.to_string(),
                            },
                        });
                    }
                }

                // Gemini's thought signature rides on the call as
                // `extra_content` and has to go back with it (#1450).
                if let Some(extra) = call.get("extra_content").filter(|v| !v.is_null()) {
                    out.push(StreamEvent::ContentBlockDelta {
                        index: block_idx,
                        delta: ContentBlockDelta::ExtraContent {
                            extra_content: extra.clone(),
                        },
                    });
                }
            }
        }
    }

    // Final chunk: `finish_reason` is non-null. Emit
    // `ContentBlockStop` for every block we opened, then
    // `MessageDelta { stop_reason }` and `MessageStop`.
    if let Some(reason) = choice.get("finish_reason").and_then(|r| r.as_str()) {
        let canonical = map_finish_reason(reason);

        if let Some(i) = state.text_block_index.take() {
            out.push(StreamEvent::ContentBlockStop { index: i });
        }
        for i in state.tool_block_for_index.drain(..).flatten() {
            out.push(StreamEvent::ContentBlockStop { index: i });
        }
        state.last_tool = None;

        out.push(StreamEvent::MessageDelta {
            delta: crate::anthropic::MessageDeltaInner {
                stop_reason: Some(canonical.to_string()),
            },
        });
        out.push(StreamEvent::MessageStop);
    }

    Ok(out)
}

/// Map an OpenAI `finish_reason` to the canonical Anthropic-shaped
/// `stop_reason` string.
pub(crate) fn map_finish_reason(r: &str) -> &str {
    match r {
        "stop" => "end_turn",
        "tool_calls" | "function_call" => "tool_use",
        "length" => "max_tokens",
        "content_filter" => "end_turn",
        other => other,
    }
}

/// Translate a canonical conversation into OpenAI `messages` JSON.
///
/// Rules:
/// * The system blocks are concatenated and emitted as one
///   `{role: "system"}` message.
/// * Anthropic's `user` messages with `tool_result` blocks become one
///   `{role: "tool", tool_call_id, content}` per block — OpenAI
///   represents tool outputs as top-level messages, not nested blocks.
/// * Anthropic's `assistant` messages combine `text` and `tool_use`
///   blocks into a single `{role: "assistant", content, tool_calls}`
///   message.
fn translate_messages(req: &MessagesRequest<'_>) -> Vec<Value> {
    let mut out = Vec::with_capacity(req.messages.len() + 1);

    // System: concatenate every Anthropic system block's text.
    let system_text: String = req
        .system
        .iter()
        .map(|b| b.text)
        .collect::<Vec<_>>()
        .join("\n\n");
    if !system_text.is_empty() {
        out.push(json!({ "role": "system", "content": system_text }));
    }

    for msg in req.messages.iter() {
        match msg.role {
            Role::User => {
                // Split into (text-and-image content) and tool_results.
                let mut text_parts: Vec<&str> = Vec::new();
                let mut tool_results: Vec<(&str, &str, Option<bool>)> = Vec::new();
                for block in &msg.content {
                    match block {
                        ContentBlock::Text { text } => text_parts.push(text.as_str()),
                        ContentBlock::ToolResult {
                            tool_use_id,
                            content,
                            is_error,
                        } => tool_results.push((tool_use_id.as_str(), content.as_str(), *is_error)),
                        // tool_use blocks shouldn't appear on user
                        // messages; if they do, ignore them — the model
                        // should never see what looks like its own
                        // tool_use originating from the user.
                        ContentBlock::ToolUse { .. } => {}
                        // Thinking is the assistant's, and OpenAI has
                        // nowhere to put it.
                        ContentBlock::Thinking { .. } | ContentBlock::RedactedThinking { .. } => {}
                    }
                }

                // Tool results come *first* so the assistant turn that
                // generated the tool_calls precedes them in conversation
                // order. (We rely on the agent loop having pushed the
                // tool_result user turn directly after the assistant
                // tool_use turn, so the relative ordering is already
                // correct here.)
                for (id, body, is_error) in tool_results {
                    let content = if matches!(is_error, Some(true)) {
                        format!("error: {body}")
                    } else {
                        body.to_string()
                    };
                    out.push(json!({
                        "role": "tool",
                        "tool_call_id": id,
                        "content": content,
                    }));
                }

                if !text_parts.is_empty() {
                    out.push(json!({
                        "role": "user",
                        "content": text_parts.join(""),
                    }));
                }
            }
            Role::Assistant => {
                let mut text_parts: Vec<&str> = Vec::new();
                let mut tool_calls: Vec<Value> = Vec::new();
                for block in &msg.content {
                    match block {
                        ContentBlock::Text { text } => text_parts.push(text.as_str()),
                        ContentBlock::ToolUse {
                            id,
                            name,
                            input,
                            extra_content,
                        } => {
                            let mut call = json!({
                                "id": id,
                                "type": "function",
                                "function": {
                                    "name": name,
                                    "arguments": serde_json::to_string(input)
                                        .unwrap_or_else(|_| "{}".to_string()),
                                }
                            });
                            // Gemini's thought signature, sent back as it
                            // came or the next request is a 400 (#1450).
                            if let Some(extra) = extra_content {
                                call["extra_content"] = extra.clone();
                            }
                            tool_calls.push(call);
                        }
                        ContentBlock::ToolResult { .. } => {
                            // Out of place on an assistant turn; skip.
                        }
                        // Chat completions has no thinking block, and a
                        // signature only Anthropic can verify is of no
                        // use to it.
                        ContentBlock::Thinking { .. } | ContentBlock::RedactedThinking { .. } => {}
                    }
                }

                let mut entry = serde_json::Map::new();
                entry.insert("role".to_string(), Value::from("assistant"));
                if text_parts.is_empty() {
                    // OpenAI requires `content` to be present on
                    // assistant messages even when only tool_calls are
                    // emitted. Use null so the JSON is well-formed.
                    entry.insert("content".to_string(), Value::Null);
                } else {
                    entry.insert("content".to_string(), Value::from(text_parts.join("")));
                }
                if !tool_calls.is_empty() {
                    entry.insert("tool_calls".to_string(), Value::from(tool_calls));
                }
                out.push(Value::Object(entry));
            }
        }
    }

    out
}

/// Translate the canonical tool schema array (Anthropic shape) into
/// OpenAI chat-completions `tools`. Returns `None` when there are no
/// tools (OpenAI rejects an empty array).
fn translate_tools(req: &MessagesRequest<'_>) -> Option<Value> {
    let arr = req.tools.as_ref()?.as_array()?;
    if arr.is_empty() {
        return None;
    }
    let translated: Vec<Value> = arr
        .iter()
        .map(|t| {
            let name = t.get("name").cloned().unwrap_or(Value::Null);
            let description = t.get("description").cloned().unwrap_or(Value::Null);
            let parameters = t
                .get("input_schema")
                .cloned()
                .unwrap_or_else(|| json!({"type":"object","properties":{}}));
            json!({
                "type": "function",
                "function": {
                    "name": name,
                    "description": description,
                    "parameters": parameters,
                }
            })
        })
        .collect();
    Some(Value::from(translated))
}
