//! Project templates.

use std::path::Path;

use tauri::Manager;

use crate::state::Workspace;

use super::*;

// ---------------------------------------------------------------------------
// Templates
// ---------------------------------------------------------------------------

#[derive(Debug, serde::Serialize)]
pub struct TemplateInfo {
    pub name: String,
    pub description: String,
}

#[tauri::command]
pub async fn list_templates(app_handle: tauri::AppHandle) -> CmdResult<Vec<TemplateInfo>> {
    let resource_dir = app_handle
        .path()
        .resource_dir()
        .map_err(|e| format!("resource dir: {e}"))?;
    let templates_dir = resource_dir.join("templates");
    // Reads every bundled template file: file work, and it takes no lock,
    // so it runs on the blocking pool.
    tauri::async_runtime::spawn_blocking(move || read_templates(&templates_dir))
        .await
        .map_err(|e| CommandError::TaskFailed(e.to_string()).to_string())?
}

/// [`list_templates`]' file work: the name and description of each
/// `.json` file in `templates_dir`.
fn read_templates(templates_dir: &Path) -> CmdResult<Vec<TemplateInfo>> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(templates_dir) else {
        return Ok(out); // dev mode: no bundled resources
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let raw = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let v: serde_json::Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        out.push(TemplateInfo {
            name: v["name"].as_str().unwrap_or("").to_string(),
            description: v["description"].as_str().unwrap_or("").to_string(),
        });
    }
    Ok(out)
}

// Appending the node waits for the store lock, which a running tool can
// hold, so it is on the blocking pool (#498).
#[tauri::command]
pub async fn apply_template(
    state: tauri::State<'_, Workspace>,
    app_handle: tauri::AppHandle,
    name: String,
) -> CmdResult<String> {
    blocking(&state, move |state| {
        apply_template_inner(state, &app_handle, name)
    })
    .await
}

fn apply_template_inner(
    state: &Workspace,
    app_handle: &tauri::AppHandle,
    name: String,
) -> CmdResult<String> {
    let resource_dir = app_handle
        .path()
        .resource_dir()
        .map_err(|e| format!("resource dir: {e}"))?;
    let templates_dir = resource_dir.join("templates");
    let entries = std::fs::read_dir(&templates_dir).map_err(|e| e.to_string())?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let raw = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let v: serde_json::Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        if v["name"].as_str().unwrap_or("") != name {
            continue;
        }
        let session_state: session::SessionState =
            serde_json::from_value(v["state"].clone()).map_err(|e| e.to_string())?;
        return crate::open_project::append_template(state, &name, session_state)
            .map_err(|e| e.to_string());
    }
    Err(format!("template '{name}' not found"))
}
