//! HTTP JSON-RPC client for remote MCP servers.
//!
//! Implements the Streamable HTTP transport: every JSON-RPC request is
//! a POST to a single endpoint, and the server answers with either
//! `application/json` or an `text/event-stream` carrying the response
//! as SSE frames. Both shapes are accepted, because which one you get
//! is the server's choice and can vary per request.
//!
//! The older two-endpoint HTTP+SSE transport (GET a stream, read an
//! `endpoint` event, POST elsewhere) is deliberately not implemented —
//! it was superseded, and supporting it would mean maintaining a second
//! connection dance for servers that are increasingly rare.
//!
//! **Why the IO runs on threads of its own.** The registry is called from
//! `async` Tauri commands. `reqwest::blocking` builds its own runtime
//! and is documented not to be used from inside one, so each request is
//! POSTed on a `std::thread`, with the caller waiting on a channel under
//! the same deadline the stdio transport uses. A thread per request, so
//! a request the caller has given up on never holds up the next (#1461).

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::config::{McpError, Result, SecretRef};
use crate::transport::{
    never_stopped, parse_tool_descriptors, ToolDescriptor, REQUEST_TIMEOUT, STOPPED, STOP_POLL,
    TOOL_CALL_TIMEOUT,
};

/// Connect timeout, kept well inside [`REQUEST_TIMEOUT`] so a dead host
/// reports as unreachable rather than as a generic timeout.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// A remote MCP server reached over Streamable HTTP.
///
/// Each request is POSTed on a thread of its own, and the caller waits on
/// a channel for it (see the module docs for why not on the caller's
/// thread). A thread each, not one IO thread for all: a request the caller
/// has given up on (a stopped or timed-out tool call may run on for up to
/// two minutes, #1461) must not hold up the next one.
#[derive(Debug)]
pub struct HttpClient {
    /// `None` only while dropping: see `Drop`.
    client: Option<reqwest::blocking::Client>,
    url: String,
    /// Set by the server on `initialize`; every later request must echo
    /// it or the server treats the call as a new session.
    session_id: Arc<Mutex<Option<String>>>,
    next_id: u64,
}

impl Drop for HttpClient {
    /// Let go of the client on a plain thread: the caller may be on an
    /// async runtime, and the last clone of a `reqwest::blocking` client
    /// shuts down the runtime it runs on, which must not happen there.
    fn drop(&mut self) {
        if let Some(client) = self.client.take() {
            std::thread::spawn(move || drop(client));
        }
    }
}

impl HttpClient {
    /// Build a client.
    ///
    /// Header values may use the `<keychain:slot>` placeholder, resolved
    /// through `resolve_secret` exactly as stdio `env` values are — an
    /// unresolved placeholder is an error before any request is sent, so
    /// a missing secret cannot surface later as a puzzling 401.
    pub fn connect(
        url: &str,
        headers: &HashMap<String, String>,
        mut resolve_secret: impl FnMut(&str) -> Option<String>,
    ) -> Result<Self> {
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(McpError::InvalidConfig(format!(
                "server url must start with http:// or https://, got `{url}`"
            )));
        }

        let mut resolved = reqwest::header::HeaderMap::new();
        for (name, raw) in headers {
            let value = match SecretRef::parse(raw) {
                Some(SecretRef(slot)) => resolve_secret(slot).ok_or_else(|| {
                    McpError::InvalidConfig(format!(
                        "header `{name}` references missing keychain slot `{slot}`"
                    ))
                })?,
                None => raw.clone(),
            };
            let header_name: reqwest::header::HeaderName = name
                .parse()
                .map_err(|_| McpError::InvalidConfig(format!("invalid header name `{name}`")))?;
            let mut header_value = reqwest::header::HeaderValue::from_str(&value)
                .map_err(|_| McpError::InvalidConfig(format!("invalid value for `{name}`")))?;
            // Auth material should not be echoed by anything that
            // debug-prints the header map.
            header_value.set_sensitive(true);
            resolved.insert(header_name, header_value);
        }

        // The client is built on a thread of its own: `reqwest::blocking`
        // constructs a runtime, which must not happen on a thread that
        // may already be inside one. Each request sets its own timeout.
        let (ready_tx, ready_rx) = mpsc::channel::<Result<reqwest::blocking::Client>>();
        std::thread::spawn(move || {
            let built = reqwest::blocking::Client::builder()
                .connect_timeout(CONNECT_TIMEOUT)
                .default_headers(resolved)
                .build()
                .map_err(|e| McpError::InvalidConfig(format!("could not build http client: {e}")));
            let _ = ready_tx.send(built);
        });
        let client = ready_rx
            .recv_timeout(CONNECT_TIMEOUT)
            .map_err(|_| McpError::InvalidConfig("http client thread failed to start".into()))??;

