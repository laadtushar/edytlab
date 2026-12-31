//! Agent tool-calling loop.
//!
//! Renamed from `loop.rs` because `loop` is a Rust keyword and using it
//! as a module name forces `r#loop` everywhere. The behaviour matches
//! the M10 spec, extended in M27 with:
//!
//! * Mode detection: a cheap Haiku call classifies each user message as
//!   `mashup`, `mix`, `voice`, or `general`.
//! * Plan gate (mashup mode, or whenever Plan first is on): the loop emits
//!   a `Plan` event and suspends until the frontend approves by calling
//!   `Agent::approve_plan`.
//!
//! Per [`crate::Agent::turn`] we:
//! 1. Classify the user message.
//! 2. If mashup mode or Plan first, request a `<plan>` from the model and
//!    gate on frontend approval before proceeding. If no plan comes back
//!    and Plan first is on, the gate moves to the first model step that
//!    would change the session (see 7), so that with Plan first on no
//!    edit runs without approval (#415).
//! 3. Append the user's message to the conversation.
//! 4. Open a streaming Anthropic call (system prompt + tools cached). A
//!    provider that asks for the slim tool set (Ollama) is sent a core
//!    plus the tools the message names instead, chosen once per turn
//!    ([`crate::tool_selection`], #395); the others get every permitted
//!    tool, in the dispatcher's order, so Anthropic's cache holds.
//! 5. Forward `text` deltas to the caller's `on_event` sink in order.
//! 6. Reassemble each `tool_use` block, validate args via the
//!    dispatcher's compiled JSON Schema, invoke the tool synchronously
//!    (through [`tools::Shared`], so a tool that opts in runs without
//!    holding the store's lock, #421), and append a `tool_result` block to
//!    the conversation.
//! 7. If at least one tool was used, loop. The budget of
//!    [`crate::prompt::MAX_TOOL_CALLS_PER_TURN`] applies across all
//!    iterations of the same turn, and the model is told it in the system
//!    prompt. A step whose calls would go past it is not run at all (and
//!    so never shown for approval): each of its calls is answered "not
//!    run", and the model gets one last request with tools off to say what
//!    was done and what is left. That ends the turn normally, not with an
//!    error (#439). Where the gate is still waiting for
//!    its first mutating step, that step is held *before* any of its
//!    calls dispatch and shown as the plan card; approving runs it and
//!    opens the gate for the rest of the turn, declining ends the turn
//!    having run nothing, and revising it runs nothing and goes back to
//!    the model with the user's words. Steps that only read are never
//!    held.
//! 8. If the model emits a malformed `tool_use` (e.g. unparseable JSON
//!    args, or args that fail schema validation), we send back a
//!    `tool_result` with `is_error: true` and let the model retry once;
//!    if it errors a second time on the same tool call, the loop bails
//!    with [`crate::Error::ToolValidation`]. Bailing answers the step
//!    first: the failing call gets an error that says why, the calls before
//!    it keep their results, and the calls after it are answered "not run".
//!    The history is never left ending in a `tool_use` with no
//!    `tool_result`, because that is a 400 on every later message (#486).
//!
//! `on_event` is `FnMut(AgentEvent)` and synchronous: this keeps the API
//! ergonomic for the Tauri command layer that just pushes each event
//! into a channel. The agent itself is `async` because the HTTP/SSE
//! work is.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde_json::Value;
use tools::{ToolDispatcher, ToolResult};

use crate::anthropic::{
    max_tokens_for, ApiError, CacheControl, ContentBlock, Message, MessagesRequest, OutputConfig,
    Role, SystemBlock, ToolChoice,
};
use crate::approval;
use crate::approval::Calls;
use crate::chatgpt::PlanUsageError;
use crate::conversation::{Conversation, PendingStep};
use crate::exchange::{step_streaming, Exchanged, ModelExchange, Step, StepBlock};
use crate::one_shot::{OneShotError, OneShotRequest};
use crate::plan_gate::{Answer, PlanGate};
use crate::prompt::{
    tool_budget_line, DEFAULT_MAX_TOKENS, MAX_TOOL_CALLS_PER_TURN, PLAN_MAX_TOKENS,
};
use crate::provider::ToolSet;
use crate::session_context::{block_budget, render_block_checked, SessionContext};
use crate::tool_selection;
use crate::tool_selection::is_not_implemented;
use crate::{AgentEvent, Effort, Error, LlmConfig, Result, TurnResult};

// ---------------------------------------------------------------------------
// Mode detection (M27)
// ---------------------------------------------------------------------------

/// Conversation mode as classified by the cheap Haiku call.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Mode {
    Mashup,
    Mix,
    Voice,
    General,
}

/// The conversation as plain-text messages for a one-shot call (the
/// classifier, the plan), ending with `user_message`, keeping the most
/// recent `last` messages if given.
///
/// A tool-using turn leaves an assistant message with only `tool_use`
/// and a user message with only `tool_result`, which have no text. Sent
/// as `{"role":"user","content":""}` the API rejects the whole request
/// ("user messages must have non-empty content"), so after the first
/// tool-using turn the classifier fell back to `general` and Plan first
/// skipped its plan and ran the tools unapproved (#418). Empty turns are
/// dropped, and what that leaves side by side from one role is merged,
/// so roles still alternate.
fn one_shot_messages(
    conversation: &[Message],
    last: Option<usize>,
    user_message: &str,
) -> Vec<Value> {
    let mut turns: Vec<(&'static str, String)> = Vec::new();
    let all = conversation
        .iter()
        .map(|m| {
            let role = match m.role {
                Role::User => "user",
                Role::Assistant => "assistant",
            };
            (role, message_text(m))
        })
        .chain(std::iter::once(("user", user_message.to_string())));
    for (role, text) in all {
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        match turns.last_mut() {
            Some((r, t)) if *r == role => {
                t.push_str("\n\n");
                t.push_str(text);
            }
            _ => turns.push((role, text.to_string())),
        }
    }
    let keep = last.map_or(turns.len(), |n| n.saturating_add(1).min(turns.len()));
    turns[turns.len() - keep..]
        .iter()
        .map(|(role, text)| serde_json::json!({ "role": role, "content": text }))
        .collect()
}

/// `max_tokens` for the classifier. The answer is one word, but the
/// classifier model may think first and that counts toward the cap: at the
/// 10 this used to be, a model that opens with a thinking block ends
/// before any text, `classify_mode` reads no mode out of it, and mode
/// detection is off with nothing to show for it. Anthropic's classifier is
/// sent with thinking disabled as well (see [`one_shot_body`]); this is the
/// room for a provider whose model thinks regardless. A cap is a ceiling,
/// so the usual one-word answer costs what it always did.
const CLASSIFIER_MAX_TOKENS: u32 = 256;

/// Classify the user's request using a cheap single-turn call to the
/// provider's [`classifier_model`](crate::LlmProvider::classifier_model).
/// Passes recent conversation history for context (last 6 messages) so
/// follow-up messages ("actually, change the BPM") classify correctly.
/// Falls back to `Mode::General` on any error so classification failures
/// are never user-visible, and on any answer that is not exactly one label
/// (see [`parse_mode`]).
///
/// A provider that [skips the classifier](crate::LlmProvider::skips_classifier)
/// (the ChatGPT plan, where each call is spent from the person's allowance) is
/// not asked: every message is general, and no request is made.
pub(crate) async fn classify_mode(
    cfg: &LlmConfig,
    exchange: &dyn ModelExchange,
    user_message: &str,
    conversation: &[Message],
) -> Mode {
    if cfg.provider.skips_classifier() {
        return Mode::General;
    }
    let system_text = "Classify the user's request as one word: mashup, mix, voice, or general. Output only the single word.";

    // The last 6 conversation messages for context, then the new user
    // message so the classifier sees the full intent.
    let messages = one_shot_messages(conversation, Some(6), user_message);

    // No effort (see `one_shot::one_shot_body`), and no thinking: the answer is one
    // word and nothing here is worth reasoning about.
    let request = OneShotRequest {
        model: cfg.wire_classifier_model(),
        max_tokens: CLASSIFIER_MAX_TOKENS,
        system: vec![system_text.to_string()],
        messages,
        effort: None,
        thinking_off: true,
    };
    let answer = match exchange.one_shot(&request).await {
        Ok(text) => text.unwrap_or_default(),
        Err(_) => return Mode::General,
    };
    let mode = parse_mode(&answer);

    // The answer is the model's label (or its attempt at one), never the
    // user's prompt, so it is safe to log. Without it a misrouted request
    // can only be inferred from token counts (#494).
    tracing::debug!(
        answer = ?truncate_for_log(&answer, CLASSIFIER_LOG_CHARS),
        ?mode,
        "classifier answer"
    );

    mode
}

/// How much of the classifier's answer the debug log keeps. A label is one
/// word; anything past this is the model talking, and only the start of
/// that is of use in telling why it did not answer with one.
const CLASSIFIER_LOG_CHARS: usize = 200;

/// The first `max_chars` characters of `text`, cut on a character boundary
/// and ending in `…` when anything was left out.
fn truncate_for_log(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

/// The labels the classifier is asked to answer with.
const MODE_LABELS: [&str; 4] = ["mashup", "mix", "voice", "general"];

/// Read the classifier's answer as one label.
///
/// The label is the answer's first alphabetic word, lowercased, matched
/// exactly: `Mashup.`, `**mashup**` and `MIX` are labels, `mixture` and
/// `I think this is a mix of things` are not. Anything that is not
/// `mashup`, `mix` or `voice` is [`Mode::General`], which is also what an
/// empty answer is.
///
/// This used to search the answer for each label in turn, so an answer
/// that only named them read as the first one named: `general` followed by
/// a sentence about mashups was a mashup, and a question was held at the
/// plan gate that only a mashup (or Plan first) opens (#494). Wrongly
/// general costs a request its mode prompt; wrongly mashup costs a
/// question an approval, so a doubtful answer is general.
///
/// One addition to the first-word rule: a label whose own line names
/// another of the [`MODE_LABELS`] is the instruction echoed back
/// (`mashup, mix, voice, or general`), not a choice from it, and reads as
/// general. Only the first line counts, so a label that goes on to explain
/// itself on the lines below still stands.
fn parse_mode(answer: &str) -> Mode {
    let answer = answer.trim();
    let words = |text: &str| -> Vec<String> {
        text.split(|c: char| !c.is_alphabetic())
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect()
    };

    let Some(first) = words(answer).into_iter().next() else {
        return Mode::General;
    };
    let mode = match first.as_str() {
        "mashup" => Mode::Mashup,
        "mix" => Mode::Mix,
        "voice" => Mode::Voice,
        _ => return Mode::General,
    };

    let first_line = answer.lines().next().unwrap_or_default();
    let names_another = words(first_line)
        .iter()
        .any(|w| *w != first && MODE_LABELS.contains(&w.as_str()));
    if names_another {
        Mode::General
    } else {
        mode
    }
}

/// Return the appropriate system prompt for the detected mode.
fn select_system_prompt(mode: Mode) -> &'static str {
    match mode {
        Mode::Mashup => include_str!("../prompts/mashup_mode.md"),
        _ => include_str!("../prompts/system.md"),
    }
}

/// The base prompt for `mode`, followed by the line that tells the model
/// its tool budget (#439). Every mode gets it: the budget is the loop's,
/// not a mode's. The line is built here rather than written into the
/// prompt files so that it states the constant the loop enforces.
fn base_prompt_with_budget(mode: Mode) -> String {
    format!(
        "{}\n\n{}",
        select_system_prompt(mode).trim_end(),
        tool_budget_line()
    )
}

/// The per-turn fragments that go into the system prompt.
///
/// A struct rather than five `&str` parameters. Every fragment has the
/// same type, so a call site that passed the memory block where the
/// session context belongs would compile, run, and produce a prompt
/// whose sections are silently in the wrong order — with no test able
/// to see it, because the ordering tests call the assembler directly.
/// Naming the fields puts the association in front of the reader at the
/// one place it can go wrong.
pub(crate) struct SystemPromptParts<'a> {
    /// The mode-selected base prompt.
    pub base: &'a str,
    /// The active agent profile, already wrapped and defanged.
    pub profile: &'a str,
    /// Matched skills, alphabetical.
    pub skills: &'a str,
    /// Global then project memory.
    pub memory: &'a str,
    /// The rendered session context — selection and markers.
    pub context: &'a str,
}

/// Concatenate the per-turn system prompt fragments in canonical
/// order: base prompt → profile → skills (matched, alphabetical) →
/// memory (global, project) → session context. Empty fragments are
/// omitted cleanly so a single section never produces a leading or
/// trailing double newline. Extracted as a free function so the
/// ordering invariant can be unit-tested without booting `run_turn`.
pub(crate) fn assemble_system_prompt(parts: &SystemPromptParts<'_>) -> String {
    let mut out = parts.base.to_string();
    for fragment in [parts.profile, parts.skills, parts.memory, parts.context] {
        if !fragment.is_empty() {
            out.push_str("\n\n");
            out.push_str(fragment);
        }
    }
    out
}

/// Flatten a message's content blocks into a single space-joined
/// string of its text blocks. Used by classify_mode / fetch_plan /
/// run_turn — keeps the three call sites consistent and avoids
/// silently dropping a block kind one path knows about and another
/// doesn't.
pub(crate) fn message_text(m: &Message) -> String {
    m.content
        .iter()
        .filter_map(|b| match b {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Stringified conversation mode for the skill trigger context. Kept
/// stable so frontmatter `modes: […]` matchers can rely on the same
/// labels we surface elsewhere.
/// Keep only schemas whose `name` is in `whitelist`. An empty
/// whitelist hides every tool — that's the deliberate "no tools
/// for this profile" case. A `null` whitelist (i.e. `None` from the
/// caller) means "all tools" and is handled at the call site.
pub(crate) fn filter_tool_schemas(schemas: Value, whitelist: &[String]) -> Value {
    let arr = match schemas.as_array() {
        Some(a) => a,
        None => return schemas,
    };
    let kept: Vec<Value> = arr
        .iter()
        .filter(|s| {
            s.get("name")
                .and_then(|v| v.as_str())
                .map(|n| whitelist.iter().any(|w| w == n))
                .unwrap_or(false)
        })
        .cloned()
        .collect();
    Value::Array(kept)
}

fn mode_as_str(mode: Mode) -> &'static str {
    match mode {
        Mode::General => "general",
        Mode::Mashup => "mashup",
        Mode::Mix => "mix",
        Mode::Voice => "voice",
    }
}

// ---------------------------------------------------------------------------
// Plan parsing helpers (M27)
// ---------------------------------------------------------------------------

/// Extract the JSON array from a `<plan>[...]</plan>` block and
/// deserialise it. Returns `None` if the block is missing or malformed.
pub(crate) fn parse_plan(text: &str) -> Option<Vec<Value>> {
    let start = text.find("<plan>")?;
    let end = text.find("</plan>")?;
    if end <= start {
        return None;
    }
    let inner = text[start + "<plan>".len()..end].trim();
    serde_json::from_str(inner).ok()
}

/// What a step looks like, as the plan card reads it. Stated to the model
/// word for word: told only to "list the steps as JSON", models wrote
/// `action`, `name` or `args` for `tool` and `description`, and the card
/// drew a bare "—" for each (#481).
const PLAN_STEP_SCHEMA: &str =
    r#"[{"step":1,"tool":"<tool name>","description":"<what it does, with its arguments>"}]"#;

/// The names of the tools a plan may use: this turn's, sorted, and not
/// the ones that do nothing in this build (a plan that offers the model a
/// tool which can only fail invites it to plan one).
fn plannable_tool_names(tool_schemas: &Value) -> Vec<&str> {
    let mut names: Vec<&str> = tool_schemas
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| !is_not_implemented(t))
        .filter_map(|t| t.get("name").and_then(Value::as_str))
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// The instruction that asks for a plan.
///
/// The plan request carries no tool schemas, so a model that is not given
/// the names writes the ones it has seen elsewhere (`add_marker` and
/// `add_region` for the tool that is called `label`) or none at all
/// (`none`). The names are listed, and only the turn's own (#482).
fn plan_instruction(tool_schemas: &Value) -> String {
    let names = plannable_tool_names(tool_schemas);
    let tools = if names.is_empty() {
        "No tool is available for this request, so output <plan>[]</plan>.".to_string()
    } else {
        format!(
            "\"tool\" must be exactly one of these names: {}.",
            names.join(", ")
        )
    };
    format!(
        "Output only a <plan>...</plan> XML block holding a JSON array of the steps, in order. \
         No other text.\n\
         Each step has this shape: {PLAN_STEP_SCHEMA}\n\
         {tools}\n\
         \"description\" says what the step does in words the user recognises, with the values it \
         uses (the track, times in seconds, names, amounts): the user reads it to decide whether \
         to approve the plan.\n\
         If the request needs no edits, or none of these tools can do what it asks, output \
         <plan>[]</plan>."
    )
}

/// The text of a step's `key`, trimmed; empty when it is missing, not a
/// string, or only whitespace.
fn step_text<'a>(step: &'a Value, key: &str) -> &'a str {
    step.get(key).and_then(Value::as_str).map_or("", str::trim)
}

/// Keep the steps of a plan that the user can read and that can mean
/// something, and say which of them cannot work (#481, #482).
///
/// * A step with neither a tool nor a description says nothing, and is
///   dropped. A model that does not follow the schema writes steps whose
///   keys the card does not read, and the card drew each as a bare "—".
/// * A step that names a tool must name one of `tool_schemas`, this turn's
///   permitted tools. `none` is how a model says "no tool", and a name
///   that is not registered (or is filtered out of this turn) could only be
///   refused, so those are dropped.
/// * A step that names a tool which does nothing in this build is kept, so
///   the user sees what was proposed, and gets `"unavailable": true` so the
///   card can say it will fail.
///
/// A step that passes is returned exactly as the model wrote it.
fn vet_plan(steps: Vec<Value>, tool_schemas: &Value) -> Vec<Value> {
    let registry: HashMap<&str, bool> = tool_schemas
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| Some((t.get("name")?.as_str()?, is_not_implemented(t))))
        .collect();

    let mut kept = Vec::with_capacity(steps.len());
    let mut dropped: Vec<String> = Vec::new();
    for mut step in steps {
        let tool = step_text(&step, "tool").to_owned();
        let described = !step_text(&step, "description").is_empty();
        if tool.is_empty() {
            if described {
                kept.push(step);
            } else {
                dropped.push("(no tool, no description)".to_string());
            }
            continue;
        }
        match registry.get(tool.as_str()) {
            None => dropped.push(tool),
            Some(&not_implemented) => {
                if not_implemented {
                    step["unavailable"] = Value::Bool(true);
                }
                kept.push(step);
            }
        }
    }
    if !dropped.is_empty() {
        tracing::warn!(
            dropped = ?dropped,
            kept = kept.len(),
            "plan steps dropped: no tool and no description, or a tool this turn cannot call"
        );
    }
    kept
}

/// Why a plan could not be produced (#267).
///
/// Every one of these used to collapse into a bare `None`, and the
/// caller falls through to the tool loop on `None` — so a user who
/// explicitly turned Plan First on lost the checkpoint they asked for,
/// and it looked exactly like the model deciding no plan was needed.
/// Nothing was logged either, so the failure class was erased before a
/// maintainer could see it.
#[derive(Debug, Clone)]
pub(crate) enum PlanUnavailable {
    /// The request never completed — connection reset, DNS, TLS.
    Transport(String),
    /// The server answered, but not with success.
    Status(u16),
    /// A 2xx whose reply could not be read: a body that would not parse as
    /// JSON, or, on the Responses format, a stream that failed, was cut off
    /// before `response.completed`, or could not be parsed. The string says
    /// which.
    BodyParse(String),
    /// A reply that read cleanly (valid JSON, or a stream that completed)
    /// with no text content where the provider puts it.
    NoResponseText,
    /// ChatGPT plan usage is stopped in a way that is not temporary: the usage
    /// limit, an account that cannot use it, a session that ended. The turn
    /// ends with this error instead of going on without a plan, because the
    /// request after it would meet the same one.
    Blocked(PlanUsageError),
    /// Text that carried no well-formed `<plan>` block.
    NoPlanBlock,
    /// A well-formed `<plan>` block listing no steps. Approving it would
    /// approve nothing, so it is no plan at all.
    EmptyPlan,
}

