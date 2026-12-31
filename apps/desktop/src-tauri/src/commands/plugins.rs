//! Bundled skills and plugin installs.

use tauri::{Manager, State};

use crate::state::Workspace;

use super::*;

// ---------------------------------------------------------------------------
// install_bundled_skills (Task 2)
// ---------------------------------------------------------------------------

/// Keep the skills bundled inside the Tauri resource dir current in
/// `~/.edytlab/skills/`. The frontend calls it at every launch.
///
/// The skills folder is the user's, so the app records what it installed
/// (`.bundled.json` in the folder) and replaces a file only while it is
/// still the text it installed (#574). Per bundled skill:
///
/// - missing and never installed: copied in;
/// - unedited and the bundled text changed: replaced (a copy from before the
///   record counts as unedited if its text is a version that shipped then);
/// - edited: left alone, with the new text written beside it as
///   `<name>.bundled.md`, which neither the agent nor the Skills editor
///   lists;
/// - deleted by the user: not brought back.
///
/// Every write is a temporary file renamed into place, and nothing is ever
/// deleted. A skill that cannot be dealt with is logged and skipped. See
/// `bundled_skills` for the rules.
///
/// Returns the number of skills written, installed or updated (0 when
/// nothing was due, or when running in dev mode where the
/// `bundled-skills/` resource subdir is absent). The skill library is
/// reloaded when that is more than 0, so the agent sees the new text
/// without a restart.
#[tauri::command]
pub fn install_bundled_skills(app: tauri::AppHandle) -> CmdResult<usize> {
    let resource_dir = app.path().resource_dir().map_err(|e| e.to_string())?;
    let bundled_dir = resource_dir.join("bundled-skills");
    let skills_dir = edytlab_skills_dir(&app)?;

    let report = crate::bundled_skills::sync(
        &bundled_dir,
        &skills_dir,
        &crate::bundled_skills::PreManifestHashes::embedded(),
    )
    .map_err(|e| e.to_string())?;
    tracing::info!(?report, "bundled skills synced");

    let written = report.written();
    if written > 0 {
        // The library was loaded at startup, before this ran.
        if let Some(state) = app.try_state::<Workspace>() {
            if let Err(e) = state.reload_skills_from_disk() {
                tracing::warn!(error = ?e, "skill reload after updating bundled skills failed");
            }
        }
    }
    Ok(written)
}

// ---------------------------------------------------------------------------
// install_plugin (Task 4)
// ---------------------------------------------------------------------------

fn edytlab_skills_dir(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    let base = match app.path().home_dir() {
        Ok(home) => home,
        Err(_) => app.path().app_data_dir().map_err(|e| e.to_string())?,
    };
    Ok(base.join(".edytlab").join("skills"))
}

fn edytlab_agents_dir(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    let base = match app.path().home_dir() {
        Ok(home) => home,
        Err(_) => app.path().app_data_dir().map_err(|e| e.to_string())?,
    };
    Ok(base.join(".edytlab").join("agents"))
}

/// Ceiling on the compressed archive we will pull down.
const PLUGIN_MAX_DOWNLOAD_BYTES: u64 = 50 * 1024 * 1024;

/// Ceiling on the *uncompressed* total. A zip's declared sizes are
/// attacker-controlled, so this is also enforced against bytes actually
/// written, not just the header claim.
const PLUGIN_MAX_UNPACKED_BYTES: u64 = 200 * 1024 * 1024;

/// Ceiling on entry count, so a zip full of empty files cannot spend
/// unbounded time and inodes.
const PLUGIN_MAX_ENTRIES: usize = 4096;

/// Network budget for fetching a plugin archive.
const PLUGIN_DOWNLOAD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// Reject `org` / `repo` components that are empty, dot-only, or contain
/// anything outside the GitHub-legal set.
///
/// Dot-only components matter: `..` passes a naive "alphanumeric, dash,
/// underscore, dot" filter, and while it can only walk the *path* of a
/// hard-coded host (never the host itself) there is no legitimate repo
/// named `.` or `..`, so it is rejected rather than reasoned about.
fn valid_github_component(s: &str) -> bool {
    !s.is_empty()
        && !s.chars().all(|c| c == '.')
        && s.chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '_' || c == '.')
}

