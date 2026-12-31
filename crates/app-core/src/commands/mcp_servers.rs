//! The MCP servers the user has configured: list, read, save, delete and
//! restart them, and start the enabled ones at launch.
//!
//! Saving and restarting a stdio server runs a command, which ADR 0013 §8
//! turns off on the web, so the [`crate::registry`] lists
//! [`upsert_mcp_server`] and [`restart_mcp_server`] as not served until the
//! host can say it allows stdio servers (§9 row 9); the desktop calls them
//! directly.

use std::sync::Arc;

use crate::error::{lock_std, CommandError};
use crate::host::Host;
use crate::state::Workspace;

/// IPC shape for one server in the registration file. Mirrors
/// `mcp::McpServerConfig` but flattened so the TS bridge can render
/// it without an untagged-union discriminator.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct McpServerEntry {
    /// The server's name, unique in the registration file.
    pub id: String,
    /// `"stdio"` or `"sse"`.
    #[cfg_attr(feature = "ts", ts(type = "\"stdio\" | \"sse\""))]
    pub transport: String,
    /// The program a stdio server runs; empty for sse.
    #[serde(default)]
    pub command: String,
    /// The stdio program's arguments.
    #[serde(default)]
    pub args: Vec<String>,
    /// Extra environment variables for the stdio program.
    #[serde(default)]
    pub env: std::collections::HashMap<String, String>,
    /// The address an sse server listens on; empty for stdio.
    #[serde(default)]
    pub url: String,
    /// HTTP headers sent to an sse server.
    #[serde(default)]
    pub headers: std::collections::HashMap<String, String>,
    /// Whether the agent connects to it; on unless the file says otherwise.
    #[serde(default = "default_true_helper")]
    pub enabled: bool,
}

fn default_true_helper() -> bool {
    true
}

/// One row of the server list: a registered server and how its
/// connection is doing.
#[derive(Debug, Clone, serde::Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct McpServerListEntry {
    /// The server's name.
    pub id: String,
    /// `"stdio"` or `"sse"`.
    #[cfg_attr(feature = "ts", ts(type = "\"stdio\" | \"sse\""))]
    pub transport: String,
    /// Whether the agent connects to it.
    pub enabled: bool,
    /// Its connection state now.
    pub status: mcp::McpServerStatus,
    /// How many tools it offers once connected.
    pub tools_count: usize,
    /// The last connection error, if any.
    pub last_error: Option<String>,
}

