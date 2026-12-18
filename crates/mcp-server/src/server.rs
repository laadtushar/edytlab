//! The MCP handler: the registry's tools for one project, over any rmcp
//! transport.
//!
//! The handler is written by hand because the list comes from the registry
//! and the tier, not from `#[tool]` items known at compile time (ADR 0010,
//! "The SDK"). Every call goes through `tools::Shared::dispatch`, so the
//! dispatcher's admission rules, the `allowed` set and the off-lock rules
//! hold as they do in the window; the server adds no lock of its own. (The
//! cross-process lock on the project folder is `session`'s: `edit` mode takes
//! it by opening the store shared, once, and holds it until the process
//! ends.)

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rmcp::{
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock,
        GetPromptRequestParams, GetPromptResponse, GetPromptResult, Implementation,
        ListPromptsResult, ListResourcesResult, ListToolsResult, PaginatedRequestParams,
        ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult, ServerCapabilities,
        ServerConfig, Tool, ToolAnnotations,
    },
    service::{RequestContext, RoleServer},
    ErrorData, ServerHandler,
};
use serde_json::Value;
use tools::{DispatchError, Shared, ToolDispatcher, ToolResult};

use crate::paths::Roots;
use crate::progress;
use crate::tier::{Mode, FULL};
use crate::{prompts, resources};

/// What the host is told about the server, once, per mode.
const READ_INSTRUCTIONS: &str = "Read-only access to one edytlab project: its tracks, buses and \
markers, measurements and previews of the head. Nothing here changes the project.";
const EDIT_INSTRUCTIONS: &str = "Edit one edytlab project. Every edit appends a session node, \
so it can be undone in the edytlab window after the project is reopened there. The window and \
this server cannot have the project open at once. The clipboard (copy_region, paste_region) \
lives as long as this server process and is lost when it exits.";
const FULL_INSTRUCTIONS: &str = "Edit one edytlab project, including exports. Every edit \
appends a session node, so it can be undone in the edytlab window after the project is reopened \
there. Files the tools write (render_final, export_*) go only under the project's exports/ \
folder or a folder the server was started with --export-dir; any other destination is refused. \
revert_to moves the head and compact_session removes unreachable history. The window and this \
server cannot have the project open at once. The clipboard (copy_region, paste_region) lives \
as long as this server process and is lost when it exits. A long tool reports progress when the \
call carries a progressToken, and stops at its next checkpoint on notifications/cancelled.";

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
    /// `edit`: the project's shared store, opened (and so locked against
    /// other processes) when the server was built. `read` opens per call.
    live: Option<session::LiveStore>,
    /// Lives as long as the process (ADR 0010, "Dispatch").
    clipboard: Mutex<Option<tools::Clipboard>>,
    dispatcher: Mutex<ToolDispatcher>,
    allowed: HashSet<String>,
    listed: Vec<Tool>,
    /// Where the prompts come from (`~/.edytlab/skills/`); `None` when the
    /// home folder cannot be found.
    skills_dir: Option<PathBuf>,
}

impl EdytlabServer {
    /// Build a server for the project at `project`. The folder must exist.
    /// `read` does not open it here (each call opens it read-only, see
    /// [`Self::dispatch_blocking`]); `edit` opens it shared now, which takes
    /// the folder's cross-process lock and is refused with the holder's name
    /// when the window or another server has the project.
    pub fn new(
        mode: Mode,
        project: PathBuf,
        import_dirs: &[PathBuf],
        export_dirs: &[PathBuf],
    ) -> Result<Self, String> {
        Self::with_dispatcher(
            mode,
            project,
            import_dirs,
            export_dirs,
            ToolDispatcher::default_dispatcher(),
            &[],
        )
    }

    /// [`Self::new`] over a given registry, serving `extra` besides the
    /// tier's tools. A seam for tests, which add a tool that runs long enough
    /// to be cancelled; the binary never calls it.
    #[doc(hidden)]
    pub fn with_dispatcher(
        mode: Mode,
        project: PathBuf,
        import_dirs: &[PathBuf],
        export_dirs: &[PathBuf],
        dispatcher: ToolDispatcher,
        extra: &[&str],
    ) -> Result<Self, String> {
        Self::build(
            mode,
            project,
            import_dirs,
            export_dirs,
            dispatcher,
            extra,
            prompts::default_dir(),
        )
    }