        Ok(Self {
            client: Some(client),
            url: url.to_string(),
            session_id: Arc::default(),
            next_id: 1,
        })
    }

    /// POST `body` on a thread of its own, held to `budget`, answering on
    /// the returned channel. The session the server gives out is kept.
    fn post(&self, body: Value, budget: Duration) -> Receiver<Result<Value>> {
        let (reply_tx, reply_rx) = mpsc::channel();
        let client = self.client.clone();
        let (url, session_id) = (self.url.clone(), Arc::clone(&self.session_id));
        std::thread::spawn(move || {
            let Some(client) = client else { return };
            let mut sid = session_id.lock().ok().and_then(|s| s.clone());
            let outcome = post_once(&client, &url, &body, &mut sid, budget);
            if let Ok(mut shared) = session_id.lock() {
                if sid.is_some() {
                    *shared = sid;
                }
            }
            // A dropped receiver just means the caller gave up and moved on.
            let _ = reply_tx.send(outcome);
        });
        reply_rx
    }

    /// Tell the server the request `id` is no longer waited for, so it can
    /// stop work on it. Best effort and not waited for.
    fn cancel(&self, id: u64, reason: &'static str) {
        let body = json!({
            "jsonrpc": "2.0",
            "method": "notifications/cancelled",
            "params": { "requestId": id, "reason": reason },
        });
        // The answer is not read: dropping the receiver is enough.
        drop(self.post(body, REQUEST_TIMEOUT));
    }

    /// MCP handshake. Returns the server's advertised name, if any.
    pub fn initialize(&mut self) -> Result<Option<String>> {
        let resp = self.request(
            REQUEST_TIMEOUT,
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
        // The spec's second half of the handshake. A server that answers
        // it with an error is not failed here: one that needed it refuses
        // the next request and says so.
        match self.send(
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized", "params": {} }),
            REQUEST_TIMEOUT,
            &never_stopped,
            "notifications/initialized",
        ) {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => {
                tracing::warn!(error = %e, "mcp: initialized notification was not accepted");
            }
            Err(_) => tracing::warn!("mcp: initialized notification was not answered in time"),
        }
        Ok(name)
    }

    pub fn list_tools(&mut self) -> Result<Vec<ToolDescriptor>> {
        let resp = self.request(REQUEST_TIMEOUT, &never_stopped, "tools/list", json!({}))?;
        parse_tool_descriptors(&resp)
    }

    pub fn call_tool(&mut self, name: &str, args: Value) -> Result<Value> {
        self.call_tool_until(name, args, &never_stopped)
    }

    /// [`Self::call_tool`] that gives up as soon as `stopped` says so,
    /// sending the server `notifications/cancelled`; see
    /// `StdioClient::call_tool_until`.
    pub fn call_tool_until(
        &mut self,
        name: &str,
        args: Value,
        stopped: &dyn Fn() -> bool,
    ) -> Result<Value> {
        self.request(
            TOOL_CALL_TIMEOUT,
            stopped,
            "tools/call",
            json!({ "name": name, "arguments": args }),
        )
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
        let body = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        match self.send(body, budget, stopped, method) {
            Ok(outcome) => outcome,
            Err(Ended::Stopped) => {
                self.cancel(id, STOPPED);
                Err(McpError::InvalidConfig(format!("{method} {STOPPED}")))
            }
            Err(Ended::TimedOut) => {
                // As the stdio transport: only a tool call is cancelled.
                if method == "tools/call" {
                    self.cancel(id, "timed out");
                }
                Err(McpError::InvalidConfig(format!(
                    "{method} timed out after {}s",
                    budget.as_secs()
                )))
            }
        }
    }

    /// Send one frame and wait for its outcome, for at most `budget`, or
    /// until `stopped` says so. The request itself is held to `budget` too,
    /// so one given up on does not run on past it.
    fn send(
        &mut self,
        body: Value,
        budget: Duration,
        stopped: &dyn Fn() -> bool,
        method: &str,
    ) -> std::result::Result<Result<Value>, Ended> {
        let reply = self.post(body, budget);
        wait_for(reply, budget, stopped, method)
    }
}

/// A wait that ended without an answer.
enum Ended {
    /// The caller's `stopped` check said so.
    Stopped,
    /// The budget ran out.
    TimedOut,
}

fn wait_for(
    rx: Receiver<Result<Value>>,
    budget: Duration,
    stopped: &dyn Fn() -> bool,
    method: &str,
) -> std::result::Result<Result<Value>, Ended> {
    let deadline = Instant::now() + budget;
    loop {
        if stopped() {
            return Err(Ended::Stopped);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(Ended::TimedOut);
        }
        match rx.recv_timeout(remaining.min(STOP_POLL)) {
            Ok(outcome) => return Ok(outcome),
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                return Ok(Err(McpError::InvalidConfig(format!(
                    "{method} failed: its request thread stopped"
                ))))
            }
        }
    }
}

