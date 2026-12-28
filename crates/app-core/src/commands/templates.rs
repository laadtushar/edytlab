//! Project templates: the `.json` files in the `templates` folder of the
//! program's bundled files ([`HostDirs::resources`]).
//!
//! [`HostDirs::resources`]: crate::host::HostDirs::resources

use std::path::{Path, PathBuf};

use crate::error::CommandError;
use crate::host::Host;
use crate::state::Workspace;

/// One template as the New Project dialog lists it.
#[derive(Debug, serde::Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct TemplateInfo {
    /// The name `apply_template` takes.
    pub name: String,
    /// What the template sets up.
    pub description: String,
}

/// The templates folder, or `None` when the program has no bundled files.
fn templates_dir(host: &dyn Host) -> Option<PathBuf> {
    host.dirs().resources.map(|dir| dir.join("templates"))
}

/// The name and description of each bundled template. Empty when there are
/// none, as in a development build without bundled resources. Reads every
/// template file and takes no lock.
pub fn list_templates(_ws: &Workspace, host: &dyn Host) -> Result<Vec<TemplateInfo>, CommandError> {
    match templates_dir(host) {
        Some(dir) => read_templates(&dir),
        None => Ok(Vec::new()),
    }
}

/// [`list_templates`]' file work: the name and description of each
/// `.json` file in `templates_dir`.
fn read_templates(templates_dir: &Path) -> Result<Vec<TemplateInfo>, CommandError> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(templates_dir) else {
        return Ok(out); // dev mode: no bundled resources
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let v = read_template(&path)?;
        out.push(TemplateInfo {
            name: v["name"].as_str().unwrap_or("").to_string(),
            description: v["description"].as_str().unwrap_or("").to_string(),
        });
    }
    Ok(out)
}

/// One template file, parsed.
fn read_template(path: &Path) -> Result<serde_json::Value, CommandError> {
    let raw = std::fs::read_to_string(path).map_err(|e| CommandError::Resource(e.to_string()))?;
    serde_json::from_str(&raw).map_err(|e| CommandError::Resource(e.to_string()))
}

/// Append the template named `name` to the session as a new node, and answer
/// its id. Waits for the store lock, which a running tool can hold, so whoever
/// calls it puts it on the blocking pool (#498).
pub fn apply_template(
    ws: &Workspace,
    host: &dyn Host,
    name: String,
) -> Result<String, CommandError> {
    let templates_dir = templates_dir(host).ok_or(CommandError::NoResources)?;
    let entries =
        std::fs::read_dir(&templates_dir).map_err(|e| CommandError::Resource(e.to_string()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let v = read_template(&path)?;
        if v["name"].as_str().unwrap_or("") != name {
            continue;
        }
        let session_state: session::SessionState = serde_json::from_value(v["state"].clone())
            .map_err(|e| CommandError::Resource(e.to_string()))?;
        return crate::open_project::append_template(ws, &name, session_state);
    }
    Err(CommandError::Resource(format!(
        "template '{name}' not found"
    )))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use crate::host::test_support::CollectingHost;
    use crate::host::{Host, HostDirs};
    use crate::registry::call;
    use crate::state::Workspace;

    /// Through the registry, as the web server calls it: the templates come
    /// from the host's bundled files, none when it has none, and an unknown
    /// name says so.
    #[tokio::test]
    async fn the_registry_lists_the_hosts_templates() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("templates")).unwrap();
        std::fs::write(
            dir.path().join("templates/podcast.json"),
            json!({"name": "Podcast", "description": "Two voices", "state": {}}).to_string(),
        )
        .unwrap();
        std::fs::write(dir.path().join("templates/notes.txt"), "not a template").unwrap();
        let host: Arc<dyn Host> = Arc::new(CollectingHost::with_dirs(HostDirs {
            resources: Some(dir.path().to_path_buf()),
            models: None,
        }));
        let ws = Workspace::new();
        let listed = call("list_templates", ws.clone(), Arc::clone(&host), json!({}))
            .await
            .expect("list_templates");
        assert_eq!(
            listed,
            json!([{"name": "Podcast", "description": "Two voices"}])
        );
        let err = call(
            "apply_template",
            ws.clone(),
            Arc::clone(&host),
            json!({"name": "Choir"}),
        )
        .await
        .unwrap_err();
        assert_eq!(err.to_string(), "template 'Choir' not found");

        let bare: Arc<dyn Host> = Arc::new(CollectingHost::default());
        let none = call("list_templates", ws.clone(), Arc::clone(&bare), json!({}))
            .await
            .expect("list_templates without bundled files");
        assert_eq!(none, json!([]));
    }

    /// Every bundled template names no audio: a project made from one must
    /// pass the open-time clip scan, which allows only files inside the
    /// project's own store. A template with audio needs a design first
    /// (copy into the store on apply, or an allowance), not a quiet change.
    #[test]
    fn bundled_templates_have_no_clips() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../apps/desktop/src-tauri/resources/templates");
        let mut seen = 0;
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let v = super::read_template(&path).unwrap();
            let state: session::SessionState = serde_json::from_value(v["state"].clone())
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            for track in &state.tracks {
                assert!(
                    track.clips.is_empty(),
                    "{}: track {} has clips",
                    path.display(),
                    track.name
                );
            }
            seen += 1;
        }
        assert!(seen > 0, "no templates found in {}", dir.display());
    }
}
