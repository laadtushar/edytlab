//! Runtime registry of MCP servers.
//!
//! Owns the in-memory state of which servers are running, the tools
//! each one advertises, and the last-error string for ones that
//! failed to start. The Tauri command layer drives the lifecycle via
//! `start`, `stop`, and `restart`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use serde_json::Value;

use crate::config::{McpServerConfig, McpTransport};
use crate::http::HttpClient;
use crate::transport::{StdioClient, ToolDescriptor};

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum McpServerStatus {
    Stopped,
    Running,
    Error,
}

#[derive(Debug, Clone, Serialize)]
pub struct McpServerSummary {
    pub id: String,
    pub transport: &'static str,
    pub status: McpServerStatus,
    pub tools_count: usize,
    /// Last error message, if `status == Error`. Surfaced verbatim in
    /// the Settings UI so the user can fix what's wrong.
    pub last_error: Option<String>,
}

/// One namespaced tool exposed by a remote MCP server. Mirrors the
/// design-doc `RemoteToolDescriptor`: the `wire_name` is what the
/// model sees (mangled to fit Anthropic's 64-char regex); the
/// `display_name` is the unmangled `<server>::<tool>` shown in the
/// capabilities menu.
#[derive(Debug, Clone, Serialize)]
pub struct RemoteToolDescriptor {
    pub wire_name: String,
    pub display_name: String,
    pub server: String,
    pub tool: String,
    pub description: String,
    /// Raw `input_schema` JSON from the MCP `tools/list` response.
    /// Needed so the dispatcher can advertise the tool to the model
    /// with full parameter schema (not just name + description).
    pub schema: Value,
}

/// A live connection to a server, over whichever transport it uses.
///
/// An enum rather than a trait object: there are exactly two transports
/// and no plans for a third, so the match arms stay exhaustive and the
/// compiler flags any future variant that forgets a method.
enum Client {
    Stdio(StdioClient),
    Http(HttpClient),
}

impl Client {
    fn initialize(&mut self) -> crate::config::Result<Option<String>> {
        match self {
            Client::Stdio(c) => c.initialize(),
            Client::Http(c) => c.initialize(),
        }
    }

    fn list_tools(&mut self) -> crate::config::Result<Vec<ToolDescriptor>> {
        match self {
            Client::Stdio(c) => c.list_tools(),
            Client::Http(c) => c.list_tools(),
        }
    }

    fn call_tool_until(
        &mut self,
        name: &str,
        args: Value,
        stopped: &dyn Fn() -> bool,
    ) -> crate::config::Result<Value> {
        match self {
            Client::Stdio(c) => c.call_tool_until(name, args, stopped),
            Client::Http(c) => c.call_tool_until(name, args, stopped),
        }
    }
}

struct RunningServer {
    /// Live JSON-RPC client. Used for `tools/call` dispatch.
    ///
    /// Locked by itself, not under the registry's lock: a tool call may
    /// wait two minutes (#1461), and the Settings list, starting or
    /// stopping another server, and the tool list for the next turn must
    /// not wait with it.
    client: Arc<Mutex<Client>>,
    tools: Vec<ToolDescriptor>,
    /// Set by [`McpRegistry::stop`], so a call waiting on this server ends
    /// and lets go of the client, whose drop ends the server.
    stopped: Arc<AtomicBool>,
}

#[derive(Default)]
struct Inner {
    running: HashMap<String, RunningServer>,
    errors: HashMap<String, String>,
}

#[derive(Default)]
pub struct McpRegistry {
    inner: Mutex<Inner>,
    /// The chat's Stop (#1461): set by [`McpRegistry::stop_calls`], cleared
    /// by [`McpRegistry::allow_calls`] when the next turn starts.
    calls_stopped: AtomicBool,
}

