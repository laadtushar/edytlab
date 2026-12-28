//! The ChatGPT plan: Sign in with ChatGPT (#474).

use tauri::State;

use crate::state::Workspace;

use super::*;

// ---------------------------------------------------------------------------
// The ChatGPT plan: Sign in with ChatGPT (#474, PR 5)
// ---------------------------------------------------------------------------
//
// Six commands, none of which returns a token or a path. The sign-in itself
// is `ai::chatgpt::ChatGptSession`'s (PKCE, the loopback listener, the ID
// token and scope checks, single-flight refresh); what is here is the app's
// side of it, in `crate::chatgpt`. The system browser is opened from Rust
// with `tauri-plugin-opener`'s `open_url`, which is **not** registered as a
// plugin: the window has no opener command or permission, so the
// capabilities and the CSP are as they were and no URL, code or token ever
// reaches the webview.
//
// The status is sent on `chatgpt://status` ([`crate::events::CHATGPT_STATUS`])
// whenever it changes, so a card can follow a sign-in that is happening in
// the browser: the commands publish it, and so do a turn and the startup
// restore, because a refresh can end the session inside either.

pub use crate::chatgpt::{ChatGptEndDto, ChatGptStatusDto, PendingMessageDto};

/// What the person asked for, as `ai::chatgpt::SignInIntent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatGptSignInIntent {
    /// Continue with ChatGPT: the saved account's client if there is one,
    /// else a first registration.
    SignIn,
    /// Turn plan usage back on after declining it: asks for consent again.
    EnablePlanUsage,
    /// Use a different ChatGPT account: a new registration.
    AnotherAccount,
}

impl From<ChatGptSignInIntent> for ai::chatgpt::SignInIntent {
    fn from(intent: ChatGptSignInIntent) -> Self {
        match intent {
            ChatGptSignInIntent::SignIn => Self::SignIn,
            ChatGptSignInIntent::EnablePlanUsage => Self::EnablePlanUsage,
            ChatGptSignInIntent::AnotherAccount => Self::AnotherAccount,
        }
    }
}

/// Opens the authorization URL in the system browser. The URL is the only
/// thing it is given and it is never logged or put in an error: the reason
/// it gives is a fixed sentence.
fn open_system_browser(url: &str) -> Result<(), String> {
    tauri_plugin_opener::open_url(url, None::<&str>)
        .map_err(|_| "no browser could be opened".to_string())
}

/// Opens ChatGPT's usage page (Settings, Usage) in the system browser, where a
/// person reviews and changes what each app may spend (G15). The window has no
/// opener of its own (see above), so this is its one way to the page.
///
/// It takes **no argument**: the address is the fixed
/// [`ai::chatgpt::errors::USAGE_URL`], so the webview cannot make the backend
/// open anything else.
#[tauri::command]
pub async fn open_chatgpt_usage() -> CmdResult<()> {
    open_chatgpt_usage_with(open_system_browser)
}

fn open_chatgpt_usage_with(open: impl FnOnce(&str) -> Result<(), String>) -> CmdResult<()> {
    open(ai::chatgpt::errors::USAGE_URL)
}

/// Where the ChatGPT sign-in stands. Reads nothing from the keychain and
/// makes no request.
#[tauri::command]
pub async fn chatgpt_status(state: State<'_, Workspace>) -> CmdResult<ChatGptStatusDto> {
    // The restore at launch is part of the startup reads.
    state.agent_settings.startup_reads_settled().await;
    Ok(state.chatgpt.status())
}

/// Signs in with ChatGPT through the system browser, and answers when the
/// sign-in is over, which can be minutes: the person is in the browser. The
/// status goes out as `signing_in` once the browser is about to open.
///
/// Cancelled (`chatgpt_cancel_sign_in`) is not an error: it answers with the
/// status as it then stands. A browser that came back with an error, a
/// timeout, a different account than the one saved, a code OpenAI refused:
/// those reject with a sentence, and the status is `signed_out` or as it was.
#[tauri::command]
pub async fn chatgpt_sign_in(
    state: State<'_, Workspace>,
    intent: ChatGptSignInIntent,
) -> CmdResult<ChatGptStatusDto> {
    chatgpt_sign_in_with(&state, intent, open_system_browser).await
}

