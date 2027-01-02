//! Stdio JSON-RPC client for MCP servers.
//!
//! Spawns the child process, performs the `initialize` handshake,
//! discovers tools via `tools/list`, and serves `tools/call` for the
//! lifetime of the connection.
//!
//! Reads are deadline-bounded. `BufRead::read_line` blocks with no
//! timeout, and callers hold the registry mutex across a request, so
//! an inline read would let one unresponsive server wedge the
//! dispatcher and the agent loop with it. stdout and stderr are each
//! drained by a thread instead; requests wait on a channel.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
#[cfg(any(windows, test))]
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::config::{McpError, Result, SecretRef};

/// How long a request to a running server waits for its matching
/// response before giving up. The MCP spec has no mandated value; 10 s
/// is short enough that a wedged server doesn't look like a hang to the
/// user. A tool call has its own, longer budget: [`TOOL_CALL_TIMEOUT`].
pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// How long a `tools/call` waits for its answer (#1461).
///
/// Separate from [`REQUEST_TIMEOUT`] because a tool does real work (a
/// search, a build, a query) where `tools/list` only describes itself, and
/// ordinary tools took longer than 10 s. Two minutes was the owner's choice
/// (#1461). A wait this long is bearable only because it can be ended: the
/// caller's `stopped` check is read every [`STOP_POLL`], so the chat's Stop,
/// or stopping the server in Settings, ends it early.
pub(crate) const TOOL_CALL_TIMEOUT: Duration = Duration::from_secs(120);

/// How often a wait for an answer checks whether it was stopped.
pub(crate) const STOP_POLL: Duration = Duration::from_millis(100);

/// Why a call ended early when its `stopped` check said so.
pub(crate) const STOPPED: &str = "stopped before the server answered";

/// How long the `initialize` handshake may take, counted from the moment
/// the request is written — which for a stdio server is right after the
/// process was spawned, so this budget includes the server starting up.
///
/// Separate from [`REQUEST_TIMEOUT`] because a server's first answer
/// carries its whole cold start, and that is a different quantity from
/// how long a running server takes to answer. `npx -y pkg` and `uvx pkg`
/// download and install the package on first use; a Windows runner under
/// load took more than 10 s just to start Git-Bash's `sh` (#340). Holding
/// the handshake to the request budget failed working servers on the
/// first start and on nothing else.
///
/// Waiting longer costs nothing elsewhere: `McpRegistry::start` handshakes
/// before it takes the registry lock, so a slow start holds up only the
/// server being started.
pub(crate) const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(60);

/// Number of trailing stderr lines retained per server for diagnostics.
const STDERR_TAIL_LINES: usize = 20;

/// How long an error path waits for the stderr drain thread to catch
/// up before giving up on including a diagnosis.
const STDERR_GRACE: Duration = Duration::from_millis(250);

/// The batch script a bare command name means on Windows, where `npx` is
/// `npx.cmd`. `Command::new` looks for `name.exe` only, and runs a `.cmd`
/// or `.bat` given its full path (through `cmd.exe`, escaping the
/// arguments). `None` leaves the name to `Command::new`: it has a folder
/// or an extension, some folder of `dirs` holds `name.exe`, or there is no
/// script either.
#[cfg(any(windows, test))]
fn batch_script(command: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    if command.is_empty() || command.contains(['/', '\\', ':', '.']) {
        return None;
    }
    let find = |extension: &str| {
        dirs.iter()
            // A relative entry would depend on the working directory.
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(format!("{command}.{extension}")))
            .find(|path| path.is_file())
    };
    if find("exe").is_some() {
        return None;
    }
    dirs.iter()
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| ["bat", "cmd"].map(|ext| dir.join(format!("{command}.{ext}"))))
        .find(|path| path.is_file())
}

/// A single tool advertised by an MCP server. The `schema` is the
/// raw `input_schema` JSON from the MCP `tools/list` response.
#[derive(Debug, Clone)]
pub struct ToolDescriptor {
    pub name: String,
    pub description: String,
    pub schema: Value,
}