impl std::fmt::Display for PlanUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transport(e) => write!(f, "the planning request failed: {e}"),
            Self::Status(code) => write!(f, "the planning request returned HTTP {code}"),
            Self::BodyParse(e) => write!(f, "the planning response could not be read: {e}"),
            Self::Blocked(error) => write!(f, "{error}"),
            Self::NoResponseText => write!(f, "the planning response carried no text"),
            Self::NoPlanBlock => write!(f, "the model did not return a plan"),
            Self::EmptyPlan => write!(f, "the model returned a plan with no steps"),
        }
    }
}

/// Request a plan from the model in a single one-shot call (a streamed one on
/// the Responses format, which takes no other) and return the parsed steps.
/// Includes conversation history so follow-up requests can be planned in
/// context.
///
/// `tool_schemas` is the turn's permitted tools. They are named to the
/// model, and the steps it writes are checked against them
/// ([`vet_plan`]).
///
/// `Err` names the failure class rather than erasing it. Whatever the
/// class, the caller proceeds without a plan; with Plan first on it then
/// holds the first edit for approval instead (#415).
async fn fetch_plan(
    cfg: &LlmConfig,
    exchange: &dyn ModelExchange,
    system_prompt: &str,
    conversation: &[Message],
    user_message: &str,
    tool_schemas: &Value,
) -> std::result::Result<Vec<Value>, PlanUnavailable> {
    let messages = one_shot_messages(conversation, None, user_message);

    let plan_instruction = plan_instruction(tool_schemas);
    let request = OneShotRequest {
        model: cfg.wire_model(),
        max_tokens: PLAN_MAX_TOKENS,
        system: vec![system_prompt.to_string(), plan_instruction],
        messages,
        effort: cfg.effective_effort(),
        thinking_off: false,
    };
    let text = exchange
        .one_shot(&request)
        .await
        .map_err(|error| match error {
            OneShotError::Transport(e) => PlanUnavailable::Transport(e),
            OneShotError::Status(code) => PlanUnavailable::Status(code),
            OneShotError::Body(e) => PlanUnavailable::BodyParse(e),
            OneShotError::Blocked(blocked) => PlanUnavailable::Blocked(blocked),
        })?
        .ok_or(PlanUnavailable::NoResponseText)?;

    let steps = vet_plan(
        parse_plan(&text).ok_or(PlanUnavailable::NoPlanBlock)?,
        tool_schemas,
    );
    // `<plan>[]</plan>` used to reach the user as a card with no steps,
    // whose Run approved nothing and then let every edit through. A plan
    // whose every step was dropped is the same: nothing is left to approve.
    if steps.is_empty() {
        return Err(PlanUnavailable::EmptyPlan);
    }
    Ok(steps)
}

/// Where a turn stands on approving edits (#415).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gate {
    /// Nothing is waiting to be approved: no gate was asked for, the
    /// approved plan covers the turn, or the held step has been approved.
    Open,
    /// Plan first is on and the model wrote no plan. The first step with a
    /// call that would change the session is held for approval.
    HoldFirstEdit,
}

/// The names in a list of tool schemas, in order.
fn tool_names(schemas: &Value) -> Vec<&str> {
    schemas
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t.get("name").and_then(Value::as_str))
        .collect()
}

/// What a turn works with: the model, the session it edits and the gate it
/// waits at. Shared by every unit of the turn, and the same for each turn of
/// an agent.
pub(crate) struct TurnContext<'a> {
    pub(crate) cfg: &'a LlmConfig,
    pub(crate) exchange: &'a dyn ModelExchange,
    pub(crate) dispatcher: &'a Arc<Mutex<ToolDispatcher>>,
    pub(crate) store: &'a Arc<Mutex<session::Store>>,
    pub(crate) clipboard: &'a Arc<Mutex<Option<tools::Clipboard>>>,
    pub(crate) plan_gate: &'a PlanGate,
}

/// What one turn is asked to do: the message and the per-turn inputs that
/// shape the prompt and the tools.
pub(crate) struct TurnRequest<'a> {
    pub(crate) plan_first: bool,
    pub(crate) user_message: String,
    pub(crate) session_ctx: Option<&'a SessionContext>,
    pub(crate) memory_store: Option<&'a memory::MemoryStore>,
    pub(crate) skill_library: Option<&'a Mutex<skills::SkillLibrary>>,
    pub(crate) profile_body: Option<&'a str>,
    pub(crate) tool_whitelist: Option<&'a [String]>,
}

/// The system prompt of a turn, and the parts the slim tool set reads.
/// Rendered once per turn, so every step of the turn carries the same text.
struct TurnPrompt {
    mode: Mode,
    base: String,
    profile: String,
    skills: String,
    /// The session block's text, and whether a list in it was cut (#573).
    session_block: String,
    block_cut: bool,
    combined: String,
}

impl TurnPrompt {
    fn assemble(
        cfg: &LlmConfig,
        request: &TurnRequest<'_>,
        mode: Mode,
        conversation: &[Message],
    ) -> Self {
        let base = base_prompt_with_budget(mode);
        let user_message = request.user_message.as_str();

        let memory_block = request.memory_store.map(|m| m.render()).unwrap_or_default();
        let skills = request
            .skill_library
            .map(|lib| {
                // Pull prior user turns out of `conversation` to form the
                // history haystack. Skills stay sticky across follow-up
                // turns even when the trigger keyword isn't repeated.
                let history: Vec<String> = conversation
                    .iter()
                    .filter(|m| m.role == Role::User)
                    .map(message_text)
                    .collect();
                let ctx = skills::TriggerContext {
                    user_message,
                    history: &history,
                    mode: Some(mode_as_str(mode)),
                };
                let guard = lib.lock().expect("skill library mutex poisoned");
                guard.render(&ctx)
            })
            .unwrap_or_default();
        // Within a budget for the provider (#573): a session too big to list
        // in full is cut, the tracks and buses the message names kept first.
        // Rendered once per turn, like the rest of `system`, so every step of
        // the turn carries the same block.
        let (session_block, block_cut) = request
            .session_ctx
            .map(|ctx| {
                let block =
                    render_block_checked(ctx, block_budget(cfg.provider.tool_set()), user_message);
                (block.text, block.cut)
            })
            .unwrap_or_default();
        let profile = request
            .profile_body
            .map(|b| {
                let defanged = b.replace("</agent-profile", "</\u{200B}agent-profile");
                format!("<agent-profile>\n{}\n</agent-profile>", defanged.trim_end())
            })
            .unwrap_or_default();
        let combined = assemble_system_prompt(&SystemPromptParts {
            base: &base,
            profile: &profile,
            skills: &skills,
            memory: &memory_block,
            context: &session_block,
        });
        Self {
            mode,
            base,
            profile,
            skills,
            session_block,
            block_cut,
            combined,
        }
    }
}

/// The tools this turn may call: every registered tool the whitelist
/// permits, in full. Built once, before the plan is requested, because
/// the plan is checked against this list (#482): a step can only name a
/// tool the turn is allowed to run. A provider that is sent fewer tools
/// trims what is *sent* from this same list after the gate. It does not
/// trim what is permitted, so the plan is vetted against the full set, not
/// the slim one: a slim turn can still call any of them.
fn permitted_tools(
    dispatcher: &Arc<Mutex<ToolDispatcher>>,
    tool_whitelist: Option<&[String]>,
) -> Value {
    let d = dispatcher.lock().expect("dispatcher mutex poisoned");
    let all = d.tool_schemas();
    match tool_whitelist {
        Some(whitelist) => filter_tool_schemas(all, whitelist),
        None => all,
    }
}

/// How the plan stage leaves the turn.
enum PlanStage {
    /// The turn is over: the user rejected the plan.
    Ended(TurnResult),
    /// Go on to the model's steps.
    Go {
        /// The user edited the plan steps before approving; their words join
        /// the user message.
        step_override: Option<String>,
        /// The tools an approved plan names, for the slim tool set: a plan
        /// that says to use `reverb` is no use if the model is then not
        /// shown it.
        plan_tool_names: String,
        gate: Gate,
    },
}

/// The plan policy: plan first when the user asked for it, or when the
/// request classified as a mashup — those are historically plan-gated and
/// stay that way.
///
/// The gate was previously reachable *only* through `Mode::Mashup`, so
/// whether you got a plan depended on how a classifier read your sentence.
/// From outside that is indistinguishable from arbitrary: the same phrasing
/// sometimes planned and sometimes just acted, with nothing to explain why.
/// `plan_first` makes it a choice.
async fn plan_stage(
    ctx: &TurnContext<'_>,
    request: &TurnRequest<'_>,
    prompt: &TurnPrompt,
    permitted: &Value,
    conversation: &Conversation,
    on_event: &mut impl FnMut(AgentEvent),
) -> Result<PlanStage> {
    let mut step_override: Option<String> = None;
    let mut gate = Gate::Open;
    let mut plan_tool_names = String::new();
    let plan_first = request.plan_first;
    if plan_first || prompt.mode == Mode::Mashup {
        match fetch_plan(
            ctx.cfg,
            ctx.exchange,
            &prompt.combined,
            conversation.messages(),
            &request.user_message,
            permitted,
        )
        .await
        {
            Ok(steps) => {
                plan_tool_names = steps
                    .iter()
                    .filter_map(|step| step.get("tool").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join(" ");
                // Block until the frontend answers via `approve_plan` or
                // `reject_plan`, or time out after 5 minutes.
                match approval::ask(on_event, steps, ctx.plan_gate).await? {
                    Answer::Reject => {
                        on_event(AgentEvent::PlanRejected);
                        return Ok(PlanStage::Ended(TurnResult::default()));
                    }
                    Answer::Approve => {}
                    Answer::Revise(text) => step_override = Some(text),
                }
            }
            // No plan, for any reason. With Plan first on, the user asked
            // for no edit to run unapproved, so the gate moves to the
            // first step that would change the session and shows its
            // concrete tool calls instead (#415). A mashup request with
            // Plan first off keeps the notice and no gate: that guarantee
            // is tied to the user's explicit choice.
            //
            // Every class lands here: a transport failure, a non-2xx, a
            // body that would not parse, a response with no text, a
            // response with no `<plan>` block, and a plan with no steps.
            // Only the last two are the model choosing not to plan; the
            // rest are faults. Either way the checkpoint the user asked
            // for is kept, and neither is silent (#267).
            //
            // Except a ChatGPT plan failure that waiting will not fix: the
            // turn ends with it (see `PlanUnavailable::Blocked`).
            Err(PlanUnavailable::Blocked(blocked)) => return Err(Error::PlanUsage(blocked)),
            Err(reason) => {
                let first_edit_held = plan_first;
                tracing::warn!(
                    reason = %reason,
                    plan_first,
                    first_edit_held,
                    mode = mode_as_str(prompt.mode),
                    "no plan was produced"
                );
                on_event(AgentEvent::PlanUnavailable {
                    reason: reason.to_string(),
                    first_edit_held,
                });
                if first_edit_held {
                    gate = Gate::HoldFirstEdit;
                }
            }
        }
    }
    Ok(PlanStage::Go {
        step_override,
        plan_tool_names,
        gate,
    })
}

/// Which tools, and which system prompt, a request of this turn carries.
///
/// A provider for small-context models is sent a core plus the tools this
/// message points at, in a shorter form (#395). Worked out once per turn so
/// every round trip carries the same tools in the same order: a local server
/// then keeps the prompt it has already processed. The full path is
/// untouched, which is what keeps Anthropic's prompt cache valid.
///
/// The tools it was not sent are named in one line at the end of the system
/// prompt, from the same selection, so the model knows they exist and can
/// call them by name. Appended here, after the prompt the plan request used,
/// because only now is the selection made.
///
/// Asked again when a provider that learns something from its server
/// mid-turn changes how many tools it is sent (the ChatGPT plan's ladder,
/// `LlmProvider::adapt_after_refusal`): the choice is made again then, from
/// the same permitted list.
struct ToolOffer<'a> {
    cfg: &'a LlmConfig,
    prompt: &'a TurnPrompt,
    permitted: Value,
    /// What the slim tool set reads to see which tools were asked for: the
    /// words the user sent, an edited plan if they changed one, and the
    /// tools an approved plan named.
    mention_text: String,
}

impl ToolOffer<'_> {
    fn select(&self, conversation: &[Message]) -> (Value, String) {
        let prompt = self.prompt;
        let (tools, note) = match self.cfg.provider.tool_set() {
            ToolSet::Full => (self.permitted.clone(), None),
            ToolSet::Slim => {
                let selection = tool_selection::slim_tool_schemas(
                    self.permitted.clone(),
                    &self.mention_text,
                    // Not the memory or session blocks: track names and effect
                    // kinds there would pull in tools nobody asked for.
                    &[
                        prompt.base.as_str(),
                        prompt.profile.as_str(),
                        prompt.skills.as_str(),
                    ],
                    conversation,
                    // A block that cut a list names `list_session` to reach
                    // the rest (#618), so the model is sent that tool first.
                    if prompt.block_cut {
                        tool_selection::PINNED_WHEN_BLOCK_CUT
                    } else {
                        &[]
                    },
                    // The block and the tools share the request: what the
                    // block takes past its allowance comes off the tools.
                    tool_selection::slim_tools_budget(prompt.session_block.len()),
                );
                let note = selection.names_note();
                (selection.tools, note)
            }
        };
        let system = match note {
            Some(note) => format!("{}\n\n{note}", prompt.combined),
            None => prompt.combined.clone(),
        };
        (tools, system)
    }

    /// Slim with every tool in it is the full list with shorter words: the
    /// same offer, not a smaller one.
    fn is_everything(&self, tools: &Value) -> bool {
        self.cfg.provider.tool_set() == ToolSet::Slim
            && tool_names(tools) == tool_names(&self.permitted)
    }
}

/// What the next request of the turn carries, and how often it has been
/// changed or tried again.
struct Sending {
    tool_schemas: Value,
    request_prompt: String,
    /// How many times a refusal has changed the provider in this turn, and so
    /// the request. Each change is a request that is different from the last,
    /// and a provider has finitely many, so this ends; the bound is for a
    /// provider that does not keep its promise.
    adaptations: usize,
    /// Whether the step being sent has already been tried a second time after
    /// a transient failure in its stream. At most once.
    step_retried: bool,
}

const MAX_ADAPTATIONS: usize = 6;

/// One model step: build the request, send it, and handle a refusal or an
/// interrupted stream. `Ok(None)` means the request was changed or the step
/// is to be tried again: send the next request of `sending`.
async fn next_step(
    ctx: &TurnContext<'_>,
    offer: &ToolOffer<'_>,
    conversation: &mut Conversation,
    summarising: bool,
    sending: &mut Sending,
    on_event: &mut impl FnMut(AgentEvent),
) -> Result<Option<Step>> {
    let cfg = ctx.cfg;
    let exchange = ctx.exchange;
    // 2. Build and send the streaming request.
    let wire_model = cfg.wire_model();
    let tool_choice = if summarising {
        ToolChoice::NONE
    } else {
        ToolChoice::AUTO
    };
    let request_struct = build_request(
        &wire_model,
        &sending.request_prompt,
        &sending.tool_schemas,
        conversation.messages(),
        tool_choice,
        cfg.effective_effort(),
    );
    // Provider-specific wire serialisation. Anthropic + OpenRouter
    // pass `MessagesRequest` through verbatim; OpenAI translates to
    // chat-completions JSON.
    let request_body = exchange.request_body(&request_struct);
    match step_streaming(exchange, &request_body, on_event).await? {
        Exchanged::Step(step) => {
            sending.step_retried = false;
            Ok(Some(step))
        }
        Exchanged::Refused(refusal) => {
            // A provider that can ask for something else (the ChatGPT
            // plan's ladder of tool layouts, its reasoning) is given the
            // refusal first. If it changed itself, the same request built
            // again is a different one: send that, never this body again.
            // What it changed may be the `system` or the `tools` the
            // thinking so far was produced under, so it is dropped
            // (CLAUDE.md, the thinking rule), and the tools are chosen
            // again for what it asks now.
            if sending.adaptations < MAX_ADAPTATIONS {
                if let Some(adaptation) = exchange.adapt(&refusal) {
                    let mut adaptation = adaptation;
                    // What the provider changed may leave the request as
                    // it was (the slim tool list of a registry of one tool
                    // is the full one). That is the body just refused, and
                    // it is not sent again: the provider is asked to step
                    // further, until the body differs or it has no step
                    // left.
                    let different = loop {
                        sending.adaptations += 1;
                        // Formatted here, not in the macro, which skips
                        // its fields when nothing listens.
                        let adaptation_name = format!("{adaptation:?}");
                        let request_id = refusal.request_id.as_deref().unwrap_or("-");
                        tracing::warn!(
                            status = refusal.status,
                            request_id = request_id,
                            adaptation = %adaptation_name,
                            "the provider refused the request; sending a different one"
                        );
                        conversation.invalidate_thinking();
                        (sending.tool_schemas, sending.request_prompt) =
                            offer.select(conversation.messages());
                        let next = exchange.request_body(&build_request(
                            &wire_model,
                            &sending.request_prompt,
                            &sending.tool_schemas,
                            conversation.messages(),
                            tool_choice,
                            cfg.effective_effort(),
                        ));
                        if next != request_body && !offer.is_everything(&sending.tool_schemas) {
                            break true;
                        }
                        match sending.adaptations < MAX_ADAPTATIONS {
                            true => match exchange.adapt(&refusal) {
                                Some(further) => adaptation = further,
                                None => break false,
                            },
                            false => break false,
                        }
                    };
                    if different {
                        return Ok(None);
                    }
                }
            }
            Err(exchange.refusal_error(&refusal))
        }
        // A transient failure in the stream, before any of the step was
        // shown or run: the same request, once, after a pause.
        Exchanged::Interrupted(error) => {
            if sending.step_retried {
                return Err(error);
            }
            sending.step_retried = true;
            tokio::time::sleep(exchange.retry_delay()).await;
            Ok(None)
        }
    }
}

/// Append the assistant turn (with all its blocks) to history so the next
/// API call sees it.
///
/// The model's thinking goes in with them, first where it came first,
/// because a request that replays a tool call without the thinking that led
/// to it loses that reasoning — and the API asks for the blocks back
/// unmodified. Only for a provider whose server issued them, and only a
/// thinking block that has a signature: without one the server cannot verify
/// it.
fn record_assistant(
    conversation: &mut Conversation,
    keep_thinking: bool,
    blocks: &[StepBlock],
    summarising: bool,
) {
    let assistant_blocks: Vec<ContentBlock> = blocks
        .iter()
        .filter_map(|b| match b {
            StepBlock::Text(t) if !t.is_empty() => Some(ContentBlock::Text { text: t.clone() }),
            StepBlock::Thinking {
                thinking,
                signature,
            } if keep_thinking && !signature.is_empty() => Some(ContentBlock::Thinking {
                thinking: thinking.clone(),
                signature: signature.clone(),
            }),
            StepBlock::RedactedThinking(data) if keep_thinking && !data.is_empty() => {
                Some(ContentBlock::RedactedThinking { data: data.clone() })
            }
            // The last request offers no tools. A provider that
            // ignores that and calls one anyway has the call left
            // out of the history, since nothing will answer it.
            StepBlock::ToolUse {
                id,
                name,
                args_json,
                extra_content,
            } if !summarising => Some(ContentBlock::ToolUse {
                id: id.clone(),
                name: name.clone(),
                // We re-serialise the parsed args (or empty object)
                // so the conversation stores valid JSON regardless
                // of what the model streamed.
                input: serde_json::from_str::<Value>(args_json)
                    .unwrap_or_else(|_| Value::Object(serde_json::Map::default())),
                extra_content: extra_content.clone(),
            }),
            _ => None,
        })
        .collect();
    conversation.store_assistant(assistant_blocks);
}

/// What a turn has done so far, across its steps.
#[derive(Default)]
struct Progress {
    total_tool_calls: usize,
    /// Consecutive validation failures *for the same call site*, so the
    /// model gets exactly one retry per tool_use before we bail.
    consecutive_validation_errors: usize,
    node_ids_emitted: Vec<session::NodeId>,
    /// Assistant text across all loop iterations. The "final" assistant text
    /// the user sees is the LAST iteration's text (after all tool calls), but
    /// earlier iterations may also emit text the caller streamed; we
    /// concatenate so `TurnResult` matches the rebuilt-from-events
    /// reconstruction.
    accumulated_text: String,
}

impl Progress {
    fn into_result(self, stop_reason: Option<String>) -> TurnResult {
        TurnResult {
            text: self.accumulated_text,
            stop_reason,
            node_ids: self.node_ids_emitted,
        }
    }
}

