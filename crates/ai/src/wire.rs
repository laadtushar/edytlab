//! One codec per wire format (ADR 0007).
//!
//! A provider speaks one of three wire formats ([`WireFormat`]): Anthropic's
//! Messages API, OpenAI's chat-completions API, or OpenAI's Responses API.
//! What each puts on the wire, and how it reads the answer back, is
//! knowledge of the format and not of any one provider, so it is grouped here
//! as a [`WireCodec`] per format. [`codec_for`] picks the codec from a
//! config once, and the HTTP exchange (`exchange.rs`) and the one-shot calls
//! (`one_shot.rs`) go through it and never match on [`WireFormat`].
//!
//! A codec owns two shapes of the format:
//!
//! * the one-shot shape: the request body ([`WireCodec::one_shot_body`]) and
//!   the reply's text and failure ([`WireCodec::read_reply`]);
//! * the streamed step's shape: the request body
//!   ([`WireCodec::serialize_request`]), one SSE payload read into canonical
//!   events ([`WireCodec::parse_stream_chunk`]) and whether the stream has an
//!   end marker of its own ([`WireCodec::needs_terminal_event`]).
//!
//! The Anthropic codec owns its streamed half outright: every provider on
//! that format passes the request through and reads the chunk as the
//! canonical event. The chat-completions and Responses codecs still reach
//! their streamed half through the provider's hooks
//! ([`LlmProvider::serialize_request`], [`LlmProvider::parse_stream_chunk`]),
//! because those carry per-provider state (the provider id in the body, the
//! ChatGPT plan's tool layout and its stream parser).

use std::future::Future;
use std::pin::Pin;

use serde_json::Value;

use crate::anthropic::{max_tokens_for, MessagesRequest, OutputConfig, StreamEvent};
use crate::models::clamp_max_tokens;
use crate::one_shot::{blocked_by, OneShotFailure};
use crate::provider::{ProviderError, ProviderFailure};
use crate::responses;
use crate::{Effort, LlmConfig, WireFormat};

/// A boxed future, so the codec is object safe.
pub(crate) type ReplyFuture<'a> =
    Pin<Box<dyn Future<Output = std::result::Result<Option<String>, OneShotFailure>> + Send + 'a>>;

/// What one wire format puts on the wire and how it reads the answer back.
pub(crate) trait WireCodec: Send + Sync {
    /// The streamed step's request body for `req`, as `cfg`'s provider sends
    /// it.
    fn serialize_request(&self, cfg: &LlmConfig, req: &MessagesRequest<'_>) -> Value;

    /// One SSE `data:` payload of a streamed step, read into zero or more
    /// canonical events.
    fn parse_stream_chunk(
        &self,
        cfg: &LlmConfig,
        raw: &str,
    ) -> Result<Vec<StreamEvent>, ProviderError>;

    /// Whether a streamed step has an end marker of its own that it must
    /// reach (see [`WireFormat::needs_terminal_event`]).
    fn needs_terminal_event(&self) -> bool;

    /// A one-shot request in this format (see [`crate::one_shot::one_shot_body`]
    /// for what each argument means).
    #[allow(clippy::too_many_arguments)]
    fn one_shot_body(
        &self,
        cfg: &LlmConfig,
        model: String,
        max_tokens: u32,
        system: &[&str],
        messages: Vec<Value>,
        effort: Option<Effort>,
        thinking_off: bool,
    ) -> Value;

    /// The text of a one-shot reply (`resp` is a success) and, when it
    /// cannot be read, why. `Ok(None)` is a reply that is there and has no
    /// text.
    fn read_reply<'a>(&'a self, cfg: &'a LlmConfig, resp: reqwest::Response) -> ReplyFuture<'a>;

    /// The text in one non-streaming reply body, for a format that has one.
    fn reply_text(&self, body: &Value) -> Option<String>;
}

/// The codec for the wire format `cfg`'s provider speaks.
pub(crate) fn codec_for(cfg: &LlmConfig) -> &'static dyn WireCodec {
    match cfg.provider.wire_format() {
        WireFormat::AnthropicMessages => &AnthropicWire,
        WireFormat::ChatCompletions => &ChatCompletionsWire,
        WireFormat::Responses => &ResponsesWire,
    }
}