/// Unpack a plugin archive into `extract_dir`, a fresh directory.
///
/// Every entry becomes a directory or a regular file, written through
/// `enclosed_name` (the zip-slip guard) with the entry and byte caps. Nothing
/// here calls `ZipArchive::extract`, so a symlink entry is written as a plain
/// file holding its target, never as a link, and no Unix mode bits from the
/// archive are applied (RUSTSEC-2026-0367, -0368 and -0369 are all about
/// `extract`).
fn unpack_plugin_archive(bytes: &[u8], extract_dir: &std::path::Path) -> Result<(), String> {
    let mut archive =
        zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| e.to_string())?;
    if archive.len() > PLUGIN_MAX_ENTRIES {
        return Err(format!(
            "plugin archive has {} entries, over the {PLUGIN_MAX_ENTRIES} limit",
            archive.len()
        ));
    }

    let mut unpacked: u64 = 0;
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
        // `enclosed_name` rejects absolute paths, drive prefixes, and any
        // `..` that escapes the root — the zip-slip guard.
        let outpath = match file.enclosed_name() {
            Some(p) => extract_dir.join(p),
            None => {
                // zip 9 reads an entry's name fallibly; an unreadable one
                // is as unsafe as an escaping one.
                let name = file.name().map(|n| n.into_owned()).unwrap_or_default();
                return Err(format!("zip entry '{name}' has unsafe path"));
            }
        };
        if file.is_dir() {
            std::fs::create_dir_all(&outpath).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = outpath.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        // Cap on bytes actually written rather than the header's claimed
        // size, which an attacker controls.
        let remaining = PLUGIN_MAX_UNPACKED_BYTES.saturating_sub(unpacked);
        let mut outfile = std::fs::File::create(&outpath).map_err(|e| e.to_string())?;
        let written = std::io::copy(
            &mut std::io::Read::take(&mut file, remaining + 1),
            &mut outfile,
        )
        .map_err(|e| e.to_string())?;
        unpacked += written;
        if unpacked > PLUGIN_MAX_UNPACKED_BYTES {
            return Err(format!(
                "plugin archive unpacks to more than {PLUGIN_MAX_UNPACKED_BYTES} bytes"
            ));
        }
    }
    Ok(())
}