/// POST one JSON-RPC frame and return its `result`, or `null` for a
/// notification, which gets no response.
fn post_once(
    client: &reqwest::blocking::Client,
    url: &str,
    body: &Value,
    session_id: &mut Option<String>,
    budget: Duration,
) -> Result<Value> {
    let mut req = client
        .post(url)
        .timeout(budget)
        // Declaring both tells a Streamable HTTP server it may answer
        // with a plain JSON body or upgrade to an event stream.
        .header(
            reqwest::header::ACCEPT,
            "application/json, text/event-stream",
        )
        .header(reqwest::header::CONTENT_TYPE, "application/json");
    if let Some(sid) = session_id.as_deref() {
        req = req.header("Mcp-Session-Id", sid);
    }

    let response = req
        .json(body)
        .send()
        .map_err(|e| McpError::InvalidConfig(format!("request failed: {e}")))?;

    if let Some(sid) = response
        .headers()
        .get("Mcp-Session-Id")
        .and_then(|v| v.to_str().ok())
    {
        *session_id = Some(sid.to_string());
    }

    let status = response.status();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    let text = response
        .text()
        .map_err(|e| McpError::InvalidConfig(format!("could not read response body: {e}")))?;

    if !status.is_success() {
        // The body usually explains far more than the status code, so
        // carry a bounded slice of it into the error the user sees.
        let detail: String = text.chars().take(300).collect();
        return Err(McpError::InvalidConfig(format!(
            "HTTP {status}{}",
            if detail.trim().is_empty() {
                String::new()
            } else {
                format!(": {}", detail.trim())
            }
        )));
    }

    let Some(id) = body.get("id") else {
        return Ok(Value::Null);
    };

    let frame: Value = if content_type.contains("text/event-stream") {
        // The server may send notifications and requests of its own first.
        // A request can reuse our id, so `method` rules it out.
        sse_messages(&text)
            .into_iter()
            .find(|m| m.get("method").is_none() && m.get("id") == Some(id))
            .ok_or_else(|| {
                McpError::InvalidConfig(
                    "event stream ended without a response to the request".into(),
                )
            })?
    } else {
        serde_json::from_str(&text)
            .map_err(|e| McpError::InvalidConfig(format!("malformed JSON response: {e}")))?
    };

    if let Some(err) = frame.get("error") {
        let message = err
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("unknown error");
        return Err(McpError::InvalidConfig(format!(
            "server returned error: {message}"
        )));
    }

    Ok(frame.get("result").cloned().unwrap_or(Value::Null))
}

/// The JSON messages of an SSE body, in the order sent.
///
/// Only `data:` lines carry payload; `event:`, `id:`, comments (`:`)
/// and blank separators are skipped. A single logical message may span
/// several `data:` lines, which the spec says to join with newlines.
fn sse_messages(body: &str) -> Vec<Value> {
    let mut messages = Vec::new();
    let mut buffer = String::new();
    // A trailing blank line ends the last event like any other.
    for line in body.lines().chain(std::iter::once("")) {
        if let Some(rest) = line.strip_prefix("data:") {
            if !buffer.is_empty() {
                buffer.push('\n');
            }
            buffer.push_str(rest.strip_prefix(' ').unwrap_or(rest));
            continue;
        }
        // A blank line terminates the event: try what we have.
        if line.trim().is_empty() && !buffer.is_empty() {
            if let Ok(v) = serde_json::from_str::<Value>(&buffer) {
                messages.push(v);
            }
            buffer.clear();
        }
    }
    messages
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_body_with_one_event_parses() {
        let body =
            "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"ok\":true}}\n\n";
        let v = sse_messages(body).pop().expect("should parse");
        assert_eq!(v["result"]["ok"], json!(true));
    }

    /// A message split across `data:` lines is joined with newlines, per
    /// the SSE spec — getting this wrong yields invalid JSON.
    #[test]
    fn sse_body_joins_multiline_data() {
        let body = "data: {\"jsonrpc\":\"2.0\",\ndata: \"id\":7,\"result\":42}\n\n";
        let v = sse_messages(body).pop().expect("should parse");
        assert_eq!(v["result"], json!(42));
        assert_eq!(v["id"], json!(7));
    }

    /// Comments and retry directives are noise and must not break the
    /// parse — servers emit them as keepalives.
    #[test]
    fn sse_body_ignores_comments_and_directives() {
        let body = ": keepalive\nretry: 1000\nid: 9\ndata: {\"result\":\"fine\"}\n\n";
        let v = sse_messages(body).pop().expect("should parse");
        assert_eq!(v["result"], json!("fine"));
    }

    #[test]
    fn sse_body_without_data_has_no_messages() {
        assert!(sse_messages(": just a comment\n\n").is_empty());
    }

    #[test]
    fn connect_rejects_a_non_http_url() {
        let err = HttpClient::connect("ftp://example.com", &HashMap::new(), |_| None)
            .expect_err("must reject non-http scheme");
        assert!(err.to_string().contains("http://"), "got: {err}");
    }

    /// An unresolved secret is caught before any request leaves the
    /// process, so the failure names the missing slot instead of
    /// surfacing later as an opaque 401.
    #[test]
    fn connect_rejects_an_unresolved_keychain_placeholder() {
        let mut headers = HashMap::new();
        headers.insert(
            "Authorization".to_string(),
            "<keychain:missing>".to_string(),
        );
        let err = HttpClient::connect("https://example.com/mcp", &headers, |_| None)
            .expect_err("must reject a missing secret");
        assert!(err.to_string().contains("missing"), "got: {err}");
    }
}