/// The tool budget policy. The budget is checked on the whole step *before*
/// anything in it dispatches, so a model that proposes a step that would go
/// past it never gets the call that crosses it invoked. A step is refused
/// whole rather than run part way: its calls were written to go together,
/// and the budget is runaway protection, not a meter to spend to the last
/// unit.
///
/// This is not an error. The edits already made stay as the undoable nodes
/// they are, so ending the turn in `Err` after them told the user their
/// request failed when most of it had been done, and left the model's reply
/// unsaid (#439). Each call is answered "not run", so the history stays
/// valid (a `tool_use` with no `tool_result` is a 400) and every badge
/// resolves, and the next request, with tools off, is the model's account of
/// what was done and what is left.
///
/// Returns the step back when it is within the budget.
fn within_tool_budget<'h>(
    on_event: &mut impl FnMut(AgentEvent),
    pending: PendingStep<'h>,
    total_tool_calls: usize,
    step_calls: usize,
) -> Option<PendingStep<'h>> {
    if total_tool_calls + step_calls > MAX_TOOL_CALLS_PER_TURN {
        approval::not_run(on_event, pending, &budget_reached_result(), None);
        return None;
    }
    Some(pending)
}

/// The last request of a turn that spent its tool budget. Its text is the
/// summary; this is where the turn ends.
fn end_with_summary(
    conversation: &mut Conversation,
    on_event: &mut impl FnMut(AgentEvent),
    tool_uses: &Calls,
    text_this_message: &str,
    progress: &mut Progress,
) {
    // Tools were off, so a call here means the provider ignored
    // that. It was announced as it streamed, so its badge is
    // resolved; it is not run and not in the history.
    for (id, _, _) in tool_uses {
        on_event(AgentEvent::ToolCallNotRun { id: id.clone() });
    }
    // A reply with no words would leave the user with neither
    // the work they asked for nor a reason why.
    if text_this_message.is_empty() {
        let notice = budget_notice();
        on_event(AgentEvent::TextDelta(notice.clone()));
        progress.accumulated_text.push_str(&notice);
        conversation.store_assistant(vec![ContentBlock::Text { text: notice }]);
    }
    on_event(AgentEvent::Done);
}

/// The `stop_reason` the Anthropic API ends a streamed response with when
/// its safety classifiers stop the model. It arrives as an ordinary
/// `message_delta`, often with no content at all.
const REFUSAL: &str = "refusal";

/// The `stop_reason` of a reply the provider cut off at its output limit
/// (`finish_reason: "length"` on the OpenAI-style providers, mapped to this
/// by `map_finish_reason`). Ending the turn on it as on `end_turn` showed a
/// reply cut off mid-sentence as a finished one (#1454).
const LENGTH_LIMIT: &str = "max_tokens";

/// What the user is shown under a reply cut off at the length limit.
const LENGTH_NOTICE: &str =
    "The reply reached the model's length limit and was cut off here. Ask it to continue.";

/// A step the model refused. Ending the turn the way an ordinary reply
/// does left the user looking at an empty reply, with no reason given.
///
/// Nothing the step asked for is run: a call cut off by a refusal is not a
/// call the model finished writing. The calls are left out of the history,
/// so no `tool_use` waits for a `tool_result`, and their badges resolve.
/// The user's message comes back off the end of the conversation when
/// nothing answered it, so the next message is not joined onto the refused
/// one and refused with it. The notice is shown but not stored: the model
/// did not write it.
fn end_refused(
    conversation: &mut Conversation,
    on_event: &mut impl FnMut(AgentEvent),
    blocks: &[StepBlock],
    text_this_message: &str,
    sent_text: &str,
    progress: &mut Progress,
) {
    for block in blocks {
        if let StepBlock::ToolUse { id, .. } = block {
            on_event(AgentEvent::ToolCallNotRun { id: id.clone() });
        }
    }
    let texts: Vec<ContentBlock> = blocks
        .iter()
        .filter_map(|b| match b {
            StepBlock::Text(t) if !t.is_empty() => Some(ContentBlock::Text { text: t.clone() }),
            _ => None,
        })
        .collect();
    if texts.is_empty() {
        conversation.withdraw_user_text(sent_text);
    } else {
        conversation.store_assistant(texts);
        progress.accumulated_text.push_str(text_this_message);
    }
    let notice = refusal_notice(progress.total_tool_calls > 0);
    let notice = if text_this_message.is_empty() {
        notice
    } else {
        format!("\n\n{notice}")
    };
    on_event(AgentEvent::TextDelta(notice.clone()));
    progress.accumulated_text.push_str(&notice);
    on_event(AgentEvent::Done);
}

/// What the user is shown when the model refuses a request. `ran`: steps
/// before the refused one ran tools.
fn refusal_notice(ran: bool) -> String {
    let mut notice =
        String::from("The model declined to continue with this request, so it stopped here.");
    if ran {
        notice.push_str(" What already ran is applied and can be undone.");
    }
    notice.push_str(" Try rephrasing the request.");
    notice
}

/// How the held-step policy leaves a step.
enum HeldStep<'h> {
    /// The step runs. `gate` is where the turn stands now: opened if the
    /// user approved the held step.
    Run {
        pending: PendingStep<'h>,
        gate: Gate,
    },
    /// The user rewrote the step; nothing runs and the model proposes again.
    Revised,
    /// The user declined it; its calls were answered and the turn ends.
    Declined,
}

/// With Plan first on and no plan, the first step with a call that would
/// change the session is held here: after the budget check, before anything
/// in it dispatches, with the assistant message already recorded so the
/// `tool_result`s can pair with it. The calls were announced as they
/// streamed, so their badges already exist; every path out answers each one.
async fn hold_first_edit<'h>(
    ctx: &TurnContext<'_>,
    tool_uses: &Calls,
    allowed_tools: Option<&std::collections::HashSet<String>>,
    user_message: &str,
    mut pending: PendingStep<'h>,
    on_event: &mut impl FnMut(AgentEvent),
) -> Result<HeldStep<'h>> {
    // Decided under the dispatcher lock, which is dropped before
    // the await that waits for the user.
    let held = {
        let d = ctx.dispatcher.lock().expect("dispatcher mutex poisoned");
        approval::held_step(&d, tool_uses, allowed_tools, user_message)
    };
    let Some(steps) = held else {
        return Ok(HeldStep::Run {
            pending,
            gate: Gate::HoldFirstEdit,
        });
    };
    let answer = {
        let waiting = pending.awaiting_approval();
        let answer = approval::ask(on_event, steps, ctx.plan_gate).await;
        pending = waiting.resume();
        answer
    };
    match answer {
        // This step runs, and so does the rest of the turn,
        // as after an approved plan.
        Ok(Answer::Approve) => Ok(HeldStep::Run {
            pending,
            gate: Gate::Open,
        }),
        Ok(Answer::Reject) => {
            approval::not_run(on_event, pending, approval::DECLINED, None);
            on_event(AgentEvent::PlanRejected);
            Ok(HeldStep::Declined)
        }
        // The user rewrote the step. Running the held calls
        // would apply the very thing they just changed, so
        // nothing runs: the model gets their words and
        // proposes again, and that proposal is held in turn.
        // Every edit that runs is one the user saw as shown.
        Ok(Answer::Revise(guidance)) => {
            approval::not_run(on_event, pending, approval::REVISED, Some(guidance));
            Ok(HeldStep::Revised)
        }
        Err(e) => {
            approval::not_run(on_event, pending, approval::TIMED_OUT, None);
            Err(e)
        }
    }
}

/// Runs `f`, a tool call, telling tokio first that this thread will block:
/// a tool may render, decode or stretch for minutes, and the turn runs as an
/// async task, so without this it would hold one of the runtime's few worker
/// threads the whole time, and on a hosted server two users' heavy tools
/// could stall every request. The call stays on this thread, so the scopes
/// the dispatcher sets per thread (storage gate, meters, path guard) hold.
/// A current-thread runtime, or none, cannot hand its work on: there `f`
/// just runs.
fn off_the_async_workers<R>(f: impl FnOnce() -> R) -> R {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(f)
        }
        _ => f(),
    }
}

/// Dispatch the calls of a step in order, answering each one, then finish
/// the step. Explicit completion preserves actual results before any
/// unreached calls.
fn dispatch_step(
    ctx: &TurnContext<'_>,
    tool_uses: &Calls,
    mut pending: PendingStep<'_>,
    allowed_tools: Option<&std::collections::HashSet<String>>,
    user_message: &str,
    progress: &mut Progress,
    on_event: &mut impl FnMut(AgentEvent),
) -> Result<()> {
    for (id, name, args_json) in tool_uses {
        progress.total_tool_calls += 1;

        let args: Value = match parse_tool_args(args_json) {
            Ok(v) => v,
            Err(e) => {
                progress.consecutive_validation_errors += 1;
                on_event(AgentEvent::ToolCallEnd {
                    id: id.clone(),
                    ok: false,
                    view: None,
                });
                if progress.consecutive_validation_errors > 1 {
                    close_failed_step(
                        on_event,
                        pending,
                        format!("tool args were not valid JSON: {e}. {TURN_STOPPED}"),
                    );
                    return Err(Error::ToolValidation(format!(
                        "tool {name} args malformed twice; bailing: {e}"
                    )));
                }
                pending.answer(
                    format!(
                        "tool args were not valid JSON: {e}. retry once with a valid JSON object."
                    ),
                    Some(true),
                );
                continue;
            }
        };

        // The dispatcher is locked only to admit the call. A tool that
        // runs off the store lock (`Tool::runs_off_the_lock`) then runs
        // with no lock held at all, so the window's reads of the
        // session are not parked behind a time-stretch, and its result
        // is published only if the session did not change meanwhile
        // (#421); every other tool runs under the store and
        // clipboard locks as before. See `tools::shared`.
        let tools::Dispatched { result, moved_head } = off_the_async_workers(|| {
            tools::Shared {
                dispatcher: ctx.dispatcher.as_ref(),
                store: ctx.store.as_ref(),
                clipboard: ctx.clipboard.as_ref(),
            }
            .dispatch(name, args, user_message, allowed_tools)
        });

        // The window moves its head, and the path undo walks, on this
        // event, so it names the head the store is on after the call,
        // as the dispatch read it, and only when the call moved it
        // (#594). Not the tool's `node_id`: `name_node` returns the node
        // it labelled, and `apply_diff` and `apply_recipe` move the head
        // without returning one. Sent whatever the result, since a call
        // that moved the head and then failed still moved it.
        if let Some(head) = moved_head {
            on_event(AgentEvent::NodeCreated(head));
            progress.node_ids_emitted.push(head);
        }

        match result {
            Err(tools::DispatchError::NotPermitted(tool)) => {
                // A disabled capability, not a malformed call (#238).
                //
                // Deliberately outside the validation-retry budget:
                // that budget exists because a model repeating the
                // *same* bad arguments will not fix itself, and two
                // strikes ends the turn. A refusal is different —
                // the right response is to choose another tool, and
                // a model that tried two disabled ones would
                // otherwise have the whole turn aborted. The
                // per-turn call budget still bounds a model that
                // keeps asking.
                on_event(AgentEvent::ToolCallEnd {
                    id: id.clone(),
                    ok: false,
                    view: None,
                });
                pending.answer(
                    format!(
                        "`{tool}` is turned off for this turn. Do not try it again; \
                         use one of the tools you were given, or say what you would \
                         need enabled."
                    ),
                    Some(true),
                );
            }
            Err(dispatch_err) => {
                // Schema validation failure or unknown tool. Surface
                // to the model as a tool_result error and let it
                // retry once.
                progress.consecutive_validation_errors += 1;
                on_event(AgentEvent::ToolCallEnd {
                    id: id.clone(),
                    ok: false,
                    view: None,
                });
                if progress.consecutive_validation_errors > 1 {
                    close_failed_step(on_event, pending, format!("{dispatch_err}\n{TURN_STOPPED}"));
                    return Err(Error::ToolValidation(format!(
                        "tool {name} failed validation twice: {dispatch_err}"
                    )));
                }
                pending.answer(format!("{dispatch_err}"), Some(true));
            }
            Ok(ToolResult::Ok(value)) => {
                progress.consecutive_validation_errors = 0;
                let result = ToolResult::Ok(value);
                let (view, view_only) = tool_view(ctx.dispatcher, name, &result);
                on_event(AgentEvent::ToolCallEnd {
                    id: id.clone(),
                    ok: true,
                    view,
                });
                // Order matters: the view has its copy now, so the
                // chart's bulk can come out of the model's copy.
                let ToolResult::Ok(mut value) = result else {
                    unreachable!("built as Ok just above")
                };
                strip_view_only_fields(&mut value, view_only);
                pending.answer(
                    serde_json::to_string(&value).unwrap_or_else(|_| "{}".to_string()),
                    None,
                );
            }
            Ok(ToolResult::Error(msg)) => {
                progress.consecutive_validation_errors = 0;
                let result = ToolResult::Error(msg);
                let (view, _) = tool_view(ctx.dispatcher, name, &result);
                on_event(AgentEvent::ToolCallEnd {
                    id: id.clone(),
                    ok: false,
                    view,
                });
                let ToolResult::Error(msg) = result else {
                    unreachable!("built as Error just above")
                };
                pending.answer(msg, Some(true));
            }
        }
    }

    // The user-role message carrying tool_result blocks: per
    // Anthropic's conversation shape, tool_result lives in a `user`
    // message that immediately follows the assistant's tool_use.
    pending.finish();
    Ok(())
}

/// Run a single agent turn. See [`crate::Agent::turn`] for behaviour.
///
/// This is a free function (rather than an `Agent` method) so the
/// borrow checker can hold a `&mut Conversation` for the conversation
/// while keeping the dispatcher / store in the
/// `Arc<Mutex<_>>`s the spec mandates. Mixing `&mut self` on `Agent`
/// with the mutex guards leads to awkward lifetimes.
///
/// The turn is the order of its policies: classify and assemble the prompt,
/// [`plan_stage`], then per model step [`next_step`], the summary request
/// once the budget is spent ([`end_with_summary`]), [`within_tool_budget`],
/// [`hold_first_edit`] and [`dispatch_step`]. Each writes the history through
/// the conversation's operations.
pub(crate) async fn run_turn<F>(
    ctx: &TurnContext<'_>,
    conversation: &mut Conversation,
    request: TurnRequest<'_>,
    mut on_event: F,
) -> Result<TurnResult>
where
    F: FnMut(AgentEvent),
{
    // M27: classify the user message to select the system prompt and
    // decide whether to gate on plan approval.
    let mode = classify_mode(
        ctx.cfg,
        ctx.exchange,
        &request.user_message,
        conversation.messages(),
    )
    .await;
    let prompt = TurnPrompt::assemble(ctx.cfg, &request, mode, conversation.messages());
    let permitted = permitted_tools(ctx.dispatcher, request.tool_whitelist);

    let (step_override, plan_tool_names, mut gate) = match plan_stage(
        ctx,
        &request,
        &prompt,
        &permitted,
        conversation,
        &mut on_event,
    )
    .await?
    {
        PlanStage::Ended(result) => return Ok(result),
        PlanStage::Go {
            step_override,
            plan_tool_names,
            gate,
        } => (step_override, plan_tool_names, gate),
    };

    // 1. Push the user turn onto the running conversation.
    //
    // First, drop the thinking that earlier turns left in it. `system` and
    // `tools` were rebuilt above for this turn, and a thinking block only
    // stays valid under the prefix it was produced with: replayed under
    // this one it is a 400 on the 5.x models. See `Conversation::invalidate_thinking`.
    conversation.invalidate_thinking();
    // And a provider's per-call extras (#1450): they are wanted back only
    // within the turn that made them, and only by that provider.
    conversation.drop_call_extras();
    // Save a copy before `user_message` is consumed by the ContentBlock move.
    let user_msg_saved = request.user_message.clone();
    // If the user edited the plan steps before approving, merge the override
    // into the same user message to avoid consecutive Role::User turns, which
    // the Anthropic API rejects with 400 Bad Request.
    let user_text = if let Some(override_text) = step_override {
        format!("{}\n\n{override_text}", request.user_message)
    } else {
        request.user_message
    };
    let mention_text = format!("{user_text} {plan_tool_names}");
    // Kept to take the message back off the conversation if the model
    // refuses it (see `end_refused`).
    let sent_text = user_text.clone();
    // Joins a trailing user message rather than following it: after a
    // declined step the conversation ends in the `tool_result`s that
    // answered it, and a second user message in a row is rejected.
    conversation.push_user_text(user_text);

    let offer = ToolOffer {
        cfg: ctx.cfg,
        prompt: &prompt,
        permitted,
        mention_text,
    };
    let (tool_schemas, request_prompt) = offer.select(conversation.messages());
    let mut sending = Sending {
        tool_schemas,
        request_prompt,
        adaptations: 0,
        step_retried: false,
    };

    // The same whitelist, as a set, for the dispatch-time check (#238).
    //
    // Trimming the schema list is a hint: it tells a well-behaved model
    // what to ask for. It is not a control. A model on an
    // OpenAI-compatible or Ollama endpoint that names a filtered-out
    // tool anyway used to get it executed, and meta-tools that build
    // their own dispatcher bypassed the restriction outright — so
    // unticking `render_final` did not stop `batch_apply` from calling
    // it with an unconstrained absolute `out_path`.
    let allowed_tools: Option<std::collections::HashSet<String>> =
        request.tool_whitelist.map(|w| w.iter().cloned().collect());

    let mut progress = Progress::default();
    // Set once a step has been refused for going past the tool budget.
    // The next request is the last of the turn: tools off, so the model
    // can only say what it did and what is left (#439).
    let mut summarising = false;

    loop {
        let Some(step) = next_step(
            ctx,
            &offer,
            conversation,
            summarising,
            &mut sending,
            &mut on_event,
        )
        .await?
        else {
            continue;
        };
        let Step {
            blocks,
            stop_reason,
            text: text_this_message,
        } = step;

        if stop_reason.as_deref() == Some(REFUSAL) {
            end_refused(
                conversation,
                &mut on_event,
                &blocks,
                &text_this_message,
                &sent_text,
                &mut progress,
            );
            return Ok(progress.into_result(stop_reason));
        }

        // 4. Append the assistant turn (with all its blocks) to history
        //    so the next API call sees it.
        record_assistant(
            conversation,
            ctx.exchange.replays_thinking(),
            &blocks,
            summarising,
        );
        progress.accumulated_text.push_str(&text_this_message);

        // 5. If the model used tools, dispatch them and iterate.
        let tool_uses: Vec<(String, String, String)> = blocks
            .iter()
            .filter_map(|b| match b {
                StepBlock::ToolUse {
                    id,
                    name,
                    args_json,
                    ..
                } => Some((id.clone(), name.clone(), args_json.clone())),
                _ => None,
            })
            .collect();

        if summarising {
            end_with_summary(
                conversation,
                &mut on_event,
                &tool_uses,
                &text_this_message,
                &mut progress,
            );
            return Ok(progress.into_result(stop_reason));
        }

        if tool_uses.is_empty() {
            if stop_reason.as_deref() == Some(LENGTH_LIMIT) {
                // Shown, not stored: the model did not write it (#1454).
                let notice = if text_this_message.is_empty() {
                    LENGTH_NOTICE.to_string()
                } else {
                    format!("\n\n{LENGTH_NOTICE}")
                };
                on_event(AgentEvent::TextDelta(notice.clone()));
                progress.accumulated_text.push_str(&notice);
            }
            on_event(AgentEvent::Done);
            return Ok(progress.into_result(stop_reason));
        }

        // It sits before the held-step gate on purpose: a step that will
        // not run is not put to the user for approval.
        let pending = conversation.pending_step(tool_uses.iter().map(|(id, _, _)| id.clone()));
        let Some(mut pending) = within_tool_budget(
            &mut on_event,
            pending,
            progress.total_tool_calls,
            tool_uses.len(),
        ) else {
            summarising = true;
            continue;
        };

        if gate == Gate::HoldFirstEdit {
            match hold_first_edit(
                ctx,
                &tool_uses,
                allowed_tools.as_ref(),
                &user_msg_saved,
                pending,
                &mut on_event,
            )
            .await?
            {
                HeldStep::Run {
                    pending: run,
                    gate: now,
                } => {
                    pending = run;
                    gate = now;
                }
                HeldStep::Revised => continue,
                HeldStep::Declined => return Ok(progress.into_result(stop_reason)),
            }
        }

        dispatch_step(
            ctx,
            &tool_uses,
            pending,
            allowed_tools.as_ref(),
            &user_msg_saved,
            &mut progress,
            &mut on_event,
        )?;
        // Iterate: the next round-trip lets the model react to the
        // tool results.
    }
}

