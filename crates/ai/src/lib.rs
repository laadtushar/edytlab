//! AI layer (Phase 1, M10).
//!
//! Wraps Anthropic's Messages API behind an [`Agent`] type that runs
//! the tool-calling loop against the [`tools::ToolDispatcher`] from
//! M07–M09. The agent owns the conversation history (in-memory; Phase 2
//! adds persistence) and emits a stream of [`AgentEvent`]s suitable for
//! piping into a Tauri channel.
//!
//! Usage sketch:
//!
//! ```ignore
//! use std::sync::{Arc, Mutex};
//! use ai::{Agent, LlmConfig};
//!
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! let api_key = ai::keychain::load_api_key(ai::ANTHROPIC_ID).expect("api key not configured");
//! let dispatcher = Arc::new(Mutex::new(tools::ToolDispatcher::default_dispatcher()));
//! let store = session::Store::open_shared(std::path::Path::new("/tmp/proj"))?.handle();
//!
//! let mut agent = Agent::new(
//!     LlmConfig::new_anthropic(api_key),
//!     dispatcher,
//!     store,
//!     ai::PlanGate::new(),
//!     Arc::new(std::sync::Mutex::new(None)),
//! );
//!
//! let result = agent
//!     .turn("normalize this to -1 dBFS".to_string(), |event| {
//!         println!("{event:?}");
//!     })
//!     .await?;
//! println!("final: {}", result.text);
//! # Ok(()) }
//! ```

pub mod agent_loop;
pub mod anthropic;
mod approval;
mod chat_completions;
pub mod chatgpt;
mod context_window;
mod conversation;
mod credential;
pub mod exchange;
pub mod keychain;
pub mod models;
pub mod oauth;
pub mod one_shot;
pub mod plan_gate;
pub mod prompt;
pub mod provider;
pub mod responses;
pub mod session_context;
pub mod tool_selection;
pub mod validate;
mod wire;

pub use wire::{stream_codec_for, StreamCodec};

pub use session_context::{
    render_block as render_session_block, BusBrief, SendBrief, SessionContext, TrackBrief,
};

use std::sync::{Arc, Mutex};

use anthropic::Message;

pub use anthropic::Effort;
pub use chatgpt::{ChatGptProvider, PlanUsageError};
pub use credential::Credential;
pub use models::{
    anthropic_fallback_models, list_models_for, list_models_for_at, Catalogue, CatalogueSource,
    ModelInfo,
};
pub use plan_gate::PlanGate;
pub use prompt::{DEFAULT_BASE_URL, DEFAULT_MODEL, MAX_TOOL_CALLS_PER_TURN};
pub use provider::{
    AnthropicProvider, CredentialKind, LlmProvider, OpenAIProvider, OpenRouterProvider,
    ProviderFailure, ToolSet, WireFormat, ANTHROPIC_ID, CHATGPT_ID, OPENAI_ID, OPENROUTER_ID,
    SUPPORTED_PROVIDER_IDS,
};

/// Classifier model used for cheap mode detection (M27): the current Haiku,
/// which the models overview describes as "for high-volume, latency-sensitive
/// tasks such as classification, extraction, and routing"
/// (<https://platform.claude.com/docs/en/about-claude/models/overview>).
/// It thinks by default, so the classifier request is sent with thinking
/// disabled (see `classify_mode`).
pub const CLASSIFIER_MODEL: &str = "claude-haiku-5-5";

