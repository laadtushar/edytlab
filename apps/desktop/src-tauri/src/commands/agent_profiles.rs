//! The user's memory files and the agent profiles.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::{AppHandle, Runtime, State};

use app_core::commands::skill_library::{quote_if_needed, split_array_items, strip_quotes};

use crate::host::TauriHost;
use crate::state::Workspace;

use super::*;

// memory: the bodies are in `app_core::commands::memory` (ADR 0013, §9 row 1)
// ---------------------------------------------------------------------------

/// The memory file for `scope` (`"global"` or `"project"`). File work, so on
/// the blocking pool. See [`app_core::commands::memory::read_memory`].
#[tauri::command]
pub async fn read_memory<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    scope: String,
) -> CmdResult<String> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(app_core::commands::memory::read_memory(
            state, &host, scope,
        )?)
    })
    .await
}

/// Replace the memory file for `scope`. See
/// [`app_core::commands::memory::write_memory`].
#[tauri::command]
pub async fn write_memory<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    scope: String,
    contents: String,
) -> CmdResult<()> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(app_core::commands::memory::write_memory(
            state, &host, scope, contents,
        )?)
    })
    .await
}

// ---------------------------------------------------------------------------
// agent profiles: list / read / upsert / delete + active selection
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct AgentProfileSummary {
    pub name: String,
    pub description: String,
    pub model: Option<AgentProfileModel>,
    pub tool_count: Option<usize>,
}

#[derive(Debug, Clone, serde::Deserialize, Serialize)]
pub struct AgentProfileModel {
    pub provider: String,
    pub id: String,
}

#[derive(Debug, Clone, serde::Deserialize, Serialize)]
pub struct AgentProfileContent {
    pub name: String,
    pub description: String,
    /// `null` = use global default model.
    pub model: Option<AgentProfileModel>,
    /// `null` = all tools; empty `[]` = no tools.
    pub tools: Option<Vec<String>>,
    pub body: String,
}

#[tauri::command]
pub async fn list_agent_profiles(
    state: State<'_, Workspace>,
) -> CmdResult<Vec<AgentProfileSummary>> {
    if let Err(e) = state.reload_agent_profiles_from_disk() {
        tracing::warn!(error = ?e, "agent-profile reload failed; returning cached library");
    }
    let lib = state
        .agent_profiles
        .lock()
        .map_err(|_| CommandError::Poisoned("agent_profiles"))?;
    Ok(lib
        .profiles()
        .iter()
        .map(|p| AgentProfileSummary {
            name: p.name.clone(),
            description: p.description.clone(),
            model: p.model.as_ref().map(|m| AgentProfileModel {
                provider: m.provider.clone(),
                id: m.id.clone(),
            }),
            tool_count: p.tools.as_ref().map(|t| t.len()),
        })
        .collect())
}

#[tauri::command]
pub async fn read_agent_profile(
    state: State<'_, Workspace>,
    name: String,
) -> CmdResult<AgentProfileContent> {
    blocking(&state, move |state| read_agent_profile_inner(state, name)).await
}

fn read_agent_profile_inner(state: &Workspace, name: String) -> CmdResult<AgentProfileContent> {
    // Same gap as `read_skill`, same fix (#266): the write and delete
    // siblings validate, this one did not.
    let dir = agent_profiles_dir(state)?;
    let path = agent_profile_path(&dir, &name)?;
    if !path.exists() {
        return Err(CommandError::InvalidPath(format!("profile `{name}` not found")).into());
    }
    let raw = std::fs::read_to_string(&path).map_err(CommandError::from)?;
    let parsed = parse_agent_profile_file(&raw)?;
    Ok(AgentProfileContent {
        name,
        description: parsed.description,
        model: parsed.model,
        tools: parsed.tools,
        body: parsed.body,
    })
}