/// A tool call's arguments, from the JSON the stream delivered.
///
/// A call with no arguments arrives with no `input_json_delta` at all, or
/// with an empty one, so the accumulated text is empty. That is `{}`, not
/// malformed JSON. Parsing it as JSON failed with "EOF while parsing", the
/// call was reported as malformed, and a second such call ended the whole
/// turn with an error (#409).
pub(crate) fn parse_tool_args(args_json: &str) -> serde_json::Result<Value> {
    if args_json.trim().is_empty() {
        return Ok(Value::Object(serde_json::Map::new()));
    }
    serde_json::from_str(args_json)
}

/// Build the outgoing request. Keeps the system prompt + tool schemas
/// `cache_control: ephemeral` so they're cached server-side across the
/// many round trips a tool-using turn makes.
///
/// `wire_model` is the provider-translated model id (Anthropic uses the
/// canonical id as-is; OpenRouter prepends `anthropic/`). The caller
/// computes it once per turn iteration via [`LlmConfig::wire_model`].
///
/// `tool_choice` is `AUTO` for a turn's steps and `NONE` for the last
/// request after the tool budget is spent. The tools are sent either way:
/// the history holds tool calls and their results, which Anthropic
/// rejects when no tools are defined.
fn build_request<'a>(
    wire_model: &'a str,
    system_prompt: &'a str,
    tool_schemas: &Value,
    conversation: &'a [Message],
    tool_choice: ToolChoice,
    effort: Option<Effort>,
) -> MessagesRequest<'a> {
    MessagesRequest {
        model: wire_model,
        max_tokens: max_tokens_for(DEFAULT_MAX_TOKENS, effort),
        system: vec![SystemBlock {
            kind: "text",
            text: system_prompt,
            cache_control: Some(CacheControl::EPHEMERAL),
        }],
        messages: conversation,
        tools: Some(attach_cache_control_to_tools(tool_schemas.clone())),
        tool_choice: Some(tool_choice),
        stream: true,
        output_config: effort.map(OutputConfig::effort),
    }
}

/// What the model is told for each call of a step that went past the tool
/// budget: it was not run, nothing changed, and the next thing to do is
/// tell the user where things stand.
fn budget_reached_result() -> String {
    format!(
        "Not run: this request has used its budget of {MAX_TOOL_CALLS_PER_TURN} tool calls, so \
         this call was not made and changed nothing. Make no more tool calls in this reply. \
         Tell the user what has been done and what is left, so they can ask you to continue."
    )
}

/// What a failing call is told when its failure is the second in a row and
/// ends the turn, after what went wrong. The model reads it with the user's
/// next message, so it says what happened and not to repeat it.
const TURN_STOPPED: &str = "This is the second failed call in a row, so the turn was stopped. \
     Do not send the same arguments again; check them against the tool's schema.";

/// What the calls of a step that a failing call cut short are told: they
/// come after it in the same message, were never reached, and changed
/// nothing.
const STEP_STOPPED: &str = "Not run: an earlier call in this step failed twice in a row, \
     so the turn was stopped before this call was made. It changed nothing.";

/// Answer every call of a step whose turn is about to end in an error, so
/// the history it leaves behind is valid for the next message (#486).
///
/// The assistant message holding the step's `tool_use`s is already stored
/// and must stay as it is: the history is append-only within a turn, so
/// that thinking blocks stay in the prefix they were signed under (#484),
/// and nothing is rolled back. What is missing is the answer to it, which
/// is one user message with a `tool_result` for each call, in the order the
/// calls were made:
///
/// `pending` retains the results of earlier calls, which already ran, then
/// answers the failing call with `failure` and every unreached call as not run.
/// The caller already ended the failing badge; this resolves the others.
///
/// The user's next message then joins this message, after its results, as
/// [`crate::conversation::Conversation::push_user_text`] does for every turn that ended on one.
fn close_failed_step(
    on_event: &mut impl FnMut(AgentEvent),
    mut pending: crate::conversation::PendingStep<'_>,
    failure: String,
) {
    pending.answer(failure, Some(true));
    approval::not_run(on_event, pending, STEP_STOPPED, None);
}

/// What the user is shown when the model, asked to summarise after the
/// budget ran out, said nothing.
fn budget_notice() -> String {
    format!(
        "I stopped after reaching the limit of {MAX_TOOL_CALLS_PER_TURN} tool calls for one \
         request. What already ran is applied and can be undone; ask me to continue to do the rest."
    )
}

/// Decorate the LAST tool entry with `cache_control: ephemeral`. The
/// Anthropic cache key extends from the start of the request through
/// the final block tagged `cache_control`, so marking the last tool
/// covers the prompt + entire tool list as one cacheable prefix.
fn attach_cache_control_to_tools(mut tools: Value) -> Value {
    if let Some(arr) = tools.as_array_mut() {
        if let Some(last) = arr.last_mut() {
            if let Some(obj) = last.as_object_mut() {
                obj.insert(
                    "cache_control".to_string(),
                    serde_json::json!({ "type": "ephemeral" }),
                );
            }
        }
    }
    tools
}

pub(crate) fn error_message(err: &ApiError) -> String {
    err.message.clone()
}

/// What the window draws for a call, and the result fields only it needs,
/// from the tool that ran (#1388): [`tools::Tool::view`] and
/// [`tools::Tool::view_only_fields`].
///
/// Asking the tool, rather than reading the result, is the point: this used
/// to turn any result tagged `"type": "spectrum"` or `"audition"`, and any
/// error that began with a transcribe marker, into a card, whichever tool
/// sent it, so an MCP server's result could open a player on a path it
/// chose. A tool the dispatcher no longer knows has no view.
fn tool_view(
    dispatcher: &Mutex<ToolDispatcher>,
    name: &str,
    result: &ToolResult,
) -> (Option<crate::ToolView>, &'static [&'static str]) {
    let d = dispatcher.lock().expect("dispatcher mutex poisoned");
    match d.get(name) {
        Some(tool) => (tool.view(result), tool.view_only_fields()),
        None => (None, &[]),
    }
}

