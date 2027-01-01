//! What every command shares and no command owns: the error a command
//! answers with, its result type, the lock helper, the home folder and the
//! "no agent" answer.
//!
//! These lived in `commands/mod.rs` until the core was extracted (ADR 0012);
//! the desktop crate re-exports them from there, so `crate::commands::CommandError`
//! still resolves.

use std::path::PathBuf;
use std::sync::Mutex;

use crate::secrets::SecretError;
use crate::state::Workspace;

/// Internal error type for the commands layer. Converts to `String`
/// at the IPC boundary because Tauri's return values must implement
/// `Serialize`, and `Display`-derived strings carry exactly as much
/// information as we want surfaced to the frontend.
#[derive(Debug, thiserror::Error)]
pub enum CommandError {
    #[error("session error: {0}")]
    Session(#[from] session::Error),

    /// A meter's refusal or a server memory refusal is already a sentence
    /// for the person and is shown as it is; anything else names the engine.
    #[error("{}", engine_text(.0))]
    Engine(#[from] audio_engine::Error),

    #[error("ai error: {0}")]
    Ai(#[from] ai::Error),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    /// A secret could not be written or removed; [`SecretError`] is in the
    /// words the window shows and never carries a stored value.
    #[error("keychain error: {0}")]
    Keychain(#[from] SecretError),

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

    #[error("No project is open. Open a project first.")]
    NoSession,

    /// The node id a caller passed is not in the project (#1362). A node
    /// missing from inside the store (the head's, a parent's) stays a
    /// [`CommandError::Session`] error: that is damage, not a bad request.
    /// The text is the session error's, which it replaces.
    #[error("session error: node not found: {0}")]
    UnknownNode(String),

    #[error("No AI provider is set up yet. Add an API key in Settings, or choose Ollama.")]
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

    /// An edit through a tool did not happen: the tool refused it, or the
    /// store could not be reached. The text is the one the window shows, as
    /// [`crate::open_project::run_track_tool`] answers it.
    #[error("{0}")]
    EditFailed(String),

    /// A batch import could not start: no files were given, or the project's
    /// store could not be opened. A file the load tool refuses is not this;
    /// it is reported in the answer's `failures`.
    #[error("{0}")]
    ImportFailed(String),
    /// A turn on the ChatGPT plan failed in a way the window tells apart
    /// (usage limit, session ended); the text is in the form the window
    /// parses ([`crate::chatgpt::plan_usage_text`]).
    #[error("{0}")]
    PlanUsage(String),
    /// A render, compare or export failed; the text is what the window shows.
    #[error("{0}")]
    RenderFailed(String),
    /// A project name or detail the window cannot keep: blank, too long or
    /// holding a control character. The text says which.
    #[error("{0}")]
    InvalidProjectMeta(String),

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

    /// A settings or key command refused, in the words the desktop has
    /// always answered (the keychain unreadable, a field refused, a
    /// provider's reply to a probe).
    #[error("{0}")]
    Settings(String),

    /// The program has no folder of bundled files (see
    /// [`crate::host::HostDirs::resources`]).
    #[error("this app has no folder of bundled files")]
    NoResources,

    /// A bundled file (a project template, the third-party notices) could
    /// not be read or used. The text names the file, never the folder.
    #[error("{0}")]
    Resource(String),
}

impl CommandError {
    /// The error as the window shows it (#1457): a variant whose own text is
    /// written for a person drops the Rust category prefix that `Display`
    /// keeps for logs (`session error: ` and the like). The web server still
    /// answers with `Display` (#1365).
    fn window_text(&self) -> String {
        use session::Error as S;
        match self {
            Self::Session(S::Io(e)) | Self::Io(e) => {
                format!("Couldn't read or write a file: {e}")
            }
            Self::Session(e) => e.to_string(),
            Self::Ai(e) => e.to_string(),
            Self::Engine(e) => e.to_string(),
            Self::InvalidSkill(text)
            | Self::InvalidMcpServer(text)
            | Self::InvalidAgentProfile(text) => text.clone(),
            other => other.to_string(),
        }
    }
}

impl From<CommandError> for String {
    fn from(value: CommandError) -> Self {
        value.window_text()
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
pub fn no_agent_error(state: &Workspace) -> CommandError {
    match state.agent_settings.refusal_note() {
        Some(why) => CommandError::NoAgentKeychainRefused(why),
        None if crate::agent_settings::effective_provider_is_session(state) => {
            CommandError::NoAgentChatGpt
        }
        None => CommandError::NoAgent,
    }
}

/// What [`CommandError::Engine`] shows: a limit's own sentence alone, so a
/// refused render reads "render limit reached for today: …" rather than
/// "audio engine error: render limit …".
fn engine_text(e: &audio_engine::Error) -> String {
    match e {
        audio_engine::Error::OverBudget(_)
        | audio_engine::Error::NoRoom
        | audio_engine::Error::WavTooLarge => e.to_string(),
        _ => format!("audio engine error: {e}"),
    }
}

#[cfg(test)]
mod window_text_tests {
    use super::CommandError;

    #[test]
    fn a_category_prefix_is_for_logs_not_the_window() {
        let cases = [
            (
                CommandError::from(session::Error::NodeNotFound("abc".into())),
                "node not found: abc".to_string(),
            ),
            (
                CommandError::from(std::io::Error::other("disk full")),
                "Couldn't read or write a file: disk full".to_string(),
            ),
            (
                CommandError::from(ai::Error::Protocol("bad".into())),
                ai::Error::Protocol("bad".into()).to_string(),
            ),
            (
                CommandError::InvalidSkill("Add at least one keyword.".into()),
                "Add at least one keyword.".to_string(),
            ),
            (
                CommandError::InvalidMcpServer("Enter the server's URL.".into()),
                "Enter the server's URL.".to_string(),
            ),
        ];
        for (error, window) in cases {
            assert_eq!(String::from(error), window);
        }
    }
}

#[cfg(test)]
mod engine_text_tests {
    use super::CommandError;

    #[test]
    fn a_limit_shows_its_own_sentence_and_other_engine_errors_name_the_engine() {
        let limit =
            "render limit reached for today: all 120 minutes are used; it resets at midnight UTC";
        let refused = CommandError::from(audio_engine::Error::OverBudget(limit.into()));
        assert_eq!(refused.to_string(), limit);
        let short = CommandError::from(audio_engine::Error::NoRoom);
        assert!(
            !short.to_string().starts_with("audio engine error"),
            "{short}"
        );
        let other = CommandError::from(audio_engine::Error::Encode("bad".into()));
        assert_eq!(other.to_string(), "audio engine error: encoder error: bad");
    }
}