#[tauri::command]
pub async fn upsert_agent_profile(
    state: State<'_, Workspace>,
    name: String,
    content: AgentProfileContent,
) -> CmdResult<()> {
    if name != content.name {
        return Err(CommandError::InvalidAgentProfile(format!(
            "name `{name}` does not match content.name `{}`",
            content.name
        ))
        .into());
    }
    let is_active = blocking(&state, move |state| {
        write_agent_profile(state, &name, &content)?;
        Ok(state.active_agent_profile().as_deref() == Some(name.as_str()))
    })
    .await?;
    // If the user is editing the currently active profile, rebuild
    // the agent so the override takes effect on the next turn.
    if is_active {
        crate::agent_settings::reapply(&state).await?;
    }
    Ok(())
}

/// [`upsert_agent_profile`]'s file work: write the profile, then reload
/// the library from disk.
fn write_agent_profile(
    state: &Workspace,
    name: &str,
    content: &AgentProfileContent,
) -> CmdResult<()> {
    let dir = agent_profiles_dir(state)?;
    std::fs::create_dir_all(&dir).map_err(CommandError::from)?;
    let path = agent_profile_path(&dir, name)?;
    let serialised = serialise_agent_profile(content);
    let mut tmp = tempfile::NamedTempFile::new_in(&dir).map_err(CommandError::from)?;
    std::io::Write::write_all(&mut tmp, serialised.as_bytes()).map_err(CommandError::from)?;
    tmp.flush().map_err(CommandError::from)?;
    tmp.persist(&path).map_err(|e| CommandError::Io(e.error))?;

    if let Err(e) = state.reload_agent_profiles_from_disk() {
        return Err(
            CommandError::InvalidAgentProfile(format!("saved but reload failed: {e}")).into(),
        );
    }
    Ok(())
}