/// Configuration for the LLM client.
///
/// Extracted from the original `AnthropicConfig` to support multiple
/// providers (Anthropic + OpenRouter today, more later). The provider
/// supplies headers and model translation; the [`LlmConfig`] owns the
/// per-call data (credential, model, optional base URL override).
///
/// `base_url_override` is parameterised so integration tests can point
/// the agent at a `wiremock` server without monkey-patching DNS or env
/// vars. When `None` the provider's default base URL is used.
#[derive(Debug, Clone)]
pub struct LlmConfig {
    /// Provider implementation: defines auth headers, default model,
    /// and model id translation.
    pub provider: Arc<dyn LlmProvider>,
    /// What each request authenticates with: an API key loaded from the OS
    /// keychain, or the signed-in ChatGPT session that hands out a fresh
    /// bearer token every time. Never logged ([`Credential`]'s `Debug` shows
    /// neither).
    pub credential: Credential,
    /// Canonical (Anthropic-shaped) model id. Translated per-provider
    /// before being sent on the wire. Defaults to the provider's
    /// [`LlmProvider::default_model`].
    pub model: String,
    /// Base URL override (no trailing slash). When `None` the
    /// provider's [`LlmProvider::base_url`] is used. Tests set this to
    /// the `wiremock` server URI.
    pub base_url_override: Option<String>,
    /// Reasoning effort the user picked, or `None` for the model's own
    /// default. Read through [`LlmConfig::effective_effort`], which
    /// drops it for a provider that cannot take it.
    pub effort: Option<Effort>,
    /// A test's hook on each streamed request body, run after the wire
    /// codec has built it ([`LlmConfig::with_body_tap`]). `None` in every
    /// production config: nothing in the app sets it.
    #[doc(hidden)]
    pub body_tap: Option<BodyTap>,
}

/// A hook that adjusts, and may record, a streamed request body once the
/// wire codec has built it. Test-only seam, see [`LlmConfig::with_body_tap`].
#[doc(hidden)]
#[derive(Clone)]
pub struct BodyTap(Arc<dyn Fn(&mut serde_json::Value) + Send + Sync>);

impl BodyTap {
    pub(crate) fn apply(&self, body: &mut serde_json::Value) {
        (self.0)(body);
    }
}

impl std::fmt::Debug for BodyTap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BodyTap")
    }
}

impl LlmConfig {
    /// Build a config from a provider + key. Uses the provider's default
    /// model and default base URL.
    pub fn new(provider: Arc<dyn LlmProvider>, api_key: impl Into<String>) -> Self {
        Self::with_credential(provider, Credential::ApiKey(api_key.into()))
    }

    /// Build a config from a provider + any [`Credential`].
    pub fn with_credential(provider: Arc<dyn LlmProvider>, credential: Credential) -> Self {
        let model = provider.default_model().to_string();
        Self {
            provider,
            credential,
            model,
            base_url_override: None,
            effort: None,
            body_tap: None,
        }
    }

    /// Override the (canonical) model id.
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = model.into();
        self
    }

    /// Override the base URL (used by tests against `wiremock`).
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url_override = Some(base_url.into());
        self
    }

    /// Set the reasoning effort. Only a provider that
    /// [`supports it`](LlmProvider::supports_effort) ever sends it.
    pub fn with_effort(mut self, effort: Effort) -> Self {
        self.effort = Some(effort);
        self
    }

    /// Test seam: run `tap` on every streamed request body after the wire
    /// codec has built it, so a test can add to the body and record what was
    /// sent (`tests/live_thinking_binding.rs`). Production never calls it.
    #[doc(hidden)]
    pub fn with_body_tap(
        mut self,
        tap: impl Fn(&mut serde_json::Value) + Send + Sync + 'static,
    ) -> Self {
        self.body_tap = Some(BodyTap(Arc::new(tap)));
        self
    }

    /// The effort a request should carry: the chosen one, if this
    /// provider's endpoint accepts it, else `None`.
    ///
    /// Every request builder reads this and not the field, so a value
    /// stored against Anthropic and left behind after a switch to
    /// OpenAI (or an OpenRouter gateway that never heard of
    /// `output_config`) cannot reach a server that would reject it.
    pub fn effective_effort(&self) -> Option<Effort> {
        self.effort.filter(|_| self.provider.supports_effort())
    }

    /// Resolve the base URL: the override if there is one and the provider
    /// [honours it](LlmProvider::honours_base_url_override), else the
    /// provider's own. The ChatGPT plan's does not, so its bearer token goes to
    /// `api.openai.com` whatever was stored or typed.
    pub fn base_url(&self) -> &str {
        match self.base_url_override.as_deref() {
            Some(url) if self.provider.honours_base_url_override() => url,
            _ => self.provider.base_url(),
        }
    }

    /// Wire-format model id (with the provider's translation applied).
    pub fn wire_model(&self) -> String {
        self.provider.translate_model(&self.model)
    }

    /// Wire-format classifier model id (with the provider's translation
    /// applied to the provider's [`LlmProvider::classifier_model`]).
    pub fn wire_classifier_model(&self) -> String {
        self.provider
            .translate_model(self.provider.classifier_model())
    }
}