async fn chatgpt_sign_in_with(
    state: &Workspace,
    intent: ChatGptSignInIntent,
    open: impl FnOnce(&str) -> Result<(), String>,
) -> CmdResult<ChatGptStatusDto> {
    state.agent_settings.startup_reads_settled().await;
    let signed = state.chatgpt.sign_in(intent.into(), open).await;
    let _ = signed
        .as_ref()
        .inspect(|s| crate::agent_settings::after_chatgpt_sign_in(state, s));
    signed
}

/// Ends the sign-in in progress, if there is one: at once if it is waiting for
/// the browser. `chatgpt_sign_in` then answers with the status as it stands.
/// A sign-in already exchanging its code finishes.
#[tauri::command]
pub async fn chatgpt_cancel_sign_in(state: State<'_, Workspace>) -> CmdResult<()> {
    state.chatgpt.cancel_sign_in();
    Ok(())
}

/// Signs out: the refresh token is revoked at OpenAI and removed from the
/// keychain, and what edytlab learned about the account's route goes with it.
/// The registered client is kept, so signing in again shows no new entry in
/// ChatGPT's settings. `notice` says what could not be confirmed, if
/// anything. An agent running on the plan is dropped: there is nothing to
/// run it on.
#[tauri::command]
pub async fn chatgpt_sign_out(state: State<'_, Workspace>) -> CmdResult<ChatGptEndDto> {
    state.agent_settings.startup_reads_settled().await;
    let end = state.chatgpt.sign_out().await?;
    drop_chatgpt_agent(&state);
    Ok(end)
}

/// Start over (G13): signs out, then forgets the registered client and the
/// account it was verified for, so the next sign-in registers edytlab again.
/// For a registration OpenAI no longer accepts. The old entry may remain in
/// ChatGPT's settings and can be disconnected there, which `notice` says.
/// Refused while a sign-in is in progress.
#[tauri::command]
pub async fn chatgpt_forget_registration(state: State<'_, Workspace>) -> CmdResult<ChatGptEndDto> {
    state.agent_settings.startup_reads_settled().await;
    let end = state.chatgpt.forget_registration().await?;
    drop_chatgpt_agent(&state);
    Ok(end)
}

/// The agent that ran on the plan has no session to run on any more.
fn drop_chatgpt_agent(state: &Workspace) {
    crate::agent_settings::chatgpt_session_ended(state);
}

/// The message a turn could not send because the ChatGPT session ended
/// (G9), taken: it is forgotten here and the status stops saying
/// `pendingMessage`. The window shows **Continue with ChatGPT**, and once the
/// person is signed in sends `resumeText` with `send_message`, with
/// `disabledTools`. `None` when nothing is kept.
///
/// It is kept in memory only, until the next message is sent, a sign-out, a
/// start over, or this call.
#[tauri::command]
pub async fn chatgpt_take_pending_message(
    state: State<'_, Workspace>,
) -> CmdResult<Option<PendingMessageDto>> {
    Ok(state.chatgpt.take_pending().map(PendingMessageDto::from))
}

/// Startup: reads the saved ChatGPT sign-in's refresh token, if there is one,
/// with the other keychain reads and not after a refusal.
pub fn restore_chatgpt_at_startup(state: &Workspace) {
    tauri::async_runtime::block_on(state.chatgpt.restore());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// G15: the window's one way to ChatGPT's usage page opens that address and
    /// no other. The command has no argument to take another from, and what it
    /// hands the opener is the one fixed constant.
    #[test]
    fn manage_usage_opens_the_fixed_usage_page_and_nothing_else() {
        let mut opened = Vec::new();
        open_chatgpt_usage_with(|url| {
            opened.push(url.to_string());
            Ok(())
        })
        .unwrap();
        assert_eq!(opened, ["https://chatgpt.com/settings/usage"]);

        // A browser that cannot be opened is the fixed sentence, with no URL.
        let err =
            open_chatgpt_usage_with(|_| Err("no browser could be opened".into())).unwrap_err();
        assert_eq!(err, "no browser could be opened");
    }
}
