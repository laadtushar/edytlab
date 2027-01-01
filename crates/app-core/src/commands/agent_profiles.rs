//! Agent profiles: list, read, write and delete the profile files, and which
//! one the agent runs on.
//!
//! The reads and the active profile's name are blocking bodies. Saving,
//! deleting and choosing a profile rebuild the agent when the active profile
//! changes, which awaits, so those three are async bodies that do their file
//! work through [`super::blocking`].

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::blocking;
use super::skill_library::{quote_if_needed, split_array_items, strip_quotes};
use crate::agent_settings;
use crate::error::CommandError;
use crate::host::Host;
use crate::state::Workspace;

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct AgentProfileSummary {
    /// The profile's name, its file name without `.md`.
    pub name: String,
    /// What the profile is for, from its frontmatter.
    pub description: String,
    /// The model it runs on, or `None` for the global default.
    pub model: Option<AgentProfileModel>,
    /// How many tools it allows, or `None` for all of them.
    pub tool_count: Option<usize>,
}

#[derive(Debug, Clone, serde::Deserialize, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct AgentProfileModel {
    /// The provider id, as `list_providers` names it.
    pub provider: String,
    /// The model id the provider takes.
    pub id: String,
}

#[derive(Debug, Clone, serde::Deserialize, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct AgentProfileContent {
    /// The profile's name; must match the name it is saved under.
    pub name: String,
    /// What the profile is for.
    pub description: String,
    /// `null` = use global default model.
    pub model: Option<AgentProfileModel>,
    /// `null` = all tools; empty `[]` = no tools.
    pub tools: Option<Vec<String>>,
    /// The instructions the agent is given, after the frontmatter.
    pub body: String,
}

