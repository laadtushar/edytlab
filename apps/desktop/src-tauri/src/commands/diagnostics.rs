//! Third-party notices and crash reports.

use tauri::{Manager, State};

use crate::state::AppState;

use super::*;

// ---------------------------------------------------------------------------
// third_party_notices
// ---------------------------------------------------------------------------

/// Where the installers put the third-party notices, relative to the
/// resource directory (`bundle.resources` in `tauri.conf.json`).
const THIRD_PARTY_NOTICES_RESOURCE: &str = "licenses/THIRD_PARTY_NOTICES.txt";

/// The text of the third-party notices file the installer carries, for
/// Settings -> Account -> Open source licences.
///
/// Read-only: it opens one fixed file inside the app's own resource
/// directory (the window passes nothing, so it cannot name a path) and
/// returns its text. The file is made from the lockfiles by
/// `scripts/third-party-notices/generate.mjs`, and CI fails when it is stale.
/// It takes none of the store, engine or dispatcher locks and is file work,
/// so it runs on the blocking pool.
#[tauri::command]
pub async fn third_party_notices(app: tauri::AppHandle) -> CmdResult<String> {
    let resource_dir = app.path().resource_dir().map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || read_third_party_notices(&resource_dir))
        .await
        .map_err(|e| CommandError::TaskFailed(e.to_string()).to_string())?
}

// ---------------------------------------------------------------------------
// crash reports (#958)
// ---------------------------------------------------------------------------

/// Settings → Account → Send crash reports: whether the person turned it on
/// (off on a fresh install) and whether this build can send at all (it was
/// built with an `EDYTLAB_SENTRY_DSN`). Reads memory only.
#[tauri::command]
pub async fn get_crash_reports(
    state: State<'_, AppState>,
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
    state: State<'_, AppState>,
    enabled: bool,
) -> CmdResult<crate::crash_reports::CrashReportsStatus> {
    let app_state = state.inner().clone();
    let saved = tauri::async_runtime::spawn_blocking(move || app_state.save_crash_reports(enabled))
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
    state: State<'_, AppState>,
    report: crate::crash_reports::WebviewErrorReport,
) -> CmdResult<()> {
    state.crash_reports.report_webview_error(&report);
    Ok(())
}

/// [`third_party_notices`]' file work: the notices under `resource_dir`.
///
/// A development build (`cargo run`, `tauri dev`) has the resource directory
/// of the build, which Tauri fills from `bundle.resources`; one that does not
/// falls back to the file in the source tree it was built from, so the entry
/// works there too. The error names the file, not the machine's folders.
fn read_third_party_notices(resource_dir: &std::path::Path) -> CmdResult<String> {
    let mut candidates = vec![resource_dir.join(THIRD_PARTY_NOTICES_RESOURCE)];
    if cfg!(debug_assertions) {
        candidates.push(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(THIRD_PARTY_NOTICES_RESOURCE),
        );
    }
    read_first_notices(&candidates)
}

/// The text of the first of `candidates` that exists. A file that is there
/// and cannot be read is an error, not a reason to try the next one.
fn read_first_notices(candidates: &[std::path::PathBuf]) -> CmdResult<String> {
    for path in candidates {
        match std::fs::read_to_string(path) {
            Ok(text) => return Ok(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                tracing::warn!(error = ?e, "could not read the third-party notices");
                return Err("The open source licences file could not be read.".to_string());
            }
        }
    }
    Err(format!(
        "The open source licences file ({THIRD_PARTY_NOTICES_RESOURCE}) is not in this build. \
         It is in the source repository and in every installer."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- third_party_notices ------------------------------------------------

    #[test]
    fn the_notices_are_read_from_the_first_file_that_exists() {
        let dir = tempfile::tempdir().expect("tempdir");
        let first = dir.path().join("missing.txt");
        let second = dir.path().join("second.txt");
        let third = dir.path().join("third.txt");
        std::fs::write(&second, "from the resource directory").expect("write");
        std::fs::write(&third, "from the source tree").expect("write");
        assert_eq!(
            read_first_notices(&[first, second, third]).as_deref(),
            Ok("from the resource directory")
        );
    }

    #[test]
    fn missing_notices_name_the_file_and_not_the_machine() {
        let dir = tempfile::tempdir().expect("tempdir");
        let err = read_first_notices(&[dir.path().join("nope.txt")]).expect_err("nothing there");
        assert!(err.contains("licenses/THIRD_PARTY_NOTICES.txt"), "{err}");
        assert!(
            !err.contains(dir.path().to_str().expect("utf-8")),
            "a local path must not reach the window: {err}"
        );
    }

    #[test]
    fn notices_that_cannot_be_read_are_an_error_not_a_fallback() {
        let dir = tempfile::tempdir().expect("tempdir");
        // A folder where the file should be: it exists, and cannot be read.
        let unreadable = dir.path().join("notices");
        std::fs::create_dir(&unreadable).expect("mkdir");
        let later = dir.path().join("later.txt");
        std::fs::write(&later, "must not be used").expect("write");
        let err = read_first_notices(&[unreadable, later]).expect_err("unreadable");
        assert!(err.contains("could not be read"), "{err}");
        assert!(!err.contains(dir.path().to_str().expect("utf-8")), "{err}");
    }
}