impl LlmConfig {
    /// Construct an Anthropic-flavoured config from just the API key —
    /// equivalent to the pre-multi-provider `AnthropicConfig::new(key)`.
    /// Preserved as the canonical short-form constructor for the
    /// Anthropic happy path (CLI, tests, the desktop `rebuild_agent`
    /// path).
    pub fn new_anthropic(api_key: impl Into<String>) -> Self {
        Self::new(Arc::new(AnthropicProvider), api_key)
    }

    /// Construct an OpenRouter-flavoured config from just the API key.
    pub fn new_openrouter(api_key: impl Into<String>) -> Self {
        Self::new(Arc::new(OpenRouterProvider), api_key)
    }

    /// Construct an OpenAI-flavoured config from just the API key.
    pub fn new_openai(api_key: impl Into<String>) -> Self {
        Self::new(Arc::new(OpenAIProvider), api_key)
    }

    /// Construct a ChatGPT-plan config from the signed-in session: no key,
    /// a bearer token for each request.
    pub fn new_chatgpt(session: Arc<chatgpt::ChatGptSession>) -> Self {
        Self::new_chatgpt_with(ChatGptProvider::default(), session)
    }

    /// [`Self::new_chatgpt`] with a provider that was set up (its tool set,
    /// its reasoning choice).
    pub fn new_chatgpt_with(
        provider: ChatGptProvider,
        session: Arc<chatgpt::ChatGptSession>,
    ) -> Self {
        Self::with_credential(Arc::new(provider), Credential::ChatGpt(session))
    }
}

/// Back-compat type alias for the pre-multi-provider type name. Existing
/// code that imports `ai::AnthropicConfig` continues to compile; new code
/// should reach for [`LlmConfig`] directly.
pub type AnthropicConfig = LlmConfig;

/// One point of a magnitude spectrum: frequency in hertz, magnitude in
/// dBFS.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct SpectrumPoint {
    pub hz: f32,
    pub db: f32,
}

/// What is wrong with the setup transcription needs: the four problems the
/// user fixes (`tools::tool::transcribe` words each, and starts its error with
/// the marker `agent_loop::extract_error_view` reads). The window draws a card
/// for each, under the tool's badge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum SpeechProblem {
    /// The speech model is not downloaded: Settings → Account → Download.
    ModelNotDownloaded,
    /// There is no usable ONNX Runtime library: a build from source.
    RuntimeUnavailable,
    /// The downloaded model will not load: Remove it and download it again.
    ModelDamaged,
    /// `WHISPER_MODEL_PATH` names something that is not the model.
    ModelPathInvalid,
}