/// A live stdio client. Owns the child process; dropping kills it.
///
/// stdout and stderr are each drained by a dedicated thread.
/// `BufRead::read_line` has no timeout of its own, so reading inline
/// would let a server that accepts a request and never answers block
/// the caller forever — and because callers hold the registry (and
/// transitively the dispatcher) mutex across a request, that single
/// hung server would wedge the whole app. Moving reads onto a thread
/// lets [`StdioClient::read_frame_until`] honour a real deadline.
pub struct StdioClient {
    child: Child,
    stdin: ChildStdin,
    /// Lines from the child's stdout, newest last. Disconnects when the
    /// child closes stdout or the reader thread hits an IO error.
    stdout_rx: Receiver<String>,
    /// Ring buffer of the child's most recent stderr lines. MCP servers
    /// report missing env vars, auth failures, and crash traces there,
    /// so it is folded into error messages rather than discarded.
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    /// Disconnects when the stderr drain thread reaches EOF — i.e. the
    /// child's stderr closed, so no further line can arrive. Used as a
    /// wait-for-event rather than sleeping a fixed period.
    stderr_done: Receiver<()>,
    next_id: u64,
    /// Budget for `initialize`; see [`HANDSHAKE_TIMEOUT`].
    handshake_timeout: Duration,
    /// Budget for every request after it but `tools/call`; see
    /// [`REQUEST_TIMEOUT`].
    request_timeout: Duration,
    /// Budget for `tools/call`; see [`TOOL_CALL_TIMEOUT`].
    tool_call_timeout: Duration,
}

