//! What every command shares and no command owns: the error a command
//! answers with, its result type, the lock helper, the home folder and the
//! "no agent" answer.
//!
//! These lived in `commands/mod.rs` until the core was extracted (ADR 0012);
//! the desktop crate re-exports them from there, so `crate::commands::CommandError`
//! still resolves.

use std::path::PathBuf;
use std::sync::Mutex;

use crate::state::AppState;

/// A keychain failure in the words the window shows. The keys, the sign-in and
/// the ChatGPT token share one credential, so the platform's size limit
/// (`TooLong`, Windows' Credential Manager) is about all of them, and the
/// remedy is to remove one. Never carries a stored value.
pub fn keychain_error_text(error: &keyring::Error) -> String {
    match error {
        keyring::Error::TooLong(..) => "this does not fit in this system's credential store, \
            which holds every saved key and the sign-in together; if other keys are saved, \
            removing one you do not use may make room"
            .to_string(),
        other => other.to_string(),
    }
}

/// Internal error type for the commands layer. Converts to `String`
/// at the IPC boundary because Tauri's return values must implement
/// `Serialize`, and `Display`-derived strings carry exactly as much
/// information as we want surfaced to the frontend.
#[derive(Debug, thiserror::Error)]
pub enum CommandError {
    #[error("session error: {0}")]
    Session(#[from] session::Error),

    #[error("audio engine error: {0}")]
    Engine(#[from] audio_engine::Error),

    #[error("ai error: {0}")]
    Ai(#[from] ai::Error),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("keychain error: {}", keychain_error_text(.0))]
    Keychain(#[from] keyring::Error),

    /// Plan first was turned on or off for this launch, but the choice could
    /// not be written to the settings file (#569), so the next launch will
    /// start from whatever was saved before. The text is for the composer
    /// to show as it is.
    #[error("could not save the Plan first setting ({0}); it applies until edytlab quits")]
    PlanFirstNotSaved(std::io::Error),

    /// Send crash reports was applied for this launch but not saved (#958).
    #[error("could not save the crash reports setting ({0}); it applies until edytlab quits")]
    CrashReportsNotSaved(std::io::Error),

    #[error("invalid node id: {0}")]
    InvalidNodeId(String),

    #[error("no session loaded; call open_project first")]
    NoSession,

    #[error("no agent configured; call set_api_key first")]
    NoAgent,

    /// No agent, because the keychain refused access at launch and was not
    /// asked again. Starts like [`CommandError::NoAgent`] so the frontend,
    /// which reads the text, still offers Settings for it.
    #[error(
        "no agent configured: {0}. Press Save in Settings to try the keychain again, \
         or unlock your keyring and restart edytlab."
    )]
    NoAgentKeychainRefused(String),

    /// No agent, because the ChatGPT plan is the provider and nobody is
    /// signed in. Starts like [`CommandError::NoAgent`] so the frontend still
    /// offers Settings for it, and does not tell anyone to set a key: the
    /// plan has none.
    #[error(
        "no agent configured: the ChatGPT plan is not signed in. Choose Continue with ChatGPT \
         in Settings to sign in."
    )]
    NoAgentChatGpt,

    #[error("invalid path: {0}")]
    InvalidPath(String),

    #[error("invalid marker: {0}")]
    InvalidMarker(String),

    #[error("invalid track control: {0}")]
    InvalidTrackControl(String),

    #[error("internal: a state mutex was poisoned ({0})")]
    Poisoned(&'static str),

    #[error("memory error: {0}")]
    Memory(#[from] memory::Error),

    #[error("invalid memory scope: {0}")]
    InvalidMemoryScope(String),

    #[error("memory store not initialised")]
    NoMemory,

    #[error("skills directory not initialised")]
    NoSkillsDir,

    #[error("invalid skill: {0}")]
    InvalidSkill(String),

    #[error("agent profiles directory not initialised")]
    NoAgentProfilesDir,

    #[error("invalid agent profile: {0}")]
    InvalidAgentProfile(String),

    #[error("mcp error: {0}")]
    Mcp(#[from] mcp::McpError),

    #[error("invalid mcp server: {0}")]
    InvalidMcpServer(String),

    /// A node names derived audio that is gone and could not be rebuilt.
    /// The message already says which file and why.
    #[error("{0}")]
    MissingAudio(String),

    /// The task a command's blocking work ran on did not finish: the work
    /// panicked, or the runtime was shutting down. See [`blocking`].
    ///
    /// A panic in the work reaches here in every build: the release profile
    /// unwinds (#908), so the frontend gets this answer instead of the app
    /// closing.
    #[error("internal: a command's task did not finish ({0})")]
    TaskFailed(String),

    /// The speech model commands (#383). The text is the downloader's own:
    /// an unknown model id, a download that is still running, a disk error.
    #[error("{0}")]
    MlModel(#[from] ml_pipeline::Error),

    /// No models folder, because the OS gave the app no data directory at
    /// launch, so there is nowhere to keep a model.
    #[error("models cannot be downloaded: the app has no data folder to keep them in")]
    NoModelsFolder,

    /// A model that is in `models.json` but that Settings does not offer
    /// yet, so the command will not start its download (see
    /// [`OFFERED_ML_MODELS`]).
    #[error("the model {0:?} is not offered for download")]
    ModelNotOffered(String),
}

impl From<CommandError> for String {
    fn from(value: CommandError) -> Self {
        value.to_string()
    }
}

pub type CmdResult<T> = std::result::Result<T, String>;

/// Convenience: lock a `std::sync::Mutex` and turn poisoning into a
/// `CommandError` so we never `unwrap()` outside test code.
pub fn lock_std<'a, T>(
    mu: &'a Mutex<T>,
    label: &'static str,
) -> Result<std::sync::MutexGuard<'a, T>, CommandError> {
    mu.lock().map_err(|_| CommandError::Poisoned(label))
}

/// `~/.edytlab`, where things that belong to no single project live.
///
/// Resolved from the OS home directory rather than from Tauri's path
/// resolver so these commands stay callable from tests, which have no
/// `App`. Same location either way.
pub fn edytlab_home() -> PathBuf {
    #[allow(deprecated)]
    std::env::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

/// The error for a turn with no agent to run it: the plain one, unless the
/// keychain refused access at launch, which is why the agent was left
/// unbuilt ([`crate::agent_settings`]) and what undoes it.
pub fn no_agent_error(state: &AppState) -> CommandError {
    match state.agent_settings.refusal_note() {
        Some(why) => CommandError::NoAgentKeychainRefused(why),
        None if crate::agent_settings::effective_provider_is_session(state) => {
            CommandError::NoAgentChatGpt
        }
        None => CommandError::NoAgent,
    }
}