/// The presentable projection of a tool result.
///
/// Tool results are JSON aimed at the model. A couple of them also
/// describe something worth *showing* — a curve to plot, audio to play
/// — and this is that part and only that part; forwarding whole results
/// to the UI would ship transcripts and analysis dumps to a frontend
/// with no use for them.
///
/// A tool opts in by tagging its result with a `type` this enum knows.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToolView {
    /// `plot_spectrum` — an FFT magnitude curve, ordered by frequency.
    Spectrum {
        points: Vec<SpectrumPoint>,
        #[serde(default)]
        summary: Option<String>,
    },
    /// `audition_effect` — an excerpt WAV to play (#258).
    ///
    /// The tool renders the session as it *would* sound with an effect
    /// added, and appends nothing. Before this variant existed the
    /// render happened and then its absolute path was printed into the
    /// chat transcript as JSON, so hearing the audition meant leaving
    /// the app and opening the file in another player — which is the
    /// whole workflow #166 set out to remove.
    ///
    /// The path travels here rather than in the model's copy of the
    /// result for the same reason the spectrum's points do: a filesystem
    /// path is something the UI can open and the model can only recite.
    Audition {
        /// Absolute path to the rendered excerpt.
        path: String,
        /// The effect being auditioned, and where.
        kind: String,
        /// The track, when the audition is on one. Absent for the master
        /// bus and for a bus, which have no index; `target` says where.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        track: Option<usize>,
        /// Where the effect was heard, in words: "track 1", "the master
        /// bus" or `bus "Drums"`. This is what the player shows.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
        start_sec: f64,
        end_sec: f64,
        #[serde(default)]
        summary: Option<String>,
    },
    /// A tool's error that is the user's to fix: the speech model or the ONNX
    /// Runtime transcription needs (#384).
    ///
    /// Unlike the two above this is not a result's tagged JSON. It is made
    /// from a failed call's error text, which begins with a marker the tool
    /// defines once (`tools::tool::transcribe::MARKERS`); the window never sees
    /// that text, only this variant, and switches on it.
    SpeechSetup { problem: SpeechProblem },
}

/// Events emitted to `on_event` during a [`Agent::turn`] call.
#[derive(Debug, Clone)]
pub enum AgentEvent {
    /// A piece of streamed assistant text. Concatenating these in order
    /// yields the assistant's natural-language output for the turn.
    TextDelta(String),
    /// The model started a tool call. The same `id` will appear later
    /// in [`AgentEvent::ToolCallEnd`].
    ToolCallStart { name: String, id: String },
    /// The dispatcher finished invoking a tool call. `ok` is false for
    /// schema validation errors and tool-level errors alike.
    ///
    /// `view` carries the drawable part of the result, for the few tools
    /// that produce one. It is `None` for every tool that returns only text
    /// and numbers, and for every error path but one: a tool's error that
    /// begins with a speech-setup marker carries [`ToolView::SpeechSetup`].
    ToolCallEnd {
        id: String,
        ok: bool,
        view: Option<ToolView>,
    },
    /// A call whose [`AgentEvent::ToolCallStart`] went out as it streamed
    /// and that will never be dispatched: the user declined the held step,
    /// reworded it, or did not answer within five minutes; or the step
    /// would have gone past the tool budget, or a provider called a tool
    /// during the tools-off summary request.
    ///
    /// It ends the badge's lifecycle the way [`AgentEvent::ToolCallEnd`]
    /// does, but it is not a failure, because nothing ran.
    ToolCallNotRun { id: String },
    /// A tool call moved the session's head, to this node: a new one, or
    /// one that was already there (`revert_to`, `fork_node`). The id is the
    /// store's head after the call, not anything in the tool's result
    /// (#594), and it is sent only when the call moved it, whether or not
    /// the call then succeeded. A move the user made while the call ran is
    /// not the call's and is not sent. At most one per call, before the
    /// matching [`AgentEvent::ToolCallEnd`].
    NodeCreated(session::NodeId),
    /// Final event of a turn. Always emitted on success.
    Done,
    /// Emitted before tool execution when something needs the user's
    /// approval. The loop suspends until `approve_plan` or `reject_plan`
    /// is called.
    ///
    /// Two things produce it. A plan the model wrote, when the user
    /// turned plan mode on or the request classified as a mashup; the
    /// steps are the model's own. Or, with Plan first on and no plan from
    /// the model (see [`AgentEvent::PlanUnavailable`]), the first step
    /// that would change the session (#415); the steps are then that
    /// step's concrete tool calls, one `{step, tool, description}` per
    /// call, `description` being the arguments it will run with.
    ///
    /// A plan the model wrote has been checked (#481, #482): a step with
    /// neither a tool nor a description is gone, and so is one that names
    /// `none` or a tool this turn cannot call. A step that names a tool
    /// which does nothing in this build is kept and carries
    /// `"unavailable": true`. Any other step is the model's, as written.
    Plan { steps: Vec<serde_json::Value> },
    /// The user declined. The turn ends having run nothing that changes
    /// the session and appended no node.
    ///
    /// For a declined held step (#415) the tool calls had already been
    /// announced, so each one's [`AgentEvent::ToolCallNotRun`] comes
    /// first, and the model was given a tool result saying the user
    /// declined. There is no [`AgentEvent::Done`] after this.
    PlanRejected,
    /// A plan was asked for and none arrived (#267).
    ///
    /// Distinct from getting no `Plan` event at all, which means no plan
    /// was requested for this turn. `reason` names the failure class —
    /// transport, HTTP status, unparseable body, no text, no `<plan>`
    /// block, or a plan with no steps — so a user who turned Plan First
    /// on can be told what happened rather than left to infer that the
    /// model decided a plan was unnecessary.
    ///
    /// `first_edit_held` says what happens next. `true`: Plan first is on,
    /// and the turn will hold its first step that would change the
    /// session for approval, as an [`AgentEvent::Plan`] (#415). `false`:
    /// a request classified as a mashup with Plan first **off** proceeds
    /// without a gate.
    PlanUnavailable {
        reason: String,
        first_edit_held: bool,
    },
}