#[tauri::command]
pub async fn delete_agent_profile(state: State<'_, Workspace>, name: String) -> CmdResult<()> {
    // The file work on the blocking pool, in two parts around the agent
    // rebuild, which awaits and so stays on the task: the order of the
    // steps is the one this command has always taken.
    let was_active = blocking(&state, move |state| {
        let dir = agent_profiles_dir(state)?;
        let path = agent_profile_path(&dir, &name)?;
        if path.exists() {
            std::fs::remove_file(&path).map_err(CommandError::from)?;
        }
        // If the deleted profile was active, drop the selection (which
        // removes its sidecar file) before the agent is rebuilt.
        let was_active = state.active_agent_profile().as_deref() == Some(name.as_str());
        if was_active {
            state
                .set_active_agent_profile(None)
                .map_err(CommandError::from)?;
        }
        Ok(was_active)
    })
    .await?;
    // Rebuild the agent against the default config.
    if was_active {
        crate::agent_settings::reapply(&state).await?;
    }
    blocking(&state, |state| {
        if let Err(e) = state.reload_agent_profiles_from_disk() {
            return Err(CommandError::InvalidAgentProfile(format!(
                "deleted but reload failed: {e}"
            ))
            .into());
        }
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn get_active_agent_profile(state: State<'_, Workspace>) -> CmdResult<Option<String>> {
    Ok(state.active_agent_profile())
}

#[tauri::command]
pub async fn set_active_agent_profile(
    state: State<'_, Workspace>,
    name: Option<String>,
) -> CmdResult<()> {
    if let Some(ref n) = name {
        validate_agent_profile_name(n)?;
        // Ensure the profile exists on disk before pinning the
        // selection; the user sees the error immediately.
        let lib = state
            .agent_profiles
            .lock()
            .map_err(|_| CommandError::Poisoned("agent_profiles"))?;
        if lib.find(n).is_none() {
            return Err(
                CommandError::InvalidAgentProfile(format!("profile `{n}` does not exist")).into(),
            );
        }
    }
    state
        .set_active_agent_profile(name)
        .map_err(CommandError::from)?;
    crate::agent_settings::reapply(&state).await?;
    Ok(())
}

fn agent_profiles_dir(state: &Workspace) -> Result<PathBuf, CommandError> {
    let dir = state
        .agent_profiles_dir
        .lock()
        .map_err(|_| CommandError::Poisoned("agent_profiles_dir"))?
        .clone();
    if dir.as_os_str().is_empty() {
        return Err(CommandError::NoAgentProfilesDir);
    }
    Ok(dir)
}

fn validate_agent_profile_name(name: &str) -> Result<(), CommandError> {
    if name.is_empty() || name.len() > 64 {
        return Err(CommandError::InvalidAgentProfile(
            "agent profile name must be 1-64 characters".into(),
        ));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(CommandError::InvalidAgentProfile(
            "agent profile name may only contain ASCII letters, digits, dash, or underscore".into(),
        ));
    }
    Ok(())
}

/// [`app_core::commands::skill_library::skill_path`] for agent profiles — same invariant, same reason.
pub(super) fn agent_profile_path(dir: &Path, name: &str) -> Result<PathBuf, CommandError> {
    validate_agent_profile_name(name)?;
    Ok(dir.join(format!("{name}.md")))
}

fn serialise_agent_profile(c: &AgentProfileContent) -> String {
    let mut out = String::from("---\n");
    out.push_str(&format!(
        "description: {}\n",
        quote_if_needed(&c.description)
    ));
    if let Some(m) = &c.model {
        out.push_str("model:\n");
        out.push_str(&format!("  provider: {}\n", quote_if_needed(&m.provider)));
        out.push_str(&format!("  id: {}\n", quote_if_needed(&m.id)));
    }
    if let Some(t) = &c.tools {
        let inner: Vec<String> = t.iter().map(|x| quote_if_needed(x.trim())).collect();
        out.push_str(&format!("tools: [{}]\n", inner.join(", ")));
    }
    out.push_str("---\n");
    out.push_str(&c.body);
    if !c.body.ends_with('\n') {
        out.push('\n');
    }
    out
}

struct ParsedAgentProfile {
    description: String,
    model: Option<AgentProfileModel>,
    tools: Option<Vec<String>>,
    body: String,
}

fn parse_agent_profile_file(raw: &str) -> Result<ParsedAgentProfile, CommandError> {
    let body_start = raw
        .strip_prefix("---\n")
        .or_else(|| raw.strip_prefix("---\r\n"))
        .ok_or_else(|| {
            CommandError::InvalidAgentProfile("missing frontmatter delimiters".into())
        })?;
    let end = body_start.find("\n---").ok_or_else(|| {
        CommandError::InvalidAgentProfile("missing frontmatter closing delimiter".into())
    })?;
    let fm = &body_start[..end];
    let body = body_start[end + "\n---".len()..]
        .trim_start_matches('\r')
        .trim_start_matches('\n')
        .to_string();

    let mut description = String::new();
    let mut model_provider: Option<String> = None;
    let mut model_id: Option<String> = None;
    let mut tools: Option<Vec<String>> = None;
    let mut in_model = false;
    for line in fm.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let indented = line.starts_with("  ") || line.starts_with('\t');
        let trimmed = line.trim();
        if indented && in_model {
            let (k, v) = match trimmed.split_once(':') {
                Some(kv) => kv,
                None => continue,
            };
            let v = strip_quotes(v.trim()).to_string();
            match k.trim() {
                "provider" => model_provider = Some(v),
                "id" => model_id = Some(v),
                _ => {}
            }
            continue;
        }
        in_model = false;
        let (k, v) = match trimmed.split_once(':') {
            Some(kv) => kv,
            None => continue,
        };
        let v_raw = v.trim();
        match k.trim() {
            "description" => description = strip_quotes(v_raw).to_string(),
            "model" => in_model = true,
            "tools" => {
                if let Some(arr) = v_raw.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                    tools = Some(split_array_items(arr));
                }
            }
            _ => {}
        }
    }
    let model = match (model_provider, model_id) {
        (Some(p), Some(i)) => Some(AgentProfileModel { provider: p, id: i }),
        _ => None,
    };
    Ok(ParsedAgentProfile {
        description,
        model,
        tools,
        body,
    })
}
