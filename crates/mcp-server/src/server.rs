//! The MCP handler: the registry's tools for one project, over any rmcp
//! transport.
//!
//! The handler is written by hand because the list comes from the registry
//! and the tier, not from `#[tool]` items known at compile time (ADR 0010,
//! "The SDK"). Every call goes through `tools::Shared::dispatch`, so the
//! dispatcher's admission rules, the `allowed` set and the off-lock rules
//! hold as they do in the window; the server adds no lock of its own.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rmcp::{
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
        ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
        ToolAnnotations,
    },
    service::{RequestContext, RoleServer},
    ErrorData, ServerHandler,
};
use serde_json::Value;
use tools::{DispatchError, Shared, ToolDispatcher, ToolResult};

use crate::paths::Roots;
use crate::tier::Mode;

/// What the host is told about the server, once.
const INSTRUCTIONS: &str = "Read-only access to one edytlab project: its tracks, buses and \
markers, measurements and previews of the head. Nothing here changes the project.";

/// A server for one project in one mode. Cheap to clone; the tool list is
/// fixed for the life of the process, which the protocol requires ("MUST NOT
/// vary per-connection").
#[derive(Clone)]
pub struct EdytlabServer {
    inner: Arc<Inner>,
}

struct Inner {
    mode: Mode,
    roots: Roots,
    dispatcher: Mutex<ToolDispatcher>,
    allowed: HashSet<String>,
    listed: Vec<Tool>,
}

impl EdytlabServer {
    /// Build a server for the project at `project`. The folder must exist; it
    /// is not opened here (each call opens it, see [`Self::dispatch_blocking`]).
    pub fn new(mode: Mode, project: PathBuf, import_dirs: &[PathBuf]) -> Result<Self, String> {
        let roots = Roots::new(&project, import_dirs)?;
        let dispatcher = ToolDispatcher::default_dispatcher();
        let allowed: HashSet<String> = mode.tools().iter().map(|s| (*s).to_string()).collect();
        let listed = list(&dispatcher, mode)?;
        Ok(Self {
            inner: Arc::new(Inner {
                mode,
                roots,
                dispatcher: Mutex::new(dispatcher),
                allowed,
                listed,
            }),
        })
    }

    /// The mode this server was launched in.
    pub fn mode(&self) -> Mode {
        self.inner.mode
    }

    /// The tools served, in the order they are listed (alphabetical).
    pub fn tools(&self) -> &[Tool] {
        &self.inner.listed
    }

    /// Run one call on the calling thread: resolve its paths, open the
    /// project read-only, and dispatch. The open is per call, so the call
    /// sees the head the window last saved; a `Store` is a path and a head,
    /// so this is cheap (ADR 0010, section 2).
    pub fn dispatch_blocking(&self, name: &str, mut args: Value) -> Result<ToolResult, ErrorData> {
        let inner = &self.inner;
        if !inner.allowed.contains(name) {
            return Err(ErrorData::invalid_params(
                format!("unknown tool: {name}"),
                None,
            ));
        }
        if let Err(reason) = inner.roots.resolve_args(name, &mut args) {
            return Ok(ToolResult::Error(reason));
        }
        let store = match session::Store::open_read_only(inner.roots.project()) {
            Ok(store) => Mutex::new(store),
            Err(e) => {
                return Ok(ToolResult::Error(format!(
                    "the project could not be opened: {e}"
                )))
            }
        };
        let engine = Mutex::new(audio_engine::Engine::new());
        let clipboard = Mutex::new(None);
        let dispatched = Shared {
            dispatcher: &inner.dispatcher,
            store: &store,
            engine: &engine,
            clipboard: &clipboard,
        }
        .dispatch(name, args, "", Some(&inner.allowed));
        match dispatched.result {
            Ok(result) => Ok(result),
            Err(DispatchError::Unknown(_) | DispatchError::NotPermitted(_)) => Err(
                ErrorData::invalid_params(format!("unknown tool: {name}"), None),
            ),
            Err(DispatchError::SchemaValidation(why)) => Err(ErrorData::invalid_params(why, None)),
            Err(e @ DispatchError::MalformedToolSchema { .. }) => {
                Err(ErrorData::internal_error(e.to_string(), None))
            }
        }
    }
}

/// The registry's tools in `mode`, as MCP tools. A tier name the registry
/// does not hold is an error: the lists are pinned and a rename must reach
/// both.
fn list(dispatcher: &ToolDispatcher, mode: Mode) -> Result<Vec<Tool>, String> {
    let mut names: Vec<&str> = mode.tools().to_vec();
    names.sort_unstable();
    names
        .into_iter()
        .map(|name| {
            let tool = dispatcher.get(name).ok_or_else(|| {
                format!("the {mode} tier names `{name}`, which is not registered")
            })?;
            let schema = tool.schema();
            let description = schema
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let input = schema
                .get("input_schema")
                .and_then(Value::as_object)
                .cloned()
                .ok_or_else(|| format!("`{name}` has no input_schema object"))?;
            // From `mutates()`, never from the tier, so a host can show it.
            // Hosts treat annotations as untrusted and so does the server:
            // nothing here relies on them (ADR 0010, section 1).
            let annotations = ToolAnnotations::new().read_only(!tool.mutates());
            Ok(Tool::new(name.to_string(), description, Arc::new(input)).annotate(annotations))
        })
        .collect()
}

impl ServerHandler for EdytlabServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("edytlab", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult {
            tools: self.inner.listed.clone(),
            ..Default::default()
        })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let name = request.name.to_string();
        let args = Value::Object(request.arguments.unwrap_or_default());
        let server = self.clone();
        // Dispatch is synchronous and may wait on a lock for seconds, as a
        // Tauri command does: it runs on the blocking pool.
        let result = tokio::task::spawn_blocking(move || server.dispatch_blocking(&name, args))
            .await
            .map_err(|e| ErrorData::internal_error(format!("the tool panicked: {e}"), None))??;
        Ok(match result {
            ToolResult::Ok(value) => {
                let text = match &value {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                CallToolResult::success(vec![ContentBlock::text(text)])
            }
            // A failed call is a result the model reads and corrects, not a
            // protocol error.
            ToolResult::Error(message) => CallToolResult::error(vec![ContentBlock::text(message)]),
        }
        .into())
    }
}