impl McpRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Status summary for `id` — useful for `list_mcp_servers`.
    pub fn summary(&self, id: &str, cfg: &McpServerConfig) -> McpServerSummary {
        let inner = self.inner.lock().expect("registry mutex poisoned");
        let status = if inner.running.contains_key(id) {
            McpServerStatus::Running
        } else if inner.errors.contains_key(id) {
            McpServerStatus::Error
        } else {
            McpServerStatus::Stopped
        };
        let tools_count = inner.running.get(id).map(|r| r.tools.len()).unwrap_or(0);
        let last_error = inner.errors.get(id).cloned();
        McpServerSummary {
            id: id.to_string(),
            transport: match cfg.transport() {
                McpTransport::Stdio => "stdio",
                McpTransport::Sse => "sse",
            },
            status,
            tools_count,
            last_error,
        }
    }

    /// Start a server: connect, handshake, and record its tools.
    pub fn start(
        &self,
        id: &str,
        cfg: &McpServerConfig,
        resolve_secret: impl FnMut(&str) -> Option<String>,
    ) -> Result<(), String> {
        // Checked once for every transport. Previously this lived inside
        // the stdio arm, so a disabled remote server would have been
        // started anyway.
        if !cfg.enabled() {
            return Err("server is disabled".into());
        }
        // Spaces around a command or URL (#1222), and quote marks around a
        // command (#1320), come off here as well as where the window saves
        // one, so a server saved before those fixes, or typed into the
        // config file by hand, still starts. Spaces inside a path
        // ("C:\Program Files\...") are part of it and stay.
        let mut client = match cfg {
            McpServerConfig::Stdio {
                command, args, env, ..
            } => Client::Stdio(
                StdioClient::spawn(crate::program_path(command), args, env, resolve_secret)
                    .map_err(|e| e.to_string())?,
            ),
            McpServerConfig::Sse { url, headers, .. } => Client::Http(
                HttpClient::connect(url.trim(), headers, resolve_secret)
                    .map_err(|e| e.to_string())?,
            ),
        };
        client.initialize().map_err(|e| e.to_string())?;
        let tools = client.list_tools().map_err(|e| e.to_string())?;

        let mut inner = self.inner.lock().expect("registry mutex poisoned");
        inner.errors.remove(id);
        inner.running.insert(
            id.to_string(),
            RunningServer {
                client: Arc::new(Mutex::new(client)),
                tools,
                stopped: Arc::default(),
            },
        );
        Ok(())
    }

    /// Stop a server, killing its child process.
    pub fn stop(&self, id: &str) {
        let mut inner = self.inner.lock().expect("registry mutex poisoned");
        // Dropping the last hold on the client triggers
        // `StdioClient::drop`, which kills the child. A call still waiting
        // on it holds it too, so it is told to stop first.
        if let Some(server) = inner.running.remove(id) {
            server.stopped.store(true, Ordering::SeqCst);
        }
    }

    /// End every tool call waiting for an answer, and any started before
    /// [`Self::allow_calls`]: the chat's Stop (#1461). A call ends within
    /// a tenth of a second and tells its server it was cancelled.
    pub fn stop_calls(&self) {
        self.calls_stopped.store(true, Ordering::SeqCst);
    }

    /// Let tool calls run again, at the start of a turn, after a
    /// [`Self::stop_calls`] for the turn before.
    pub fn allow_calls(&self) {
        self.calls_stopped.store(false, Ordering::SeqCst);
    }

    /// Restart = stop + start.
    pub fn restart(
        &self,
        id: &str,
        cfg: &McpServerConfig,
        resolve_secret: impl FnMut(&str) -> Option<String>,
    ) -> Result<(), String> {
        self.stop(id);
        match self.start(id, cfg, resolve_secret) {
            Ok(()) => Ok(()),
            Err(e) => {
                let mut inner = self.inner.lock().expect("registry mutex poisoned");
                inner.errors.insert(id.to_string(), e.clone());
                Err(e)
            }
        }
    }

    /// Mark `id` as not started, for a reason found before trying: stop it
    /// if it is running and keep `reason` for the Settings list to show as
    /// its `Error` badge, the same state a failed [`Self::restart`] leaves.
    pub fn record_failure(&self, id: &str, reason: &str) {
        self.stop(id);
        let mut inner = self.inner.lock().expect("registry mutex poisoned");
        inner.errors.insert(id.to_string(), reason.to_string());
    }

    /// Invoke `tool_name` on the named server. The call is synchronous
    /// and waits up to two minutes for the answer (#1461), less if
    /// [`Self::stop_calls`] or [`Self::stop`] ends it. Returns the
    /// raw JSON-RPC `result` shape from the server — typically
    /// `{ "content": [...], "isError": false }` per the MCP spec.
    ///
    /// `Err` covers: server not running, tool not advertised by that
    /// server, transport / protocol failures. The agent loop maps any
    /// `Err` here onto a `ToolResult::Error` so the model can recover.
    pub fn call_remote_tool(
        &self,
        server_id: &str,
        tool_name: &str,
        args: Value,
    ) -> std::result::Result<Value, String> {
        let (client, server_stopped) = {
            let inner = self.inner.lock().expect("registry mutex poisoned");
            let server = inner
                .running
                .get(server_id)
                .ok_or_else(|| format!("mcp server `{server_id}` is not running"))?;
            if !server.tools.iter().any(|t| t.name == tool_name) {
                return Err(format!(
                    "tool `{tool_name}` is not advertised by `{server_id}`"
                ));
            }
            (Arc::clone(&server.client), Arc::clone(&server.stopped))
        };
        let stopped =
            || self.calls_stopped.load(Ordering::SeqCst) || server_stopped.load(Ordering::SeqCst);
        // A second call to the same server waits here for the first, as
        // it did under the registry's lock, and can be stopped meanwhile
        // only once it has the client; the first ends within its own
        // budget or at the same Stop.
        let mut client = client.lock().expect("mcp client mutex poisoned");
        if stopped() {
            return Err(format!("tools/call {}", crate::transport::STOPPED));
        }
        client
            .call_tool_until(tool_name, args, &stopped)
            .map_err(|e| e.to_string())
    }

    /// Snapshot the union of every running server's tools, namespaced
    /// for safe exposure to the model. Empty when no servers are
    /// running.
    pub fn remote_tools(&self) -> Vec<RemoteToolDescriptor> {
        let inner = self.inner.lock().expect("registry mutex poisoned");
        let mut out = Vec::new();
        for (id, server) in &inner.running {
            for t in &server.tools {
                let wire_name = namespaced_wire_name(id, &t.name);
                out.push(RemoteToolDescriptor {
                    wire_name,
                    display_name: format!("{id}::{}", t.name),
                    server: id.clone(),
                    tool: t.name.clone(),
                    description: t.description.clone(),
                    schema: t.schema.clone(),
                });
            }
        }
        out.sort_by(|a, b| a.display_name.cmp(&b.display_name));
        out
    }
}