#[derive(Debug, Deserialize)]
struct JsonRpcResponse {
    #[serde(default)]
    result: Option<Value>,
    #[serde(default)]
    error: Option<JsonRpcError>,
    #[serde(default)]
    // populated by serde for protocol completeness; not inspected after parsing
    // required by JSON-RPC spec; value is only needed for request correlation
    #[allow(dead_code)]
    id: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct JsonRpcError {
    // required by JSON-RPC spec; only `message` is surfaced to callers
    #[allow(dead_code)]
    code: i64,
    message: String,
}

impl StdioClient {
    /// Spawn the child process with the given command + args + env.
    /// Env values that match the `<keychain:slot>` shape are resolved
    /// via the caller-supplied `resolve_secret` closure; an
    /// unresolved placeholder errors out before the child is
    /// spawned, so the user gets a precise failure rather than a
    /// silently-broken server.
    pub fn spawn(
        command: &str,
        args: &[String],
        env: &HashMap<String, String>,
        mut resolve_secret: impl FnMut(&str) -> Option<String>,
    ) -> Result<Self> {
        #[cfg(windows)]
        let mut cmd = {
            let child_path = env
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
                .map(|(_, v)| v.as_str());
            let parent_path = std::env::var_os("PATH");
            let dirs: Vec<PathBuf> = child_path
                .map(std::ffi::OsStr::new)
                .into_iter()
                .chain(parent_path.as_deref())
                .flat_map(std::env::split_paths)
                .collect();
            match batch_script(command, &dirs) {
                Some(script) => Command::new(script),
                None => Command::new(command),
            }
        };
        #[cfg(not(windows))]
        let mut cmd = Command::new(command);
        cmd.args(args);
        for (k, v) in env {
            let resolved = match SecretRef::parse(v) {
                Some(SecretRef(slot)) => match resolve_secret(slot) {
                    Some(val) => val,
                    None => {
                        return Err(McpError::InvalidConfig(format!(
                            "env `{k}` references missing keychain slot `{slot}`"
                        )));
                    }
                },
                None => v.clone(),
            };
            cmd.env(k, resolved);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|source| McpError::Io {
            path: command.into(),
            source,
        })?;
        let stdin = child.stdin.take().ok_or_else(|| {
            McpError::InvalidConfig("child stdin not captured (spawn race)".into())
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            McpError::InvalidConfig("child stdout not captured (spawn race)".into())
        })?;
        let stderr = child.stderr.take().ok_or_else(|| {
            McpError::InvalidConfig("child stderr not captured (spawn race)".into())
        })?;

        // Drain stdout on a thread so reads can be deadline-bounded.
        // Both threads exit on EOF, which `Drop` guarantees by killing
        // the child.
        let (tx, stdout_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                // Bytes, not `read_line`: a banner in another encoding
                // must not end the reading.
                let mut bytes = Vec::new();
                match reader.read_until(b'\n', &mut bytes) {
                    Ok(0) => break,
                    Ok(_) => {
                        let line = String::from_utf8_lossy(&bytes).into_owned();
                        // Receiver dropped: the client is gone, stop reading.
                        if tx.send(line).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "mcp: stdout read failed");
                        break;
                    }
                }
            }
        });

        let stderr_tail = Arc::new(Mutex::new(VecDeque::with_capacity(STDERR_TAIL_LINES)));
        let (stderr_done_tx, stderr_done) = mpsc::channel::<()>();
        {
            let tail = Arc::clone(&stderr_tail);
            let server = command.to_string();
            std::thread::spawn(move || {
                // Owned solely so that finishing this thread disconnects
                // the channel; nothing is ever sent on it.
                let _signal_on_drop = stderr_done_tx;
                for line in BufReader::new(stderr)
                    .lines()
                    .map_while(std::result::Result::ok)
                {
                    tracing::warn!(server = %server, line = %line, "mcp: server stderr");
                    // A poisoned tail is not worth panicking a drain
                    // thread over — diagnostics are best-effort.
                    if let Ok(mut t) = tail.lock() {
                        if t.len() == STDERR_TAIL_LINES {
                            t.pop_front();
                        }
                        t.push_back(line);
                    }
                }
            });
        }

        Ok(Self {
            child,
            stdin,
            stdout_rx,
            stderr_tail,
            stderr_done,
            next_id: 1,
            handshake_timeout: HANDSHAKE_TIMEOUT,
            request_timeout: REQUEST_TIMEOUT,
            tool_call_timeout: TOOL_CALL_TIMEOUT,
        })
    }

    /// Replace the handshake and per-request budgets.
    ///
    /// The defaults are what every server gets. This exists so a test can
    /// prove each budget bounds what it should, and which one applies,
    /// without waiting out the real values.
    pub fn with_timeouts(mut self, handshake: Duration, request: Duration) -> Self {
        self.handshake_timeout = handshake;
        self.request_timeout = request;
        self
    }

    /// Replace the `tools/call` budget, for the same reason as
    /// [`Self::with_timeouts`].
    pub fn with_tool_call_timeout(mut self, tool_call: Duration) -> Self {
        self.tool_call_timeout = tool_call;
        self
    }

    /// Trailing stderr rendered for inclusion in an error message, or
    /// `""` when the server has said nothing. Turns an opaque
    /// "server closed stdout" into something the user can act on.
    ///
    /// `grace` bounds how long to wait for the drain thread to catch
    /// up. A server that fails to start typically writes its diagnosis
    /// and exits immediately, and stdout EOF routinely beats the stderr
    /// drain — without a grace period the most useful message would be
    /// dropped exactly when it matters most. Callers pass
    /// [`Duration::ZERO`] when the server is known to still be alive.
    fn stderr_context(&self, grace: Duration) -> String {
        if let Some(rendered) = self.rendered_stderr_tail() {
            return rendered;
        }
        if !grace.is_zero() {
            // Wait for the drain thread to sign off rather than sleeping
            // a fixed period. When the server has died — precisely when
            // this diagnosis matters — EOF on its stderr is the exact
            // moment the last line becomes available. Polling a fixed
            // 250ms raced the scheduler instead, and lost under load.
            let _ = self.stderr_done.recv_timeout(grace);
            if let Some(rendered) = self.rendered_stderr_tail() {
                return rendered;
            }
        }
        String::new()
    }

    /// The buffered stderr lines as an error suffix, or `None` when
    /// nothing has been captured.
    fn rendered_stderr_tail(&self) -> Option<String> {
        let tail = self.stderr_tail.lock().ok()?;
        if tail.is_empty() {
            return None;
        }
        let joined = tail
            .iter()
            .map(|l| l.trim_end())
            .collect::<Vec<_>>()
            .join(" | ");
        Some(format!("; last stderr: {joined}"))
    }

    /// MCP handshake: send `initialize`, wait for response. Returns
    /// the server's `serverInfo.name` when present.
    pub fn initialize(&mut self) -> Result<Option<String>> {
        let budget = self.handshake_timeout;
        let resp = self.request(
            budget,
            &never_stopped,
            "initialize",
            json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "edytlab", "version": env!("CARGO_PKG_VERSION") }
            }),
        )?;
        let name = resp
            .get("serverInfo")
            .and_then(|s| s.get("name"))
            .and_then(|n| n.as_str())
            .map(str::to_string);
        // Per the MCP spec the client should follow up with
        // `notifications/initialized` to confirm the handshake.
        self.notify("notifications/initialized", json!({}))?;
        Ok(name)
    }

    /// Invoke a tool on the server (`tools/call`). Returns the raw
    /// `result` payload from the JSON-RPC response — typically the
    /// `content` array per the MCP spec, plus an optional
    /// `isError` flag. The caller is responsible for surfacing that
    /// shape to the agent as either a `ToolResult::Ok` or
    /// `ToolResult::Error`.
    pub fn call_tool(&mut self, name: &str, args: Value) -> Result<Value> {
        self.call_tool_until(name, args, &never_stopped)
    }

    /// [`Self::call_tool`] that gives up as soon as `stopped` says so,
    /// telling the server with `notifications/cancelled`, as the MCP spec
    /// asks of a client that stops waiting. A late answer to the
    /// cancelled call is skipped by the next request, which waits for its
    /// own id.
    pub fn call_tool_until(
        &mut self,
        name: &str,
        args: Value,
        stopped: &dyn Fn() -> bool,
    ) -> Result<Value> {
        let budget = self.tool_call_timeout;
        self.request(
            budget,
            stopped,
            "tools/call",
            json!({ "name": name, "arguments": args }),
        )
    }

    /// Call `tools/list`. Returns the parsed tool descriptors.
    pub fn list_tools(&mut self) -> Result<Vec<ToolDescriptor>> {
        let budget = self.request_timeout;
        let resp = self.request(budget, &never_stopped, "tools/list", json!({}))?;
        parse_tool_descriptors(&resp)
    }

    fn request(
        &mut self,
        budget: Duration,
        stopped: &dyn Fn() -> bool,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let frame = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        self.write_frame(&frame)?;

        // One deadline for the whole exchange, not per read: a server
        // that streams unrelated notifications must not extend the
        // budget indefinitely.
        let deadline = Instant::now() + budget;
        loop {
            let frame = match self.read_frame_until(deadline, budget, stopped) {
                Ok(Some(frame)) => frame,
                Ok(None) => {
                    self.cancel(id, STOPPED);
                    return Err(McpError::InvalidConfig(format!("{method} {STOPPED}")));
                }
                Err(e) => {
                    // The spec asks a sender that stops waiting to say so.
                    // Only for a tool call: `initialize` must not be
                    // cancelled, and `tools/list` does no work to stop.
                    if method == "tools/call" && Instant::now() >= deadline {
                        self.cancel(id, "timed out");
                    }
                    return Err(e);
                }
            };
            // Skip notifications, responses that don't match our id, and
            // the server's own requests: those have a `method`, and their
            // ids are numbered apart from ours, so one can equal ours.
            if frame.get("method").is_some() || frame.get("id").and_then(|v| v.as_u64()) != Some(id)
            {
                continue;
            }
            let resp: JsonRpcResponse = serde_json::from_value(frame)
                .map_err(|e| McpError::InvalidConfig(e.to_string()))?;
            if let Some(e) = resp.error {
                return Err(McpError::InvalidConfig(format!(
                    "{method} returned error: {}",
                    e.message
                )));
            }
            return Ok(resp.result.unwrap_or(Value::Null));
        }
    }

    /// Tell the server the request `id` is no longer waited for
    /// (`notifications/cancelled`). Best effort: a server that has died or
    /// stopped reading cannot be told, and the caller has stopped waiting
    /// either way.
    fn cancel(&mut self, id: u64, reason: &str) {
        let _ = self.notify(
            "notifications/cancelled",
            json!({ "requestId": id, "reason": reason }),
        );
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<()> {
        let frame = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        self.write_frame(&frame)
    }

    fn write_frame(&mut self, frame: &Value) -> Result<()> {
        let bytes =
            serde_json::to_vec(frame).map_err(|e| McpError::InvalidConfig(e.to_string()))?;
        let written = self
            .stdin
            .write_all(&bytes)
            .and_then(|_| self.stdin.write_all(b"\n"))
            .and_then(|_| self.stdin.flush());

        match written {
            Ok(()) => Ok(()),
            Err(source) => {
                // A server that dies on startup usually loses the race
                // to our first write, so this is `EPIPE` rather than an
                // EOF on the read side — and it is exactly the moment
                // the user needs to know *why* it died. Without the
                // stderr tail the whole failure reads as "Broken pipe".
                Err(McpError::InvalidConfig(format!(
                    "server exited before it could be sent a request ({source}){}",
                    self.stderr_context(STDERR_GRACE)
                )))
            }
        }
    }

    /// Read one JSON frame, giving up at `deadline`, or with `None` once
    /// `stopped` says so. A line that is not JSON (a startup banner, a
    /// stray print) is logged and skipped.
    ///
    /// The reader thread does the blocking work; here we only wait on
    /// the channel, so an unresponsive server costs at most the
    /// remaining budget rather than hanging forever.
    fn read_frame_until(
        &mut self,
        deadline: Instant,
        budget: Duration,
        stopped: &dyn Fn() -> bool,
    ) -> Result<Option<Value>> {
        loop {
            if stopped() {
                return Ok(None);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            // With no time left, queued lines are not read either, or a
            // server that never stops printing would never time out.
            let received = if remaining.is_zero() {
                Err(RecvTimeoutError::Timeout)
            } else {
                self.stdout_rx.recv_timeout(remaining.min(STOP_POLL))
            };
            let line = match received {
                Ok(line) => line,
                // A slice of the budget is over, not the budget.
                Err(RecvTimeoutError::Timeout) if !remaining.is_zero() => continue,
                Err(RecvTimeoutError::Timeout) => {
                    // The server is still alive and has had the whole
                    // budget to write anything it wanted to; no grace
                    // period needed.
                    return Err(McpError::InvalidConfig(format!(
                        "server did not respond within {budget:?}{}",
                        self.stderr_context(Duration::ZERO)
                    )));
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(McpError::InvalidConfig(format!(
                        "server exited without responding (closed stdout){}",
                        self.stderr_context(STDERR_GRACE)
                    )));
                }
            };
            match serde_json::from_str(line.trim()) {
                Ok(frame) => return Ok(Some(frame)),
                Err(e) => {
                    let start: String = line.trim().chars().take(200).collect();
                    tracing::warn!(error = %e, line = %start, "mcp: skipped non-JSON stdout line");
                }
            }
        }
    }
}

/// The `stopped` check of a request nothing can stop.
pub(crate) fn never_stopped() -> bool {
    false
}

impl Drop for StdioClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Parse a `tools/list` result into descriptors.
///
/// Shared by both transports so a tool advertised over HTTP is
/// interpreted exactly as the same tool advertised over stdio — the
/// schema default in particular, which the dispatcher relies on to
/// advertise parameters to the model.
pub(crate) fn parse_tool_descriptors(resp: &Value) -> Result<Vec<ToolDescriptor>> {
    let arr = resp
        .get("tools")
        .and_then(|t| t.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::with_capacity(arr.len());
    for t in arr {
        let name = t
            .get("name")
            .and_then(|v| v.as_str())
            .ok_or_else(|| McpError::InvalidConfig("tool entry missing string `name`".into()))?
            .to_string();
        let description = t
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let schema = t
            .get("inputSchema")
            .cloned()
            .unwrap_or(json!({ "type": "object" }));
        out.push(ToolDescriptor {
            name,
            description,
            schema,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lookup `StdioClient::spawn` does on Windows only, run here on
    /// every system.
    #[test]
    fn a_bare_name_finds_its_batch_script() {
        let dir = tempfile::tempdir().expect("tempdir");
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        std::fs::create_dir_all(&first).expect("first");
        std::fs::create_dir_all(&second).expect("second");
        // Node ships a POSIX `npx` beside `npx.cmd`.
        for file in ["npx", "npx.cmd", "uvx.cmd"] {
            std::fs::write(first.join(file), "").expect("script");
        }
        std::fs::write(second.join("uvx.exe"), "").expect("exe");
        let dirs = [PathBuf::from("relative"), first.clone(), second];

        assert_eq!(batch_script("npx", &dirs), Some(first.join("npx.cmd")));
        // `Command::new` finds an `.exe` itself, as it did before.
        assert_eq!(batch_script("uvx", &dirs), None);
        assert_eq!(batch_script("missing", &dirs), None);
        // A path or an extension is used as typed.
        assert_eq!(batch_script("npx.cmd", &dirs), None);
        assert_eq!(batch_script("bin/npx", &dirs), None);
        assert_eq!(batch_script("C:npx", &dirs), None);
    }
}
