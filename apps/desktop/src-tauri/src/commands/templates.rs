//! Project templates. The bodies are in [`app_core::commands::templates`],
//! where their documentation is.

use tauri::{AppHandle, Runtime, State};

use app_core::commands::templates;

use crate::host::TauriHost;
use crate::state::Workspace;

use super::*;

pub use app_core::commands::templates::TemplateInfo;

/// The bundled templates. Reads every template file and takes no lock, but is
/// file work, so it runs on the blocking pool. See
/// [`templates::list_templates`].
#[tauri::command]
pub async fn list_templates<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
) -> CmdResult<Vec<TemplateInfo>> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(templates::list_templates(state, &host)?)
    })
    .await
}

/// Append a template as a new node. Appending waits for the store lock,
/// which a running tool can hold, so it is on the blocking pool (#498). See
/// [`templates::apply_template`].
#[tauri::command]
pub async fn apply_template<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    name: String,
) -> CmdResult<String> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(templates::apply_template(state, &host, name)?)
    })
    .await
}
