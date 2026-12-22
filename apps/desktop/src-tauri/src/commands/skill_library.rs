//! The Skills editor and the capabilities menu: `list_skills`, `read_skill`,
//! `upsert_skill`, `delete_skill` and `list_capabilities`.
//!
//! The bodies are in `app_core::commands::skill_library` (ADR 0013, §9 row 1);
//! each command here hands the workspace and a host to its body. The skill
//! commands read and write files in the user's home directory, and
//! `list_capabilities` waits on the dispatcher lock, which a running tool can
//! hold (#498), so every body runs on the blocking pool.

use app_core::commands::skill_library::{self, Capabilities, SkillContent, SkillSummary};
use tauri::{AppHandle, Runtime, State};

use crate::host::TauriHost;
use crate::state::Workspace;

use super::*;

/// The skills in the library, refreshed from disk. See
/// [`skill_library::list_skills`].
#[tauri::command]
pub async fn list_skills<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
) -> CmdResult<Vec<SkillSummary>> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(skill_library::list_skills(state, &host)?)
    })
    .await
}

/// The skill `name`, for the editor. See [`skill_library::read_skill`].
#[tauri::command]
pub async fn read_skill<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    name: String,
) -> CmdResult<SkillContent> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(skill_library::read_skill(state, &host, name)?)
    })
    .await
}

/// Write the skill `name`. See [`skill_library::upsert_skill`].
#[tauri::command]
pub async fn upsert_skill<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    name: String,
    content: SkillContent,
) -> CmdResult<()> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(skill_library::upsert_skill(state, &host, name, content)?)
    })
    .await
}

/// Delete the skill `name`. See [`skill_library::delete_skill`].
#[tauri::command]
pub async fn delete_skill<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    name: String,
) -> CmdResult<()> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(skill_library::delete_skill(state, &host, name)?)
    })
    .await
}

/// What the `+` capabilities menu lists. See
/// [`skill_library::list_capabilities`].
#[tauri::command]
pub async fn list_capabilities<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
) -> CmdResult<Capabilities> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(skill_library::list_capabilities(state, &host)?)
    })
    .await
}
