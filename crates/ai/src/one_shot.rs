//! The one-shot requests of a turn, per wire format (ADR 0007).
//!
//! The classifier and the plan are asked for in one request and answered in
//! one reply, not streamed step by step. What such a request looks like, and
//! how its text is read back, depends on the provider's wire format
//! (Anthropic messages, chat completions, the Responses API). That knowledge
//! lives here, behind [`crate::exchange::ModelExchange::one_shot`], so the
//! turn's policy asks for text and never matches on [`WireFormat`].

use std::future::Future;
use std::pin::Pin;

use serde_json::Value;

use crate::anthropic::{max_tokens_for, OutputConfig};
use crate::chatgpt::PlanUsageError;
use crate::models::clamp_max_tokens;
use crate::provider::ProviderFailure;
use crate::responses;
use crate::{Effort, Error, LlmConfig, WireFormat};

/// What a one-shot call asks of the model, before it is put in a wire
/// format.
#[derive(Debug, Clone)]
pub struct OneShotRequest {
    /// The model as the provider names it (already translated).
    pub model: String,
    pub max_tokens: u32,
    /// The system prompt's parts, in order.
    pub system: Vec<String>,
    /// Plain-text `{role, content}` messages.
    pub messages: Vec<Value>,
    /// The reasoning effort, where the wire format has a place for it.
    pub effort: Option<Effort>,
    /// Ask the model not to think (Anthropic's body only).
    pub thinking_off: bool,
}

/// Why a one-shot call produced no text to read.
#[derive(Debug, Clone)]
pub enum OneShotError {
    /// The request never completed, or its credential could not be had.
    Transport(String),
    /// The server answered, but not with success.
    Status(u16),
    /// A success whose reply could not be read.
    Body(String),
    /// A ChatGPT plan failure that waiting will not fix.
    Blocked(PlanUsageError),
}

/// A one-shot reply's text: `Ok(None)` is a reply that is there and has no
/// text.
pub type OneShotReply = std::result::Result<Option<String>, OneShotError>;

/// A boxed future, so the port is object safe.
pub type OneShotFuture<'a> = Pin<Box<dyn Future<Output = OneShotReply> + Send + 'a>>;

/// Send `request` to `cfg`'s provider in its own wire format and read the
/// text back. The one place the one-shot calls branch on the wire format.
pub(crate) async fn send(
    cfg: &LlmConfig,
    http: &reqwest::Client,
    request: &OneShotRequest,
) -> OneShotReply {
    let system: Vec<&str> = request.system.iter().map(String::as_str).collect();
    let body = one_shot_body(
        cfg,
        request.model.clone(),
        request.max_tokens,
        &system,
        request.messages.clone(),
        request.effort,
        request.thinking_off,
    );
    let resp = cfg.post_json(http, &body).await.map_err(|e| match e {
        // The credential could not be had: not a connection problem.
        Error::PlanUsage(blocked) if !blocked.is_temporary() => OneShotError::Blocked(blocked),
        other => OneShotError::Transport(other.to_string()),
    })?;
    let status = resp.status();
    if !status.is_success() {
        // A failure the provider names (the ChatGPT plan's usage limit, an
        // account that cannot use it) is not "the request failed": it stops
        // the turn, as the request after it would.
        let request_id = responses::request_id_of(resp.headers());
        let body = resp.text().await.unwrap_or_default();
        return Err(
            match blocked_by(
                cfg,
                &ProviderFailure::Http {
                    status: status.as_u16(),
                    body: &body,
                    request_id: request_id.as_deref(),
                },
            ) {
                Some(blocked) => OneShotError::Blocked(blocked),
                None => OneShotError::Status(status.as_u16()),
            },
        );
    }
    read_one_shot_text(cfg, resp)
        .await
        .map_err(|failure| match failure.blocked {
            Some(blocked) => OneShotError::Blocked(blocked),
            None => OneShotError::Body(failure.message),
        })
}

