//! Tauri command handlers wiring the frontend to the Phase 1 core.
//!
//! Each command converts its internal error type to `String` at the
//! IPC boundary because Tauri's command return values must serialise
//! straightforwardly. Internal errors flow through [`CommandError`] so
//! the call sites stay readable; a single `From` impl per source error
//! keeps the conversion noise out of the command bodies.
//!
//! State invariant: the agent is built lazily once both an API key and
//! a project store exist. `save_provider_settings` and `open_project` are
//! the two entry points that may trigger that construction; both go through
//! [`crate::agent_settings`], the one producer of the agent's configuration,
//! so the two commands cannot drift.
//!
//! The commands live in one file per concern (each file says which); this file
//! holds what they share: [`CommandError`], [`CmdResult`], the lock helper and
//! [`blocking`]. Every command is re-exported here, so `crate::commands::name`
//! and the `generate_handler!` list in `lib.rs` do not depend on the file it is in.

use std::path::PathBuf;
use std::sync::Mutex;

use tauri::State;

use crate::state::AppState;

mod agent;
mod agent_profiles;
mod chatgpt;
mod diagnostics;
mod history;
mod import;
mod markers;
mod mcp_servers;
mod ml;
mod plugins;
mod project;
mod recording;
mod render;
mod settings;
mod skill_library;
mod templates;
#[cfg(test)]
mod test_support;
mod tracks;
mod transcript;

pub use self::agent::*;
pub use self::agent_profiles::*;
pub use self::chatgpt::*;
pub use self::diagnostics::*;
pub use self::history::*;
pub use self::import::*;
pub use self::markers::*;
pub use self::mcp_servers::*;
pub use self::ml::*;
pub use self::plugins::*;
pub use self::project::*;
pub use self::recording::*;
pub use self::render::*;
pub use self::settings::*;
pub use self::skill_library::*;
pub use self::templates::*;
pub use self::tracks::*;
pub use self::transcript::*;

/// A keychain failure in the words the window shows. The keys, the sign-in and
/// the ChatGPT token share one credential, so the platform's size limit
/// (`TooLong`, Windows' Credential Manager) is about all of them, and the
/// remedy is to remove one. Never carries a stored value.
pub(crate) fn keychain_error_text(error: &keyring::Error) -> String {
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

pub(crate) type CmdResult<T> = std::result::Result<T, String>;

/// Convenience: lock a `std::sync::Mutex` and turn poisoning into a
/// `CommandError` so we never `unwrap()` outside test code.
pub(crate) fn lock_std<'a, T>(
    mu: &'a Mutex<T>,
    label: &'static str,
) -> Result<std::sync::MutexGuard<'a, T>, CommandError> {
    mu.lock().map_err(|_| CommandError::Poisoned(label))
}

/// Run a command's blocking work on Tokio's blocking pool, and wait for it
/// (#498).
///
/// The session commands wait on `std::sync::Mutex` locks (the store and
/// the dispatcher) that a running tool can hold for a long time. A
/// `std` lock blocks the thread rather than the task, so a command that
/// waited inside its async task held one of the runtime's few workers until
/// the lock came free: about as many waiting fader clicks as there are
/// cores, during one long tool, left no worker to run any async command,
/// including ones that take no lock. The blocking pool exists to be
/// blocked, so the wait happens there and the worker stays free.
///
/// `body` gets the state as the commands do, as `&AppState`. [`AppState`]
/// is a bundle of `Arc`s, so the clone it runs on costs a few reference
/// counts and shares every lock with the original. Keep the rule in
/// CLAUDE.md inside `body`: take the store lock, drop it, then take the
/// dispatcher's (or a render permit).
///
/// A panic in `body` (a poisoned mutex that is `expect`ed, say) comes back
/// as an error; without this it would end the command's task and the
/// frontend's promise would never settle. That holds in a shipped build
/// too, whose release profile unwinds (#908). This also covers the runtime
/// shutting down under the command.
///
/// What goes here is any command that can wait on a lock a tool holds.
/// `tests/main_thread_commands.rs` checks that none is left outside it.
async fn blocking<T, F>(state: &State<'_, AppState>, body: F) -> CmdResult<T>
where
    T: Send + 'static,
    F: FnOnce(&AppState) -> CmdResult<T> + Send + 'static,
{
    let state = AppState::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || body(&state))
        .await
        .map_err(|e| CommandError::TaskFailed(e.to_string()))?
}

