//! Integration tests for the Streamable HTTP transport.
//!
//! These drive a real TCP listener rather than a mocking library: the
//! behaviour under test *is* HTTP framing and content-type handling, so
//! a fake that speaks the same abstraction would test nothing. The
//! server is deliberately minimal — it reads a request, matches on the
//! JSON-RPC `method`, and writes a canned response.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use mcp::HttpClient;

/// How a scripted server should answer one request.
#[derive(Clone)]
struct Reply {
    status: &'static str,
    content_type: &'static str,
    body: String,
}

impl Reply {
    fn json(body: &str) -> Self {
        Self {
            status: "200 OK",
            content_type: "application/json",
            body: body.to_string(),
        }
    }
    fn sse(body: &str) -> Self {
        Self {
            status: "200 OK",
            content_type: "text/event-stream",
            body: body.to_string(),
        }
    }
}

/// Spawn a server that answers each request by looking up the JSON-RPC
/// `method` in `routes`. Returns its base URL and a receiver of the
/// raw request text, so tests can assert on what was actually sent.
fn scripted_server(routes: Vec<(&'static str, Reply)>) -> (String, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();

    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let request = read_request(&mut stream);
            let reply = routes
                .iter()
                .find(|(method, _)| request.contains(&format!("\"method\":\"{method}\"")))
                .map(|(_, r)| r.clone())
                .unwrap_or_else(|| {
                    Reply::json(
                        r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32601,"message":"no route"}}"#,
                    )
                });
            let _ = tx.send(request);
            let response = format!(
                "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nMcp-Session-Id: sess-1\r\nConnection: close\r\n\r\n{}",
                reply.status,
                reply.content_type,
                reply.body.len(),
                reply.body
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        }
    });

    (format!("http://127.0.0.1:{port}/mcp"), rx)
}

/// Read headers, then exactly `Content-Length` bytes of body.
fn read_request(stream: &mut TcpStream) -> String {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    // Headers terminate at the blank line.
    while !buf.ends_with(b"\r\n\r\n") {
        match stream.read(&mut byte) {
            Ok(0) | Err(_) => return String::from_utf8_lossy(&buf).to_string(),
            Ok(_) => buf.push(byte[0]),
        }
    }
    let headers = String::from_utf8_lossy(&buf).to_string();
    let len: usize = headers
        .lines()
        .find_map(|l| {
            l.strip_prefix("Content-Length: ")
                .or_else(|| l.strip_prefix("content-length: "))
        })
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; len];
    if len > 0 && stream.read_exact(&mut body).is_err() {
        return headers;
    }
    format!("{headers}{}", String::from_utf8_lossy(&body))
}

const INIT_OK: &str =
    r#"{"jsonrpc":"2.0","id":1,"result":{"serverInfo":{"name":"demo"},"capabilities":{}}}"#;

#[test]
fn initialize_and_list_tools_over_json() {
    let (url, _rx) = scripted_server(vec![
        ("initialize", Reply::json(INIT_OK)),
        (
            "tools/list",
            Reply::json(
                r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[
                    {"name":"search","description":"find things",
                     "inputSchema":{"type":"object","properties":{"q":{"type":"string"}}}}
                ]}}"#,
            ),
        ),
    ]);

    let mut client = HttpClient::connect(&url, &HashMap::new(), |_| None).expect("connect");
    let name = client.initialize().expect("initialize");
    assert_eq!(name.as_deref(), Some("demo"));

    let tools = client.list_tools().expect("tools/list");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "search");
    // The schema must survive intact — the dispatcher advertises it to
    // the model, so dropping it would leave the tool uncallable.
    assert_eq!(tools[0].schema["properties"]["q"]["type"], "string");
}

/// The same exchange, but the server answers with an event stream. A
/// Streamable HTTP server may choose either shape per request.
#[test]
fn a_server_answering_with_an_event_stream_works_identically() {
    let (url, _rx) = scripted_server(vec![
        (
            "initialize",
            Reply::sse(&format!("event: message\ndata: {INIT_OK}\n\n")),
        ),
        (
            "tools/call",
            Reply::sse(
                "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"done\"}]}}\n\n",
            ),
        ),
    ]);

    let mut client = HttpClient::connect(&url, &HashMap::new(), |_| None).expect("connect");
    client.initialize().expect("initialize over sse");
    let out = client
        .call_tool("anything", serde_json::json!({"x": 1}))
        .expect("tools/call over sse");
    assert_eq!(out["content"][0]["text"], "done");
}