    /// [`Self::new`] serving the prompts from `skills_dir` instead of
    /// `~/.edytlab/skills/`. A seam for tests (the binary has no flag for
    /// it: the folder is the window's).
    #[doc(hidden)]
    pub fn with_skills_dir(
        mode: Mode,
        project: PathBuf,
        import_dirs: &[PathBuf],
        export_dirs: &[PathBuf],
        skills_dir: PathBuf,
    ) -> Result<Self, String> {
        Self::build(
            mode,
            project,
            import_dirs,
            export_dirs,
            ToolDispatcher::default_dispatcher(),
            &[],
            Some(skills_dir),
        )
    }

    fn build(
        mode: Mode,
        project: PathBuf,
        import_dirs: &[PathBuf],
        export_dirs: &[PathBuf],
        dispatcher: ToolDispatcher,
        extra: &[&str],
        skills_dir: Option<PathBuf>,
    ) -> Result<Self, String> {
        let roots = Roots::new(&project, import_dirs, export_dirs)?;
        let live =
            if mode.writes() {
                Some(session::Store::open_shared_strict(roots.project()).map_err(|e| {
                format!("the project could not be opened for editing: {e}. Nothing was changed.")
            })?)
            } else {
                None
            };
        let mut names = mode.tools();
        names.extend(extra.iter().copied());
        let allowed: HashSet<String> = names.iter().map(|s| (*s).to_string()).collect();
        let listed = list(&dispatcher, names, mode)?;
        // Long tools report through one process-wide sink; see `progress`.
        progress::install();
        Ok(Self {
            inner: Arc::new(Inner {
                mode,
                roots,
                live,
                clipboard: Mutex::new(None),
                dispatcher: Mutex::new(dispatcher),
                allowed,
                listed,
                skills_dir,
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

    /// Run `f` on the project's store: the shared one in `edit` and `full`,
    /// one opened read-only for the call in `read` (as a tool call does).
    fn with_store<T>(&self, f: impl FnOnce(&session::Store) -> T) -> Result<T, String> {
        match &self.inner.live {
            Some(live) => {
                let store = live.lock().map_err(|_| "the project's store is poisoned")?;
                Ok(f(&store))
            }
            None => {
                let store = session::Store::open_read_only(self.inner.roots.project())
                    .map_err(|e| format!("the project could not be opened: {e}"))?;
                Ok(f(&store))
            }
        }
    }

    /// Run one call on the calling thread: resolve its paths and dispatch.
    /// `read` opens the project read-only per call, so the call sees the head
    /// the window last saved (a `Store` is a path and a head, so this is
    /// cheap, ADR 0010, section 2); `edit` dispatches against the one shared
    /// store it holds.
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
        let read_only;
        let (store, clipboard_local);
        let (store, clipboard): (&Mutex<session::Store>, &Mutex<Option<tools::Clipboard>>) =
            match &inner.live {
                Some(live) => (live, &inner.clipboard),
                None => {
                    read_only = match session::Store::open_read_only(inner.roots.project()) {
                        Ok(store) => Mutex::new(store),
                        Err(e) => {
                            return Ok(ToolResult::Error(format!(
                                "the project could not be opened: {e}"
                            )))
                        }
                    };
                    store = &read_only;
                    clipboard_local = Mutex::new(None);
                    (store, &clipboard_local)
                }
            };
        let engine = Mutex::new(audio_engine::Engine::new());
        let dispatched = Shared {
            dispatcher: &inner.dispatcher,
            store,
            engine: &engine,
            clipboard,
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

/// The registry's tools in `names`, as MCP tools. A tier name the registry
/// does not hold is an error: the lists are pinned and a rename must reach
/// both.
fn list(
    dispatcher: &ToolDispatcher,
    mut names: Vec<&str>,
    mode: Mode,
) -> Result<Vec<Tool>, String> {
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
            // `readOnlyHint` from `mutates()`, never from the tier;
            // `destructiveHint` for what only `full` serves (exports a file
            // the caller names, history moves). A host can show them. Hosts
            // treat annotations as untrusted and so does the server: nothing
            // here relies on them (ADR 0010, section 1).
            let annotations = if tool.mutates() {
                ToolAnnotations::new()
                    .read_only(false)
                    .destructive(FULL.contains(&name))
            } else {
                ToolAnnotations::new().read_only(true)
            };
            Ok(Tool::new(name.to_string(), description, Arc::new(input)).annotate(annotations))
        })
        .collect()
}

impl ServerHandler for EdytlabServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .enable_prompts()
                .build(),
        )
        .with_server_info(Implementation::new("edytlab", env!("CARGO_PKG_VERSION")))
        .with_instructions(match self.inner.mode {
            Mode::Read => READ_INSTRUCTIONS,
            Mode::Edit => EDIT_INSTRUCTIONS,
            Mode::Full => FULL_INSTRUCTIONS,
        })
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

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        Ok(ListResourcesResult {
            resources: resources::list(),
            ..Default::default()
        })
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        let uri = request.uri;
        let server = self.clone();
        let read = tokio::task::spawn_blocking({
            let uri = uri.clone();
            move || server.with_store(|store| resources::read(store, &uri))
        })
        .await
        .map_err(|e| ErrorData::internal_error(format!("the read panicked: {e}"), None))?
        .map_err(|e| ErrorData::internal_error(e, None))?;
        match read {
            None => Err(ErrorData::resource_not_found(
                format!("unknown resource: {uri}"),
                None,
            )),
            Some(Err(why)) => Err(ErrorData::internal_error(why, None)),
            Some(Ok(contents)) => Ok(ReadResourceResult::new(vec![contents]).into()),
        }
    }

    async fn list_prompts(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListPromptsResult, ErrorData> {
        let dir = self.inner.skills_dir.clone();
        let prompts = tokio::task::spawn_blocking(move || prompts::list(dir.as_deref()))
            .await
            .map_err(|e| ErrorData::internal_error(format!("the listing panicked: {e}"), None))?;
        Ok(ListPromptsResult {
            prompts,
            ..Default::default()
        })
    }

    async fn get_prompt(
        &self,
        request: GetPromptRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<GetPromptResponse, ErrorData> {
        let dir = self.inner.skills_dir.clone();
        let name = request.name;
        let found = tokio::task::spawn_blocking({
            let name = name.clone();
            move || prompts::get(dir.as_deref(), &name)
        })
        .await
        .map_err(|e| ErrorData::internal_error(format!("the read panicked: {e}"), None))?;
        match found {
            None => Err(ErrorData::invalid_params(
                format!("unknown prompt: {name}"),
                None,
            )),
            Some((description, message)) => Ok(GetPromptResult::new(vec![message])
                .with_description(description)
                .into()),
        }
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let name = request.name.to_string();
        let args = Value::Object(request.arguments.unwrap_or_default());
        let server = self.clone();
        // Progress goes only to a client that asked for it with a token.
        let token = context.meta.get_progress_token();
        let mut subscription = token.is_some().then(progress::subscribe);
        let mut last_progress = 0.0;
        // Dispatch is synchronous and may wait on a lock for seconds, as a
        // Tauri command does: it runs on the blocking pool.
        let mut task = tokio::task::spawn_blocking(move || server.dispatch_blocking(&name, args));
        let mut cancel_sent = false;
        let joined = loop {
            tokio::select! {
                joined = &mut task => break joined,
                // `notifications/cancelled` for this request: rmcp cancels
                // its token. The cancel switch is process-wide (ADR 0010,
                // "Dispatch"), set only while this call is still running; the
                // tool stops at its next checkpoint, appends no node, and the
                // call still answers (the client has stopped listening).
                _ = context.ct.cancelled(), if !cancel_sent => {
                    cancel_sent = true;
                    tools::progress::request_cancel();
                }
                Some(event) = recv(&mut subscription) => {
                    if let Some(token) = &token {
                        let param = progress::notification(token, &mut last_progress, &event);
                        let _ = context.peer.notify_progress(param).await;
                    }
                }
            }
        };
        // What was reported before the tool returned still goes out first.
        if let (Some(sub), Some(token)) = (subscription.as_mut(), &token) {
            while let Ok(event) = sub.events.try_recv() {
                let param = progress::notification(token, &mut last_progress, &event);
                let _ = context.peer.notify_progress(param).await;
            }
        }
        drop(subscription);
        let result = joined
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

/// The next progress event of a call, or never when it asked for none.
async fn recv(subscription: &mut Option<progress::Subscription>) -> Option<Value> {
    match subscription {
        Some(sub) => sub.events.recv().await,
        None => std::future::pending().await,
    }
}