/// The profiles in the agent-profiles folder, read again from disk first; on a
/// read failure the library as last loaded.
pub fn list_agent_profiles(
    ws: &Workspace,
    _host: &dyn Host,
) -> Result<Vec<AgentProfileSummary>, CommandError> {
    if let Err(e) = ws.reload_agent_profiles_from_disk() {
        tracing::warn!(error = ?e, "agent-profile reload failed; returning cached library");
    }
    let lib = ws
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

/// One profile as its file holds it. Refuses a name that would leave the
/// folder (#266).
pub fn read_agent_profile(
    ws: &Workspace,
    _host: &dyn Host,
    name: String,
) -> Result<AgentProfileContent, CommandError> {
    let state = ws;
    // Same gap as `read_skill`, same fix (#266): the write and delete
    // siblings validate, this one did not.
    let dir = agent_profiles_dir(state)?;
    let path = agent_profile_path(&dir, &name)?;
    if !path.exists() {
        return Err(CommandError::InvalidPath(format!(
            "profile `{name}` not found"
        )));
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

/// Save a profile under `name`, which must be `content.name`; when it is the
/// active profile, rebuild the agent so the change applies to the next turn.
pub async fn upsert_agent_profile(
    ws: &Workspace,
    _host: &dyn Host,
    name: String,
    content: AgentProfileContent,
) -> Result<(), CommandError> {
    if name != content.name {
        return Err(CommandError::InvalidAgentProfile(format!(
            "name `{name}` does not match content.name `{}`",
            content.name
        )));
    }
    let is_active = blocking(ws, move |state| {
        write_agent_profile(state, &name, &content)?;
        Ok(state.active_agent_profile().as_deref() == Some(name.as_str()))
    })
    .await?;
    // If the user is editing the currently active profile, rebuild
    // the agent so the override takes effect on the next turn.
    if is_active {
        agent_settings::reapply(ws).await?;
    }
    Ok(())
}

/// [`upsert_agent_profile`]'s file work: write the profile, then reload
/// the library from disk.
fn write_agent_profile(
    state: &Workspace,
    name: &str,
    content: &AgentProfileContent,
) -> Result<(), CommandError> {
    let dir = agent_profiles_dir(state)?;
    std::fs::create_dir_all(&dir).map_err(CommandError::from)?;
    let path = agent_profile_path(&dir, name)?;
    let serialised = serialise_agent_profile(content);
    let mut tmp = tempfile::NamedTempFile::new_in(&dir).map_err(CommandError::from)?;
    std::io::Write::write_all(&mut tmp, serialised.as_bytes()).map_err(CommandError::from)?;
    tmp.flush().map_err(CommandError::from)?;
    tmp.persist(&path).map_err(|e| CommandError::Io(e.error))?;

    if let Err(e) = state.reload_agent_profiles_from_disk() {
        return Err(CommandError::InvalidAgentProfile(format!(
            "saved but reload failed: {e}"
        )));
    }
    // The library skips a file it cannot read rather than failing, so a
    // save it then could not read is asked about here, not left to vanish
    // from the list.
    let unreadable = state
        .agent_profiles
        .lock()
        .map_err(|_| CommandError::Poisoned("agent_profiles"))?
        .is_unreadable(name);
    if unreadable {
        return Err(CommandError::InvalidAgentProfile(format!(
            "saved, but the profile `{name}` could not be read back"
        )));
    }
    Ok(())
}

/// Delete a profile; when it was the active one, drop the selection and
/// rebuild the agent on the default configuration.
pub async fn delete_agent_profile(
    ws: &Workspace,
    _host: &dyn Host,
    name: String,
) -> Result<(), CommandError> {
    // The file work on the blocking pool, in two parts around the agent
    // rebuild, which awaits and so stays on the task: the order of the
    // steps is the one this command has always taken.
    let was_active = blocking(ws, move |state| {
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
        agent_settings::reapply(ws).await?;
    }
    blocking(ws, |state| {
        if let Err(e) = state.reload_agent_profiles_from_disk() {
            return Err(CommandError::InvalidAgentProfile(format!(
                "deleted but reload failed: {e}"
            )));
        }
        Ok(())
    })
    .await
}

/// The active profile's name, or `None` for the default configuration.
pub fn get_active_agent_profile(
    ws: &Workspace,
    _host: &dyn Host,
) -> Result<Option<String>, CommandError> {
    Ok(ws.active_agent_profile())
}

/// Make `name` the active profile (it must exist), or `None` for the default
/// configuration, and rebuild the agent on it.
pub async fn set_active_agent_profile(
    ws: &Workspace,
    _host: &dyn Host,
    name: Option<String>,
) -> Result<(), CommandError> {
    let state = ws;
    if let Some(ref n) = name {
        validate_agent_profile_name(n)?;
        // Ensure the profile exists on disk before pinning the
        // selection; the user sees the error immediately.
        let lib = state
            .agent_profiles
            .lock()
            .map_err(|_| CommandError::Poisoned("agent_profiles"))?;
        if lib.find(n).is_none() {
            return Err(CommandError::InvalidAgentProfile(format!(
                "profile `{n}` does not exist"
            )));
        }
    }
    state
        .set_active_agent_profile(name)
        .map_err(CommandError::from)?;
    agent_settings::reapply(ws).await?;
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

/// [`super::skill_library::skill_path`] for agent profiles — same invariant,
/// same reason.
pub fn agent_profile_path(dir: &Path, name: &str) -> Result<PathBuf, CommandError> {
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

#[cfg(test)]
mod tests {
    use super::*;

    // ---- Path traversal at the IPC boundary (#266) ----------------

    #[test]
    fn agent_profile_path_refuses_names_that_escape_the_directory() {
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
        let profile = agent_profile_path(dir.path(), "editor").expect("valid name");
        assert!(profile.starts_with(dir.path()));
    }

    /// Through the registry as the web server calls it: a profile saved,
    /// listed, read back, made active, and deleted, which drops the selection.
    #[tokio::test]
    async fn the_registry_reaches_the_profile_bodies_as_tauri_does() {
        use std::sync::Arc;

        use serde_json::json;

        use crate::host::test_support::CollectingHost;
        use crate::registry::call;

        let dir = tempfile::tempdir().unwrap();
        let host: Arc<dyn Host> = Arc::new(CollectingHost::default());
        let ws = Workspace::new();
        *ws.agent_profiles_dir.lock().unwrap() = dir.path().to_path_buf();
        let content = json!({
            "name": "editor",
            "description": "cuts: tight",
            "model": null,
            "tools": ["gain", "trim"],
            "body": "Edit for pace.\n",
        });
        call(
            "upsert_agent_profile",
            ws.clone(),
            Arc::clone(&host),
            json!({"name": "editor", "content": content}),
        )
        .await
        .expect("upsert_agent_profile");
        let listed = call(
            "list_agent_profiles",
            ws.clone(),
            Arc::clone(&host),
            json!({}),
        )
        .await
        .expect("list_agent_profiles");
        assert_eq!(listed[0]["name"], "editor");
        assert_eq!(listed[0]["tool_count"], 2);
        let read = call(
            "read_agent_profile",
            ws.clone(),
            Arc::clone(&host),
            json!({"name": "editor"}),
        )
        .await
        .expect("read_agent_profile");
        assert_eq!(read, content);
        call(
            "set_active_agent_profile",
            ws.clone(),
            Arc::clone(&host),
            json!({"name": "editor"}),
        )
        .await
        .expect("set_active_agent_profile");
        assert_eq!(
            call(
                "get_active_agent_profile",
                ws.clone(),
                Arc::clone(&host),
                json!({})
            )
            .await
            .unwrap(),
            json!("editor")
        );
        call(
            "delete_agent_profile",
            ws.clone(),
            Arc::clone(&host),
            json!({"name": "editor"}),
        )
        .await
        .expect("delete_agent_profile");
        assert_eq!(ws.active_agent_profile(), None);
        assert!(!dir.path().join("editor.md").exists());
        let escape = call(
            "read_agent_profile",
            ws.clone(),
            Arc::clone(&host),
            json!({"name": "../x"}),
        )
        .await
        .unwrap_err();
        assert!(
            escape.to_string().contains("agent profile name"),
            "{escape}"
        );
    }
}