/// `~/.edytlab`, where things that belong to no single project live.
///
/// Resolved from the OS home directory rather than from Tauri's path
/// resolver so these commands stay callable from tests, which have no
/// `App`. Same location either way.
pub(crate) fn edytlab_home() -> PathBuf {
    #[allow(deprecated)]
    std::env::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

/// The error for a turn with no agent to run it: the plain one, unless the
/// keychain refused access at launch, which is why the agent was left
/// unbuilt ([`crate::agent_settings`]) and what undoes it.
pub(crate) fn no_agent_error(state: &AppState) -> CommandError {
    match state.agent_settings.refusal_note() {
        Some(why) => CommandError::NoAgentKeychainRefused(why),
        None if crate::agent_settings::effective_provider_is_session(state) => {
            CommandError::NoAgentChatGpt
        }
        None => CommandError::NoAgent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    /// The keys and the sign-in share one credential (#734), so a save that no
    /// longer fits says that and what to do, and names no value.
    #[test]
    fn a_credential_that_is_too_long_says_what_may_make_room() {
        let text = CommandError::from(keyring::Error::TooLong("secret".into(), 2560)).to_string();
        assert!(text.starts_with("keychain error: "), "{text}");
        assert!(text.contains("does not fit"), "{text}");
        assert!(text.contains("may make room"), "{text}");
        assert_eq!(
            CommandError::from(keyring::Error::NoEntry).to_string(),
            format!("keychain error: {}", keyring::Error::NoEntry)
        );
    }

    #[test]
    fn command_error_serializes_to_string_at_boundary() {
        let err: String = CommandError::NoSession.into();
        assert!(err.contains("no session loaded"), "got: {err}");

        let err: String = CommandError::NoAgent.into();
        assert!(err.contains("no agent configured"), "got: {err}");
    }

    // ---- Path traversal at the IPC boundary (#266) ----------------

    /// The names `upsert_skill` and `delete_skill` always rejected, and
    /// `read_skill` did not until #266.
    ///
    /// `/etc/hosts` is the one that matters most and is the least
    /// obvious: `Path::join` with an absolute argument *discards the
    /// base*, so this never resolved under the skills directory at all.
    /// `..` traversal is the familiar case; both are refused by the
    /// same character rule, since `/` and `\\` are not in the allowed
    /// set.
    #[test]
    fn skill_path_refuses_names_that_escape_the_directory() {
        let dir = tempdir().unwrap();
        for name in [
            "../x",
            "../../Documents/notes",
            "/etc/hosts",
            "..\\x",
            "a/b",
            "",
        ] {
            assert!(
                skill_path(dir.path(), name).is_err(),
                "skill_path accepted `{name}`, which does not resolve \
                 inside the skills directory"
            );
        }
    }

    #[test]
    fn agent_profile_path_refuses_names_that_escape_the_directory() {
        let dir = tempdir().unwrap();
        for name in ["../x", "/etc/hosts", "a/b", ""] {
            assert!(
                agent_profile_path(dir.path(), name).is_err(),
                "agent_profile_path accepted `{name}`"
            );
        }
    }

    /// The rejection has to be the *escape*, not the join — an ordinary
    /// name must still resolve, and resolve inside the directory.
    #[test]
    fn a_valid_name_resolves_inside_the_directory() {
        let dir = tempdir().unwrap();
        let path = skill_path(dir.path(), "my-skill_2").expect("valid name");
        assert_eq!(path, dir.path().join("my-skill_2.md"));
        assert!(path.starts_with(dir.path()));

        let profile = agent_profile_path(dir.path(), "editor").expect("valid name");
        assert!(profile.starts_with(dir.path()));
    }

    /// Why the helper exists rather than a convention to call the
    /// validator first: without it, the join silently leaves the base.
    #[test]
    fn an_unvalidated_join_would_leave_the_directory() {
        let dir = tempdir().unwrap();
        let unchecked = dir.path().join(format!("{}.md", "/etc/hosts"));
        assert!(
            !unchecked.starts_with(dir.path()),
            "this test encodes the reason for skill_path; if an absolute \
             join now stays under the base, the helper's rationale has \
             changed"
        );
    }
}