/// A JSON-RPC `error` member must surface as an `Err`, not be handed
/// back as if it were a result — the agent would otherwise report
/// success to the model.
#[test]
fn a_json_rpc_error_becomes_an_err() {
    let (url, _rx) = scripted_server(vec![
        ("initialize", Reply::json(INIT_OK)),
        (
            "tools/call",
            Reply::json(
                r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32602,"message":"unknown tool bogus"}}"#,
            ),
        ),
    ]);

    let mut client = HttpClient::connect(&url, &HashMap::new(), |_| None).expect("connect");
    client.initialize().expect("initialize");
    let err = client
        .call_tool("bogus", serde_json::json!({}))
        .expect_err("must not report a protocol error as success");
    assert!(err.to_string().contains("unknown tool bogus"), "got: {err}");
}

/// An HTTP failure should carry the body, which is where servers put
/// the actual explanation.
#[test]
fn an_http_error_includes_the_response_body() {
    let (url, _rx) = scripted_server(vec![(
        "initialize",
        Reply {
            status: "401 Unauthorized",
            content_type: "application/json",
            body: r#"{"error":"token expired"}"#.to_string(),
        },
    )]);

    let mut client = HttpClient::connect(&url, &HashMap::new(), |_| None).expect("connect");
    let err = client.initialize().expect_err("401 must fail");
    let msg = err.to_string();
    assert!(msg.contains("401"), "got: {msg}");
    assert!(msg.contains("token expired"), "body should be shown: {msg}");
}

/// Configured headers must reach the server, with `<keychain:slot>`
/// resolved — this is how a remote server gets its bearer token.
#[test]
fn resolved_headers_are_sent_on_every_request() {
    let (url, rx) = scripted_server(vec![("initialize", Reply::json(INIT_OK))]);

    let mut headers = HashMap::new();
    headers.insert(
        "Authorization".to_string(),
        "<keychain:remote_token>".to_string(),
    );
    let mut client = HttpClient::connect(&url, &headers, |slot| {
        assert_eq!(slot, "remote_token");
        Some("Bearer super-secret".to_string())
    })
    .expect("connect");
    client.initialize().expect("initialize");

    let seen = rx.recv_timeout(Duration::from_secs(5)).expect("a request");
    assert!(
        seen.contains("Bearer super-secret"),
        "resolved header missing from request: {seen}"
    );
    // Both content types are advertised so the server may pick either.
    assert!(seen.contains("text/event-stream"), "accept header: {seen}");
}

/// A server that accepts the connection and never answers must not hang
/// the caller forever — the whole reason this transport runs its IO on
/// a thread. Bounded well under the 10s request deadline.
#[test]
fn a_silent_server_times_out_rather_than_hanging() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        // Accept and hold the connection open, answering nothing.
        let held: Vec<TcpStream> = listener.incoming().filter_map(|s| s.ok()).collect();
        thread::sleep(Duration::from_secs(60));
        drop(held);
    });

    let url = format!("http://127.0.0.1:{port}/mcp");
    let mut client = HttpClient::connect(&url, &HashMap::new(), |_| None).expect("connect");

    let started = std::time::Instant::now();
    let err = client.initialize().expect_err("must not hang");
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "returned only after {:?}",
        started.elapsed()
    );
    let _ = err;
}

/// A server may send notifications, and requests of its own, on the stream
/// before the response. None of them is the answer, even a request whose id
/// happens to equal ours.
#[test]
fn messages_before_the_response_on_a_stream_are_not_the_response() {
    let progress = r#"{"jsonrpc":"2.0","method":"notifications/progress","params":{"progressToken":1,"progress":1}}"#;
    let list = concat!(
        r#"data: {"jsonrpc":"2.0","method":"notifications/message","params":{"level":"info","data":"hi"}}"#,
        "\n\n",
        r#"data: {"jsonrpc":"2.0","id":2,"method":"ping"}"#,
        "\n\n",
        r#"data: {"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"search"}]}}"#,
        "\n\n",
    );
    let call = format!(
        "data: {progress}\n\ndata: {}\n\n",
        r#"{"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"done"}]}}"#
    );
    let (url, _rx) = scripted_server(vec![
        ("initialize", Reply::json(INIT_OK)),
        ("tools/list", Reply::sse(list)),
        ("tools/call", Reply::sse(&call)),
    ]);

    let mut client = HttpClient::connect(&url, &HashMap::new(), |_| None).expect("connect");
    client.initialize().expect("initialize");
    let tools = client.list_tools().expect("tools/list");
    assert_eq!(
        tools.len(),
        1,
        "the response after the notification is read"
    );
    let out = client
        .call_tool("search", serde_json::json!({}))
        .expect("tools/call");
    assert_eq!(out["content"][0]["text"], "done");
}