/// A reply that is one JSON body: `resp.json()`, then `text_of`.
async fn read_json_reply(
    resp: reqwest::Response,
    text_of: impl FnOnce(&Value) -> Option<String>,
) -> std::result::Result<Option<String>, OneShotFailure> {
    let body: Value = resp.json().await.map_err(|e| OneShotFailure {
        message: e.to_string(),
        blocked: None,
    })?;
    Ok(text_of(&body))
}

// ---------------------------------------------------------------------------
// Anthropic Messages
// ---------------------------------------------------------------------------

/// Anthropic's Messages API, also OpenRouter's passthrough.
pub(crate) struct AnthropicWire;

impl AnthropicWire {
    /// The request as the canonical [`MessagesRequest`] serialises: the
    /// format's own shape.
    pub(crate) fn serialize(req: &MessagesRequest<'_>) -> Value {
        serde_json::to_value(req).expect("MessagesRequest serialisation must not fail")
    }

    /// A chunk is the canonical event, deserialised as it stands.
    pub(crate) fn parse(raw: &str) -> Result<Vec<StreamEvent>, ProviderError> {
        let ev: StreamEvent =
            serde_json::from_str(raw).map_err(|e| ProviderError::Parse(e.to_string()))?;
        Ok(vec![ev])
    }
}

impl WireCodec for AnthropicWire {
    fn serialize_request(&self, _cfg: &LlmConfig, req: &MessagesRequest<'_>) -> Value {
        Self::serialize(req)
    }

    fn parse_stream_chunk(
        &self,
        _cfg: &LlmConfig,
        raw: &str,
    ) -> Result<Vec<StreamEvent>, ProviderError> {
        Self::parse(raw)
    }

    fn needs_terminal_event(&self) -> bool {
        WireFormat::AnthropicMessages.needs_terminal_event()
    }

    fn one_shot_body(
        &self,
        _cfg: &LlmConfig,
        model: String,
        max_tokens: u32,
        system: &[&str],
        messages: Vec<Value>,
        effort: Option<Effort>,
        thinking_off: bool,
    ) -> Value {
        let system = match system {
            [one] => serde_json::json!(one),
            many => Value::Array(
                many.iter()
                    .map(|t| serde_json::json!({ "type": "text", "text": t }))
                    .collect(),
            ),
        };
        let mut body = serde_json::json!({
            "model": model,
            "max_tokens": max_tokens_for(max_tokens, effort),
            "system": system,
            "messages": messages,
            "stream": false
        });
        if let Some(effort) = effort {
            body["output_config"] = serde_json::json!(OutputConfig::effort(effort));
        }
        if thinking_off {
            body["thinking"] = serde_json::json!({ "type": "disabled" });
        }
        body
    }

    fn read_reply<'a>(&'a self, _cfg: &'a LlmConfig, resp: reqwest::Response) -> ReplyFuture<'a> {
        Box::pin(read_json_reply(resp, |body| self.reply_text(body)))
    }

    fn reply_text(&self, body: &Value) -> Option<String> {
        // The first block carrying text, not the first block: a reply to
        // a request with a reasoning effort leads with a `thinking`
        // block, which has no `text`.
        body.get("content")
            .and_then(|c| c.as_array())
            .and_then(|arr| arr.iter().find_map(|b| b.get("text")))
            .and_then(|t| t.as_str())
            .map(|s| s.to_string())
    }
}

// ---------------------------------------------------------------------------
// OpenAI chat-completions
// ---------------------------------------------------------------------------

/// OpenAI's chat-completions API, which Groq, Gemini and Ollama also speak.
pub(crate) struct ChatCompletionsWire;

impl WireCodec for ChatCompletionsWire {
    fn serialize_request(&self, cfg: &LlmConfig, req: &MessagesRequest<'_>) -> Value {
        cfg.provider.serialize_request(req)
    }

    fn parse_stream_chunk(
        &self,
        cfg: &LlmConfig,
        raw: &str,
    ) -> Result<Vec<StreamEvent>, ProviderError> {
        cfg.provider.parse_stream_chunk(raw)
    }

