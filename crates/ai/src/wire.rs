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
//! * the streamed step's shape ([`StreamCodec`]): the request body
//!   ([`StreamCodec::serialize_request`]), one SSE payload read into
//!   canonical events ([`StreamCodec::parse_stream_chunk`]) and whether the
//!   stream has an end marker of its own
//!   ([`StreamCodec::needs_terminal_event`]).
//!
//! All three codecs own their streamed half outright, and with it the state
//! of the response in flight, because that state is the format's: the
//! chat-completions parser's block bookkeeping and the Responses parser's
//! items. A codec is built per [`codec_for`] call, so one lives as long as
//! the exchange that asked for it, and each request it serialises starts a
//! fresh response in it. What is a provider's own stays on the provider and
//! is asked for when the codec needs it: the provider's id
//! ([`LlmProvider::id`], in the chat-completions body) and, for Responses,
//! how this request is laid out ([`LlmProvider::responses_options`], where
//! the ChatGPT plan's adaptation ladder answers).

use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;

use serde_json::Value;

use crate::anthropic::{max_tokens_for, MessagesRequest, OutputConfig, StreamEvent};
use crate::chat_completions::{self, ChatCompletionsStream};
use crate::models::clamp_max_tokens;
use crate::one_shot::{blocked_by, OneShotFailure};
use crate::provider::{LlmProvider, ProviderError, ProviderFailure};
use crate::responses::{self, request_body_for, ResponsesStream};
use crate::{Effort, LlmConfig, WireFormat};

/// A boxed future, so the codec is object safe.
pub(crate) type ReplyFuture<'a> =
    Pin<Box<dyn Future<Output = std::result::Result<Option<String>, OneShotFailure>> + Send + 'a>>;