/// Outcome of a single [`Agent::turn`] call.
#[derive(Debug, Clone, Default)]
pub struct TurnResult {
    /// All assistant text concatenated, in order. The same string the
    /// caller could rebuild from the `TextDelta` events.
    pub text: String,
    /// `stop_reason` from the final Anthropic response (`end_turn`,
    /// `tool_use`, `max_tokens`, ...). `None` if the server did not
    /// emit one.
    pub stop_reason: Option<String>,
    /// The heads the agent's calls moved the session to during the turn,
    /// in order: one per [`AgentEvent::NodeCreated`].
    pub node_ids: Vec<session::NodeId>,
}

/// AI layer error type. Distinct from tool-level errors (which surface
/// via `tool_result { is_error: true }` to the model).
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("http error: {0}")]
    Http(reqwest::Error),

    // Not "anthropic ...": this is the error for every provider, and a
    // person on Ollama reads that as the app talking to the wrong service
    // (#405). Which provider is in use is on the Settings screen; what
    // failed is the status and the server's own message.
    #[error("the model provider returned an error ({status}): {message}")]
    Api { status: u16, message: String },

    /// The request did not fit the model's context window (#395).
    ///
    /// Split out of [`Error::Api`] because it is the one provider error
    /// with something the person can do about it, and the server's own
    /// words ("exceed_context_size_error") say nothing of that. The
    /// counts are there when the server gave them (llama.cpp does).
    /// Like `Api`, the text names no hosted provider (#405) (it names the
    /// two local servers, Ollama and llama.cpp, only to say where their
    /// context is raised), and it avoids the words a credential error is
    /// recognised by, so the chat does not offer Settings for it.
    #[error("{}", crate::context_window::explain(.needed, .available))]
    ContextTooSmall {
        /// Tokens the request needed, when the server said.
        needed: Option<u64>,
        /// Tokens the model's context holds, when the server said.
        available: Option<u64>,
        /// The server's own body, for the log.
        message: String,
    },

    /// The provider has no model of the id that was sent (#468): retired,
    /// renamed, or never there. See [`provider::is_model_unavailable`] for
    /// what counts, and what does not.
    ///
    /// The text names no provider (#405) and shows none of the provider's
    /// JSON, and the two ids sit in backticks after fixed phrases because the
    /// chat reads them back out of this string to offer the default
    /// (`parseModelUnavailable` in `chat-errors.ts`): change the wording
    /// there too. It avoids the words a credential error is recognised by,
    /// so the chat does not read it as a key problem.
    #[error("model unavailable: the model provider has no model `{model}` (HTTP {status}); it may have been retired. Choose another model in Settings; this provider's default is `{default_model}`.")]
    ModelUnavailable {
        /// The model that was asked for (as the user chose it).
        model: String,
        /// The provider's own default, which is what to switch to.
        default_model: String,
        status: u16,
    },

    #[error("the model provider's stream failed: {0}")]
    ApiStream(String),

    /// ChatGPT plan usage failed in a way that has its own recovery (#474):
    /// the usage limit, an account that is not eligible, plan usage switched
    /// off, a session that ended, a temporary outage, a request the preview
    /// refuses. Nothing is retried on another provider. Its text is for the
    /// person; [`PlanUsageError::code`] is for the window to switch on.
    #[error("{0}")]
    PlanUsage(PlanUsageError),

    #[error("sse parse error: {0}")]
    Sse(eventsource_stream::EventStreamError<std::io::Error>),

    #[error("json parse error: {0}")]
    Json(serde_json::Error),

    #[error("streaming protocol violation: {0}")]
    Protocol(String),

    #[error("tool argument validation failed twice: {0}")]
    ToolValidation(String),

    #[error("plan approval timed out after 5 minutes; nothing was run")]
    PlanTimeout,
}