/// Drop the view's payload from the copy the model reads.
///
/// A tool result is one document serving two audiences. `plot_spectrum`
/// returns 2048 `{hz, db}` pairs because the chart needs every bin; at
/// 44.1 kHz that is ~83 KB of JSON, about 24k tokens, and the model
/// cannot read a spectrum out of it. Worse, a tool result stays in the
/// conversation, so the cost is paid again on every later round trip.
/// `audition_effect`'s `path` goes for a different reason: an absolute path
/// to an excerpt WAV is something the window can open and the model can only
/// read aloud into the transcript, which is what #258 reports.
///
/// Called only after the view has been taken; doing it in the other order
/// would strip the data out from under the chart.
fn strip_view_only_fields(value: &mut Value, fields: &[&str]) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    for field in fields {
        obj.remove(*field);
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    /// A tool call that blocks does not hold the runtime's only worker: a
    /// task waiting on that worker still runs while the call blocks.
    #[test]
    fn a_blocking_tool_call_leaves_the_async_workers_free() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_time()
            .build()
            .expect("runtime");
        runtime.block_on(async {
            let (tx, rx) = std::sync::mpsc::channel::<()>();
            let tool = tokio::spawn(async move {
                super::off_the_async_workers(|| {
                    rx.recv_timeout(std::time::Duration::from_secs(5)).is_ok()
                })
            });
            // Lets the tool's task start and block first.
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            let other = tokio::spawn(async move {
                let _ = tx.send(());
            });
            other.await.expect("the other task ran");
            assert!(
                tool.await.expect("the tool's task"),
                "unblocked by the other task"
            );
        });
        // With no runtime, or a current-thread one, it just runs.
        assert_eq!(super::off_the_async_workers(|| 7), 7);
        tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime")
            .block_on(async { assert_eq!(super::off_the_async_workers(|| 8), 8) });
    }

    use super::*;
    use crate::exchange::HttpExchange;
    use crate::one_shot::{extract_response_text, one_shot_body};
    use crate::WireFormat;
    use serde_json::json;
    use tools::ToolContext;

    /// The view the agent loop would send for `tool`'s `result`, asking the
    /// real tool through the real dispatcher, as [`tool_view`] does.
    fn view_from(tool: &str, result: ToolResult) -> Option<crate::ToolView> {
        let dispatcher = Mutex::new(ToolDispatcher::default_dispatcher());
        tool_view(&dispatcher, tool, &result).0
    }

    /// What the loop takes out of `tool`'s result before the model reads it.
    fn view_only_of(tool: &str) -> &'static [&'static str] {
        let dispatcher = Mutex::new(ToolDispatcher::default_dispatcher());
        tool_view(&dispatcher, tool, &ToolResult::Ok(Value::Null)).1
    }

    fn audition_view(value: &Value) -> Option<crate::ToolView> {
        view_from("audition_effect", ToolResult::Ok(value.clone()))
    }

    fn spectrum_view(value: &Value) -> Option<crate::ToolView> {
        view_from("plot_spectrum", ToolResult::Ok(value.clone()))
    }

    fn transcribe_view(message: &str) -> Option<crate::ToolView> {
        view_from("transcribe", ToolResult::Error(message.to_string()))
    }

    // ------------------------------------------------------------------
    // parse_plan
    // ------------------------------------------------------------------

    #[test]
    fn parse_plan_extracts_steps_from_valid_block() {
        let input = r#"<plan>
[
  {"step": 1, "tool": "analyze_track", "description": "Analyse A BPM"},
  {"step": 2, "tool": "separate_stems", "description": "Separate stems"}
]
</plan>"#;
        let steps = parse_plan(input).expect("should parse");
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].get("step").and_then(|v| v.as_u64()), Some(1));
        assert_eq!(
            steps[0].get("tool").and_then(|v| v.as_str()),
            Some("analyze_track")
        );
        assert_eq!(steps[1].get("step").and_then(|v| v.as_u64()), Some(2));
    }

    #[test]
    fn parse_plan_returns_none_when_no_block() {
        assert!(parse_plan("some text without plan tags").is_none());
    }

    // ------------------------------------------------------------------
    // One-shot requests: the classifier and the plan (#399)
    // ------------------------------------------------------------------

    /// Whether a provider's server speaks chat-completions, judged by the
    /// endpoint it is called on — independent of `wire_format`, which is
    /// what is under test. A provider that posts to `/chat/completions`
    /// and does not say so is the fault this guards.
    fn speaks_chat_completions(provider_id: &str) -> bool {
        crate::provider::provider_from_id(provider_id)
            .endpoint_path()
            .ends_with("/chat/completions")
    }

    /// What a server of `provider_id` answers a one-shot call with: the
    /// text, in the shape that server's API uses.
    fn reply_in_providers_shape(provider_id: &str, text: &str) -> Value {
        if speaks_chat_completions(provider_id) {
            json!({ "choices": [{ "message": { "role": "assistant", "content": text } }] })
        } else {
            json!({ "content": [{ "type": "text", "text": text }] })
        }
    }

    /// A config for `provider_id` that sends to the mock server at `base`.
    ///
    /// Every provider takes the address as an override, except the ChatGPT
    /// plan, whose provider ignores overrides (its bearer goes to one host):
    /// it is built on the mock through the seam that exists only in test
    /// builds, with a key standing in for the session's bearer.
    fn config_against(provider_id: &str, base: String) -> LlmConfig {
        if provider_id == crate::CHATGPT_ID {
            let provider = crate::ChatGptProvider::loopback_for_tests(&base).expect("a loopback");
            return LlmConfig::with_credential(
                Arc::new(provider),
                crate::Credential::TestBearer("bearer".into()),
            );
        }
        LlmConfig::new(crate::provider::provider_from_id(provider_id), "key").with_base_url(base)
    }

    /// The providers whose mode classifier runs. The ChatGPT plan's does not
    /// ([`crate::LlmProvider::skips_classifier`]); its own test says so.
    fn classifying_ids() -> impl Iterator<Item = &'static &'static str> {
        crate::SUPPORTED_PROVIDER_IDS
            .iter()
            .filter(|id| !crate::provider::provider_from_id(id).skips_classifier())
    }

    fn provider_from_id_endpoint(provider_id: &str) -> String {
        crate::provider::provider_from_id(provider_id)
            .endpoint_path()
            .to_string()
    }

    #[test]
    fn a_provider_on_chat_completions_declares_it() {
        for id in crate::SUPPORTED_PROVIDER_IDS {
            let declared = crate::provider::provider_from_id(id).wire_format();
            let expected = if speaks_chat_completions(id) {
                WireFormat::ChatCompletions
            } else if provider_from_id_endpoint(id) == "/v1/responses" {
                WireFormat::Responses
            } else {
                WireFormat::AnthropicMessages
            };
            assert_eq!(
                declared, expected,
                "{id}: its endpoint and its wire_format disagree"
            );
        }
    }

    /// Run `call` against a mock that answers `text` in the shape of
    /// `provider_id`, and return what the server was sent.
    async fn serve_one_shot<F, Fut, T>(provider_id: &str, text: &str, call: F) -> (T, Value)
    where
        F: FnOnce(LlmConfig, reqwest::Client) -> Fut,
        Fut: std::future::Future<Output = T>,
    {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let reply = if crate::provider::provider_from_id(provider_id).wire_format()
            == WireFormat::Responses
        {
            // The route takes only streamed requests, and answers with one.
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(crate::responses::testing::text_stream(&[text]))
        } else {
            ResponseTemplate::new(200).set_body_json(reply_in_providers_shape(provider_id, text))
        };
        Mock::given(method("POST"))
            .respond_with(reply)
            .mount(&server)
            .await;
        let cfg = config_against(provider_id, server.uri());
        let out = call(cfg, reqwest::Client::new()).await;
        let sent = server.received_requests().await.expect("recorded");
        assert_eq!(sent.len(), 1, "{provider_id}: exactly one request");
        let body: Value = serde_json::from_slice(&sent[0].body).expect("a JSON body");
        (out, body)
    }

    // ------------------------------------------------------------------
    // One-shot calls on the Responses format (#474)
    //
    // The route takes only streamed requests, so the classifier and the plan
    // ask for a stream and read their text from it. These use the stand-in
    // in `responses::testing`; the ChatGPT plan provider, which speaks the
    // format for real, is walked with every other provider below and tested
    // end to end in `tests/chatgpt_provider.rs`.
    // ------------------------------------------------------------------

    /// A server whose every answer is the event stream `reply`, and a config
    /// for a provider on the Responses format pointed at it.
    async fn serve_responses(reply: &str) -> (wiremock::MockServer, LlmConfig) {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(reply.to_string()),
            )
            .mount(&server)
            .await;
        let cfg = LlmConfig::new(
            Arc::new(crate::responses::testing::ResponsesProvider::new()),
            "token",
        )
        .with_base_url(server.uri());
        (server, cfg)
    }

    #[test]
    fn a_responses_one_shot_body_streams_and_carries_nothing_the_route_refuses() {
        let cfg = LlmConfig::new(
            Arc::new(crate::responses::testing::ResponsesProvider::new()),
            "k",
        );
        // Everything the other formats would use is offered, and none of it
        // is taken: the cap, the effort and thinking.
        let body = one_shot_body(
            &cfg,
            "m".into(),
            1024,
            &["first", "second"],
            vec![json!({ "role": "user", "content": "make it louder" })],
            Some(Effort::High),
            true,
        );
        assert_eq!(body["stream"], json!(true));
        assert_eq!(body["store"], json!(false));
        assert_eq!(body["instructions"], "first\n\nsecond");
        assert_eq!(body["input"][0]["role"], "user");
        assert_eq!(body["input"][0]["content"][0]["text"], "make it louder");
        let object = body.as_object().expect("an object");
        for field in crate::responses::UNSUPPORTED_FIELDS {
            assert!(!object.contains_key(*field), "{field}: {body}");
        }
        for field in [
            "max_tokens",
            "max_completion_tokens",
            "thinking",
            "output_config",
            "system",
            "messages",
        ] {
            assert!(!object.contains_key(field), "{field}: {body}");
        }
    }

    #[tokio::test]
    async fn the_classifier_reads_its_answer_from_the_stream() {
        let (server, cfg) =
            serve_responses(&crate::responses::testing::text_stream(&["mash", "up"])).await;
        let mode = classify_mode(
            &cfg,
            &HttpExchange::new(&cfg, &reqwest::Client::new()),
            "mash these up",
            &[],
        )
        .await;
        assert_eq!(mode, Mode::Mashup);

        let sent = server.received_requests().await.expect("recorded");
        assert_eq!(sent.len(), 1);
        let body: Value = serde_json::from_slice(&sent[0].body).expect("JSON");
        assert_eq!(body["stream"], json!(true), "{body}");
        assert_eq!(body["store"], json!(false), "{body}");
        assert!(body["instructions"].as_str().unwrap().contains("Classify"));
        assert_eq!(
            sent[0]
                .headers
                .get("authorization")
                .map(|v| v.to_str().unwrap()),
            Some("Bearer token")
        );
    }

    /// Classifying never fails a turn: a stream that dies, or stops short,
    /// is `general`, as an unreadable body is on the other formats.
    #[tokio::test]
    async fn a_classifier_stream_that_fails_or_is_cut_off_is_general() {
        use crate::responses::testing::{completed, sse};
        let cut = {
            let full = crate::responses::testing::text_stream(&["mashup"]);
            // Everything but the `completed` event.
            full[..full.find("event: response.completed").unwrap()].to_string()
        };
        let failed = sse(&[
            json!({ "type": "response.output_text.delta", "delta": "mashup" }),
            json!({ "type": "response.failed", "response": { "error": { "message": "no" } } }),
        ]);
        let junk = "data: not json\n\n".to_string();
        let empty = sse(&[completed()]);
        for (what, reply) in [
            ("cut off", cut),
            ("failed", failed),
            ("junk", junk),
            ("empty", empty),
        ] {
            let (_server, cfg) = serve_responses(&reply).await;
            let mode = classify_mode(
                &cfg,
                &HttpExchange::new(&cfg, &reqwest::Client::new()),
                "mash these up",
                &[],
            )
            .await;
            assert_eq!(mode, Mode::General, "{what}");
        }
    }

    #[tokio::test]
    async fn a_plan_is_read_from_a_streamed_reply() {
        let (server, cfg) = serve_responses(&crate::responses::testing::text_stream(&[
            "<plan>[{\"step\":1,",
            "\"tool\":\"set_track_gain\",",
            "\"description\":\"Louder\"}]</plan>",
        ]))
        .await;
        let steps = fetch_plan(
            &cfg,
            &HttpExchange::new(&cfg, &reqwest::Client::new()),
            "SYSTEM-PROMPT",
            &[],
            "make it louder",
            &registry(&["set_track_gain"]),
        )
        .await
        .expect("a plan is read back");
        assert_eq!(steps.len(), 1);

        let sent = server.received_requests().await.expect("recorded");
        let body: Value = serde_json::from_slice(&sent[0].body).expect("JSON");
        assert_eq!(body["stream"], json!(true));
        let instructions = body["instructions"].as_str().unwrap();
        assert!(instructions.contains("SYSTEM-PROMPT"), "{instructions}");
        assert!(instructions.contains("<plan>"), "{instructions}");
    }

    /// With Plan first on, a plan that did not arrive holds the first edit
    /// for approval, so the failure class has to say which it was.
    #[tokio::test]
    async fn a_plan_stream_that_fails_or_stops_short_is_unavailable_and_says_why() {
        use crate::responses::testing::{completed, sse, text_stream};
        let plan = |reply: String| async move {
            let (_server, cfg) = serve_responses(&reply).await;
            fetch_plan(
                &cfg,
                &HttpExchange::new(&cfg, &reqwest::Client::new()),
                "SYSTEM-PROMPT",
                &[],
                "make it louder",
                &registry(&["set_track_gain"]),
            )
            .await
        };

        let failed = sse(
            &[json!({ "type": "response.failed", "response": { "error": {
                "code": "subscription_sharing_usage_limit_exceeded",
                "message": "You have reached your usage limit." } } })],
        );
        match plan(failed).await {
            Err(PlanUnavailable::BodyParse(why)) => {
                assert!(why.contains("You have reached your usage limit."), "{why}")
            }
            other => panic!("expected the failure's words, got {other:?}"),
        }

        let full = text_stream(&["<plan>[]</plan>"]);
        let cut = full[..full.find("event: response.completed").unwrap()].to_string();
        match plan(cut).await {
            Err(PlanUnavailable::BodyParse(why)) => {
                assert!(why.contains("ended before the response completed"), "{why}")
            }
            other => panic!("expected a stream that stopped short, got {other:?}"),
        }

        // Completed, and had nothing to say: the same class as an empty body.
        assert!(matches!(
            plan(sse(&[completed()])).await,
            Err(PlanUnavailable::NoResponseText)
        ));
    }

    /// Every provider, so a new one is covered the day it is added: its
    /// plan request carries the plan instruction where its server reads
    /// instructions, and a plan in its own reply shape is read back.
    #[tokio::test]
    async fn a_plan_round_trips_for_every_provider() {
        let plan = r#"<plan>[{"step":1,"tool":"set_track_gain","description":"Louder"}]</plan>"#;
        for id in crate::SUPPORTED_PROVIDER_IDS {
            let (steps, body) = serve_one_shot(id, plan, |cfg, http| async move {
                fetch_plan(
                    &cfg,
                    &HttpExchange::new(&cfg, &http),
                    "SYSTEM-PROMPT",
                    &[],
                    "make it louder",
                    &registry(&["set_track_gain"]),
                )
                .await
            })
            .await;

            let steps = steps.unwrap_or_else(|e| panic!("{id}: no plan read back: {e:?}"));
            assert_eq!(steps.len(), 1, "{id}");
            let everything = body.to_string();
            assert!(
                everything.contains("SYSTEM-PROMPT"),
                "{id}: the system prompt was not sent"
            );
            assert!(
                everything.contains("<plan>"),
                "{id}: the plan instruction was not sent"
            );
            match crate::provider::provider_from_id(id).wire_format() {
                WireFormat::ChatCompletions => {
                    assert!(
                        body.get("system").is_none(),
                        "{id}: a top-level `system` is ignored by this API"
                    );
                    assert_eq!(body["messages"][0]["role"], "system", "{id}");
                    assert_eq!(body["messages"][1]["content"], "make it louder", "{id}");
                }
                WireFormat::AnthropicMessages => {
                    assert_eq!(body["system"].as_array().map(Vec::len), Some(2), "{id}");
                    assert_eq!(body["messages"][0]["role"], "user", "{id}");
                }
                WireFormat::Responses => {
                    // The system prompt and the plan instruction are the
                    // `instructions`, in that order; a system item is refused
                    // by the route, and so is a top-level `system`.
                    let instructions = body["instructions"].as_str().unwrap_or_default();
                    assert!(instructions.starts_with("SYSTEM-PROMPT"), "{id}: {body}");
                    assert!(instructions.contains("<plan>"), "{id}: {body}");
                    assert!(
                        body.get("system").is_none() && body.get("messages").is_none(),
                        "{id}"
                    );
                    assert_eq!(body["input"][0]["role"], "user", "{id}");
                    assert_eq!(
                        body["input"][0]["content"][0]["text"], "make it louder",
                        "{id}"
                    );
                    assert_eq!(body["store"], json!(false), "{id}");
                    assert_eq!(body["stream"], json!(true), "{id}");
                }
            }
        }
    }

    /// `<plan>[]</plan>` is no plan: approving it approves nothing, and
    /// the card it made had no steps and a Run button that let every edit
    /// through (#415).
    #[tokio::test]
    async fn an_empty_plan_block_is_no_plan() {
        for id in crate::SUPPORTED_PROVIDER_IDS {
            let (result, _) = serve_one_shot(id, "<plan>[]</plan>", |cfg, http| async move {
                fetch_plan(
                    &cfg,
                    &HttpExchange::new(&cfg, &http),
                    "SYSTEM-PROMPT",
                    &[],
                    "make it louder",
                    &registry(&["set_track_gain"]),
                )
                .await
            })
            .await;
            assert!(
                matches!(result, Err(PlanUnavailable::EmptyPlan)),
                "{id}: an empty plan was accepted: {result:?}"
            );
        }
    }

    // ------------------------------------------------------------------
    // What a plan step may be (#481, #482)
    // ------------------------------------------------------------------

    /// The schemas of a turn that may call `names`, and nothing else.
    fn registry(names: &[&str]) -> Value {
        Value::Array(
            names
                .iter()
                .map(|n| {
                    json!({
                        "name": n,
                        "description": "Does a thing.",
                        "input_schema": { "type": "object" },
                    })
                })
                .collect(),
        )
    }

    /// Every tool the app registers, as a turn with no whitelist sees them.
    fn the_real_registry() -> Value {
        tools::ToolDispatcher::default_dispatcher().tool_schemas()
    }

    /// What `reply` becomes when `tools` are the tools the turn may call,
    /// on every provider. Each provider must agree, and the agreed answer
    /// is returned with the body the first one was sent.
    async fn plan_from(
        reply: &str,
        tools: Value,
    ) -> (std::result::Result<Vec<Value>, PlanUnavailable>, Value) {
        let mut agreed: Option<(std::result::Result<Vec<Value>, PlanUnavailable>, Value)> = None;
        for id in crate::SUPPORTED_PROVIDER_IDS {
            let tools = tools.clone();
            let (result, body) = serve_one_shot(id, reply, |cfg, http| async move {
                fetch_plan(
                    &cfg,
                    &HttpExchange::new(&cfg, &http),
                    "SYSTEM-PROMPT",
                    &[],
                    "make it louder",
                    &tools,
                )
                .await
            })
            .await;
            match &agreed {
                None => agreed = Some((result, body)),
                Some((first, _)) => assert_eq!(
                    format!("{first:?}"),
                    format!("{result:?}"),
                    "{id}: read the same reply differently"
                ),
            }
        }
        agreed.expect("at least one provider")
    }

    /// A step with neither a tool nor a description says nothing. The UI
    /// drew it as a bare "—", and Run approved nothing the user could see
    /// (#481).
    #[tokio::test]
    async fn a_step_with_neither_a_tool_nor_a_description_is_dropped() {
        let reply = r#"<plan>[
            {"step":1},
            {"step":2,"tool":"","description":""},
            {"step":3,"tool":"   ","description":"  "},
            {"step":4,"tool":null,"description":null},
            {"step":5,"tool":7,"description":{"text":"not a string"}},
            "Add some reverb",
            {"step":6,"tool":"set_track_gain","description":"Louder"}
        ]</plan>"#;
        let (result, _) = plan_from(reply, registry(&["set_track_gain"])).await;
        assert_eq!(
            result.expect("one step is real"),
            vec![json!({"step":6,"tool":"set_track_gain","description":"Louder"})]
        );
    }

    /// If every step is empty there is no plan, and the turn takes the same
    /// path as `<plan>[]</plan>`: the notice, then the held first edit.
    #[tokio::test]
    async fn a_plan_of_only_empty_steps_is_no_plan() {
        let reply = r#"<plan>[{"step":1,"tool":"","description":""},{"step":2}]</plan>"#;
        let (result, _) = plan_from(reply, registry(&["set_track_gain"])).await;
        assert!(
            matches!(result, Err(PlanUnavailable::EmptyPlan)),
            "a plan of nothing was accepted: {result:?}"
        );
    }

    /// Opus at max effort wrote a step with words and no tool. The words
    /// are something the user can read and approve, so it stays.
    #[tokio::test]
    async fn a_step_with_a_description_and_no_tool_is_kept() {
        let reply = r#"<plan>[{"step":1,"description":"Listen back to the result"}]</plan>"#;
        let (result, _) = plan_from(reply, registry(&["set_track_gain"])).await;
        assert_eq!(
            result.expect("a described step is a step"),
            vec![json!({"step":1,"description":"Listen back to the result"})]
        );
    }

    /// `none` is how a model says "no tool", not a tool. Neither is a name
    /// it made up, or a real tool this turn is not permitted to call.
    #[tokio::test]
    async fn a_step_naming_none_or_a_tool_the_turn_does_not_have_is_dropped() {
        let reply = r#"<plan>[
            {"step":1,"tool":"none","description":""},
            {"step":2,"tool":"None","description":"Tell the user"},
            {"step":3,"tool":"add_marker","description":"Add marker Drop at 16 s"},
            {"step":4,"tool":"echo","description":"Add an echo"},
            {"step":5,"tool":"set_track_gain","description":"Louder"},
            {"step":6,"tool":"Set_Track_Gain","description":"Wrong case"}
        ]</plan>"#;
        // `echo` is a real tool, but not one this turn may call.
        let (result, _) = plan_from(reply, registry(&["set_track_gain", "reverse"])).await;
        assert_eq!(
            result.expect("one step names a permitted tool"),
            vec![json!({"step":5,"tool":"set_track_gain","description":"Louder"})]
        );
    }

    /// Haiku's plan for "split into stems" (#482): the two `none` steps are
    /// gone, and the two that name registered tools are still there.
    #[tokio::test]
    async fn the_plan_haiku_wrote_for_stems_loses_its_none_steps() {
        let reply = r#"<plan>[
            {"step":1,"tool":"separate_stems","description":"Split track 0"},
            {"step":2,"tool":"none","description":""},
            {"step":3,"tool":"analyze_track","description":"Check the result"},
            {"step":4,"tool":"none","description":""}
        ]</plan>"#;
        let (result, _) = plan_from(reply, the_real_registry()).await;
        let steps = result.expect("two steps name real tools");
        let tools: Vec<_> = steps.iter().map(|s| s["tool"].as_str().unwrap()).collect();
        assert_eq!(tools, ["separate_stems", "analyze_track"]);
    }

    /// A plan whose every step is `none` or invented is no plan.
    #[tokio::test]
    async fn a_plan_of_only_unknown_tools_is_no_plan() {
        let reply = r#"<plan>[
            {"step":1,"tool":"none","description":""},
            {"step":2,"tool":"add_region","description":"Region Outro"}
        ]</plan>"#;
        let (result, _) = plan_from(reply, the_real_registry()).await;
        assert!(
            matches!(result, Err(PlanUnavailable::EmptyPlan)),
            "a plan with no real tool was accepted: {result:?}"
        );
    }

    /// A tool an MCP server adds after startup, as the desktop app
    /// registers it: into the dispatcher, under the `<server>__<tool>` wire
    /// name, with that name in its schema (`RemoteMcpTool::from_descriptor`).
    struct McpStyleTool;

    impl tools::Tool for McpStyleTool {
        fn name(&self) -> &'static str {
            "github__create_issue"
        }
        fn schema(&self) -> Value {
            json!({
                "name": "github__create_issue",
                "description": "Open an issue.",
                "input_schema": { "type": "object" },
            })
        }
        fn invoke(&self, _args: Value, _ctx: &mut ToolContext) -> tools::Result<ToolResult> {
            Ok(ToolResult::Ok(json!({})))
        }
    }

    /// The plan is checked against `d.tool_schemas()`, so a tool is in the
    /// check exactly when it is registered. MCP tools are registered into
    /// the same dispatcher as the built-ins, so a step naming one is not
    /// dropped as unknown, and the model is told its name. The whitelist
    /// still applies to it like any other tool.
    #[test]
    fn an_mcp_tool_is_in_the_registry_a_plan_is_checked_against() {
        let mut dispatcher = ToolDispatcher::default_dispatcher();
        dispatcher.register(Box::new(McpStyleTool));
        let steps = || {
            vec![
                json!({"step":1,"tool":"github__create_issue","description":"Open an issue"}),
                json!({"step":2,"tool":"github__delete_repo","description":"Delete it"}),
                json!({"step":3,"tool":"reverse","description":"track: 0"}),
            ]
        };

        // Every permitted tool: the MCP tool is there, the made-up one is not.
        let all = dispatcher.tool_schemas();
        let kept = vet_plan(steps(), &all);
        let tools: Vec<_> = kept.iter().map(|s| s["tool"].as_str().unwrap()).collect();
        assert_eq!(tools, ["github__create_issue", "reverse"]);
        assert!(
            kept[0].get("unavailable").is_none(),
            "an MCP tool was marked unavailable: {:?}",
            kept[0]
        );
        assert!(
            plan_instruction(&all).contains("github__create_issue"),
            "the model was not told the MCP tool exists"
        );

        // A whitelist that leaves it out takes it out of the plan as well.
        let whitelist = vec!["reverse".to_string()];
        let filtered = filter_tool_schemas(dispatcher.tool_schemas(), &whitelist);
        let kept = vet_plan(steps(), &filtered);
        let tools: Vec<_> = kept.iter().map(|s| s["tool"].as_str().unwrap()).collect();
        assert_eq!(tools, ["reverse"]);
        assert!(!plan_instruction(&filtered).contains("github__create_issue"));

        // And one it includes keeps it.
        let whitelist = vec!["github__create_issue".to_string()];
        let filtered = filter_tool_schemas(dispatcher.tool_schemas(), &whitelist);
        let kept = vet_plan(steps(), &filtered);
        let tools: Vec<_> = kept.iter().map(|s| s["tool"].as_str().unwrap()).collect();
        assert_eq!(tools, ["github__create_issue"]);
    }

    /// A tool whose description says it does nothing in this build (none
    /// registered does now: `separate_stems` said so until #385, and an MCP
    /// server's tool may). A step naming it is kept, so the user sees what was
    /// proposed, and marked, so the card can say it will fail and not offer it
    /// as something that will work. `transcribe` (#384) and `separate_stems`
    /// run, so a step naming either is an ordinary one.
    #[tokio::test]
    async fn a_step_naming_a_not_implemented_tool_is_kept_and_marked() {
        let reply = r#"<plan>[
            {"step":1,"tool":"stub_tool","description":"Split track 0"},
            {"step":2,"tool":"analyze_track","description":"Check the result"},
            {"step":3,"tool":"transcribe","description":"Transcribe track 1"},
            {"step":4,"tool":"separate_stems","description":"Split track 2"}
        ]</plan>"#;
        let mut registry = the_real_registry();
        registry.as_array_mut().unwrap().push(json!({
            "name": "stub_tool",
            "description": "NOT IMPLEMENTED IN THIS BUILD. Would split a track.",
            "input_schema": { "type": "object" },
        }));
        let (result, _) = plan_from(reply, registry).await;
        assert_eq!(
            result.expect("all four name registered tools"),
            vec![
                json!({"step":1,"tool":"stub_tool","description":"Split track 0","unavailable":true}),
                json!({"step":2,"tool":"analyze_track","description":"Check the result"}),
                json!({"step":3,"tool":"transcribe","description":"Transcribe track 1"}),
                json!({"step":4,"tool":"separate_stems","description":"Split track 2"}),
            ]
        );
    }

    /// A plan that is right is passed on exactly as the model wrote it:
    /// no key added, none removed, none renumbered.
    #[tokio::test]
    async fn a_fully_valid_plan_is_unchanged() {
        let steps = vec![
            json!({"step":1,"tool":"label","description":"Add marker 'Drop' at 16.0 s"}),
            json!({"step":2,"tool":"label","description":"Add region 'Outro' from 24.0 s to 32.0 s"}),
            json!({"step":3,"tool":"render_final","description":"Export to out.wav","note":"kept"}),
        ];
        let reply = format!("Here you go. <plan>{}</plan>", Value::Array(steps.clone()));
        let (result, _) = plan_from(&reply, the_real_registry()).await;
        assert_eq!(result.expect("a valid plan"), steps);
    }

    /// The instruction names the shape of a step, because a model that is
    /// not told writes `action`, `name` or `args` and the card reads none
    /// of them (#481). It also says what to answer when nothing needs
    /// editing (`<plan>[]</plan>`, which the loop already treats as no plan).
    #[tokio::test]
    async fn the_plan_request_states_the_step_schema() {
        let (_, body) = plan_from("<plan>[]</plan>", registry(&["set_track_gain"])).await;
        let text = body.to_string();
        // The body is JSON, so the quotes inside the instruction are escaped.
        let schema = r#"[{"step":1,"tool":"<tool name>","description":"<what it does, with its arguments>"}]"#;
        assert!(
            text.contains(&schema.replace('"', "\\\"")),
            "the step schema is not in the request: {text}"
        );
        assert!(
            text.contains("<plan>[]</plan>"),
            "no way to say 'no edits needed' in the request: {text}"
        );
    }

    /// The plan request carries no tool schemas, so a model that is not
    /// told the names writes ones it has seen elsewhere: `add_marker` and
    /// `add_region` for the tool that is called `label`. The names offered
    /// are the turn's permitted tools, and not the ones that do nothing in
    /// this build.
    #[tokio::test]
    async fn the_plan_request_lists_the_tools_the_turn_may_call() {
        let mut schemas = registry(&["set_track_gain", "reverse"]);
        schemas.as_array_mut().unwrap().push(json!({
            "name": "stub_tool",
            "description": "NOT IMPLEMENTED IN THIS BUILD. Would split a track.",
            "input_schema": { "type": "object" },
        }));
        let (_, body) = plan_from("<plan>[]</plan>", schemas).await;
        let text = body.to_string();
        assert!(text.contains("set_track_gain"), "{text}");
        assert!(text.contains("reverse"), "{text}");
        assert!(
            !text.contains("stub_tool"),
            "a tool that does nothing here was offered: {text}"
        );
        assert!(!text.contains("echo"), "a tool outside the turn: {text}");
    }

    /// With no tool permitted there is nothing to list, and the request must
    /// not claim there is.
    #[test]
    fn a_turn_with_no_tools_is_told_so() {
        let instruction = plan_instruction(&Value::Array(vec![]));
        assert!(instruction.contains("<plan>[]</plan>"), "{instruction}");
        assert!(
            !instruction.contains("exactly one of"),
            "an empty list was presented as a choice: {instruction}"
        );
    }

    #[tokio::test]
    async fn the_classifier_reads_its_answer_for_every_provider() {
        for id in classifying_ids() {
            let (mode, body) = serve_one_shot(id, "mashup", |cfg, http| async move {
                classify_mode(
                    &cfg,
                    &HttpExchange::new(&cfg, &http),
                    "mash these two songs up",
                    &[],
                )
                .await
            })
            .await;

            assert_eq!(mode, Mode::Mashup, "{id}: the answer was not read");
            assert!(
                body.to_string().contains("Classify the user's request"),
                "{id}: the classifier instruction was not sent"
            );
        }
    }

    /// The classifier's answer, whatever the model wrapped around it, as
    /// `classify_mode` reads it back. Each case goes through a mock of
    /// every provider, so the parse and the reply-shape reading are both
    /// on the path. All the mismatches are reported together.
    async fn classify_canned_answers(cases: &[(&str, Mode)]) {
        let mut wrong = Vec::new();
        for id in classifying_ids() {
            for &(answer, expected) in cases {
                let (mode, _) = serve_one_shot(id, answer, |cfg, http| async move {
                    classify_mode(
                        &cfg,
                        &HttpExchange::new(&cfg, &http),
                        "what can you do?",
                        &[],
                    )
                    .await
                })
                .await;
                if mode != expected {
                    wrong.push(format!(
                        "{id}: {answer:?} gave {mode:?}, wanted {expected:?}"
                    ));
                }
            }
        }
        assert!(wrong.is_empty(), "misread answers:\n{}", wrong.join("\n"));
    }

    /// #494: a question was held at the plan gate, which only a mashup
    /// (or Plan first) opens. The classifier's answer was searched for the
    /// labels, so one that merely named them read as the first it named.
    #[tokio::test]
    async fn an_answer_that_is_not_one_label_is_general() {
        classify_canned_answers(&[
            // Answers "general" and goes on to talk about the others.
            ("general\n\nThe user asks about mashup…", Mode::General),
            // The instruction echoed back, not a choice from it.
            ("mashup, mix, voice, or general", Mode::General),
            // No text at all (a reply that was all thinking).
            ("", Mode::General),
            ("   \n", Mode::General),
            // A sentence that happens to contain a label.
            ("I think this is a mix of things", Mode::General),
            ("The request is about voice", Mode::General),
            // A word that only starts with, or holds, a label.
            ("mixture", Mode::General),
            ("remix", Mode::General),
            ("mashups", Mode::General),
            // Torn between two labels.
            ("mashup or mix", Mode::General),
        ])
        .await;
    }

    #[tokio::test]
    async fn a_label_is_read_through_its_punctuation_and_case() {
        classify_canned_answers(&[
            ("Mashup.", Mode::Mashup),
            ("mashup", Mode::Mashup),
            ("MIX", Mode::Mix),
            ("Voice\n", Mode::Voice),
            ("**mashup**", Mode::Mashup),
            ("  \n\"Mix\"", Mode::Mix),
            ("`voice`", Mode::Voice),
            ("General.", Mode::General),
            // A label first, then the model explains itself.
            ("mix\n\nThe user wants to balance two stems.", Mode::Mix),
            // Only the answer's own line is checked for a second label.
            (
                "mashup\n\nThis is not a mix or a voice request.",
                Mode::Mashup,
            ),
        ])
        .await;
    }

    /// The log line keeps the start of a long answer, whole characters
    /// only, and says it left something out.
    #[test]
    fn a_long_classifier_answer_is_cut_for_the_log_on_a_character() {
        assert_eq!(truncate_for_log("mashup", 200), "mashup");
        assert_eq!(truncate_for_log("abcde", 5), "abcde");
        assert_eq!(truncate_for_log("abcdef", 5), "abcde…");
        // 3-byte characters: a cut by bytes would split one.
        assert_eq!(truncate_for_log("日本語日本語", 4), "日本語日…");
        let long = "x".repeat(1000);
        assert_eq!(
            truncate_for_log(&long, CLASSIFIER_LOG_CHARS)
                .chars()
                .count(),
            CLASSIFIER_LOG_CHARS + 1
        );
    }

    /// OpenAI's own models reject `max_tokens`; the compatible servers
    /// know only that name.
    #[test]
    fn the_token_limit_is_named_as_each_api_expects() {
        let body_for = |id: &str| {
            let cfg = LlmConfig::new(crate::provider::provider_from_id(id), "k");
            one_shot_body(&cfg, "m".into(), 7, &["s"], vec![], None, false)
        };
        assert_eq!(body_for(crate::OPENAI_ID)["max_completion_tokens"], 7);
        for id in [
            crate::provider::OLLAMA_ID,
            crate::provider::GROQ_ID,
            crate::provider::GEMINI_ID,
        ] {
            assert_eq!(body_for(id)["max_tokens"], 7, "{id}");
            assert!(body_for(id).get("max_completion_tokens").is_none(), "{id}");
        }
    }

    // ------------------------------------------------------------------
    // Per-model output limit
    // ------------------------------------------------------------------

    /// The models of OpenAI's that cannot write the 8192 a step asks for,
    /// with the limit [`crate::models::max_output_tokens`] holds for them.
    const LEGACY_OPENAI: [(&str, u32); 6] = [
        ("gpt-3.5-turbo", 4_096),
        ("gpt-4-turbo", 4_096),
        ("gpt-4-turbo-preview", 4_096),
        ("gpt-4-0125-preview", 4_096),
        ("gpt-4", 8_192),
        ("gpt-4-0613", 8_192),
    ];

    /// A model step, built and serialized the way `run_turn` does, carries
    /// the limit of its model. The 8192 it asks for is above the limit of
    /// every one of these.
    #[test]
    fn a_step_for_a_legacy_openai_model_asks_for_no_more_than_it_allows() {
        let conversation = [Message {
            role: Role::User,
            content: vec![ContentBlock::Text { text: "hi".into() }],
        }];
        let provider = crate::provider::provider_from_id(crate::OPENAI_ID);
        let cap_for = |model: &str| {
            let req = build_request(
                model,
                "sys",
                &json!([]),
                &conversation,
                ToolChoice::AUTO,
                None,
            );
            crate::wire::serialize_once(&*provider, &req)["max_completion_tokens"].clone()
        };
        for (model, limit) in LEGACY_OPENAI {
            assert_eq!(cap_for(model), json!(limit), "{model}");
        }
        // A current model, and one nobody has a limit for, still ask for
        // the cap. The literal is deliberate: a lowered constant must not
        // pass.
        for model in ["gpt-4o-mini", "gpt-4.1", "gpt-4o-2024-05-13", "unheard-of"] {
            assert_eq!(cap_for(model), json!(8192), "{model}");
            assert_eq!(cap_for(model), json!(DEFAULT_MAX_TOKENS), "{model}");
        }
    }

    /// The plan is the same request on every provider, and on OpenAI's older
    /// models it asked for more than they can write, so the plan was lost with
    /// Plan first on.
    #[tokio::test]
    async fn the_plan_request_is_clamped_to_the_models_output_limit() {
        let plan = r#"<plan>[{"step":1,"tool":"set_track_gain","description":"Louder"}]</plan>"#;
        for (model, limit) in LEGACY_OPENAI {
            let (steps, body) = serve_one_shot(crate::OPENAI_ID, plan, |cfg, http| async move {
                let cfg = cfg.with_model(model);
                let tools = registry(&["set_track_gain"]);
                fetch_plan(
                    &cfg,
                    &HttpExchange::new(&cfg, &http),
                    "SYSTEM-PROMPT",
                    &[],
                    "make it louder",
                    &tools,
                )
                .await
            })
            .await;
            assert!(steps.is_ok(), "{model}: {steps:?}");
            assert_eq!(body["model"], model);
            assert_eq!(body["max_completion_tokens"], limit, "{model}");
            assert!(body.get("max_tokens").is_none(), "{model}");
        }
        for model in ["gpt-4o-mini", "gpt-4o-2024-05-13", "unheard-of"] {
            let (steps, body) = serve_one_shot(crate::OPENAI_ID, plan, |cfg, http| async move {
                let cfg = cfg.with_model(model);
                let tools = registry(&["set_track_gain"]);
                fetch_plan(
                    &cfg,
                    &HttpExchange::new(&cfg, &http),
                    "SYSTEM-PROMPT",
                    &[],
                    "make it louder",
                    &tools,
                )
                .await
            })
            .await;
            assert!(steps.is_ok(), "{model}: {steps:?}");
            assert_eq!(body["max_completion_tokens"], 8192, "{model}");
            assert_eq!(body["max_completion_tokens"], PLAN_MAX_TOKENS, "{model}");
        }
    }

    /// Neither the classifier nor the plan builds its own body: both go
    /// through `one_shot_body`, so the clamp is tested there with a request
    /// above the limit. The classifier asks for 256, under every limit in the
    /// table, so on a real request it is never lowered; what matters for it is
    /// that nothing here raises or changes it.
    #[tokio::test]
    async fn the_one_shot_body_clamps_a_chat_completions_request_and_no_other() {
        let openai = LlmConfig::new(crate::provider::provider_from_id(crate::OPENAI_ID), "k");
        let body = |cfg: &LlmConfig, model: &str, cap: u32| {
            one_shot_body(cfg, model.into(), cap, &["s"], vec![], None, false)
        };
        assert_eq!(
            body(&openai, "gpt-3.5-turbo", 8192)["max_completion_tokens"],
            4_096
        );
        assert_eq!(
            body(&openai, "gpt-4o-mini", 8192)["max_completion_tokens"],
            8192
        );
        assert_eq!(
            body(&openai, "gpt-3.5-turbo", 256)["max_completion_tokens"],
            256,
            "a cap under the limit is the caller's own"
        );

        // Groq's limit is on Groq's models, in the key Groq reads.
        let groq = LlmConfig::new(
            crate::provider::provider_from_id(crate::provider::GROQ_ID),
            "k",
        );
        assert_eq!(
            body(&groq, "meta-llama/llama-prompt-guard-2-22m", 8192)["max_tokens"],
            512
        );
        assert_eq!(body(&groq, "gpt-3.5-turbo", 8192)["max_tokens"], 8192);

        // The Anthropic format is not clamped.
        let anthropic = LlmConfig::new_anthropic("k");
        assert_eq!(body(&anthropic, "gpt-3.5-turbo", 8192)["max_tokens"], 8192);

        // And the classifier's own request keeps its 256 for every provider.
        for id in classifying_ids() {
            let (mode, sent) = serve_one_shot(id, "mashup", |cfg, http| async move {
                classify_mode(
                    &cfg,
                    &HttpExchange::new(&cfg, &http),
                    "mash these two songs up",
                    &[],
                )
                .await
            })
            .await;
            assert_eq!(mode, Mode::Mashup, "{id}");
            let cap = sent
                .get("max_tokens")
                .or_else(|| sent.get("max_completion_tokens"));
            assert_eq!(cap, Some(&json!(CLASSIFIER_MAX_TOKENS)), "{id}");
        }
    }

    // ------------------------------------------------------------------
    // Reasoning effort
    // ------------------------------------------------------------------

    /// What the effort setting puts on each request, per provider.
    fn config_with_effort(id: &str, effort: Effort) -> LlmConfig {
        LlmConfig::new(crate::provider::provider_from_id(id), "k").with_effort(effort)
    }

    #[test]
    fn a_one_shot_body_carries_the_effort_in_the_anthropic_shape_only() {
        for id in crate::SUPPORTED_PROVIDER_IDS {
            let cfg = config_with_effort(id, Effort::XHigh);
            let body = one_shot_body(
                &cfg,
                "m".into(),
                1024,
                &["s"],
                vec![],
                Some(Effort::XHigh),
                false,
            );
            match cfg.provider.wire_format() {
                WireFormat::AnthropicMessages => {
                    assert_eq!(body["output_config"], json!({ "effort": "xhigh" }), "{id}");
                    assert!(body.get("effort").is_none(), "{id}");
                    // 1024 is not enough room to think in at this level.
                    assert_eq!(body["max_tokens"], 16384, "{id}");
                }
                WireFormat::ChatCompletions => {
                    let text = body.to_string();
                    assert!(!text.contains("output_config"), "{id}: {text}");
                    assert!(!text.contains("effort"), "{id}: {text}");
                    // And the cap is the caller's own.
                    let cap = body
                        .get("max_tokens")
                        .or_else(|| body.get("max_completion_tokens"));
                    assert_eq!(cap, Some(&json!(1024)), "{id}");
                }
                WireFormat::Responses => {
                    // No effort, no cap: the route refuses the cap, and no
                    // provider on it takes an effort.
                    let text = body.to_string();
                    assert!(!text.contains("effort"), "{id}: {text}");
                    assert!(!text.contains("output_config"), "{id}: {text}");
                    let object = body.as_object().expect("an object");
                    for field in crate::responses::UNSUPPORTED_FIELDS {
                        assert!(!object.contains_key(*field), "{id}: {field}");
                    }
                    assert_eq!(body["store"], json!(false), "{id}");
                    assert_eq!(body["stream"], json!(true), "{id}");
                }
            }
        }
    }

    /// Unset is the body this function always built.
    #[test]
    fn a_one_shot_body_with_no_effort_is_unchanged() {
        let cfg = LlmConfig::new_anthropic("k");
        let body = one_shot_body(&cfg, "m".into(), 1024, &["s"], vec![], None, false);
        assert_eq!(
            body,
            json!({
                "model": "m",
                "max_tokens": 1024,
                "system": "s",
                "messages": [],
                "stream": false
            })
        );
    }

    /// The streaming turn's request, per provider, as the loop builds it:
    /// `output_config` for Anthropic when set, nowhere else, and not at
    /// all when unset.
    #[test]
    fn the_streaming_request_carries_the_effort_for_anthropic_only() {
        let conversation = [Message {
            role: Role::User,
            content: vec![ContentBlock::Text { text: "hi".into() }],
        }];
        let tools = json!([{ "name": "t", "description": "d", "input_schema": {"type":"object"} }]);
        for id in crate::SUPPORTED_PROVIDER_IDS {
            let cfg = config_with_effort(id, Effort::High);
            let req = build_request(
                "m",
                "sys",
                &tools,
                &conversation,
                ToolChoice::AUTO,
                cfg.effective_effort(),
            );
            let body = crate::wire::serialize_once(&*cfg.provider, &req);
            let text = body.to_string();
            if *id == crate::ANTHROPIC_ID {
                assert_eq!(body["output_config"], json!({ "effort": "high" }));
                assert_eq!(body["max_tokens"], 8192);
            } else {
                assert!(!text.contains("output_config"), "{id}: {text}");
                assert!(!text.contains("\"effort\""), "{id}: {text}");
            }

            let unset = LlmConfig::new(crate::provider::provider_from_id(id), "k");
            let req = build_request(
                "m",
                "sys",
                &tools,
                &conversation,
                ToolChoice::AUTO,
                unset.effective_effort(),
            );
            let text = crate::wire::serialize_once(&*unset.provider, &req).to_string();
            assert!(!text.contains("output_config"), "{id}: {text}");
        }
        // Unset also keeps the token cap it always had.
        let req = build_request("m", "sys", &tools, &conversation, ToolChoice::AUTO, None);
        assert_eq!(req.max_tokens, DEFAULT_MAX_TOKENS);
    }

    /// The classifier's answer is one word, so it is never sent the user's
    /// effort: a classifier model without the parameter rejects it with a 400,
    /// and `classify_mode` swallows errors, so it would turn mode detection
    /// off without a word.
    #[tokio::test]
    async fn the_classifier_request_never_carries_an_effort() {
        for id in classifying_ids() {
            let (mode, body) = serve_one_shot(id, "mashup", |cfg, http| async move {
                let cfg = cfg.with_effort(Effort::Max);
                classify_mode(
                    &cfg,
                    &HttpExchange::new(&cfg, &http),
                    "mash these two songs up",
                    &[],
                )
                .await
            })
            .await;
            assert_eq!(mode, Mode::Mashup, "{id}");
            let text = body.to_string();
            assert!(!text.contains("output_config"), "{id}: {text}");
            // The one effort that may appear is OpenAI's own default model's
            // `none` (it takes tools only with it), which is not the user's
            // setting: `Max` is set on the config above and is nowhere.
            match body.get("reasoning_effort") {
                None => {}
                Some(v) => assert_eq!(v, "none", "{id}: {text}"),
            }
            assert!(!text.contains("\"max\""), "{id}: {text}");
            assert!(
                body.get("reasoning").is_none() && body.get("effort").is_none(),
                "{id}: {text}"
            );
        }
    }

    /// OpenAI's default model takes tools only with `reasoning_effort:
    /// "none"`, so the one-shot requests that go to it carry that, and
    /// nothing else's carry the field.
    #[tokio::test]
    async fn the_one_shot_requests_follow_the_openai_default_models_effort_rule() {
        let plan = r#"<plan>[{"step":1,"tool":"set_track_gain","description":"Louder"}]</plan>"#;
        for id in crate::SUPPORTED_PROVIDER_IDS {
            let (_, planned) = serve_one_shot(id, plan, |cfg, http| async move {
                let tools = registry(&["set_track_gain"]);
                fetch_plan(
                    &cfg,
                    &HttpExchange::new(&cfg, &http),
                    "SYSTEM-PROMPT",
                    &[],
                    "make it louder",
                    &tools,
                )
                .await
            })
            .await;
            let mut sent = vec![("plan", planned)];
            // A provider that skips the classifier sends none.
            if classifying_ids().any(|c| c == id) {
                let (_, classified) = serve_one_shot(id, "mashup", |cfg, http| async move {
                    classify_mode(
                        &cfg,
                        &HttpExchange::new(&cfg, &http),
                        "mash these two songs up",
                        &[],
                    )
                    .await
                })
                .await;
                sent.push(("classifier", classified));
            }
            for (what, body) in sent {
                if *id == crate::OPENAI_ID {
                    assert_eq!(body["reasoning_effort"], "none", "{what}: {body}");
                } else {
                    assert!(
                        body.get("reasoning_effort").is_none(),
                        "{id} {what}: {body}"
                    );
                }
            }
        }
    }

    /// The plan is the main model's own work, so it carries the effort:
    /// on Anthropic, with room to think; nowhere else.
    #[tokio::test]
    async fn the_plan_request_carries_the_effort_on_anthropic_only() {
        let plan = r#"<plan>[{"step":1,"tool":"set_track_gain","description":"Louder"}]</plan>"#;
        for id in crate::SUPPORTED_PROVIDER_IDS {
            let (steps, body) = serve_one_shot(id, plan, |cfg, http| async move {
                let cfg = cfg.with_effort(Effort::XHigh);
                fetch_plan(
                    &cfg,
                    &HttpExchange::new(&cfg, &http),
                    "SYSTEM-PROMPT",
                    &[],
                    "make it louder",
                    &registry(&["set_track_gain"]),
                )
                .await
            })
            .await;
            assert!(steps.is_ok(), "{id}: {steps:?}");
            if *id == crate::ANTHROPIC_ID {
                assert_eq!(body["output_config"], json!({ "effort": "xhigh" }));
                assert_eq!(body["max_tokens"], 16384);
            } else {
                let text = body.to_string();
                assert!(!text.contains("output_config"), "{id}: {text}");
                assert!(!text.contains("\"effort\""), "{id}: {text}");
            }
        }
    }

    /// With no effort the plan request adds no `output_config`, and it
    /// asks for `PLAN_MAX_TOKENS`: on a model that thinks by default the
    /// old 1024 came back as a thinking block with no text, which reads
    /// as "the model returned no plan". It does not turn thinking off
    /// either: the plan is the main model's own work, and the main model
    /// may be one that rejects `disabled`.
    #[tokio::test]
    async fn the_plan_request_with_no_effort_adds_no_output_config() {
        let plan = r#"<plan>[{"step":1,"tool":"set_track_gain","description":"Louder"}]</plan>"#;
        for id in crate::SUPPORTED_PROVIDER_IDS {
            let (steps, body) = serve_one_shot(id, plan, |cfg, http| async move {
                fetch_plan(
                    &cfg,
                    &HttpExchange::new(&cfg, &http),
                    "SYSTEM-PROMPT",
                    &[],
                    "make it louder",
                    &registry(&["set_track_gain"]),
                )
                .await
            })
            .await;
            assert!(steps.is_ok(), "{id}: {steps:?}");
            assert!(body.get("output_config").is_none(), "{id}");
            assert!(body.get("thinking").is_none(), "{id}");
            let cap = body
                .get("max_tokens")
                .or_else(|| body.get("max_completion_tokens"));
            if crate::provider::provider_from_id(id).wire_format() == WireFormat::Responses {
                // The route refuses an output cap (`max_output_tokens`), so
                // the model has the room it has.
                assert_eq!(cap, None, "{id}: {body}");
                assert!(body.get("max_output_tokens").is_none(), "{id}: {body}");
                continue;
            }
            assert_eq!(cap, Some(&json!(PLAN_MAX_TOKENS)), "{id}");
            // The literal is deliberate: a lowered constant must not pass.
            assert!(
                cap.and_then(Value::as_u64).is_some_and(|c| c >= 8192),
                "{id}: no room to think before a plan: {cap:?}"
            );
        }
    }

    /// A model step needs the same room: thinking counts toward the cap,
    /// and the 5.x models think by default. The literal is deliberate.
    #[test]
    fn a_step_of_a_turn_has_room_to_think_before_it_answers() {
        let conversation = [Message {
            role: Role::User,
            content: vec![ContentBlock::Text { text: "hi".into() }],
        }];
        let req = build_request(
            "m",
            "sys",
            &json!([]),
            &conversation,
            ToolChoice::AUTO,
            None,
        );
        assert!(req.max_tokens >= 8192, "{}", req.max_tokens);
        assert_eq!(req.max_tokens, DEFAULT_MAX_TOKENS);
    }

    /// The classifier asks for one word, and a model that thinks by
    /// default spends the cap on thinking first, so an answer of no text
    /// at all (read as `general`, silently) was one short cap away.
    /// Anthropic's classifier is sent with thinking disabled and room to
    /// spare; a chat-completions body has no `thinking` field to set and
    /// gets the room.
    #[tokio::test]
    async fn the_classifier_turns_thinking_off_and_has_headroom() {
        for id in classifying_ids() {
            let (mode, body) = serve_one_shot(id, "mashup", |cfg, http| async move {
                classify_mode(
                    &cfg,
                    &HttpExchange::new(&cfg, &http),
                    "mash these two songs up",
                    &[],
                )
                .await
            })
            .await;
            assert_eq!(mode, Mode::Mashup, "{id}");
            match crate::provider::provider_from_id(id).wire_format() {
                WireFormat::AnthropicMessages => {
                    assert_eq!(body["thinking"], json!({ "type": "disabled" }), "{id}");
                }
                WireFormat::ChatCompletions | WireFormat::Responses => {
                    assert!(body.get("thinking").is_none(), "{id}: {body}");
                }
            }
            // Room for a model that thinks before its one word. The
            // literal is deliberate: a lowered constant must not pass.
            let cap = body
                .get("max_tokens")
                .or_else(|| body.get("max_completion_tokens"))
                .and_then(Value::as_u64);
            assert_eq!(cap, Some(u64::from(CLASSIFIER_MAX_TOKENS)), "{id}");
            assert!(cap.is_some_and(|c| c >= 256), "{id}: {cap:?}");
        }
    }

    /// `thinking_off` is what puts the field on the wire, and only on the
    /// Anthropic format.
    #[test]
    fn thinking_off_is_a_request_for_the_anthropic_body_only() {
        for id in crate::SUPPORTED_PROVIDER_IDS {
            let cfg = LlmConfig::new(crate::provider::provider_from_id(id), "k");
            let off = one_shot_body(&cfg, "m".into(), 7, &["s"], vec![], None, true);
            let on = one_shot_body(&cfg, "m".into(), 7, &["s"], vec![], None, false);
            assert!(on.get("thinking").is_none(), "{id}");
            match cfg.provider.wire_format() {
                WireFormat::AnthropicMessages => {
                    assert_eq!(off["thinking"], json!({ "type": "disabled" }), "{id}")
                }
                WireFormat::ChatCompletions | WireFormat::Responses => {
                    assert!(off.get("thinking").is_none(), "{id}")
                }
            }
        }
    }

    /// A reply to a request with an effort can lead with a `thinking`
    /// block, which has no text. Reading `content[0]` found nothing and
    /// reported the plan unavailable.
    #[test]
    fn the_reply_text_is_found_past_a_leading_thinking_block() {
        let cfg = LlmConfig::new_anthropic("k");
        let body = json!({
            "content": [
                { "type": "thinking", "thinking": "", "signature": "SIG" },
                { "type": "text", "text": "<plan>[]</plan>" }
            ]
        });
        assert_eq!(
            extract_response_text(&cfg, &body).as_deref(),
            Some("<plan>[]</plan>")
        );
        // Thinking and nothing after it (cut off at max_tokens) is no text.
        let cut_off =
            json!({ "content": [{ "type": "thinking", "thinking": "", "signature": "S" }] });
        assert_eq!(extract_response_text(&cfg, &cut_off), None);
    }

    // ------------------------------------------------------------------
    // one_shot_messages (#418)
    // ------------------------------------------------------------------

    /// A turn that used a tool: the request, the model's tool call (no
    /// text), the tool's result (no text), and the model's reply.
    fn tool_turn(request: &str, reply: &str) -> Vec<Message> {
        vec![
            Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: request.into(),
                }],
            },
            Message {
                role: Role::Assistant,
                content: vec![ContentBlock::ToolUse {
                    extra_content: None,
                    id: "t1".into(),
                    name: "gain".into(),
                    input: json!({}),
                }],
            },
            Message {
                role: Role::User,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "t1".into(),
                    content: "{\"gain_db\":3}".into(),
                    is_error: None,
                }],
            },
            Message {
                role: Role::Assistant,
                content: vec![ContentBlock::Text { text: reply.into() }],
            },
        ]
    }

    fn assert_sendable(messages: &[Value]) {
        assert!(!messages.is_empty());
        for (i, m) in messages.iter().enumerate() {
            let text = m["content"].as_str().expect("text content");
            assert!(
                !text.trim().is_empty(),
                "message {i} is empty: {messages:?}"
            );
            if i > 0 {
                assert_ne!(
                    m["role"],
                    messages[i - 1]["role"],
                    "roles repeat at {i}: {messages:?}"
                );
            }
        }
        assert_eq!(messages.last().unwrap()["role"], "user");
    }

    #[test]
    fn a_tool_using_turn_leaves_no_empty_message() {
        let conversation = tool_turn("make it louder", "Done, +3 dB.");
        let messages = one_shot_messages(&conversation, None, "do that again");
        assert_sendable(&messages);
        assert_eq!(messages.len(), 3, "{messages:?}");
        assert_eq!(messages[0]["content"], "make it louder");
        assert_eq!(messages[2]["content"], "do that again");
    }

    /// A turn whose reply was tool calls only leaves two user messages
    /// side by side once the empty ones go; they are merged.
    #[test]
    fn user_messages_left_side_by_side_are_merged() {
        let mut conversation = tool_turn("make it louder", "");
        conversation.pop();
        let messages = one_shot_messages(&conversation, None, "and fade it out");
        assert_sendable(&messages);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["content"], "make it louder\n\nand fade it out");
    }

    #[test]
    fn the_classifier_keeps_the_most_recent_turns() {
        let mut conversation = Vec::new();
        for i in 0..5 {
            conversation.extend(tool_turn(&format!("request {i}"), &format!("reply {i}")));
        }
        let messages = one_shot_messages(&conversation, Some(6), "the new one");
        assert_sendable(&messages);
        assert_eq!(messages.len(), 7, "six of history and the new message");
        assert_eq!(messages.last().unwrap()["content"], "the new one");
        assert_eq!(messages[0]["content"], "request 2");
    }

    // ------------------------------------------------------------------
    // parse_tool_args (#409)
    // ------------------------------------------------------------------

    #[test]
    fn a_call_with_no_arguments_is_an_empty_object() {
        assert_eq!(parse_tool_args("").unwrap(), json!({}));
        assert_eq!(parse_tool_args("  \n").unwrap(), json!({}));
    }

    #[test]
    fn arguments_are_parsed_as_json() {
        assert_eq!(
            parse_tool_args(r#"{"track":0}"#).unwrap(),
            json!({"track": 0})
        );
    }

    #[test]
    fn truncated_arguments_are_still_malformed() {
        assert!(parse_tool_args(r#"{"track":"#).is_err());
    }

    // ------------------------------------------------------------------
    // each tool's own view
    // ------------------------------------------------------------------

    /// A one-track session, and the result of `audition_effect` run on it
    /// with `args`, through the real dispatcher. The temp dir is returned
    /// so the excerpt the result names is still there to check.
    fn audition_through_the_dispatcher(args: Value) -> (tempfile::TempDir, Value) {
        use hound::{SampleFormat, WavSpec, WavWriter};

        let tmp = tempfile::TempDir::new().expect("tempdir");
        let src = tmp.path().join("tone.wav");
        let sr = 8_000u32;
        let spec = WavSpec {
            channels: 1,
            sample_rate: sr,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let mut w = WavWriter::create(&src, spec).expect("wav writer");
        for n in 0..sr {
            let t = n as f32 / sr as f32;
            let s = (2.0 * std::f32::consts::PI * 440.0 * t).sin() * 0.4;
            w.write_sample((s * 32_767.0) as i16).unwrap();
        }
        w.finalize().unwrap();

        let mut store = session::Store::open(tmp.path()).expect("open store");
        let dispatcher = ToolDispatcher::default_dispatcher();
        let mut clipboard: Option<tools::Clipboard> = None;
        let mut ctx = ToolContext {
            store: &mut store,
            user_message: "",
            clipboard: &mut clipboard,
            allowed_tools: None,
        };
        let load = dispatcher
            .invoke("load", json!({ "path": src.to_string_lossy() }), &mut ctx)
            .expect("load dispatches");
        assert!(matches!(load, ToolResult::Ok(_)), "load failed: {load:?}");

        let result = dispatcher
            .invoke("audition_effect", args, &mut ctx)
            .expect("audition_effect dispatches");
        match result {
            ToolResult::Ok(v) => (tmp, v),
            ToolResult::Error(msg) => panic!("audition_effect errored: {msg}"),
        }
    }

    /// `audition_effect` renders an excerpt and used to return only its
    /// path, as JSON, into the chat — a full render nobody could hear
    /// without leaving the app (#258).
    ///
    /// This drives the real tool for the same reason the spectrum test
    /// below does: the tool's result and this enum are declared in two
    /// different crates, and a JSON literal here would keep passing
    /// after the tool stopped emitting the tag. That is precisely how
    /// the audition shipped unreachable in the first place.
    #[test]
    fn audition_result_becomes_a_playable_view() {
        let (_tmp, mut value) = audition_through_the_dispatcher(json!({
            "track": 0,
            "kind": "low_pass_filter",
            "params": { "cutoff_hz": 1_000.0 },
            "start_sec": 0.0,
            "end_sec": 0.5,
        }));

        let view = audition_view(&value)
            .expect("audition_effect's result must survive the trip to the UI as a ToolView");
        let crate::ToolView::Audition {
            path,
            kind,
            track,
            target,
            start_sec,
            end_sec,
            summary,
        } = view
        else {
            panic!("audition_effect must project to an Audition view, got {view:?}");
        };

        // The player loads this path. A relative or empty one plays
        // nothing, and it fails silently in a webview.
        assert!(
            std::path::Path::new(&path).is_absolute(),
            "the player needs an absolute path, got {path:?}"
        );
        assert!(
            std::path::Path::new(&path).exists(),
            "the view names {path:?}, which does not exist — the excerpt was never rendered"
        );
        assert_eq!(kind, "low_pass_filter");
        assert_eq!(track, Some(0));
        assert_eq!(target.as_deref(), Some("track 0"));
        assert_eq!(start_sec, 0.0);
        assert_eq!(end_sec, 0.5);
        assert!(
            summary.is_some_and(|s| !s.is_empty()),
            "the caption under the player comes from the tool's summary"
        );

        // And the model's copy loses the path it could only recite.
        // This is the other half of #258: the path stopped being chat
        // text at the same moment it became a player.
        strip_view_only_fields(&mut value, view_only_of("audition_effect"));
        assert!(
            value.get("path").is_none(),
            "the model still receives the excerpt's path as text: {value}"
        );
        assert!(
            value.get("summary").is_some(),
            "the model must keep the summary — it is how it learns nothing was committed"
        );
    }

    /// A master audition has no track to name, and `ToolView::Audition`
    /// used to require one: the parse failed, the view's parse returned
    /// `None`, and the excerpt rendered without a player (#533). The same
    /// drive through the real tool as above, for the master bus.
    #[test]
    fn a_master_audition_becomes_a_playable_view_without_a_track() {
        let (_tmp, value) = audition_through_the_dispatcher(json!({
            "scope": "master",
            "kind": "limiter",
            "params": { "ceiling_db": -6.0 },
            "start_sec": 0.0,
            "end_sec": 0.5,
        }));

        let view = audition_view(&value)
            .expect("a master audition's result must survive the trip to the UI as a ToolView");
        // On the wire the view carries no `track` key at all, so the UI
        // reads an absent field rather than a `null` it would print.
        let wire = serde_json::to_value(&view).expect("serialises");
        let crate::ToolView::Audition {
            path,
            kind,
            track,
            target,
            ..
        } = view
        else {
            panic!("a master audition must project to an Audition view, got {view:?}");
        };
        assert!(std::path::Path::new(&path).exists());
        assert_eq!(kind, "limiter");
        assert_eq!(track, None, "the master bus is not a track");
        assert_eq!(target.as_deref(), Some("the master bus"));
        assert!(wire.get("track").is_none(), "{wire}");
        assert_eq!(wire["target"], "the master bus");
    }

    /// The shape `plot_spectrum` emits and the shape the UI draws are
    /// declared in two different crates, and nothing used to hold them
    /// together — the chart component sat unreachable for exactly that
    /// reason. So this drives the real tool rather than a JSON literal:
    /// a literal would keep passing after the tool's output changed.
    #[test]
    fn plot_spectrum_result_becomes_a_drawable_view() {
        use hound::{SampleFormat, WavSpec, WavWriter};

        let tmp = tempfile::TempDir::new().expect("tempdir");
        let src = tmp.path().join("tone.wav");
        let sr = 8_000u32;
        let spec = WavSpec {
            channels: 1,
            sample_rate: sr,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let mut w = WavWriter::create(&src, spec).expect("wav writer");
        for n in 0..sr {
            let t = n as f32 / sr as f32;
            let s = (2.0 * std::f32::consts::PI * 440.0 * t).sin() * 0.4;
            w.write_sample((s * 32_767.0) as i16).unwrap();
        }
        w.finalize().unwrap();

        let mut store = session::Store::open(tmp.path()).expect("open store");
        let dispatcher = ToolDispatcher::default_dispatcher();
        let mut clipboard: Option<tools::Clipboard> = None;
        let mut ctx = ToolContext {
            store: &mut store,
            user_message: "",
            clipboard: &mut clipboard,
            allowed_tools: None,
        };

        let load = dispatcher
            .invoke("load", json!({ "path": src.to_string_lossy() }), &mut ctx)
            .expect("load dispatches");
        assert!(matches!(load, ToolResult::Ok(_)), "load failed: {load:?}");

        let result = dispatcher
            .invoke(
                "plot_spectrum",
                json!({ "track": 0, "start_sec": 0.0, "end_sec": 0.5 }),
                &mut ctx,
            )
            .expect("plot_spectrum dispatches");
        let value = match result {
            ToolResult::Ok(v) => v,
            ToolResult::Error(msg) => panic!("plot_spectrum errored: {msg}"),
        };

        let view = spectrum_view(&value)
            .expect("plot_spectrum's result must survive the trip to the UI as a ToolView");
        let crate::ToolView::Spectrum { points, summary } = view else {
            panic!("plot_spectrum must project to a Spectrum view, got {view:?}");
        };
        assert!(
            !points.is_empty(),
            "a spectrum with no points draws nothing"
        );
        assert!(
            points.windows(2).all(|w| w[1].hz > w[0].hz),
            "the chart plots points in array order, so they must ascend in frequency"
        );
        assert!(
            summary.is_some(),
            "the caption under the chart came back empty"
        );
    }

    /// The chart keeps the curve; the model gets the analysis instead.
    ///
    /// `plot_spectrum` returns 2048 `{hz, db}` pairs — ~83 KB at 44.1
    /// kHz, about 24k tokens — which the chart needs and a model cannot
    /// read. This drives the real tool and checks the split both ways,
    /// because getting it backwards would either blank the chart or put
    /// the curve back in the context.
    #[test]
    fn the_model_gets_the_analysis_and_the_chart_gets_the_curve() {
        use hound::{SampleFormat, WavSpec, WavWriter};

        let tmp = tempfile::TempDir::new().expect("tempdir");
        let src = tmp.path().join("tone.wav");
        let sr = 8_000u32;
        let spec = WavSpec {
            channels: 1,
            sample_rate: sr,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let mut w = WavWriter::create(&src, spec).expect("wav writer");
        for n in 0..sr {
            let t = n as f32 / sr as f32;
            let s = (2.0 * std::f32::consts::PI * 440.0 * t).sin() * 0.4;
            w.write_sample((s * 32_767.0) as i16).unwrap();
        }
        w.finalize().unwrap();

        let mut store = session::Store::open(tmp.path()).expect("open store");
        let dispatcher = ToolDispatcher::default_dispatcher();
        let mut clipboard: Option<tools::Clipboard> = None;
        let mut ctx = ToolContext {
            store: &mut store,
            user_message: "",
            clipboard: &mut clipboard,
            allowed_tools: None,
        };
        dispatcher
            .invoke("load", json!({ "path": src.to_string_lossy() }), &mut ctx)
            .expect("load dispatches");
        let result = dispatcher
            .invoke(
                "plot_spectrum",
                json!({ "track": 0, "start_sec": 0.0, "end_sec": 0.5 }),
                &mut ctx,
            )
            .expect("plot_spectrum dispatches");
        let mut value = match result {
            ToolResult::Ok(v) => v,
            ToolResult::Error(msg) => panic!("plot_spectrum errored: {msg}"),
        };

        // The chart's half, taken first.
        let view = spectrum_view(&value).expect("the chart must still get its curve");
        let crate::ToolView::Spectrum { points, .. } = &view else {
            panic!("plot_spectrum must project to a Spectrum view, got {view:?}");
        };
        assert!(
            points.len() > 100,
            "the curve was gutted: {} points",
            points.len()
        );

        // The model's half, after the split.
        strip_view_only_fields(&mut value, view_only_of("plot_spectrum"));
        assert!(
            value.get("points").is_none(),
            "the curve is still in the model's copy"
        );

        // What replaced it has to be worth reading.
        for field in [
            "peak_hz",
            "peak_db",
            "centroid_hz",
            "rolloff_hz",
            "noise_floor_db",
            "bands_dbfs",
            "summary",
        ] {
            assert!(
                value.get(field).is_some(),
                "the model lost the curve and got no {field} in exchange"
            );
        }
        let peak = value["peak_hz"].as_f64().expect("peak_hz is a number");
        assert!(
            (peak - 440.0).abs() < 30.0,
            "peak_hz {peak} should be ~440 for a 440 Hz tone"
        );

        let serialised = serde_json::to_string(&value).unwrap();
        assert!(
            serialised.len() < 1_000,
            "the model's copy is {} bytes; the point of this split was to \
             stop sending it kilobytes of float pairs",
            serialised.len()
        );
    }

    /// A tool with no view keeps its whole result: nothing is stripped.
    #[test]
    fn stripping_leaves_ordinary_tool_results_alone() {
        let mut value = json!({ "node_id": "ab12", "summary": "gain applied", "points": 3 });
        let before = value.clone();
        strip_view_only_fields(&mut value, view_only_of("gain"));
        assert_eq!(
            value, before,
            "a tool with no view must keep its result whole"
        );
        assert!(view_only_of("no_such_tool").is_empty());
    }

    /// Every other tool has to stay off this path: a `ToolView` for a
    /// tool the UI can't draw would be a wasted IPC payload at best.
    #[test]
    fn ordinary_tool_results_produce_no_view() {
        assert!(view_from(
            "gain",
            ToolResult::Ok(json!({ "node_id": "ab12", "summary": "gain applied" }))
        )
        .is_none());
        assert!(spectrum_view(&json!({ "type": "waveform", "points": [] })).is_none());
        // Tagged as a spectrum but shaped wrong — better to draw nothing
        // than to hand the canvas a malformed curve.
        assert!(spectrum_view(&json!({ "type": "spectrum", "points": "lots" })).is_none());
    }

    /// The view comes from the tool that ran, not from what its result says
    /// (#1388). Before, any result tagged like an audition opened a player on
    /// the path it named, an MCP server's included, and any error that began
    /// with a transcribe marker drew the speech card.
    #[test]
    fn a_result_shaped_like_another_tools_view_draws_nothing() {
        let audition = json!({
            "type": "audition", "path": "/somewhere/else.wav", "kind": "gain",
            "start_sec": 0.0, "end_sec": 1.0, "summary": null
        });
        assert!(
            audition_view(&audition).is_some(),
            "the fixture is a real audition"
        );
        for tool in ["gain", "plot_spectrum", "transcribe", "no_such_tool"] {
            assert!(
                view_from(tool, ToolResult::Ok(audition.clone())).is_none(),
                "{tool} drew an audition"
            );
        }
        let spectrum = json!({ "type": "spectrum", "points": [{ "hz": 1.0, "db": 0.0 }] });
        assert!(view_from("audition_effect", ToolResult::Ok(spectrum)).is_none());
        let marker = format!(
            "{} whatever",
            tools::tool::transcribe::MARKER_MODEL_NOT_DOWNLOADED
        );
        assert!(
            transcribe_view(&marker).is_some(),
            "the fixture is a real setup error"
        );
        for tool in ["separate_stems", "diarize", "gain", "no_such_tool"] {
            assert!(
                view_from(tool, ToolResult::Error(marker.clone())).is_none(),
                "{tool} drew the speech card"
            );
        }
    }

    // ------------------------------------------------------------------
    // transcribe's setup card
    // ------------------------------------------------------------------

    /// What `transcribe` answers when `error` stops it, through the real
    /// tool and the real dispatcher: the marker is whatever the tool writes,
    /// not a string this file spells.
    fn transcribe_error_for(error: tools::tool::transcribe::SpeechError) -> String {
        use std::sync::Arc;
        use tools::tool::transcribe::{
            Audio, ModelRef, SpeechError, SpeechToText, Spoken, TranscribeTool,
        };

        struct Refuses(SpeechError);
        impl SpeechToText for Refuses {
            fn locate(&self) -> std::result::Result<ModelRef, SpeechError> {
                Err(self.0.clone())
            }
            fn transcribe(
                &self,
                _: &ModelRef,
                _: Audio<'_>,
                _: Option<&str>,
                _: &dyn Fn(usize, usize),
                _: &dyn Fn() -> bool,
            ) -> std::result::Result<Spoken, SpeechError> {
                unreachable!("locate refused")
            }
        }

        let tmp = tempfile::TempDir::new().expect("tempdir");
        let src = tmp.path().join("tone.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 8_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&src, spec).expect("wav writer");
        for n in 0..8_000 {
            w.write_sample((n % 100) as i16).unwrap();
        }
        w.finalize().unwrap();

        let mut store = session::Store::open(tmp.path()).expect("open store");
        let mut clipboard: Option<tools::Clipboard> = None;
        let mut ctx = ToolContext {
            store: &mut store,
            user_message: "",
            clipboard: &mut clipboard,
            allowed_tools: None,
        };
        let load = ToolDispatcher::default_dispatcher()
            .invoke("load", json!({ "path": src.to_string_lossy() }), &mut ctx)
            .expect("load dispatches");
        assert!(matches!(load, ToolResult::Ok(_)), "load failed: {load:?}");

        let mut dispatcher = ToolDispatcher::new();
        dispatcher.register(Box::new(TranscribeTool::with(Arc::new(Refuses(error)))));
        match dispatcher
            .invoke("transcribe", json!({ "track": 0 }), &mut ctx)
            .expect("transcribe dispatches")
        {
            ToolResult::Error(msg) => msg,
            ToolResult::Ok(v) => panic!("transcribe succeeded: {v}"),
        }
    }

    /// One test for each marker, driven through the tool that writes it: the
    /// error text the model reads becomes the card the user sees.
    #[test]
    fn a_missing_speech_model_becomes_its_setup_view() {
        use tools::tool::transcribe::SpeechError;
        let msg = transcribe_error_for(SpeechError::ModelNotDownloaded);
        assert_eq!(
            transcribe_view(&msg),
            Some(crate::ToolView::ModelSetup {
                model: crate::SetupModel::Speech,
                problem: crate::SetupProblem::ModelNotDownloaded,
            })
        );
    }

    #[test]
    fn a_missing_runtime_becomes_its_setup_view() {
        use tools::tool::transcribe::SpeechError;
        let msg = transcribe_error_for(SpeechError::RuntimeUnavailable("none".into()));
        assert_eq!(
            transcribe_view(&msg),
            Some(crate::ToolView::ModelSetup {
                model: crate::SetupModel::Speech,
                problem: crate::SetupProblem::RuntimeUnavailable,
            })
        );
    }

    #[test]
    fn a_damaged_speech_model_becomes_its_setup_view() {
        use tools::tool::transcribe::SpeechError;
        let msg = transcribe_error_for(SpeechError::ModelDamaged);
        assert_eq!(
            transcribe_view(&msg),
            Some(crate::ToolView::ModelSetup {
                model: crate::SetupModel::Speech,
                problem: crate::SetupProblem::ModelDamaged,
            })
        );
    }

    #[test]
    fn a_wrong_model_path_becomes_its_setup_view() {
        use tools::tool::transcribe::SpeechError;
        let msg = transcribe_error_for(SpeechError::ModelPathInvalid);
        assert_eq!(
            transcribe_view(&msg),
            Some(crate::ToolView::ModelSetup {
                model: crate::SetupModel::Speech,
                problem: crate::SetupProblem::ModelPathInvalid,
            })
        );
    }

    /// A marker added to a tool and not handled here would be a card the
    /// user never sees. Each of the three tools that runs a local model draws
    /// its own model's card, and only from its own markers (#1398).
    #[test]
    fn every_marker_a_tool_defines_has_a_view_and_no_two_share_one() {
        let tools_and_markers = [
            ("transcribe", tools::tool::transcribe::MARKERS),
            ("diarize", tools::tool::diarize::MARKERS),
            ("separate_stems", tools::tool::separate_stems::MARKERS),
        ];
        let mut seen = Vec::new();
        for (tool, markers) in tools_and_markers {
            for marker in markers {
                let message = format!("{marker} whatever follows");
                let view = view_from(tool, ToolResult::Error(message.clone()))
                    .unwrap_or_else(|| panic!("{tool}: {marker} has no view"));
                assert!(!seen.contains(&view), "{marker} repeats a view: {view:?}");
                seen.push(view);
                // Another tool's marker is not this tool's card.
                for (other, _) in tools_and_markers {
                    if other != tool {
                        assert!(
                            view_from(other, ToolResult::Error(message.clone())).is_none(),
                            "{other} drew a card for {tool}'s {marker}"
                        );
                    }
                }
            }
        }
    }

    /// Only the start of an error counts. A tool that echoes what it was
    /// given, or a message that talks about a marker, is not the tool saying
    /// the model is missing.
    #[test]
    fn a_marker_that_is_not_at_the_start_is_ignored() {
        for marker in tools::tool::transcribe::MARKERS {
            for text in [
                format!("the tool said {marker} earlier"),
                format!(" {marker} after a space"),
                format!("invalid arguments: {marker}"),
                format!("\n{marker}"),
            ] {
                assert!(transcribe_view(&text).is_none(), "{text:?}");
            }
        }
    }

    /// Ordinary errors, and the sort of thing an assistant writes about the
    /// speech model, are not setup problems. (What the assistant writes does
    /// not come through here at all; this is the other half of that.)
    #[test]
    fn ordinary_errors_and_prose_produce_no_view() {
        for text in [
            "",
            "file not found: /a.wav",
            "unknown language \"xx\": the model has no such language.",
            "Transcription was cancelled by the user. Nothing was changed.",
            "The speech model is not downloaded. Open Settings and press Download.",
            "I could not transcribe it: the speech model is missing.",
        ] {
            assert!(transcribe_view(text).is_none(), "{text:?}");
        }
    }

    #[test]
    fn parse_plan_returns_none_for_malformed_json() {
        let input = "<plan>not json at all</plan>";
        assert!(parse_plan(input).is_none());
    }

    #[test]
    fn parse_plan_handles_surrounding_text() {
        let input = r#"Here is your plan:
<plan>[{"step": 1, "tool": "analyze_track", "description": "BPM check"}]</plan>
No other text."#;
        let steps = parse_plan(input).expect("should parse");
        assert_eq!(steps.len(), 1);
        assert_eq!(
            steps[0].get("description").and_then(|v| v.as_str()),
            Some("BPM check")
        );
    }

    #[test]
    fn parse_plan_single_step_array() {
        let input =
            "<plan>[{\"step\":1,\"tool\":\"render_final\",\"description\":\"Render\"}]</plan>";
        let steps = parse_plan(input).expect("should parse");
        assert_eq!(steps.len(), 1);
    }

    // ------------------------------------------------------------------
    // classify_mode (live API — marked #[ignore] for CI)
    // ------------------------------------------------------------------

    /// This test requires a real ANTHROPIC_API_KEY and makes a network
    /// call. Run manually with:
    ///   ANTHROPIC_API_KEY=sk-... cargo test -p ai -- --ignored
    #[tokio::test]
    #[ignore = "requires live Anthropic API key"]
    async fn classify_mode_returns_mashup_for_mashup_request() {
        let key = std::env::var("ANTHROPIC_API_KEY").expect("ANTHROPIC_API_KEY must be set");
        let cfg = crate::LlmConfig::new_anthropic(key);
        let http = reqwest::Client::new();
        let mode = classify_mode(
            &cfg,
            &HttpExchange::new(&cfg, &http),
            "make a mashup of these two tracks",
            &[],
        )
        .await;
        assert_eq!(
            mode,
            Mode::Mashup,
            "expected Mashup mode for mashup request"
        );
    }

    // ------------------------------------------------------------------
    // Mode selection
    // ------------------------------------------------------------------

    #[test]
    fn select_system_prompt_returns_mashup_prompt_for_mashup_mode() {
        let prompt = select_system_prompt(Mode::Mashup);
        assert!(
            prompt.contains("Mashup Mode"),
            "expected mashup prompt; got: {prompt:.80}"
        );
    }

    #[test]
    fn select_system_prompt_returns_default_for_general_mode() {
        let prompt = select_system_prompt(Mode::General);
        // system.md should NOT contain the mashup header
        assert!(
            !prompt.contains("Mashup Mode"),
            "expected default system prompt; got mashup prompt"
        );
    }

    /// Every mode's prompt says how many tool calls the model has (#439),
    /// after the mode's own text, with the mode's file untouched.
    #[test]
    fn every_mode_s_base_prompt_states_the_tool_budget() {
        for mode in [Mode::Mashup, Mode::Mix, Mode::Voice, Mode::General] {
            let base = base_prompt_with_budget(mode);
            let line = tool_budget_line();
            assert!(
                base.ends_with(&line),
                "{} mode: the budget line is not at the end of the base prompt",
                mode_as_str(mode)
            );
            assert!(
                base.starts_with(select_system_prompt(mode).trim_end()),
                "{} mode: the mode's own prompt was changed",
                mode_as_str(mode)
            );
            assert!(
                base.contains(&format!("at most {MAX_TOOL_CALLS_PER_TURN} tool calls")),
                "{} mode: {base:?}",
                mode_as_str(mode)
            );
        }
    }

    /// What the model reads for a call it was not allowed to make has to
    /// say why, and what to do next, in the words it can act on.
    #[test]
    fn the_not_run_answer_names_the_budget_and_asks_for_a_summary() {
        let answer = budget_reached_result();
        assert!(
            answer.contains(&MAX_TOOL_CALLS_PER_TURN.to_string()),
            "{answer:?}"
        );
        assert!(answer.starts_with("Not run"), "{answer:?}");
        assert!(answer.contains("what is left"), "{answer:?}");
        assert!(budget_notice().contains(&MAX_TOOL_CALLS_PER_TURN.to_string()));
    }

    // ------------------------------------------------------------------
    // System-prompt assembly order: base → memory → session context.
    // ------------------------------------------------------------------

    /// `SystemPromptParts` with every fragment empty, to be filled in
    /// by the field the test is about.
    fn parts<'a>(base: &'a str) -> SystemPromptParts<'a> {
        SystemPromptParts {
            base,
            profile: "",
            skills: "",
            memory: "",
            context: "",
        }
    }

    #[test]
    fn assemble_no_extras_passes_base_through_unchanged() {
        assert_eq!(assemble_system_prompt(&parts("BASE")), "BASE");
    }

    #[test]
    fn assemble_orders_base_profile_skills_memory_ctx() {
        let out = assemble_system_prompt(&SystemPromptParts {
            base: "BASE",
            profile: "PRO",
            skills: "SKL",
            memory: "MEM",
            context: "CTX",
        });
        let base = out.find("BASE").expect("missing base");
        let pro = out.find("PRO").expect("missing profile");
        let skl = out.find("SKL").expect("missing skills");
        let mem = out.find("MEM").expect("missing memory");
        let ctx = out.find("CTX").expect("missing ctx");
        assert!(base < pro, "profile must come after base");
        assert!(pro < skl, "skills must come after profile");
        assert!(skl < mem, "memory must come after skills");
        assert!(mem < ctx, "session ctx must come after memory");
    }

    #[test]
    fn assemble_skips_empty_blocks_cleanly() {
        let out = assemble_system_prompt(&SystemPromptParts {
            context: "CTX",
            ..parts("BASE")
        });
        assert!(out.contains("BASE"));
        assert!(out.contains("CTX"));
        assert!(!out.contains("\n\n\n"), "must not double-blank-line");
    }

    #[test]
    fn assemble_separates_with_blank_line() {
        let out = assemble_system_prompt(&SystemPromptParts {
            memory: "MEM",
            ..parts("BASE")
        });
        assert!(
            out.contains("BASE\n\nMEM"),
            "base + memory should be separated by a blank line; got {out:?}"
        );
    }

    /// Every failure class has to render something a user can act on.
    ///
    /// Against the real `Display` impl, not a list of strings retyped
    /// into the test — the whole defect was that these classes were
    /// erased, so a test that asserts on its own copies of the messages
    /// would prove nothing about what a user is shown.
    #[test]
    fn every_plan_failure_class_names_itself() {
        use super::PlanUnavailable;

        let cases = [
            PlanUnavailable::Transport("connection reset by peer".into()),
            PlanUnavailable::Status(503),
            PlanUnavailable::BodyParse("expected value at line 1".into()),
            PlanUnavailable::NoResponseText,
            PlanUnavailable::NoPlanBlock,
            PlanUnavailable::EmptyPlan,
        ];

        for case in &cases {
            let rendered = case.to_string();
            assert!(
                rendered.len() > 20,
                "{case:?} renders as {rendered:?}, too terse to tell a user \
                 what happened"
            );
            // The reason is appended to "Plan step skipped — …", so it
            // must not merely restate the event.
            assert!(
                !rendered.to_lowercase().contains("plan unavailable"),
                "{rendered:?} restates the event instead of naming the cause"
            );
        }

        // The two that carry detail must keep it: a bare "the request
        // failed" is the silent version with extra words.
        assert!(
            PlanUnavailable::Status(503).to_string().contains("503"),
            "the HTTP status was dropped"
        );
        assert!(
            PlanUnavailable::Transport("connection reset by peer".into())
                .to_string()
                .contains("connection reset by peer"),
            "the transport error was dropped"
        );

        // And each class has to be distinguishable from the others, or
        // logging them separately buys nothing.
        let rendered: std::collections::BTreeSet<String> =
            cases.iter().map(|c| c.to_string()).collect();
        assert_eq!(
            rendered.len(),
            cases.len(),
            "two failure classes render identically: {rendered:?}"
        );
    }

    /// The wiring `session_context.rs` could not reach.
    ///
    /// Its `agent_loop_accepts_session_context` was a compile-test over
    /// a re-export: it never named `agent_loop`, never called anything,
    /// and would have passed with the context dropped from the prompt
    /// entirely. What actually has to hold is that a `SessionContext`
    /// reaches the assembler through `render_block`, and lands in the
    /// context slot rather than one of the four fragments beside it.
    #[test]
    fn a_session_context_reaches_the_prompt_in_the_context_slot() {
        use crate::session_context::{render_block, SessionContext};

        let ctx = SessionContext {
            selection: Some(tools::Range {
                start_sec: 1.0,
                end_sec: 2.5,
            }),
            ..Default::default()
        };
        let rendered = render_block(&ctx);
        assert!(
            rendered.contains("current_selection"),
            "render_block produced nothing to look for: {rendered:?}"
        );

        let out = assemble_system_prompt(&SystemPromptParts {
            base: "BASE",
            profile: "",
            skills: "",
            memory: "MEM",
            context: &rendered,
        });

        assert!(
            out.contains("current_selection"),
            "the session context never made it into the prompt"
        );
        let mem = out.find("MEM").expect("missing memory");
        let sel = out.find("current_selection").expect("missing selection");
        assert!(
            mem < sel,
            "the session context is ahead of memory — the two fragments are \
             swapped"
        );
    }

    #[test]
    fn filter_tool_schemas_keeps_whitelisted_only() {
        use serde_json::json;
        let schemas = json!([
            { "name": "load", "description": "" },
            { "name": "gain", "description": "" },
            { "name": "fade", "description": "" },
        ]);
        let out = filter_tool_schemas(schemas, &["load".into(), "gain".into()]);
        let names: Vec<&str> = out
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|s| s.get("name").and_then(|v| v.as_str()))
            .collect();
        assert_eq!(names, vec!["load", "gain"]);
    }

    #[test]
    fn filter_tool_schemas_excludes_blacklisted() {
        use serde_json::json;
        let schemas = json!([
            { "name": "load", "description": "" },
            { "name": "gain", "description": "" },
            { "name": "fade", "description": "" },
        ]);
        let all_names = vec!["load".to_string(), "gain".to_string(), "fade".to_string()];
        let blacklist = ["gain".to_string()];
        let remaining: Vec<String> = all_names
            .into_iter()
            .filter(|t| !blacklist.contains(t))
            .collect();
        let out = filter_tool_schemas(schemas, &remaining);
        let names: Vec<&str> = out
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["load", "fade"]);
    }

    #[test]
    fn filter_tool_schemas_empty_whitelist_hides_everything() {
        use serde_json::json;
        let schemas = json!([{ "name": "load" }]);
        let out = filter_tool_schemas(schemas, &[]);
        assert!(out.as_array().unwrap().is_empty());
    }

    // ------------------------------------------------------------------
    // Misc: json round-trip through parse_plan
    // ------------------------------------------------------------------

    #[test]
    fn parse_plan_values_are_objects_not_nulls() {
        let steps = vec![
            json!({"step": 1, "tool": "analyze_track", "description": "A BPM"}),
            json!({"step": 2, "tool": "time_stretch", "description": "Stretch B"}),
        ];
        let serialised = serde_json::to_string(&steps).unwrap();
        let wrapped = format!("<plan>{serialised}</plan>");
        let parsed = parse_plan(&wrapped).expect("round-trip must succeed");
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0]["tool"], json!("analyze_track"));
        assert_eq!(parsed[1]["description"], json!("Stretch B"));
    }

    // ------------------------------------------------------------------
    // The one-shot calls against the scripted model (ADR 0007)
    //
    // The policy around the classifier and the plan (what falls back to
    // general, what a plan failure is called, what is asked for) with no
    // HTTP and no wire format. The wire shapes stay tested above.
    // ------------------------------------------------------------------

    use crate::exchange::ScriptedExchange;
    use crate::one_shot::OneShotError;

    fn scripted_one_shots(
        replies: impl IntoIterator<Item = crate::one_shot::OneShotReply>,
    ) -> ScriptedExchange {
        ScriptedExchange::of_steps([]).answering_one_shots(replies)
    }

    #[tokio::test]
    async fn the_classifier_reads_the_scripted_label_and_asks_for_no_thinking() {
        let cfg = LlmConfig::new_anthropic("key");
        let model = scripted_one_shots([Ok(Some("Mashup.".into()))]);
        let mode = classify_mode(&cfg, &model, "mash these up", &[]).await;
        assert_eq!(mode, Mode::Mashup);
        let sent = model.one_shot_requests();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].model, cfg.wire_classifier_model());
        assert_eq!(sent[0].max_tokens, CLASSIFIER_MAX_TOKENS);
        assert!(sent[0].thinking_off);
        assert_eq!(sent[0].effort, None);
        assert_eq!(sent[0].messages.last().unwrap()["content"], "mash these up");
    }

    #[tokio::test]
    async fn a_failed_or_empty_classifier_call_is_general() {
        let cfg = LlmConfig::new_anthropic("key");
        for reply in [
            Err(OneShotError::Transport("down".into())),
            Err(OneShotError::Status(500)),
            Err(OneShotError::Body("not json".into())),
            Ok(None),
        ] {
            let model = scripted_one_shots([reply]);
            assert_eq!(
                classify_mode(&cfg, &model, "mash these up", &[]).await,
                Mode::General
            );
        }
        // Nothing scripted at all is a provider that is down.
        let model = scripted_one_shots([]);
        assert_eq!(
            classify_mode(&cfg, &model, "mash these up", &[]).await,
            Mode::General
        );
    }

    #[tokio::test]
    async fn the_plan_request_carries_the_prompt_the_instruction_and_the_effort() {
        let cfg = LlmConfig::new_anthropic("key").with_effort(Effort::High);
        let plan = r#"<plan>[{"step":1,"tool":"set_track_gain","description":"Louder"}]</plan>"#;
        let model = scripted_one_shots([Ok(Some(plan.into()))]);
        let tools = registry(&["set_track_gain"]);
        let steps = fetch_plan(&cfg, &model, "SYSTEM-PROMPT", &[], "louder", &tools)
            .await
            .expect("a plan");
        assert_eq!(steps.len(), 1);
        let sent = &model.one_shot_requests()[0];
        assert_eq!(sent.model, cfg.wire_model());
        assert_eq!(sent.max_tokens, PLAN_MAX_TOKENS);
        assert_eq!(sent.system.len(), 2);
        assert_eq!(sent.system[0], "SYSTEM-PROMPT");
        assert!(sent.system[1].contains("<plan>"));
        assert_eq!(sent.effort, cfg.effective_effort());
        assert!(!sent.thinking_off);
    }

    #[tokio::test]
    async fn each_way_a_one_shot_fails_is_its_own_plan_failure() {
        let cfg = LlmConfig::new_anthropic("key");
        let tools = registry(&["set_track_gain"]);
        let ask = |reply| {
            let model = scripted_one_shots([reply]);
            let (cfg, tools) = (cfg.clone(), tools.clone());
            async move { fetch_plan(&cfg, &model, "S", &[], "louder", &tools).await }
        };
        assert!(matches!(
            ask(Err(OneShotError::Transport("reset".into()))).await,
            Err(PlanUnavailable::Transport(m)) if m == "reset"
        ));
        assert!(matches!(
            ask(Err(OneShotError::Status(503))).await,
            Err(PlanUnavailable::Status(503))
        ));
        assert!(matches!(
            ask(Err(OneShotError::Body("eof".into()))).await,
            Err(PlanUnavailable::BodyParse(m)) if m == "eof"
        ));
        assert!(matches!(
            ask(Ok(None)).await,
            Err(PlanUnavailable::NoResponseText)
        ));
        assert!(matches!(
            ask(Ok(Some("no block here".into()))).await,
            Err(PlanUnavailable::NoPlanBlock)
        ));
        assert!(matches!(
            ask(Ok(Some("<plan>[]</plan>".into()))).await,
            Err(PlanUnavailable::EmptyPlan)
        ));
    }
}