/// Mangle `<server>::<tool>` into an Anthropic-compatible wire name
/// (`^[a-zA-Z0-9_-]{1,64}$`). When the natural `<server>__<tool>`
/// form fits, return it verbatim. Otherwise truncate and append an
/// 8-hex blake3 suffix so two long names that share a prefix don't
/// collide.
pub fn namespaced_wire_name(server: &str, tool: &str) -> String {
    fn sanitise(s: &str) -> String {
        s.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    }
    let sserver = sanitise(server);
    let stool = sanitise(tool);
    let natural = format!("{sserver}__{stool}");
    if natural.len() <= 64 {
        return natural;
    }
    // 64 = prefix + "_" + 8 hex chars  →  prefix = 55. Split between
    // server and tool so neither side disappears entirely; leave at
    // least 8 chars to the tool name.
    let suffix = {
        let mut hasher = blake3::Hasher::new();
        hasher.update(server.as_bytes());
        hasher.update(b"::");
        hasher.update(tool.as_bytes());
        let hex = hasher.finalize().to_hex();
        hex.as_str()[..8].to_string()
    };
    let budget = 64 - 1 - suffix.len(); // 55
    let tool_keep = stool.len().min(budget.saturating_sub(2)); // leave >= 2 chars for server
    let server_keep = budget.saturating_sub(tool_keep + 2);
    let trimmed_server: String = sserver.chars().take(server_keep).collect();
    let trimmed_tool: String = stool.chars().take(tool_keep).collect();
    format!("{trimmed_server}__{trimmed_tool}_{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn namespaced_short_name_round_trip() {
        assert_eq!(
            namespaced_wire_name("github", "create_issue"),
            "github__create_issue"
        );
    }

    #[test]
    fn namespaced_sanitises_unsafe_chars() {
        let out = namespaced_wire_name("@scope/pkg", "do.it");
        assert!(out
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        // The natural form `_scope_pkg__do_it` is well within 64.
        assert!(out.contains("__"));
    }

    #[test]
    fn namespaced_truncates_with_hash_when_too_long() {
        let server = "a".repeat(60);
        let tool = "b".repeat(60);
        let out = namespaced_wire_name(&server, &tool);
        assert!(out.len() <= 64, "got {} chars: {}", out.len(), out);
        assert!(out.contains("__"));
        assert!(out.split('_').next_back().unwrap().len() == 8);
    }

    #[test]
    fn namespaced_collisions_are_unlikely() {
        // Two long server names with the same prefix must differ in
        // the wire name thanks to the blake3 suffix.
        let big = "a".repeat(60);
        let a = namespaced_wire_name(&format!("{big}1"), "tool");
        let b = namespaced_wire_name(&format!("{big}2"), "tool");
        assert_ne!(a, b);
    }

    /// A server that was not started for a reason found beforehand shows
    /// what a failed start shows: the `Error` badge, with the reason.
    #[test]
    fn a_recorded_failure_shows_as_an_error_with_its_reason() {
        let registry = McpRegistry::new();
        let cfg = McpServerConfig::Stdio {
            command: "npx".into(),
            args: vec![],
            env: HashMap::default(),
            enabled: true,
        };
        assert_eq!(
            registry.summary("github", &cfg).status,
            McpServerStatus::Stopped
        );

        registry.record_failure("github", "keychain is locked");

        let summary = registry.summary("github", &cfg);
        assert_eq!(summary.status, McpServerStatus::Error);
        assert_eq!(summary.last_error.as_deref(), Some("keychain is locked"));
        assert_eq!(summary.tools_count, 0);
        assert_eq!(
            registry.summary("other", &cfg).status,
            McpServerStatus::Stopped,
            "only that server"
        );
    }

    /// #1222: a URL saved with spaces around it (before the save trimmed
    /// it, or by hand) is still tried as the URL, not refused for not
    /// starting with http://.
    #[test]
    fn a_url_with_spaces_around_it_is_tried_as_the_url() {
        let registry = McpRegistry::new();
        let cfg = McpServerConfig::Sse {
            url: " http://127.0.0.1:9/mcp ".into(),
            headers: HashMap::default(),
            enabled: true,
        };
        let err = registry.start("remote", &cfg, |_| None).unwrap_err();
        assert!(!err.contains("must start with"), "{err}");
    }

    /// #1222: a stdio command saved with spaces around it is launched by
    /// its trimmed name. The program does not exist, so the start fails,
    /// but the failure names the trimmed command, not " name ".
    #[test]
    fn a_stdio_command_with_spaces_around_it_is_launched_trimmed() {
        let registry = McpRegistry::new();
        let cfg = McpServerConfig::Stdio {
            command: "  no-such-mcp-server-1222 ".into(),
            args: vec![],
            env: HashMap::default(),
            enabled: true,
        };
        let err = registry.start("local", &cfg, |_| None).unwrap_err();
        assert!(
            err.contains("io error on no-such-mcp-server-1222:"),
            "{err}"
        );
    }

    /// #1320: a program path pasted with quote marks around it, as
    /// Windows' "Copy as path" makes it, starts the program at that path,
    /// spaces in the folder name included. The program here is this test
    /// binary, placed in "my tools"; it is not an MCP server, so the
    /// handshake fails, but only after the program was found and launched.
    /// CI runs this on Linux, macOS and Windows.
    #[test]
    fn a_quoted_program_path_with_spaces_is_launched_without_the_quotes() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("my tools");
        std::fs::create_dir(&folder).unwrap();
        let exe = std::env::current_exe().unwrap();
        let copy = folder.join(exe.file_name().unwrap());
        // A link on Unix: a copy still open for writing when a parallel
        // test forks could fail to start with "Text file busy". Windows has
        // no such race, and its links need extra rights, so it copies.
        #[cfg(unix)]
        std::os::unix::fs::symlink(&exe, &copy).unwrap();
        #[cfg(not(unix))]
        std::fs::copy(&exe, &copy).unwrap();
        let path = copy.to_str().unwrap();
        let registry = McpRegistry::new();
        // The failed handshake kills the launched copy, sometimes while a
        // coverage build of it is still writing its profile at exit. Point
        // that profile into the temporary folder, so a cut-off one never
        // reaches the coverage report (#1417).
        let profile = dir.path().join("child-%p.profraw");
        let env = HashMap::from([(
            "LLVM_PROFILE_FILE".to_owned(),
            profile.to_str().unwrap().to_owned(),
        )]);
        for quoted in [format!("\"{path}\""), format!(" '{path}' ")] {
            let cfg = McpServerConfig::Stdio {
                command: quoted.clone(),
                // Lists this binary's tests and exits: launched, not an MCP server.
                args: vec!["--list".into()],
                env: env.clone(),
                enabled: true,
            };
            let err = registry.start("local", &cfg, |_| None).unwrap_err();
            // A failed launch is the only "io error on"; once the program
            // runs, its non-MCP output fails the handshake as invalid config.
            assert!(!err.contains("io error on"), "{quoted}: {err}");
            assert!(err.starts_with("invalid server config:"), "{quoted}: {err}");
        }
    }
}