/// A one-shot request in the shape `cfg.provider` speaks, so the provider
/// reads its system prompt and its reply can be read back by
/// [`read_one_shot_text`]. It is a single JSON reply on the first two wire
/// formats; the Responses API takes no non-streaming request at all, so on
/// that one the body asks for a stream and carries no output cap, effort or
/// `thinking` (see [`responses::one_shot_body`]).
///
/// This used to branch on the provider being OpenAI itself. Groq, Gemini
/// and Ollama speak the same chat-completions API but got Anthropic's
/// body — a top-level `system` their servers ignore, so neither the
/// classifier nor the plan request carried its instructions — and their
/// replies were read as Anthropic's, so every plan came back "carried no
/// text" and every request classified as general (#399).
///
/// `effort` is the reasoning effort for the request, and only the
/// Anthropic wire format has a place for it: chat-completions bodies are
/// built without it whatever is passed. The caller decides whether the
/// request wants it. The plan does, being the main model's own work. The
/// classifier does not: its answer is one word, so the effort the user chose
/// for the main model's work has nothing to do there, and a classifier model
/// without the parameter (Haiku 4.5, which the one before the current one
/// was) answers any `output_config.effort` with a 400 ("This model does not
/// support the effort parameter"). `classify_mode` swallows errors, so that
/// would quietly turn mode detection off. A set effort also raises
/// `max_tokens` to what that effort needs (see [`Effort::min_max_tokens`]).
///
/// `thinking_off` sends `thinking: {"type": "disabled"}` on the Anthropic
/// wire format, for a request that wants a few words and nothing else. The
/// current Anthropic models think by default and what they write while
/// thinking counts toward `max_tokens`, so a short cap can end before any
/// text. The caller must be on a model that accepts `disabled`, which the
/// Haiku models do at their default effort and Sonnet 5.5, Opus 5.5 and
/// Fable 5.1 do not (400): that is why the plan, the main model's own work,
/// never sets it. Chat completions bodies are built without it, as without
/// an effort.
///
/// On a chat-completions body `max_tokens` is lowered to the output limit of
/// `model` where [`crate::models::max_output_tokens`] knows one, since the
/// plan asks for [`PLAN_MAX_TOKENS`] of every provider and OpenAI is reported
/// to reject a request above a model's limit (see
/// [`DEFAULT_MAX_TOKENS`](crate::prompt::DEFAULT_MAX_TOKENS)). The
/// Anthropic-format body is not clamped: the models it is sent for
/// (Anthropic's current ones, and OpenRouter's defaults) allow 128K.
pub(crate) fn one_shot_body(
    cfg: &LlmConfig,
    model: String,
    max_tokens: u32,
    system: &[&str],
    messages: Vec<serde_json::Value>,
    effort: Option<Effort>,
    thinking_off: bool,
) -> serde_json::Value {
    match cfg.provider.wire_format() {
        WireFormat::ChatCompletions => {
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
        WireFormat::AnthropicMessages => {
            let system = match system {
                [one] => serde_json::json!(one),
                many => serde_json::Value::Array(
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
        WireFormat::Responses => {
            let effort = cfg.provider.effort_for_model(&model, effort);
            responses::one_shot_body(&model, system, &messages, effort)
        }
    }
}

/// Why a one-shot reply could not be read.
pub(crate) struct OneShotFailure {
    /// What went wrong, in words.
    pub(crate) message: String,
    /// The provider's own name for it, when it has one that waiting will not
    /// fix (see [`blocked_by`]).
    pub(crate) blocked: Option<PlanUsageError>,
}

/// The failure `cfg`'s provider names for `failure`, if it names one that is
/// not temporary. Today only the ChatGPT plan does, and only [`PlanUsageError`]s.
pub(crate) fn blocked_by(cfg: &LlmConfig, failure: &ProviderFailure<'_>) -> Option<PlanUsageError> {
    match cfg.provider.classify_failure(failure) {
        Some(Error::PlanUsage(error)) if !error.is_temporary() => Some(error),
        _ => None,
    }
}

/// The text of a one-shot reply (`resp` is a success), read the way
/// `cfg.provider`'s wire format sends it.
///
/// `Ok(None)` is a reply that is there and has no text. `Err` is one that
/// could not be read: on the first two formats a body that is not JSON, on
/// Responses a stream that failed or stopped before `response.completed`
/// (with the provider's name for it, if it has one).
pub(crate) async fn read_one_shot_text(
    cfg: &LlmConfig,
    resp: reqwest::Response,
) -> std::result::Result<Option<String>, OneShotFailure> {
    if cfg.provider.wire_format() == WireFormat::Responses {
        return responses::collect_text(resp).await.map_err(|failure| {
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
        });
    }
    let body: Value = resp.json().await.map_err(|e| OneShotFailure {
        message: e.to_string(),
        blocked: None,
    })?;
    Ok(extract_response_text(cfg, &body))
}

/// Extract the assistant's text reply from a non-streaming response
/// body, handling both Anthropic-shape (`content[0].text`) and
/// OpenAI-shape (`choices[0].message.content`).
///
/// A Responses reply is never one body: it is read from its stream by
/// [`responses::collect_text`], so this finds nothing in one.
pub(crate) fn extract_response_text(cfg: &LlmConfig, body: &Value) -> Option<String> {
    match cfg.provider.wire_format() {
        WireFormat::ChatCompletions => body
            .get("choices")
            .and_then(|c| c.as_array())
            .and_then(|a| a.first())
            .and_then(|c| c.get("message"))
            .and_then(|m| m.get("content"))
            .and_then(|t| t.as_str())
            .map(|s| s.to_string()),
        // The first block carrying text, not the first block: a reply to
        // a request with a reasoning effort leads with a `thinking`
        // block, which has no `text`.
        WireFormat::AnthropicMessages => body
            .get("content")
            .and_then(|c| c.as_array())
            .and_then(|arr| arr.iter().find_map(|b| b.get("text")))
            .and_then(|t| t.as_str())
            .map(|s| s.to_string()),
        WireFormat::Responses => None,
    }
}
