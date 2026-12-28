//! Third-party notices and crash reports.

use tauri::{AppHandle, Runtime, State};

use app_core::commands::diagnostics;

use crate::host::TauriHost;
use crate::state::Workspace;

use super::*;

// ---------------------------------------------------------------------------
// third_party_notices
// ---------------------------------------------------------------------------

/// The text of the third-party notices file the installer carries. One fixed
/// file and no lock, but file work, so it runs on the blocking pool. See
/// [`app_core::commands::diagnostics::third_party_notices`].
#[tauri::command]
pub async fn third_party_notices<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
) -> CmdResult<String> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(diagnostics::third_party_notices(state, &host)?)
    })
    .await
}

// ---------------------------------------------------------------------------
// crash reports (#958)
// ---------------------------------------------------------------------------

/// Settings → Account → Send crash reports: whether the person turned it on
/// (off on a fresh install) and whether this build can send at all (it was
/// built with an `EDYTLAB_SENTRY_DSN`). Reads memory only.
#[tauri::command]
pub async fn get_crash_reports(
    state: State<'_, Workspace>,
) -> CmdResult<crate::crash_reports::CrashReportsStatus> {
    Ok(state.crash_reports.status())
}

/// Turn Send crash reports on or off, at once and for later launches: it is
/// saved to `~/.edytlab/settings.json`, never the keychain. On makes the
/// reporting client (nothing is sent until something goes wrong, and only
/// in a build with a DSN); off closes it, after waiting up to two seconds
/// for a report already on its way, so it runs on the blocking pool.
///
/// The choice applies to this launch whatever the disk does. If it could not
/// be saved the answer is an error that says so, and Settings reads the
/// status again rather than assuming the click failed.
#[tauri::command]
pub async fn set_crash_reports(
    state: State<'_, Workspace>,
    enabled: bool,
) -> CmdResult<crate::crash_reports::CrashReportsStatus> {
    let workspace = state.inner().clone();
    let saved = tauri::async_runtime::spawn_blocking(move || workspace.save_crash_reports(enabled))
        .await
        .map_err(|e| CommandError::TaskFailed(e.to_string()).to_string())?;
    if let Err(e) = saved {
        tracing::warn!(error = %e, "could not save the crash reports setting");
        return Err(CommandError::CrashReportsNotSaved(e).to_string());
    }
    Ok(state.crash_reports.status())
}

/// An uncaught error in the webview (`window.onerror`, an unhandled
/// rejection), forwarded by `lib/crashReports.ts` so the app has one
/// reporting client and one consent check, and the CSP stays as it is. Does
/// nothing unless Send crash reports is on in a build that can send; the
/// report is scrubbed before it leaves (`crash_reports::scrub_event`).
/// Never fails: a report that cannot be made is not the window's problem.
#[tauri::command]
pub async fn report_webview_error(
    state: State<'_, Workspace>,
    report: crate::crash_reports::WebviewErrorReport,
) -> CmdResult<()> {
    state.crash_reports.report_webview_error(&report);
    Ok(())
}