/// The streamed half of a wire format: the step's request body, and its
/// reply read back one SSE payload at a time. A codec holds the state of the
/// response in flight, so one is used for one exchange at a time.
pub trait StreamCodec: Send + Sync {
    /// The streamed step's request body for `req`, as `cfg`'s provider sends
    /// it. Starts a new response in the codec: what it held of the last is
    /// dropped.
    fn serialize_request(&self, provider: &dyn LlmProvider, req: &MessagesRequest<'_>) -> Value;

    /// One SSE `data:` payload of a streamed step, read into zero or more
    /// canonical events.
    fn parse_stream_chunk(
        &self,
        provider: &dyn LlmProvider,
        raw: &str,
    ) -> Result<Vec<StreamEvent>, ProviderError>;

    /// Whether a streamed step has an end marker of its own that it must
    /// reach (see [`WireFormat::needs_terminal_event`]).
    fn needs_terminal_event(&self) -> bool;
}

/// What one wire format puts on the wire and how it reads the answer back.
pub(crate) trait WireCodec: StreamCodec {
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

/// The codec for the wire format `cfg`'s provider speaks, with no response
/// in flight.
pub(crate) fn codec_for(cfg: &LlmConfig) -> Box<dyn WireCodec> {
    codec_for_provider(&*cfg.provider)
}

fn codec_for_provider(provider: &dyn LlmProvider) -> Box<dyn WireCodec> {
    match provider.wire_format() {
        WireFormat::AnthropicMessages => Box::new(AnthropicWire),
        WireFormat::ChatCompletions => Box::new(ChatCompletionsWire::default()),
        WireFormat::Responses => Box::new(ResponsesWire::default()),
    }
}

/// The streamed request body for `req`, from a codec of its own: what a unit
/// test that reads one body goes through.
#[cfg(test)]
pub(crate) fn serialize_once(provider: &dyn LlmProvider, req: &MessagesRequest<'_>) -> Value {
    codec_for_provider(provider).serialize_request(provider, req)
}

/// The streamed half of the codec for `provider`'s wire format: what a test
/// that reads a request body or a stream directly goes through, as the HTTP
/// exchange does. The codec is new, with no response in flight.
pub fn stream_codec_for(provider: &dyn LlmProvider) -> Box<dyn StreamCodec> {
    codec_for_provider(provider)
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

/// `codec`'s request body for `req`, as it goes to `base_url`: the codec's
/// own, less the progress-updates display when `base_url` is not the
/// provider's own address (#1440).
///
/// The display is a beta of Anthropic's: without its header the API answers
/// a 400, and a gateway or proxy set as the base URL may not know the value
/// or may drop the header, so every step would be refused. Such a body goes
/// out with no `thinking` field, as before #1439: the 5.6 models think
/// adaptively without one, and only a note longer than a sentence or two,
/// which comes back empty, is lost. Every request that can carry the display
/// is built here: the turn's steps and the Settings probes.
pub(crate) fn serialize_to<C: StreamCodec + ?Sized>(
    codec: &C,
    provider: &dyn LlmProvider,
    base_url: &str,
    req: &MessagesRequest<'_>,
) -> Value {
    let mut body = codec.serialize_request(provider, req);
    if crate::credential::asks_for_progress_updates(&body)
        && !same_origin(base_url, provider.base_url())
    {
        if let Some(fields) = body.as_object_mut() {
            fields.remove("thinking");
        }
    }
    body
}

/// Whether two addresses share scheme, host and port. One that does not
/// parse matches nothing.
fn same_origin(a: &str, b: &str) -> bool {
    match (url::Url::parse(a), url::Url::parse(b)) {
        (Ok(a), Ok(b)) => a.origin() == b.origin(),
        _ => false,
    }
}

/// Anthropic's Messages API, also OpenRouter's passthrough.
pub(crate) struct AnthropicWire;

impl StreamCodec for AnthropicWire {
    /// The request as the canonical [`MessagesRequest`] serialises: the
    /// format's own shape, with the conversation marked for the cache
    /// ([`mark_conversation_for_cache`]), asking for the model's progress
    /// updates where the provider shows them
    /// ([`LlmProvider::shows_progress_updates`]).
    ///
    /// `type: "adaptive"` is the only thinking type the 5.6 models take
    /// (a budget, or `disabled`, is a 400 there), and it is what they do
    /// with no field at all, so naming it changes nothing but the display.
    /// [`crate::credential`] adds the beta header to a body that asks, and
    /// [`serialize_to`] takes the field off a body for another address.
    fn serialize_request(&self, provider: &dyn LlmProvider, req: &MessagesRequest<'_>) -> Value {
        let mut body =
            serde_json::to_value(req).expect("MessagesRequest serialisation must not fail");
        mark_conversation_for_cache(&mut body);
        if provider.shows_progress_updates(req.model) {
            body["thinking"] = serde_json::json!({ "type": "adaptive", "display": "updates" });
        }
        body
    }

    /// A chunk is the canonical event, deserialised as it stands.
    fn parse_stream_chunk(
        &self,
        _provider: &dyn LlmProvider,
        raw: &str,
    ) -> Result<Vec<StreamEvent>, ProviderError> {
        let ev: StreamEvent =
            serde_json::from_str(raw).map_err(|e| ProviderError::Parse(e.to_string()))?;
        Ok(vec![ev])
    }

    fn needs_terminal_event(&self) -> bool {
        WireFormat::AnthropicMessages.needs_terminal_event()
    }
}

/// Mark the last block of the last message `cache_control: ephemeral`, so
/// the next request of the same turn reads the whole conversation so far
/// from the cache instead of paying full price for it again.
///
/// The system prompt and the last tool already carry a marker
/// (`build_request` in `agent_loop.rs`), which caches tools and system: the
/// prefix every request shares. Without this one the conversation after
/// them, which grows with every step of a tool-using turn, was sent uncached
/// on every step. Anthropic's cache key runs from the start of the request
/// to a marked block, and a later request finds the longest cached prefix
/// within 20 blocks before its own marker, so marking the end of each
/// request lets the next one read everything up to there:
/// <https://docs.claude.com/en/docs/build-with-claude/prompt-caching>.
/// That makes three markers of the four a request may carry.
///
/// Left unmarked: a `thinking` or `redacted_thinking` block, which the API
/// refuses a marker on, and an empty text block, which it also refuses. A
/// step's request ends on a user message (tool results, or the user's
/// words), so neither normally comes last. Only this wire marks it: the
/// chat-completions and Responses codecs translate the conversation and
/// have no such field.
fn mark_conversation_for_cache(body: &mut Value) {
    let Some(block) = body
        .get_mut("messages")
        .and_then(Value::as_array_mut)
        .and_then(|messages| messages.last_mut())
        .and_then(|message| message.get_mut("content"))
        .and_then(Value::as_array_mut)
        .and_then(|content| content.last_mut())
    else {
        return;
    };
    let markable = match block.get("type").and_then(Value::as_str) {
        Some("thinking" | "redacted_thinking") => false,
        Some("text") => block
            .get("text")
            .and_then(Value::as_str)
            .is_some_and(|text| !text.is_empty()),
        _ => true,
    };
    if let (true, Some(block)) = (markable, block.as_object_mut()) {
        block.insert(
            "cache_control".to_string(),
            serde_json::json!({ "type": "ephemeral" }),
        );
    }
}

impl WireCodec for AnthropicWire {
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
#[derive(Default)]
pub(crate) struct ChatCompletionsWire {
    /// The response in flight (see [`ChatCompletionsStream`]).
    state: Mutex<ChatCompletionsStream>,
}

impl StreamCodec for ChatCompletionsWire {
    /// The body [`chat_completions::serialize_request`] writes, under the id
    /// of the provider serving it (OpenAI, or Groq, Gemini or Ollama).
    fn serialize_request(&self, provider: &dyn LlmProvider, req: &MessagesRequest<'_>) -> Value {
        // Reset per-stream state for the new turn iteration. The agent
        // loop constructs one request per round-trip, so resetting here
        // matches the lifetime of the SSE stream that follows.
        if let Ok(mut s) = self.state.lock() {
            *s = ChatCompletionsStream::default();
        }
        chat_completions::serialize_request(provider.id(), req)
    }

    fn parse_stream_chunk(
        &self,
        _provider: &dyn LlmProvider,
        raw: &str,
    ) -> Result<Vec<StreamEvent>, ProviderError> {
        chat_completions::parse_stream_chunk(&self.state, raw)
    }

    fn needs_terminal_event(&self) -> bool {
        WireFormat::ChatCompletions.needs_terminal_event()
    }
}

impl WireCodec for ChatCompletionsWire {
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
pub(crate) struct ResponsesWire {
    /// The response in flight, read as the options of its request say
    /// (whether reasoning items are kept).
    stream: Mutex<ResponsesStream>,
}

impl Default for ResponsesWire {
    fn default() -> Self {
        Self {
            stream: Mutex::new(ResponsesStream::new()),
        }
    }
}

impl ResponsesWire {
    /// The usage the response in flight reported at `response.completed`, if
    /// it has and did (see [`ResponsesStream::usage`]). The canonical stream
    /// carries none, so this is where it is read from.
    #[cfg(test)]
    pub(crate) fn usage(&self) -> Option<responses::Usage> {
        self.stream.lock().ok().and_then(|stream| stream.usage())
    }
}

impl StreamCodec for ResponsesWire {
    /// The body for `req` as the provider's options say
    /// ([`LlmProvider::responses_options`]), and a fresh parser, keeping
    /// reasoning items or not as those options say, for the stream it will
    /// get.
    fn serialize_request(&self, provider: &dyn LlmProvider, req: &MessagesRequest<'_>) -> Value {
        let options = provider.responses_options(req);
        if let Ok(mut stream) = self.stream.lock() {
            *stream = ResponsesStream::with_reasoning(options.reasoning);
        }
        request_body_for(req, &options)
    }

    /// One SSE payload of the stream (see [`ResponsesStream::feed`]).
    fn parse_stream_chunk(
        &self,
        _provider: &dyn LlmProvider,
        raw: &str,
    ) -> Result<Vec<StreamEvent>, ProviderError> {
        self.stream
            .lock()
            .map_err(|_| ProviderError::Parse("responses stream state poisoned".into()))?
            .feed(raw)
    }

    fn needs_terminal_event(&self) -> bool {
        WireFormat::Responses.needs_terminal_event()
    }
}

impl WireCodec for ResponsesWire {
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

#[cfg(test)]
mod tests {
    use super::mark_conversation_for_cache;

    /// The display and its beta go to Anthropic's own address only; a base
    /// URL set in its place gets a body with no `thinking` field (#1440).
    #[test]
    fn progress_updates_are_asked_only_at_the_providers_own_address() {
        use crate::anthropic::{ContentBlock, Message, MessagesRequest, Role};
        use crate::provider::{AnthropicProvider, OpenRouterProvider};
        let messages = vec![Message {
            role: Role::User,
            content: vec![ContentBlock::Text { text: "hi".into() }],
        }];
        let req = |model| MessagesRequest {
            model,
            max_tokens: 10,
            system: Vec::new(),
            messages: &messages,
            tools: None,
            tool_choice: None,
            stream: true,
            output_config: None,
        };
        let body = |provider: &dyn crate::provider::LlmProvider, base: &str, model| {
            let codec = super::codec_for_provider(provider);
            super::serialize_to(&*codec, provider, base, &req(model))
        };
        let a = AnthropicProvider;
        for base in ["https://api.anthropic.com", "https://api.anthropic.com/"] {
            let b = body(&a, base, "claude-sonnet-5-6");
            assert_eq!(b["thinking"]["display"], "updates", "{base}");
        }
        for base in [
            "https://gateway.example.com",
            "http://localhost:4000",
            "https://api.anthropic.com.example.com",
            "not a url",
        ] {
            let b = body(&a, base, "claude-sonnet-5-6");
            assert!(b.get("thinking").is_none(), "{base}: {b}");
            assert!(!crate::credential::asks_for_progress_updates(&b));
            // Nothing else about the body changes.
            assert_eq!(
                b["messages"],
                body(&a, "https://api.anthropic.com", "claude-sonnet-5-6")["messages"]
            );
        }
        // A model that is not asked, and OpenRouter, are untouched either way.
        let haiku = body(&a, "https://gateway.example.com", "claude-haiku-5-5");
        assert!(haiku.get("thinking").is_none());
        let or = OpenRouterProvider;
        assert!(body(
            &or,
            "https://openrouter.ai/api",
            "anthropic/claude-sonnet-5.6"
        )
        .get("thinking")
        .is_none());
    }
    use serde_json::{json, Value};

    fn marked(last_message: Value) -> Value {
        let mut body = json!({ "messages": [
            { "role": "user", "content": [{ "type": "text", "text": "hi" }] },
            last_message,
        ]});
        mark_conversation_for_cache(&mut body);
        body
    }

    #[test]
    fn marks_only_the_last_block_of_the_last_message() {
        let body = marked(json!({ "role": "user", "content": [
            { "type": "tool_result", "tool_use_id": "a", "content": "ok" },
            { "type": "tool_result", "tool_use_id": "b", "content": "ok" },
        ]}));
        assert!(body["messages"][0]["content"][0]
            .get("cache_control")
            .is_none());
        assert!(body["messages"][1]["content"][0]
            .get("cache_control")
            .is_none());
        assert_eq!(
            body["messages"][1]["content"][1]["cache_control"],
            json!({ "type": "ephemeral" })
        );
    }

    /// The API refuses a marker on thinking and on an empty text block, so
    /// those are left as they are rather than turned into a 400.
    #[test]
    fn leaves_blocks_the_api_refuses_a_marker_on() {
        for block in [
            json!({ "type": "thinking", "thinking": "t", "signature": "s" }),
            json!({ "type": "redacted_thinking", "data": "d" }),
            json!({ "type": "text", "text": "" }),
        ] {
            let body = marked(json!({ "role": "assistant", "content": [block.clone()] }));
            assert_eq!(body["messages"][1]["content"][0], block);
        }
    }

    #[test]
    fn a_body_with_no_messages_is_left_alone() {
        let mut body = json!({ "model": "m" });
        mark_conversation_for_cache(&mut body);
        assert_eq!(body, json!({ "model": "m" }));
    }
}