/// Download and unpack a plugin archive into a temp directory.
///
/// The returned [`tempfile::TempDir`] owns the extraction root: dropping
/// it removes the tree, so every early return below cleans up without a
/// bespoke error path.
fn download_github_plugin(repo: &str) -> Result<(std::path::PathBuf, tempfile::TempDir), String> {
    let parts: Vec<&str> = repo.splitn(2, '/').collect();
    if parts.len() != 2 {
        return Err(format!("invalid GitHub repo `{repo}`; expected `org/repo`"));
    }
    if !valid_github_component(parts[0]) || !valid_github_component(parts[1]) {
        return Err(format!(
            "invalid GitHub repo `{repo}`; org and repo must be alphanumeric/-/_/."
        ));
    }
    // `HEAD` is the repo's default branch, whatever it is called, so a
    // plugin whose default branch is `master` installs too (#1202).
    let url = format!("https://github.com/{repo}/archive/HEAD.zip");
    let client = reqwest::blocking::Client::builder()
        .timeout(PLUGIN_DOWNLOAD_TIMEOUT)
        .build()
        .map_err(|e| e.to_string())?;
    let response = client
        .get(&url)
        .send()
        .map_err(|e| format!("fetch {url}: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("HTTP {} fetching {url}", response.status()));
    }

    // Refuse an oversized body up front when the server declares one,
    // then cap the read regardless — `Content-Length` is a hint, not a
    // promise.
    if let Some(len) = response.content_length() {
        if len > PLUGIN_MAX_DOWNLOAD_BYTES {
            return Err(format!(
                "plugin archive is {len} bytes, over the {PLUGIN_MAX_DOWNLOAD_BYTES} byte limit"
            ));
        }
    }
    let mut bytes = Vec::new();
    let mut capped = std::io::Read::take(response, PLUGIN_MAX_DOWNLOAD_BYTES + 1);
    std::io::Read::read_to_end(&mut capped, &mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > PLUGIN_MAX_DOWNLOAD_BYTES {
        return Err(format!(
            "plugin archive exceeds the {PLUGIN_MAX_DOWNLOAD_BYTES} byte limit"
        ));
    }

    // `TempDir` gives RAII cleanup and a name that is not predictable,
    // so a pre-existing attacker-created path cannot be hijacked.
    let tmp = tempfile::Builder::new()
        .prefix("edytlab-plugin-")
        .tempdir()
        .map_err(|e| e.to_string())?;

    let extract_dir = tmp.path().join("extracted");
    std::fs::create_dir_all(&extract_dir).map_err(|e| e.to_string())?;

    unpack_plugin_archive(&bytes, &extract_dir)?;

    // GitHub zip extracts to a single top-level dir, <repo-name>-<ref>/
    let plugin_dir = std::fs::read_dir(&extract_dir)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok())
        .find(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| e.path())
        .ok_or_else(|| "extracted zip has no top-level directory".to_string())?;

    Ok((plugin_dir, tmp))
}

/// Install a plugin from a GitHub repo (`github:org/repo`) or a local
/// directory (`local:/abs/path`).
///
/// For GitHub sources the command downloads the default branch's zip,
/// extracts it to a temp directory, then delegates to
/// `skills::plugin::PluginManifest` to copy skill and agent files into
/// the user's `~/.edytlab/` directories.
///
/// MCP servers declared by the manifest are registered too, but always
/// **disabled** — see [`register_plugin_mcp_servers`].
///
/// Returns a JSON summary: counts of installed skills and agents, the
/// server ids that were registered, and any that were skipped because
/// the id was already taken.
///
/// The download (up to a minute), the unpacking and the copies run on the
/// blocking pool: a plain `fn` command runs on the main thread, which would
/// freeze the window, "installing" state included, until they finish (#1202).
#[tauri::command]
pub async fn install_plugin(
    source: String,
    app: tauri::AppHandle,
    state: State<'_, Workspace>,
) -> CmdResult<serde_json::Value> {
    super::blocking(&state, move |state| {
        install_plugin_body(source, &app, state)
    })
    .await
}

fn install_plugin_body(
    source: String,
    app: &tauri::AppHandle,
    state: &Workspace,
) -> CmdResult<serde_json::Value> {
    // `_tmp` is bound rather than dropped so the extracted tree outlives
    // the install; every return below cleans it up automatically.
    let (plugin_dir, _tmp) = if let Some(repo) = source.strip_prefix("github:") {
        let (dir, tmp) = download_github_plugin(repo)?;
        (dir, Some(tmp))
    } else if let Some(raw) = source.strip_prefix("local:") {
        // The user names this path themselves in the UI, so reading from
        // it is their choice, not an escalation. `..` is still refused so
        // a relative source cannot quietly climb out of the working
        // directory into somewhere they did not mean to point at.
        let p = std::path::PathBuf::from(raw);
        if p.components().any(|c| c == std::path::Component::ParentDir) {
            return Err("local: path must not contain `..` components".into());
        }
        (p, None)
    } else {
        return Err(format!(
            "unknown source `{source}`. Use `github:org/repo` or `local:/path/to/dir`"
        ));
    };

    let manifest_path = plugin_dir.join("edytlab-plugin.json");
    if !manifest_path.exists() {
        return Err(format!(
            "no edytlab-plugin.json found in `{}`",
            plugin_dir.display()
        ));
    }

    let manifest = skills::plugin::PluginManifest::load(&manifest_path)?;
    // Asked before anything is installed, so a refusal leaves no half
    // installed plugin (its skills and agents written, its servers not).
    if !manifest.mcp_servers.is_empty() {
        state
            .check_mcp_config_writable()
            .map_err(CommandError::from)?;
    }

    let skills_installed = manifest.install_skills(&plugin_dir, &edytlab_skills_dir(app)?)?;
    let agents_installed = manifest.install_agents(&plugin_dir, &edytlab_agents_dir(app)?)?;
    let mcp = register_plugin_mcp_servers(state, &manifest.mcp_servers)?;

    let mut summary = format!(
        "Installed plugin '{}' v{}: {} skill(s), {} agent(s)",
        manifest.name,
        manifest.version,
        skills_installed.len(),
        agents_installed.len(),
    );
    if !mcp.registered.is_empty() {
        summary.push_str(&format!(
            ", {} MCP server(s) added but left disabled — review each command before enabling",
            mcp.registered.len()
        ));
    }
    if !mcp.skipped.is_empty() {
        summary.push_str(&format!(
            ", {} MCP server(s) skipped (id already in use)",
            mcp.skipped.len()
        ));
    }

    Ok(serde_json::json!({
        "name": manifest.name,
        "version": manifest.version,
        "skills_installed": skills_installed.len(),
        "agents_installed": agents_installed.len(),
        // Kept for back-compat with callers that only wanted the names.
        "mcp_keys": mcp.registered,
        "mcp_registered": mcp.registered,
        "mcp_skipped": mcp.skipped,
        "summary": summary,
    }))
}

/// Outcome of merging a manifest's `mcpServers` into the user's config.
#[derive(Debug, Default)]
struct PluginMcpOutcome {
    registered: Vec<String>,
    /// Ids already present in the user's config. A plugin must not be
    /// able to redefine a server the user has configured — that would
    /// swap out a command line they vetted.
    skipped: Vec<String>,
}

/// Merge plugin-declared MCP servers into `~/.edytlab/mcp.json`.
///
/// Two rules, both load-bearing:
///
/// 1. **Everything lands disabled.** An MCP server config is a command
///    line, and enabled servers are spawned at launch, so registering a
///    plugin's server in an enabled state would make *installing* a
///    plugin equivalent to *running* whatever it names. Enabling stays a
///    deliberate per-server act with the command visible in Settings.
/// 2. **Existing ids are never overwritten.** Otherwise a plugin could
///    redefine a server the user already trusts and inherit its
///    keychain-backed secrets.
///
/// Malformed entries are reported rather than silently dropped: a
/// manifest that declares a server the app cannot parse is a broken
/// plugin, and saying so beats pretending it installed.
fn register_plugin_mcp_servers(
    state: &Workspace,
    declared: &std::collections::HashMap<String, serde_json::Value>,
) -> Result<PluginMcpOutcome, CommandError> {
    let mut outcome = PluginMcpOutcome::default();
    if declared.is_empty() {
        return Ok(outcome);
    }

    {
        let mut cfg = state
            .mcp_config
            .lock()
            .map_err(|_| CommandError::Poisoned("mcp_config"))?;
        // Deterministic order so the summary reads the same twice.
        let mut ids: Vec<&String> = declared.keys().collect();
        ids.sort();
        for id in ids {
            validate_mcp_id(id)?;
            if cfg.servers.contains_key(id) {
                outcome.skipped.push(id.clone());
                continue;
            }
            let parsed: mcp::McpServerConfig = serde_json::from_value(declared[id].clone())
                .map_err(|e| {
                    CommandError::InvalidMcpServer(format!(
                        "plugin declares MCP server `{id}` in an unrecognised shape: {e}"
                    ))
                })?;
            cfg.servers.insert(id.clone(), parsed.disabled());
            outcome.registered.push(id.clone());
        }
    }

    if !outcome.registered.is_empty() {
        state.save_mcp_config().map_err(CommandError::from)?;
    }
    Ok(outcome)
}

#[cfg(test)]
mod plugin_archive_tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    fn archive(build: impl FnOnce(&mut zip::ZipWriter<std::io::Cursor<Vec<u8>>>)) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        build(&mut w);
        w.finish().unwrap().into_inner()
    }

    fn deflated() -> SimpleFileOptions {
        SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)
    }

    /// A GitHub branch archive: one top-level folder holding the plugin.
    #[test]
    fn a_github_style_archive_unpacks_into_its_folder() {
        let bytes = archive(|w| {
            w.add_directory("plugin-main/", deflated()).unwrap();
            w.start_file("plugin-main/plugin.json", deflated()).unwrap();
            w.write_all(br#"{"name":"demo"}"#).unwrap();
            w.start_file("plugin-main/skills/a/SKILL.md", deflated())
                .unwrap();
            w.write_all(b"# a").unwrap();
        });
        let dir = tempfile::tempdir().unwrap();
        unpack_plugin_archive(&bytes, dir.path()).unwrap();
        let root = dir.path().join("plugin-main");
        assert_eq!(
            std::fs::read_to_string(root.join("plugin.json")).unwrap(),
            r#"{"name":"demo"}"#
        );
        assert_eq!(
            std::fs::read_to_string(root.join("skills/a/SKILL.md")).unwrap(),
            "# a"
        );
    }

    /// The zip-slip guard: an entry that climbs out of the folder is refused
    /// and nothing is written beside it.
    #[test]
    fn an_entry_that_escapes_the_folder_is_refused() {
        let bytes = archive(|w| {
            w.start_file("plugin-main/../../escaped.txt", deflated())
                .unwrap();
            w.write_all(b"x").unwrap();
        });
        let outer = tempfile::tempdir().unwrap();
        let dir = outer.path().join("extracted");
        std::fs::create_dir_all(&dir).unwrap();
        let err = unpack_plugin_archive(&bytes, &dir).unwrap_err();
        assert!(err.contains("unsafe path"), "{err}");
        assert!(!outer.path().join("escaped.txt").exists());
    }

    /// RUSTSEC-2026-0368's case: a symlink entry pointing outside the folder.
    /// It must come out as a plain file holding the target text, never as a
    /// link, so nothing written later through it can land outside.
    #[test]
    fn a_symlink_entry_is_written_as_a_plain_file() {
        let outer = tempfile::tempdir().unwrap();
        let target = outer.path().join("outside");
        let bytes = archive(|w| {
            w.add_directory("plugin-main/", deflated()).unwrap();
            w.add_symlink("plugin-main/link", target.to_str().unwrap(), deflated())
                .unwrap();
            w.start_file("plugin-main/link/payload", deflated()).ok();
        });
        let dir = outer.path().join("extracted");
        std::fs::create_dir_all(&dir).unwrap();
        // Whatever the second entry does, nothing reaches `outside`.
        let _ = unpack_plugin_archive(&bytes, &dir);
        let link = dir.join("plugin-main/link");
        let meta = std::fs::symlink_metadata(&link).unwrap();
        assert!(!meta.file_type().is_symlink(), "a symlink was created");
        assert!(!target.exists(), "something was written outside the folder");
    }
}