pub type Result<T> = std::result::Result<T, Error>;

/// The agent. Owns the HTTP client and conversation history; takes
/// shared references to the tool dispatcher, session store so multiple agents (or other callers) can share them.
pub struct Agent {
    cfg: LlmConfig,
    http: reqwest::Client,
    /// The model the turn talks to, when it is not the provider over HTTP
    /// (a scripted one in tests).
    exchange: Option<Arc<dyn exchange::ModelExchange>>,
    dispatcher: Arc<Mutex<tools::ToolDispatcher>>,
    store: Arc<Mutex<session::Store>>,
    /// In-memory audio clipboard for copy_region / paste_region. Shared
    /// with `Workspace` so the same clipboard persists across turns.
    pub(crate) clipboard: Arc<Mutex<Option<tools::Clipboard>>>,
    /// Per-agent conversation history. Phase 1 keeps this in memory;
    /// persistence comes later.
    conversation: conversation::Conversation,
    /// The plan gate (M27, ADR 0002): where a turn waits for the user to
    /// approve, revise or reject a plan. A clone of the handle the Tauri
    /// `Workspace` holds, so `approve_plan` and `reject_plan` answer it
    /// without acquiring the agent Mutex.
    pub(crate) plan_gate: PlanGate,
    /// Ask for a plan on every turn, not only the ones a classifier
    /// happens to call a mashup.
    pub(crate) plan_first: bool,
    /// User memory (global + project). When present, `render()` is
    /// called per turn and the result is spliced into the system
    /// prompt after the base prompt and before `SessionContext`.
    /// `None` for tests / CLI callers that don't wire memory.
    pub(crate) memory: Option<Arc<memory::MemoryStore>>,
    /// User-authored skills library. When present, the agent loop
    /// calls `matches()` against each turn's user message + history
    /// and appends matched skill bodies between the base prompt and
    /// memory.
    pub(crate) skills: Option<Arc<Mutex<skills::SkillLibrary>>>,
    /// Optional agent-profile body — appended to the system prompt
    /// between the base prompt and the matched skills.
    pub(crate) profile_body: Option<String>,
    /// Optional tool-name whitelist. When present, only tools whose
    /// name is in this set are exposed to the model. Combined with
    /// any future capabilities-menu gate by intersection.
    pub(crate) tool_whitelist: Option<Vec<String>>,
}