/// A stream that ends without our response is a failure, not an empty
/// success.
#[test]
fn a_stream_without_our_response_is_an_error() {
    let (url, _rx) = scripted_server(vec![
        ("initialize", Reply::json(INIT_OK)),
        (
            "tools/call",
            Reply::sse(
                "data: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/message\",\"params\":{}}\n\n",
            ),
        ),
    ]);

    let mut client = HttpClient::connect(&url, &HashMap::new(), |_| None).expect("connect");
    client.initialize().expect("initialize");
    client
        .call_tool("x", serde_json::json!({}))
        .expect_err("no response arrived");
}

/// `initialize` is followed by `notifications/initialized`, in the session
/// the server opened, and the server's `202 Accepted` with no body is fine.
#[test]
fn initialize_is_followed_by_the_initialized_notification() {
    let (url, rx) = scripted_server(vec![
        ("initialize", Reply::json(INIT_OK)),
        (
            "notifications/initialized",
            Reply {
                status: "202 Accepted",
                content_type: "application/json",
                body: String::new(),
            },
        ),
    ]);

    let mut client = HttpClient::connect(&url, &HashMap::new(), |_| None).expect("connect");
    client.initialize().expect("initialize");

    let wait = Duration::from_secs(5);
    let first = rx.recv_timeout(wait).expect("initialize request");
    assert!(first.contains("\"method\":\"initialize\""), "{first}");
    let second = rx.recv_timeout(wait).expect("a second request");
    assert!(
        second.contains("\"method\":\"notifications/initialized\""),
        "{second}"
    );
    assert!(!second.contains("\"id\""), "a notification has no id");
    assert!(
        second
            .to_ascii_lowercase()
            .contains("mcp-session-id: sess-1"),
        "{second}"
    );
}

/// #1461. Over HTTP too, a stopped tool call ends the wait at once though
/// the server has not answered, and the server is sent
/// `notifications/cancelled` for it, on its own request beside the one
/// still waiting, with the session the server gave out; and the next
/// request does not wait behind the one given up on.
#[test]
fn stopping_a_tool_call_ends_the_wait_and_tells_the_server() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel::<String>();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let tx = tx.clone();
            // A connection each, so the wedged call does not hold up the
            // cancel.
            thread::spawn(move || {
                let request = read_request(&mut stream);
                let _ = tx.send(request.clone());
                if request.contains("\"method\":\"tools/call\"") {
                    thread::sleep(Duration::from_secs(60));
                    return;
                }
                let (status, body) = if request.contains("\"method\":\"initialize\"") {
                    ("200 OK", INIT_OK)
                } else if request.contains("\"method\":\"tools/list\"") {
                    (
                        "200 OK",
                        r#"{"jsonrpc":"2.0","id":3,"result":{"tools":[{"name":"wedged"}]}}"#,
                    )
                } else {
                    ("202 Accepted", "")
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nMcp-Session-Id: sess-1\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            });
        }
    });

    let url = format!("http://127.0.0.1:{port}/mcp");
    let mut client = HttpClient::connect(&url, &HashMap::new(), |_| None).expect("connect");
    client.initialize().expect("initialize");

    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let presser = std::sync::Arc::clone(&stop);
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(500));
        presser.store(true, std::sync::atomic::Ordering::SeqCst);
    });

    let started = std::time::Instant::now();
    let err = client
        .call_tool_until("wedged", serde_json::json!({}), &|| {
            stop.load(std::sync::atomic::Ordering::SeqCst)
        })
        .expect_err("a stopped call is not a success");
    let elapsed = started.elapsed();
    assert!(err.to_string().contains("stopped"), "got: {err}");
    assert!(
        elapsed < Duration::from_secs(5),
        "the call ended {elapsed:?} after it began, not soon after the stop"
    );

    let cancel = loop {
        let request = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("the server was never told");
        if request.contains("notifications/cancelled") {
            break request;
        }
    };
    let body = &cancel[cancel.find("\r\n\r\n").expect("headers end") + 4..];
    let frame: serde_json::Value = serde_json::from_str(body).expect("one JSON frame");
    // The call's own id: initialize was 1, tools/call 2.
    assert_eq!(frame["params"]["requestId"], 2);
    assert!(frame.get("id").is_none(), "a notification has no id");
    assert!(
        cancel
            .to_ascii_lowercase()
            .contains("mcp-session-id: sess-1"),
        "the cancel carries the session: {cancel}"
    );

    // The stopped call's request is still open at the server, and the next
    // request does not queue behind it.
    let asked = std::time::Instant::now();
    let tools = client.list_tools().expect("tools/list after the stop");
    assert_eq!(tools.len(), 1);
    assert!(
        asked.elapsed() < Duration::from_secs(5),
        "the next request waited {:?} behind the stopped one",
        asked.elapsed()
    );
}