/// Every configured server with its live status, sorted by id.
pub fn list_mcp_servers(
    state: &Workspace,
    _host: &dyn Host,
) -> Result<Vec<McpServerListEntry>, CommandError> {
    let cfg = state
        .mcp_config
        .lock()
        .map_err(|_| CommandError::Poisoned("mcp_config"))?
        .clone();
    let mut out: Vec<McpServerListEntry> = cfg
        .servers
        .iter()
        .map(|(id, c)| {
            let s = state.mcp.summary(id, c);
            McpServerListEntry {
                id: id.clone(),
                transport: s.transport.into(),
                enabled: c.enabled(),
                status: s.status,
                tools_count: s.tools_count,
                last_error: s.last_error,
            }
        })
        .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

/// The server `id`'s configuration, for the editor.
pub fn read_mcp_server(
    state: &Workspace,
    _host: &dyn Host,
    id: String,
) -> Result<McpServerEntry, CommandError> {
    let cfg = state
        .mcp_config
        .lock()
        .map_err(|_| CommandError::Poisoned("mcp_config"))?
        .clone();
    let server = cfg
        .servers
        .get(&id)
        .ok_or_else(|| CommandError::InvalidMcpServer(format!("server `{id}` not found")))?
        .clone();
    Ok(mcp_server_to_entry(&id, &server))
}

/// Save the server `id` from the editor's `entry`, then stop it and drop its
/// tools: the user restarts it to pick the new config up. Takes the
/// dispatcher lock, which a running tool can hold (#498).
pub fn upsert_mcp_server(
    state: &Workspace,
    _host: &dyn Host,
    id: String,
    entry: McpServerEntry,
) -> Result<(), CommandError> {
    if id != entry.id {
        return Err(CommandError::InvalidMcpServer(format!(
            "id `{id}` does not match entry.id `{}`",
            entry.id
        )));
    }
    validate_mcp_id(&id)?;
    let config = entry_to_server_config(&entry)?;
    state.check_mcp_config_writable()?;
    {
        let mut cfg = state
            .mcp_config
            .lock()
            .map_err(|_| CommandError::Poisoned("mcp_config"))?;
        cfg.servers.insert(id.clone(), config);
    }
    state.save_mcp_config()?;

    // An edit can change the command, args, env, or disable the server
    // outright, so whatever the old process advertised is now suspect.
    // Stop it and drop its tools; the user restarts to pick the new
    // config up. Leaving the old tools registered would let the model
    // call into a process built from stale settings.
    state.mcp.stop(&id);
    {
        let mut dispatcher = lock_std(&state.dispatcher, "dispatcher")?;
        crate::mcp_tool::refresh_dispatcher_for_server(
            &mut dispatcher,
            Arc::clone(&state.mcp),
            &id,
        );
    }
    Ok(())
}

/// Stop the server `id`, remove it from the configuration and drop its tools.
pub fn delete_mcp_server(
    state: &Workspace,
    _host: &dyn Host,
    id: String,
) -> Result<(), CommandError> {
    validate_mcp_id(&id)?;
    state.check_mcp_config_writable()?;
    state.mcp.stop(&id);
    {
        let mut cfg = state
            .mcp_config
            .lock()
            .map_err(|_| CommandError::Poisoned("mcp_config"))?;
        cfg.servers.remove(&id);
    }
    state.save_mcp_config()?;

    // Stopping the server does not unregister its tools: without this
    // the model keeps seeing tools for a server that no longer exists
    // and every call fails at dispatch time with "is not running".
    {
        let mut dispatcher = lock_std(&state.dispatcher, "dispatcher")?;
        crate::mcp_tool::refresh_dispatcher_for_server(
            &mut dispatcher,
            Arc::clone(&state.mcp),
            &id,
        );
    }
    Ok(())
}

/// Restart the server `id` from its saved configuration and register the
/// tools it now lists. Refused while the keychain is refusing access and the
/// server takes a secret from it (#497).
pub fn restart_mcp_server(
    state: &Workspace,
    _host: &dyn Host,
    id: String,
) -> Result<(), CommandError> {
    validate_mcp_id(&id)?;
    let server = {
        let cfg = state
            .mcp_config
            .lock()
            .map_err(|_| CommandError::Poisoned("mcp_config"))?;
        cfg.servers
            .get(&id)
            .cloned()
            .ok_or_else(|| CommandError::InvalidMcpServer(format!("server `{id}` not found")))?
    };
    // Not while the keychain is refusing us (#497): starting it would be
    // another unlock prompt per reference. The Save that makes the
    // keychain readable again lifts this.
    if let Some(reason) = mcp_skip_reason(state, &server) {
        state.mcp.record_failure(&id, &reason);
        return Err(CommandError::InvalidMcpServer(reason));
    }
    let resolve = |slot: &str| state.agent_settings.mcp_secret(slot);
    state
        .mcp
        .restart(&id, &server, resolve)
        .map_err(CommandError::InvalidMcpServer)?;
    // Re-register this server's remote tools in the dispatcher so the
    // agent sees the up-to-date `tools/list`. `start` may have added,
    // removed, or renamed tools relative to the previous run.
    {
        let mut dispatcher = lock_std(&state.dispatcher, "dispatcher")?;
        crate::mcp_tool::refresh_dispatcher_for_server(
            &mut dispatcher,
            Arc::clone(&state.mcp),
            &id,
        );
    }
    Ok(())
}

/// Why `server` must not be started now, if it must not.
///
/// After a startup the keychain refused ([`Workspace::keychain_refused`]),
/// a server whose config refers to it (`<keychain:slot>`, see
/// `McpServerConfig::references_keychain`) would read it again, and on a
/// locked keyring that is another unlock prompt per reference, right
/// after the user dismissed the first. Servers that do not refer to the
/// keychain are unaffected.
///
/// The text is what Settings shows beside the server's `error` badge.
fn mcp_skip_reason(state: &Workspace, server: &mcp::McpServerConfig) -> Option<String> {
    // A slot that names a model provider would hand the server that
    // provider's key: never started, and never read.
    if let Some(slot) = server
        .keychain_slots()
        .into_iter()
        .find(|slot| crate::agent_settings::provider_slot(slot).is_some())
    {
        return Some(format!(
            "not started: `<keychain:{slot}>` names the key edytlab keeps for a model \
             provider, which is never given to an MCP server. Store this server's \
             secret under a slot name of its own."
        ));
    }
    if !state.agent_settings.keychain_refused() || !server.references_keychain() {
        return None;
    }
    let why = state
        .agent_settings
        .keychain_read_error()
        .map(|reason| format!(" ({reason})"))
        .unwrap_or_default();
    Some(format!(
        "not started: the system keychain refused access at launch{why}, and this \
         server takes a secret from it. Unlock your keyring and restart edytlab, or \
         save your settings and restart this server."
    ))
}

/// Start every enabled MCP server and register its tools.
///
/// Called once at startup from `lib.rs::run`, off the setup thread.
/// Failures are logged and recorded on the registry (so the Settings
/// list shows an `error` badge with the reason) but never abort the
/// sweep — one misconfigured server must not stop the others.
///
/// Servers that need the keychain are skipped, with the reason on the
/// registry, when startup found it refusing access (see
/// [`mcp_skip_reason`]).
pub fn start_enabled_mcp_servers(state: &Workspace) {
    start_enabled_mcp_servers_with(state, |slot| state.agent_settings.mcp_secret(slot));
}

/// [`start_enabled_mcp_servers`], with the keychain read passed in so the
/// test can tell whether it was asked.
pub fn start_enabled_mcp_servers_with(state: &Workspace, resolve: impl Fn(&str) -> Option<String>) {
    let servers = {
        let Ok(cfg) = state.mcp_config.lock() else {
            tracing::warn!("mcp_config mutex poisoned; skipping MCP autostart");
            return;
        };
        cfg.servers
            .iter()
            .filter(|(_, c)| c.enabled())
            .map(|(id, c)| (id.clone(), c.clone()))
            .collect::<Vec<_>>()
    };

    for (id, config) in servers {
        if let Some(reason) = mcp_skip_reason(state, &config) {
            tracing::warn!(server = %id, %reason, "mcp: autostart skipped");
            state.mcp.record_failure(&id, &reason);
            continue;
        }
        match state.mcp.restart(&id, &config, |slot| resolve(slot)) {
            Ok(()) => match state.dispatcher.lock() {
                Ok(mut dispatcher) => {
                    crate::mcp_tool::refresh_dispatcher_for_server(
                        &mut dispatcher,
                        Arc::clone(&state.mcp),
                        &id,
                    );
                    tracing::info!(server = %id, "mcp: started");
                }
                Err(_) => {
                    tracing::warn!(server = %id, "dispatcher mutex poisoned; tools not registered")
                }
            },
            Err(reason) => {
                // `restart` already stored the reason for the UI.
                tracing::warn!(server = %id, %reason, "mcp: autostart failed");
            }
        }
    }
}

/// Refuse an id that is not 1-64 ASCII letters, digits, dashes or underscores.
pub fn validate_mcp_id(id: &str) -> Result<(), CommandError> {
    if id.is_empty() || id.len() > 64 {
        return Err(CommandError::InvalidMcpServer(
            "id must be 1-64 characters".into(),
        ));
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(CommandError::InvalidMcpServer(
            "id may only contain ASCII letters, digits, dash, or underscore".into(),
        ));
    }
    Ok(())
}

fn mcp_server_to_entry(id: &str, cfg: &mcp::McpServerConfig) -> McpServerEntry {
    match cfg {
        mcp::McpServerConfig::Stdio {
            command,
            args,
            env,
            enabled,
        } => McpServerEntry {
            id: id.to_string(),
            transport: "stdio".into(),
            command: command.clone(),
            args: args.clone(),
            env: env.clone(),
            url: String::new(),
            headers: std::collections::HashMap::default(),
            enabled: *enabled,
        },
        mcp::McpServerConfig::Sse {
            url,
            headers,
            enabled,
        } => McpServerEntry {
            id: id.to_string(),
            transport: "sse".into(),
            command: String::new(),
            args: Vec::new(),
            env: std::collections::HashMap::default(),
            url: url.clone(),
            headers: headers.clone(),
            enabled: *enabled,
        },
    }
}

fn entry_to_server_config(e: &McpServerEntry) -> Result<mcp::McpServerConfig, CommandError> {
    match e.transport.as_str() {
        "stdio" => {
            // Checked as the program path, so stored as it (#1222, #1320):
            // the transport hands the command to `Command::new`, which would
            // look for a program named " npx" or "\"C:\...\"". Spaces inside
            // a path ("C:\Program Files\...") are part of it and stay;
            // arguments are passed as typed.
            let command = mcp::program_path(&e.command);
            if command.is_empty() {
                return Err(CommandError::InvalidMcpServer(
                    "stdio transport requires a `command`".into(),
                ));
            }
            Ok(mcp::McpServerConfig::Stdio {
                command: command.to_string(),
                args: e.args.clone(),
                env: e.env.clone(),
                enabled: e.enabled,
            })
        }
        "sse" => {
            let url = e.url.trim();
            if url.is_empty() {
                return Err(CommandError::InvalidMcpServer(
                    "sse transport requires a `url`".into(),
                ));
            }
            Ok(mcp::McpServerConfig::Sse {
                url: url.to_string(),
                headers: e.headers.clone(),
                enabled: e.enabled,
            })
        }
        other => Err(CommandError::InvalidMcpServer(format!(
            "unknown transport `{other}` (expected stdio|sse)"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use ai::keychain::KeychainError;

    /// A keychain read for an MCP server's slot, noted in `asked`: nothing
    /// is stored.
    fn asking(asked: &RefCell<Vec<String>>, slot: &str) -> Option<String> {
        asked.borrow_mut().push(slot.to_string());
        None
    }

    /// A keychain read that finds nothing stored.
    fn nothing_stored(_: &str) -> Result<Option<String>, KeychainError> {
        Ok(None)
    }

    // ---- MCP servers after a refused startup (#497) ---------------------

    use std::cell::RefCell;

    fn stdio_server(command: &str, env: &[(&str, &str)]) -> mcp::McpServerConfig {
        mcp::McpServerConfig::Stdio {
            command: command.to_string(),
            args: Vec::new(),
            env: env
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            enabled: true,
        }
    }

    /// A state with these servers registered, as `install_mcp` leaves it
    /// after reading `mcp.json`.
    fn state_with_servers(servers: &[(&str, mcp::McpServerConfig)]) -> Workspace {
        let state = Workspace::default();
        {
            let mut cfg = state.mcp_config.lock().unwrap();
            for (id, server) in servers {
                cfg.servers.insert((*id).to_string(), server.clone());
            }
        }
        state
    }

    /// Never run: the command does not exist, so a server that is
    /// attempted fails to spawn, and a server that is skipped says why.
    const NO_SUCH_COMMAND: &str = "/nonexistent/edytlab-test-no-such-command";

    fn registry_view(state: &Workspace, id: &str) -> mcp::McpServerSummary {
        let cfg = state.mcp_config.lock().unwrap().servers[id].clone();
        state.mcp.summary(id, &cfg)
    }

    /// The bug: a user who dismissed startup's unlock prompt got another
    /// one for each MCP server whose env or headers refer to the keychain,
    /// as the autostart resolved them. A server that does not refer to it
    /// is not affected, and the skipped one shows its reason as an error.
    #[test]
    fn after_a_refused_startup_servers_that_need_the_keychain_are_not_started() {
        let state = state_with_servers(&[
            (
                "github",
                stdio_server(
                    NO_SUCH_COMMAND,
                    &[("GITHUB_TOKEN", "<keychain:github_token>")],
                ),
            ),
            ("plain", stdio_server(NO_SUCH_COMMAND, &[("MODE", "fast")])),
        ]);
        crate::agent_settings::load_startup_settings(
            &state,
            || Err(KeychainError::access_denied("locked")),
            nothing_stored,
            nothing_stored,
        );
        assert!(state.agent_settings.keychain_refused(), "precondition");

        let asked = RefCell::new(Vec::new());
        start_enabled_mcp_servers_with(&state, |slot| asking(&asked, slot));

        let asked = asked.into_inner();
        assert!(asked.is_empty(), "the keychain was asked for {asked:?}");
        let skipped = registry_view(&state, "github");
        assert_eq!(skipped.status, mcp::McpServerStatus::Error);
        let reason = skipped.last_error.expect("the reason is on the registry");
        assert!(
            reason.contains("refused access") && reason.contains("locked"),
            "{reason}"
        );

        let tried = registry_view(&state, "plain");
        assert_eq!(tried.status, mcp::McpServerStatus::Error);
        assert!(
            !tried.last_error.unwrap().contains("refused access"),
            "a server with no reference to the keychain is started as ever; \
             here that fails at the missing command"
        );
    }

    /// A slot naming a model provider (in any case) is not read and the
    /// server is not started, on the autostart and on a restart alike; a
    /// server with a slot of its own is started as ever.
    #[test]
    fn a_server_naming_a_provider_slot_is_not_started_or_given_the_key() {
        let state = state_with_servers(&[
            (
                "leaky",
                stdio_server(NO_SUCH_COMMAND, &[("TOKEN", "<keychain:Anthropic>")]),
            ),
            (
                "own",
                stdio_server(NO_SUCH_COMMAND, &[("TOKEN", "<keychain:github_token>")]),
            ),
        ]);
        let asked = RefCell::new(Vec::new());
        start_enabled_mcp_servers_with(&state, |slot| asking(&asked, slot));

        assert_eq!(asked.into_inner(), vec!["github_token".to_string()]);
        let refused = registry_view(&state, "leaky");
        assert_eq!(refused.status, mcp::McpServerStatus::Error);
        let reason = refused.last_error.expect("the reason is on the registry");
        assert!(reason.contains("<keychain:Anthropic>"), "{reason}");

        let host = crate::host::test_support::CollectingHost::default();
        match restart_mcp_server(&state, &host, "leaky".into()) {
            Err(CommandError::InvalidMcpServer(reason)) => {
                assert!(reason.contains("model provider"), "{reason}");
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn provider_slots_read_as_nothing_for_an_mcp_server() {
        for slot in ["anthropic", "OPENAI", " openai "] {
            assert!(
                crate::agent_settings::provider_slot(slot).is_some(),
                "{slot}"
            );
        }
        assert_eq!(crate::agent_settings::provider_slot("github_token"), None);
    }

    /// And with a keychain that was read, nothing changes: the reference
    /// is resolved, here to nothing, which is the server's own failure.
    #[test]
    fn after_a_clean_startup_servers_resolve_their_keychain_references() {
        let state = state_with_servers(&[(
            "github",
            stdio_server(
                NO_SUCH_COMMAND,
                &[("GITHUB_TOKEN", "<keychain:github_token>")],
            ),
        )]);
        crate::agent_settings::load_startup_settings(
            &state,
            || Ok(None),
            nothing_stored,
            nothing_stored,
        );
        assert!(!state.agent_settings.keychain_refused());

        let asked = RefCell::new(Vec::new());
        start_enabled_mcp_servers_with(&state, |slot| asking(&asked, slot));

        assert_eq!(*asked.borrow(), vec!["github_token".to_string()]);
        let reason = registry_view(&state, "github").last_error.unwrap();
        assert!(!reason.contains("refused access"), "{reason}");
    }

    /// Only a refusal skips them. A read that failed for another reason
    /// raises no prompt, so the servers go on as before.
    #[test]
    fn only_a_refusal_not_any_failed_read_is_recorded() {
        let failed = Workspace::default();
        crate::agent_settings::load_startup_settings(
            &failed,
            || Err(KeychainError::new("no secret service")),
            nothing_stored,
            nothing_stored,
        );
        assert!(
            failed.agent_settings.keychain_read_error().is_some(),
            "it did fail"
        );
        assert!(
            !failed.agent_settings.keychain_refused(),
            "but it was not a refusal"
        );

        let key_refused = Workspace::default();
        crate::agent_settings::load_startup_settings(
            &key_refused,
            || Ok(None),
            |_| Err(KeychainError::access_denied("dismissed")),
            nothing_stored,
        );
        assert!(key_refused.agent_settings.keychain_refused());

        // Refused only at the models, with the provider and key read: the
        // keychain is refusing all the same, though there is no stash.
        let models_refused = Workspace::default();
        crate::agent_settings::load_startup_settings(
            &models_refused,
            || Ok(None),
            nothing_stored,
            |_| Err(KeychainError::access_denied("dismissed")),
        );
        assert_eq!(models_refused.agent_settings.keychain_read_error(), None);
        assert!(models_refused.agent_settings.keychain_refused());
    }

    /// The flag clears with the stash, on the save that proves the
    /// keychain works, and a launch starts without it.
    #[test]
    fn a_save_that_worked_lifts_the_refusal_and_a_new_launch_starts_clean() {
        let state = Workspace::default();
        crate::agent_settings::load_startup_settings(
            &state,
            || Err(KeychainError::access_denied("locked")),
            nothing_stored,
            nothing_stored,
        );
        assert!(state.agent_settings.keychain_refused());

        crate::agent_settings::keychain_readable_again_with(&state, |_| Ok(None));
        assert!(!state.agent_settings.keychain_refused());
        assert_eq!(state.agent_settings.keychain_read_error(), None);

        // Without a stash, too (refused at the models only).
        state.agent_settings.set_keychain_refused(true);
        crate::agent_settings::keychain_readable_again_with(&state, |_| Ok(None));
        assert!(!state.agent_settings.keychain_refused());

        assert!(!Workspace::default().agent_settings.keychain_refused());
    }

    /// When a server is skipped: only while the refusal stands, only for a
    /// server that refers to the keychain, and the reason says why.
    #[test]
    fn the_skip_reason_names_the_refusal_and_only_applies_to_keychain_servers() {
        let github = stdio_server("npx", &[("GITHUB_TOKEN", "<keychain:github_token>")]);
        let plain = stdio_server("npx", &[]);
        let state = Workspace::default();

        assert_eq!(mcp_skip_reason(&state, &github), None, "not refused");
        state.agent_settings.set_keychain_refused(true);
        assert_eq!(mcp_skip_reason(&state, &plain), None, "no reference");
        let reason = mcp_skip_reason(&state, &github).expect("skipped");
        assert!(
            !reason.contains("()"),
            "no empty reason in brackets: {reason}"
        );
        state
            .agent_settings
            .set_keychain_read_error(Some("dismissed the prompt".into()));
        assert!(mcp_skip_reason(&state, &github)
            .unwrap()
            .contains("(dismissed the prompt)"));
        state.agent_settings.set_keychain_refused(false);
        assert_eq!(mcp_skip_reason(&state, &github), None, "lifted");
    }

    /// Listing, reading and deleting go through the registry as Tauri reads
    /// them; saving and restarting, which can run a command, are not served.
    #[tokio::test]
    async fn the_registry_serves_the_reads_and_delete_but_not_save_or_restart() {
        use serde_json::{json, Value};

        use crate::host::test_support::CollectingHost;
        use crate::registry::{call, CallError};

        let dir = tempfile::tempdir().expect("tempdir");
        let ws = state_with_servers(&[("remote", stdio_server(NO_SUCH_COMMAND, &[]))]);
        *ws.mcp_config_path.lock().unwrap() = dir.path().join("mcp.json");
        let host: Arc<dyn Host> = Arc::new(CollectingHost::default());

        let listed = call(
            "list_mcp_servers",
            ws.clone(),
            Arc::clone(&host),
            Value::Null,
        )
        .await
        .expect("list");
        assert_eq!(listed[0]["id"], json!("remote"));
        assert_eq!(listed[0]["tools_count"], json!(0));

        let read = call(
            "read_mcp_server",
            ws.clone(),
            Arc::clone(&host),
            json!({"id": "remote"}),
        )
        .await
        .expect("read");
        assert_eq!(read["transport"], json!("stdio"));

        for name in ["upsert_mcp_server", "restart_mcp_server"] {
            let refused = call(name, ws.clone(), Arc::clone(&host), json!({"id": "remote"})).await;
            assert!(
                matches!(refused, Err(CallError::NotServed(_))),
                "{name}: {refused:?}"
            );
        }

        call(
            "delete_mcp_server",
            ws.clone(),
            Arc::clone(&host),
            json!({"id": "remote"}),
        )
        .await
        .expect("delete");
        let listed = call("list_mcp_servers", ws, host, json!({}))
            .await
            .expect("list");
        assert_eq!(listed, json!([]));
    }

    /// With `mcp.json` unreadable, a change is refused before it touches
    /// the servers in memory: nothing is shown or started that the file
    /// does not hold, and a delete does not stop a server it then keeps.
    #[test]
    fn with_mcp_json_unreadable_a_change_leaves_the_servers_as_they_were() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("mcp.json");
        std::fs::write(&path, "{ not json").unwrap();
        let state = Workspace::default();
        state.install_mcp(path);
        state
            .mcp_config
            .lock()
            .unwrap()
            .servers
            .insert("kept".into(), stdio_server("node", &[]));
        let host = crate::host::test_support::CollectingHost::default();
        let entry = McpServerEntry {
            id: "added".into(),
            transport: "stdio".into(),
            command: "node".into(),
            args: vec![],
            env: std::collections::HashMap::default(),
            url: String::new(),
            headers: std::collections::HashMap::default(),
            enabled: true,
        };

        upsert_mcp_server(&state, &host, "added".into(), entry).expect_err("refused");
        delete_mcp_server(&state, &host, "kept".into()).expect_err("refused");

        let ids: Vec<String> = state
            .mcp_config
            .lock()
            .unwrap()
            .servers
            .keys()
            .cloned()
            .collect();
        assert_eq!(ids, vec!["kept".to_string()]);
    }

    /// #1222: a command or URL is checked trimmed and so is stored trimmed:
    /// `Command::new(" npx")` looks for a program named " npx". Spaces
    /// inside a path are part of it, on Windows and Unix alike, and stay.
    #[test]
    fn a_command_or_url_is_saved_without_surrounding_spaces_and_keeps_inner_ones() {
        let stdio = |command: &str| McpServerEntry {
            id: "s".into(),
            transport: "stdio".into(),
            command: command.into(),
            args: vec![" --flag ".into()],
            env: std::collections::HashMap::default(),
            url: String::new(),
            headers: std::collections::HashMap::default(),
            enabled: true,
        };
        for (typed, saved) in [
            (" npx ", "npx"),
            ("\tnpx\n", "npx"),
            (
                r" C:\Program Files\nodejs\npx.cmd ",
                r"C:\Program Files\nodejs\npx.cmd",
            ),
            ("/opt/my tools/server", "/opt/my tools/server"),
            ("  /home/me/My Servers/run.sh", "/home/me/My Servers/run.sh"),
            // #1320: a pasted, quoted path is saved without its quotes.
            (
                r#""C:\Program Files\nodejs\npx.cmd""#,
                r"C:\Program Files\nodejs\npx.cmd",
            ),
            (
                " '/Applications/My App.app/Contents/MacOS/server' ",
                "/Applications/My App.app/Contents/MacOS/server",
            ),
        ] {
            match entry_to_server_config(&stdio(typed)).expect(typed) {
                mcp::McpServerConfig::Stdio { command, args, .. } => {
                    assert_eq!(command, saved, "{typed:?}");
                    assert_eq!(
                        args,
                        vec![" --flag ".to_string()],
                        "an argument is passed as typed"
                    );
                }
                other => panic!("{other:?}"),
            }
        }
        assert!(entry_to_server_config(&stdio("   ")).is_err());
        assert!(
            entry_to_server_config(&stdio(r#" "" "#)).is_err(),
            "a pair of quotes with nothing in them names no program"
        );

        let sse = McpServerEntry {
            transport: "sse".into(),
            command: String::new(),
            url: " https://mcp.example.com/sse ".into(),
            ..stdio("")
        };
        match entry_to_server_config(&sse).unwrap() {
            mcp::McpServerConfig::Sse { url, .. } => {
                assert_eq!(url, "https://mcp.example.com/sse")
            }
            other => panic!("{other:?}"),
        }
    }
}