impl Agent {
    /// Ask for a plan before every turn, rather than only when the
    /// request classifies as a mashup.
    ///
    /// With this on, **no edit runs without approval**. If the model
    /// writes a plan, the user approves the plan. If it does not (it
    /// chose not to, or planning failed for any reason), the first step
    /// that would change the session is shown for approval before it runs
    /// (#415). Tools that only read the session never wait for one.
    pub fn set_plan_first(&mut self, on: bool) {
        self.plan_first = on;
    }

    /// Whether this agent holds edits for approval ([`Agent::set_plan_first`]).
    ///
    /// The app builds a new agent at launch and on every key, model or
    /// base-URL change, and carries the setting into each from its own
    /// state; this is how a test sees that it did.
    pub fn plan_first(&self) -> bool {
        self.plan_first
    }

    /// Build a new agent. `dispatcher`, `store` and `clipboard`
    /// are reference-counted so the caller can keep using them concurrently
    /// (under their respective mutexes). `plan_gate` is a handle on the
    /// gate the caller answers plans through. A caller with no UI to answer
    /// (the CLI) passes a `PlanGate::new()` nothing answers, so a turn that
    /// asks for approval waits out the timeout.
    pub fn new(
        cfg: LlmConfig,
        dispatcher: Arc<Mutex<tools::ToolDispatcher>>,
        store: Arc<Mutex<session::Store>>,
        plan_gate: PlanGate,
        clipboard: Arc<Mutex<Option<tools::Clipboard>>>,
    ) -> Self {
        Self {
            cfg,
            http: reqwest::Client::new(),
            exchange: None,
            dispatcher,
            store,
            clipboard,
            conversation: conversation::Conversation::default(),
            plan_gate,
            plan_first: false,
            memory: None,
            skills: None,
            profile_body: None,
            tool_whitelist: None,
        }
    }

    /// Builder — attach the active agent profile's body. Appended
    /// between the base prompt and the matched skills.
    pub fn with_profile_body(mut self, body: String) -> Self {
        self.profile_body = Some(body);
        self
    }

    /// Builder — take the model's steps from `exchange` instead of the
    /// provider over HTTP. The classifier and the plan request still go to
    /// the provider, so a test that scripts the steps also picks a provider
    /// that [skips the classifier](LlmProvider::skips_classifier) and leaves
    /// Plan first off.
    pub fn with_exchange(mut self, exchange: Arc<dyn exchange::ModelExchange>) -> Self {
        self.exchange = Some(exchange);
        self
    }

    /// Builder — restrict the tool set the model is shown.
    pub fn with_tool_whitelist(mut self, whitelist: Vec<String>) -> Self {
        self.tool_whitelist = Some(whitelist);
        self
    }

    /// Replace the current tool whitelist in place. Returns the previous
    /// value so the caller can restore it after a single turn.
    pub fn swap_tool_whitelist(&mut self, whitelist: Option<Vec<String>>) -> Option<Vec<String>> {
        std::mem::replace(&mut self.tool_whitelist, whitelist)
    }

    /// Builder — attach a memory store. Returns `self` so callers can
    /// chain: `Agent::new(...).with_memory(store)`.
    pub fn with_memory(mut self, memory: Arc<memory::MemoryStore>) -> Self {
        self.memory = Some(memory);
        self
    }

    /// Builder — attach a skill library. Skills are evaluated per
    /// turn against the user message + history; matched skill bodies
    /// are appended to the system prompt between the base prompt and
    /// memory.
    pub fn with_skills(mut self, skills: Arc<Mutex<skills::SkillLibrary>>) -> Self {
        self.skills = Some(skills);
        self
    }