    fn needs_terminal_event(&self) -> bool {
        WireFormat::ChatCompletions.needs_terminal_event()
    }

    fn one_shot_body(
        &self,
        cfg: &LlmConfig,
        model: String,
        max_tokens: u32,
        system: &[&str],
        messages: Vec<Value>,
        _effort: Option<Effort>,
        _thinking_off: bool,
    ) -> Value {
        // OpenAI's newer models reject `max_tokens`; the compatible
        // servers know only that name.
        let limit_key = if cfg.provider.id() == crate::OPENAI_ID {
            "max_completion_tokens"
        } else {
            "max_tokens"
        };
        let max_tokens = clamp_max_tokens(cfg.provider.id(), &model, max_tokens);
        let mut body = serde_json::json!({
            "model": model,
            limit_key: max_tokens,
            "messages": std::iter::once(serde_json::json!({
                    "role": "system",
                    "content": system.join("\n\n"),
                }))
                .chain(messages)
                .collect::<Vec<_>>(),
            "stream": false
        });
        // OpenAI's default model takes tools only with this set, and the
        // plan is asked for with the tools off but on the same model, so
        // the rule is the one a streamed step follows. Only OpenAI's own
        // endpoint: the other chat-completions providers would not know
        // the field.
        if cfg.provider.id() == crate::OPENAI_ID {
            if let Some(effort) = crate::provider::openai_reasoning_effort(&model) {
                body["reasoning_effort"] = serde_json::json!(effort);
            }
        }
        body
    }

    fn read_reply<'a>(&'a self, _cfg: &'a LlmConfig, resp: reqwest::Response) -> ReplyFuture<'a> {
        Box::pin(read_json_reply(resp, |body| self.reply_text(body)))
    }

    fn reply_text(&self, body: &Value) -> Option<String> {
        body.get("choices")
            .and_then(|c| c.as_array())
            .and_then(|a| a.first())
            .and_then(|c| c.get("message"))
            .and_then(|m| m.get("content"))
            .and_then(|t| t.as_str())
            .map(|s| s.to_string())
    }
}

// ---------------------------------------------------------------------------
// OpenAI Responses (the ChatGPT plan)
// ---------------------------------------------------------------------------

/// OpenAI's Responses API ([`crate::responses`]).
pub(crate) struct ResponsesWire;

impl WireCodec for ResponsesWire {
    fn serialize_request(&self, cfg: &LlmConfig, req: &MessagesRequest<'_>) -> Value {
        cfg.provider.serialize_request(req)
    }

    fn parse_stream_chunk(
        &self,
        cfg: &LlmConfig,
        raw: &str,
    ) -> Result<Vec<StreamEvent>, ProviderError> {
        cfg.provider.parse_stream_chunk(raw)
    }

    fn needs_terminal_event(&self) -> bool {
        WireFormat::Responses.needs_terminal_event()
    }

    fn one_shot_body(
        &self,
        cfg: &LlmConfig,
        model: String,
        _max_tokens: u32,
        system: &[&str],
        messages: Vec<Value>,
        effort: Option<Effort>,
        _thinking_off: bool,
    ) -> Value {
        let effort = cfg.provider.effort_for_model(&model, effort);
        responses::one_shot_body(&model, system, &messages, effort)
    }

    fn read_reply<'a>(&'a self, cfg: &'a LlmConfig, resp: reqwest::Response) -> ReplyFuture<'a> {
        Box::pin(async move {
            responses::collect_text(resp).await.map_err(|failure| {
                let blocked = failure.kind.as_deref().and_then(|kind| {
                    blocked_by(
                        cfg,
                        &ProviderFailure::Stream {
                            kind,
                            message: &failure.message,
                            param: failure.param.as_deref(),
                            request_id: failure.request_id.as_deref(),
                        },
                    )
                });
                OneShotFailure {
                    message: failure.message,
                    blocked,
                }
            })
        })
    }

    /// A Responses reply is never one body: it is read from its stream by
    /// [`responses::collect_text`], so this finds nothing in one.
    fn reply_text(&self, _body: &Value) -> Option<String> {
        None
    }
}