    /// Single conversational turn. Streams the assistant's response,
    /// dispatches any tool calls (synchronously, against the
    /// dispatcher), and loops until the model emits a non-tool stop.
    ///
    /// `on_event` is called from the same task that drives the HTTP
    /// stream, in order; it should not block. The Tauri command layer
    /// pushes events into a `tauri::ipc::Channel` and returns
    /// immediately.
    pub async fn turn<F>(&mut self, user_message: String, on_event: F) -> Result<TurnResult>
    where
        F: FnMut(AgentEvent),
    {
        self.turn_with_context(user_message, None, on_event).await
    }

    /// Like [`Agent::turn`] but takes an optional [`SessionContext`]
    /// (current selection + markers). The context is spliced into the
    /// per-turn system prompt; pass `None` for the no-context default.
    pub async fn turn_with_context<F>(
        &mut self,
        user_message: String,
        session_ctx: Option<&SessionContext>,
        on_event: F,
    ) -> Result<TurnResult>
    where
        F: FnMut(AgentEvent),
    {
        let sent = user_message.clone();
        let http_exchange = exchange::HttpExchange::new(&self.cfg, &self.http);
        let exchange: &dyn exchange::ModelExchange = match &self.exchange {
            Some(scripted) => scripted.as_ref(),
            None => &http_exchange,
        };
        let result = agent_loop::run_turn(
            &agent_loop::TurnContext {
                cfg: &self.cfg,
                exchange,
                dispatcher: &self.dispatcher,
                store: &self.store,
                clipboard: &self.clipboard,
                plan_gate: &self.plan_gate,
            },
            &mut self.conversation,
            agent_loop::TurnRequest {
                plan_first: self.plan_first,
                user_message,
                session_ctx,
                memory_store: self.memory.as_deref(),
                skill_library: self.skills.as_ref().map(Arc::as_ref),
                profile_body: self.profile_body.as_deref(),
                tool_whitelist: self.tool_whitelist.as_deref(),
            },
            on_event,
        )
        .await;
        // A turn that failed before the model answered leaves the message
        // at the end of the conversation. The window's Retry sends it again
        // (#736), and `push_user_text` would join the second copy onto the
        // first, so the model would read it twice. A turn that got further
        // (the model answered, tools ran) ends in something else and is
        // left alone.
        if result.is_err() {
            self.conversation.withdraw_user_text(&sent);
        }
        result
    }

    /// Read-only access to the running conversation, for the UI to
    /// re-render history after a reload.
    pub fn conversation(&self) -> &[Message] {
        self.conversation.messages()
    }

    /// The session store this agent's tool calls edit: the handle it was
    /// built with, which is not necessarily the one the app has open now.
    ///
    /// An agent keeps its store for as long as it lives, so whoever swaps
    /// the open project has to build a new agent. This is how that is
    /// checked: a handle that is not the app's current one means the agent
    /// is editing another project.
    pub fn store(&self) -> &Arc<Mutex<session::Store>> {
        &self.store
    }

    /// The configuration the agent runs on: its provider, credential and
    /// model. Read-only; for a caller that needs to know which provider
    /// instance the agent holds.
    pub fn llm_config(&self) -> &LlmConfig {
        &self.cfg
    }

    /// Takes `text`, the user's message of a turn that failed, back off the
    /// end of the conversation, if the turn left it there unanswered. The
    /// ChatGPT plan keeps such a message to send again after a new sign-in
    /// (#474, G9), and a conversation that still held it would join the second
    /// copy onto the first. `false`, and nothing changed, when the end of the
    /// conversation is anything else (the model answered, or tools ran).
    pub fn withdraw_unanswered_text(&mut self, text: &str) -> bool {
        self.conversation.withdraw_user_text(text)
    }

    /// Reset the conversation history. The next [`Agent::turn`] starts
    /// from a clean slate; the dispatcher / store are
    /// untouched.
    pub fn reset(&mut self) {
        self.conversation.reset();
    }
}
