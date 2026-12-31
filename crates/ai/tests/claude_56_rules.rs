//! A stand-in for the Claude 5.6 Messages API that enforces the request
//! rules the Sonnet 5.6 migration guide lists, and the prefix check the way
//! the prefix-checks page describes it:
//! <https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks>
//!
//! * each thinking block's signature records a fingerprint of what came
//!   before it (`system`, `tools`, every earlier message), compared as
//!   parsed JSON with `cache_control` markers ignored;
//! * thinking blocks sent back must be an unbroken run (oldest, newest or
//!   all may be left out, none in between);
//! * `tool_choice` `any`/`tool`, `temperature`/`top_p`/`top_k`, a
//!   prefilled assistant turn, `thinking.type` other than `adaptive` and
//!   `display: "updates"` without its beta header are all 400s.
//!
//! It then drives edytlab's own `Agent` against it as `claude-sonnet-5-6`
//! over three turns with tool calls and a session that changes every turn,
//! and runs a negative control that proves the checker bites (#1401).
//!
//! A request that asks for progress updates gets the note before each tool
//! call as an update, a `thinking` block with text, the way the
//! progress-updates reference streams it:
//! <https://platform.claude.com/docs/en/build-with-claude/thinking/progress-updates/reference>.
//! The note has to reach the person as the model's words, and the block has
//! to go back in the history with the rest of the turn's thinking.

mod common;

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Mutex;

use ai::{Agent, Effort, LlmConfig, SessionContext};
use common::{encode_sse, finish, text_block, Echo};
use serde_json::{json, Value};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

fn strip_cache_control(v: &Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(
            m.iter()
                .filter(|(k, _)| k.as_str() != "cache_control")
                .map(|(k, v)| (k.clone(), strip_cache_control(v)))
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(strip_cache_control).collect()),
        other => other.clone(),
    }
}

/// serde_json's default map is ordered by key, so `to_string` is canonical.
fn fingerprint(system: &Value, tools: &Value, before: &[Value]) -> String {
    let canon = json!({
        "system": strip_cache_control(system),
        "tools": strip_cache_control(tools),
        "messages": strip_cache_control(&Value::Array(before.to_vec())),
    });
    let mut h = DefaultHasher::new();
    canon.to_string().hash(&mut h);
    format!("{:016x}", h.finish())
}

fn is_thinking(b: &Value) -> bool {
    matches!(b["type"].as_str(), Some("thinking" | "redacted_thinking"))
}

fn err400(message: &str) -> ResponseTemplate {
    ResponseTemplate::new(400)
        .insert_header("content-type", "application/json")
        .set_body_json(json!({
            "type": "error",
            "error": { "type": "invalid_request_error", "message": message }
        }))
}

#[derive(Default)]
struct Log {
    /// (model, stream, outcome) for every request.
    calls: Vec<(String, bool, String)>,
    /// Signatures of every thinking block that passed the check on replay.
    replayed_ok: Vec<String>,
    /// Streamed requests to a 5.6 model that did not ask for updates.
    without_updates: usize,
    /// Requests that carried the updates beta without asking for updates
    /// (the classifier on Haiku 5.5 must not).
    beta_without_updates: usize,
    /// Requests that carried the progress-updates beta header at all.
    beta: usize,
}

struct Claude56 {
    log: Mutex<Log>,
    /// How many tool steps each streamed turn takes before it answers.
    tool_steps: usize,
    counter: Mutex<usize>,
    /// The tool each tool step calls, and its arguments.
    tool: (&'static str, &'static str),
}

impl Claude56 {
    fn check(&self, req: &Request, body: &Value) -> Result<(), String> {
        let model = body["model"].as_str().unwrap_or("");
        let is_56 = model.ends_with("5-6");
        if !is_56 {
            return Ok(()); // classifier on Haiku 5.5: not under these rules here
        }
        for p in ["temperature", "top_p", "top_k"] {
            if body.get(p).is_some() {
                return Err(format!("{p}: not supported for this model"));
            }
        }
        if let Some(t) = body["tool_choice"]["type"].as_str() {
            if t == "any" || t == "tool" {
                return Err(
                    "tool_choice: type \"tool\" and \"any\" are not supported for this model"
                        .into(),
                );
            }
        }
        if let Some(t) = body["thinking"]["type"].as_str() {
            if t != "adaptive" {
                return Err(format!(
                    "\"thinking.type.{t}\" is not supported for this model"
                ));
            }
        }
        if body["thinking"]["display"] == "updates" {
            let betas = req
                .headers
                .get("anthropic-beta")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if !betas.contains("thinking-display-updates-2026-08-18") {
                return Err("thinking.display: 'updates' needs its beta header".into());
            }
        }
        let messages = body["messages"].as_array().cloned().unwrap_or_default();
        if messages
            .last()
            .map(|m| m["role"] == "assistant")
            .unwrap_or(false)
        {
            return Err("This model does not support assistant message prefill. The conversation must end with a user message.".into());
        }
        // Prefix check + unbroken run.
        let mut prev_sig: Option<String> = None;
        let mut gap_since_last = false;
        let mut seen_any = false;
        for (i, m) in messages.iter().enumerate() {
            if m["role"] != "assistant" {
                continue;
            }
            let content = m["content"].as_array().cloned().unwrap_or_default();
            let leading: Vec<&Value> = content.iter().take_while(|b| is_thinking(b)).collect();
            if leading.is_empty() {
                if seen_any {
                    gap_since_last = true;
                }
                continue;
            }
            if gap_since_last {
                return Err("thinking blocks are not an unbroken run".into());
            }
            let fp = fingerprint(&body["system"], &body["tools"], &messages[..i]);
            for b in &leading {
                let sig = b["signature"]
                    .as_str()
                    .or_else(|| b["data"].as_str())
                    .unwrap_or("");
                // SIG:<fp>:<prev>:<n>  /  RED:<fp>:<prev>:<n>
                let parts: Vec<&str> = sig.split(':').collect();
                if parts.len() != 4 || parts[1] != fp {
                    return Err(format!(
                        "messages.{i}.content.0: Invalid signature in thinking block. The block is bound to a different conversation"
                    ));
                }
                let recorded_prev = parts[2];
                let expect_prev = prev_sig.clone().unwrap_or_else(|| "-".into());
                if seen_any && recorded_prev != expect_prev {
                    return Err("thinking blocks are not an unbroken run".into());
                }
                prev_sig = Some(parts[3].to_string());
                seen_any = true;
                self.log.lock().unwrap().replayed_ok.push(sig.to_string());
            }
        }
        Ok(())
    }

    fn last_thinking_id(body: &Value) -> String {
        let mut last = "-".to_string();
        for m in body["messages"].as_array().into_iter().flatten() {
            for b in m["content"].as_array().into_iter().flatten() {
                if is_thinking(b) {
                    let s = b["signature"]
                        .as_str()
                        .or_else(|| b["data"].as_str())
                        .unwrap_or("");
                    if let Some(n) = s.split(':').nth(3) {
                        last = n.to_string();
                    }
                }
            }
        }
        last
    }
}

fn thinking_events(index: usize, sig: &str) -> Vec<(&'static str, Value)> {
    update_events(index, "", sig)
}

/// A thinking block as it streams: opened empty, its text (none for a
/// reasoning block under `updates` or `omitted`), its signature, closed.
fn update_events(index: usize, text: &str, sig: &str) -> Vec<(&'static str, Value)> {
    let mut events = vec![(
        "content_block_start",
        json!({"type":"content_block_start","index":index,
                   "content_block":{"type":"thinking","thinking":"","signature":""}}),
    )];
    if !text.is_empty() {
        events.push((
            "content_block_delta",
            json!({"type":"content_block_delta","index":index,
                   "delta":{"type":"thinking_delta","thinking":text}}),
        ));
    }
    events.push((
        "content_block_delta",
        json!({"type":"content_block_delta","index":index,
               "delta":{"type":"signature_delta","signature":sig}}),
    ));
    events.push((
        "content_block_stop",
        json!({"type":"content_block_stop","index":index}),
    ));
    events
}

impl Respond for Claude56 {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).unwrap();
        let model = body["model"].as_str().unwrap_or("").to_string();
        let stream = body["stream"] == json!(true);
        if let Err(e) = self.check(req, &body) {
            self.log
                .lock()
                .unwrap()
                .calls
                .push((model, stream, format!("400 {e}")));
            return err400(&e);
        }
        let updates = body["thinking"]["display"] == "updates";
        {
            let mut log = self.log.lock().unwrap();
            log.calls.push((model.clone(), stream, "200".into()));
            if stream && model.ends_with("5-6") && !updates {
                log.without_updates += 1;
            }
            let beta = req
                .headers
                .get("anthropic-beta")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.contains("thinking-display-updates"));
            if beta {
                log.beta += 1;
            }
            if beta && !updates {
                log.beta_without_updates += 1;
            }
        }
        if !stream {
            // Classifier (or any one-shot): a mode word.
            return ResponseTemplate::new(200)
                .insert_header("content-type", "application/json")
                .set_body_json(json!({
                    "id":"msg_c","type":"message","role":"assistant","model":model,
                    "content":[{"type":"text","text":"{\"mode\":\"general\"}"}],
                    "stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}
                }));
        }
        let n = {
            let mut c = self.counter.lock().unwrap();
            *c += 1;
            *c
        };
        let messages = body["messages"].as_array().cloned().unwrap_or_default();
        let fp = fingerprint(&body["system"], &body["tools"], &messages);
        let sig = format!("SIG:{fp}:{}:{n}", Self::last_thinking_id(&body));
        // Steps since the last plain user text message decide tool vs answer.
        let steps_this_turn = messages
            .iter()
            .rev()
            .take_while(|m| {
                !(m["role"] == "user"
                    && m["content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|b| b["type"] == "text"))
            })
            .filter(|m| m["role"] == "assistant")
            .count();
        let mut events = vec![common::message_start()];
        events.extend(thinking_events(0, &sig));
        if steps_this_turn < self.tool_steps {
            // The note before the tool call: an update of its own, with its
            // own signature next in the run, when the request asked for
            // updates; a text block, as older models write it, when not.
            if updates {
                events.extend(update_events(1, NOTE, &format!("SIG:{fp}:{n}:{n}u")));
            } else {
                events.extend(text_block(1, NOTE));
            }
            let id = format!("toolu_{n}");
            events.push((
                "content_block_start",
                json!({"type":"content_block_start","index":2,
                       "content_block":{"type":"tool_use","id":id,"name":self.tool.0,"input":{}}}),
            ));
            events.push((
                "content_block_delta",
                json!({"type":"content_block_delta","index":2,
                       "delta":{"type":"input_json_delta","partial_json":self.tool.1}}),
            ));
            events.push((
                "content_block_stop",
                json!({"type":"content_block_stop","index":2}),
            ));
            events.extend(finish("tool_use"));
        } else {
            events.extend(text_block(1, "Done."));
            events.extend(finish("end_turn"));
        }
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(encode_sse(&events))
    }
}

/// What the stand-in writes before each tool call.
const NOTE: &str = "Checking the track.";

fn ctx(head: &str, tracks: usize) -> SessionContext {
    SessionContext {
        head: Some(head.to_string()),
        markers: Vec::new(),
        tracks: (0..tracks)
            .map(|i| ai::TrackBrief {
                name: format!("Track {i}"),
                clips: vec![(0.0, 10.0)],
                gain_db: 0.0,
                pan: 0.0,
                muted: false,
                soloed: false,
                effects: Vec::new(),
            })
            .collect(),
        ..SessionContext::default()
    }
}

/// Anthropic, but with the stand-in as its own address: what edytlab sends
/// to `api.anthropic.com`. A config that points `new_anthropic` at the
/// stand-in with a base-URL override is a gateway instead, and is not asked
/// for progress updates (#1440).
#[derive(Debug)]
struct AnthropicAt(String);

impl ai::LlmProvider for AnthropicAt {
    fn id(&self) -> &'static str {
        ai::AnthropicProvider.id()
    }
    fn base_url(&self) -> &str {
        &self.0
    }
    fn default_model(&self) -> &str {
        "claude-sonnet-5-6"
    }
    fn classifier_model(&self) -> &str {
        ai::CLASSIFIER_MODEL
    }
    fn translate_model(&self, model: &str) -> String {
        model.to_string()
    }
    fn supports_effort(&self) -> bool {
        true
    }
    fn shows_progress_updates(&self, model: &str) -> bool {
        ai::AnthropicProvider.shows_progress_updates(model)
    }
    fn apply_auth(&self, req: reqwest::RequestBuilder, api_key: &str) -> reqwest::RequestBuilder {
        ai::AnthropicProvider.apply_auth(req, api_key)
    }
}

/// Where the requests go: Anthropic's own address (`direct`), or a gateway
/// set as the base URL.
fn config_for(server: &MockServer, direct: bool) -> LlmConfig {
    let cfg = if direct {
        LlmConfig::new(std::sync::Arc::new(AnthropicAt(server.uri())), "k")
    } else {
        LlmConfig::new_anthropic("k").with_base_url(server.uri())
    };
    cfg.with_model("claude-sonnet-5-6")
}

async fn run(effort: Option<Effort>) -> (Log, String) {
    run_at(effort, true).await
}

async fn run_at(effort: Option<Effort>, direct: bool) -> (Log, String) {
    let server = MockServer::start().await;
    let responder = Claude56 {
        log: Mutex::new(Log::default()),
        tool_steps: 2,
        counter: Mutex::new(0),
        tool: ("echo", "{\"track\":1}"),
    };
    let shared = std::sync::Arc::new(responder);
    struct Shared(std::sync::Arc<Claude56>);
    impl Respond for Shared {
        fn respond(&self, r: &Request) -> ResponseTemplate {
            self.0.respond(r)
        }
    }
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(Shared(shared.clone()))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let mut dispatcher = tools::ToolDispatcher::new();
    dispatcher.register(Box::new(Echo));
    let mut cfg = config_for(&server, direct);
    if let Some(e) = effort {
        cfg = cfg.with_effort(e);
    }
    let mut agent: Agent = common::agent_over(
        cfg,
        dispatcher,
        common::store_in(dir.path()),
        ai::PlanGate::new(),
    );
    let mut shown = String::new();
    for (turn, (head, tracks)) in [("aaaa", 1), ("bbbb", 2), ("cccc", 3)].iter().enumerate() {
        let r = agent
            .turn_with_context(format!("turn {turn}"), Some(&ctx(head, *tracks)), |e| {
                if let ai::AgentEvent::TextDelta(t) = e {
                    shown.push_str(&t);
                }
            })
            .await;
        assert!(r.is_ok(), "turn {turn} failed: {r:?}");
    }
    let log = std::mem::take(&mut *shared.log.lock().unwrap());
    (log, shown)
}

#[tokio::test]
async fn edytlab_as_is_passes_the_56_rules_over_three_turns() {
    for effort in [None, Some(Effort::High)] {
        let (log, shown) = run(effort).await;
        assert!(log.calls.iter().all(|c| c.2 == "200"), "{:#?}", log.calls);
        // 3 turns x (classifier + 3 steps) = 12 requests, every step asking
        // for updates (with the beta header, or the stand-in's 400).
        assert_eq!(log.calls.len(), 12, "{:#?}", log.calls);
        assert_eq!(log.without_updates, 0);
        assert_eq!(log.beta_without_updates, 0);
        // Each turn's second and third steps replayed that turn's thinking:
        // the reasoning block and the update of each earlier tool step,
        // 3 x (2 + 4).
        assert_eq!(log.replayed_ok.len(), 18, "{:?}", log.replayed_ok);
        // Every note reached the person, one paragraph each, before the
        // answer: two tool steps a turn.
        let note = format!("{NOTE}\n\n");
        assert_eq!(shown, format!("{note}{note}Done.").repeat(3), "{effort:?}");
    }
}

/// A gateway set as Anthropic's base URL is sent neither the display nor
/// its beta header, which it may not know (#1440): every step goes out with
/// no `thinking` field, as before 5.6. The notes, which come as text here,
/// still reach the person a paragraph each.
#[tokio::test]
async fn a_custom_base_url_is_not_asked_for_progress_updates() {
    let (log, shown) = run_at(None, false).await;
    assert!(log.calls.iter().all(|c| c.2 == "200"), "{:#?}", log.calls);
    assert_eq!(log.calls.len(), 12, "{:#?}", log.calls);
    // Every step (3 a turn) went without the display, and none carried the
    // header.
    assert_eq!(log.without_updates, 9);
    assert_eq!(log.beta, 0);
    let note = format!("{NOTE}\n\n");
    assert_eq!(shown, format!("{note}{note}Done.").repeat(3));
}

/// Negative control: replay a turn-1 thinking block under turn 2's
/// changed system prompt. The stand-in must answer the 5.6 400.
#[tokio::test]
async fn the_stand_in_rejects_thinking_under_a_changed_system() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(Claude56 {
            log: Mutex::new(Log::default()),
            tool_steps: 0,
            counter: Mutex::new(0),
            tool: ("echo", "{}"),
        })
        .mount(&server)
        .await;
    let tools = json!([{"name":"echo","input_schema":{"type":"object"}}]);
    let m1 = json!({"role":"user","content":[{"type":"text","text":"hi"}]});
    let sys1 = json!([{"type":"text","text":"base\n<session>head aaaa</session>"}]);
    let sys2 = json!([{"type":"text","text":"base\n<session>head bbbb</session>"}]);
    let fp = fingerprint(&sys1, &tools, std::slice::from_ref(&m1));
    let asst = json!({"role":"assistant","content":[
        {"type":"thinking","thinking":"","signature":format!("SIG:{fp}:-:1")},
        {"type":"text","text":"ok"}]});
    let m2 = json!({"role":"user","content":[{"type":"text","text":"again"}]});
    let client = reqwest::Client::new();
    let send = |sys: Value| {
        let body = json!({"model":"claude-sonnet-5-6","max_tokens":10,"stream":true,
            "system":sys,"tools":tools,"messages":[m1,asst,m2]});
        client
            .post(format!("{}/v1/messages", server.uri()))
            .json(&body)
            .send()
    };
    let same = send(sys1.clone()).await.unwrap().status().as_u16();
    let changed = send(sys2).await.unwrap();
    let status = changed.status().as_u16();
    let text = changed.text().await.unwrap();
    assert_eq!(same, 200, "unchanged prefix must pass");
    assert_eq!(status, 400, "{text}");
    assert!(text.contains("bound to a different conversation"), "{text}");
    // And the rules: forced tool, sampling, prefill.
    for (extra, needle) in [
        (json!({"tool_choice":{"type":"any"}}), "not supported"),
        (json!({"temperature":1.0}), "temperature"),
        (
            json!({"thinking":{"type":"enabled","budget_tokens":1000}}),
            "thinking.type.enabled",
        ),
        (
            json!({"thinking":{"type":"adaptive","display":"updates"}}),
            "beta header",
        ),
    ] {
        let mut body = json!({"model":"claude-sonnet-5-6","max_tokens":10,"stream":true,
            "system":sys1,"tools":tools,"messages":[m1]});
        for (k, v) in extra.as_object().unwrap() {
            body[k] = v.clone();
        }
        let r = client
            .post(format!("{}/v1/messages", server.uri()))
            .json(&body)
            .send()
            .await
            .unwrap();
        let s = r.status().as_u16();
        let t = r.text().await.unwrap();
        assert_eq!(s, 400, "{extra} -> {t}");
        assert!(t.contains(needle), "{extra} -> {t}");
    }
}

/// The case #1401 is really about: a tool call inside the turn changes the
/// session (a real `add_markers` on a real store moves the head) before
/// the next step sends that turn's thinking back. The session block must
/// not be rebuilt between the steps, and the stand-in must accept them.
#[tokio::test]
async fn a_tool_that_edits_the_session_mid_turn_leaves_the_prefix_alone() {
    let server = MockServer::start().await;
    let responder = std::sync::Arc::new(Claude56 {
        log: Mutex::new(Log::default()),
        tool_steps: 2,
        counter: Mutex::new(0),
        tool: (
            "add_markers",
            "{\"markers\":[{\"name\":\"Drop\",\"time\":4.0}]}",
        ),
    });
    struct Shared(std::sync::Arc<Claude56>);
    impl Respond for Shared {
        fn respond(&self, r: &Request) -> ResponseTemplate {
            self.0.respond(r)
        }
    }
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(Shared(responder.clone()))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let store = common::store_in(dir.path());
    let base = store.lock().unwrap().append(common::base_node()).unwrap();
    let mut dispatcher = tools::ToolDispatcher::new();
    dispatcher.register(Box::new(tools::tool::AddMarkersTool));
    let cfg = config_for(&server, true);
    let mut agent = common::agent_over(cfg, dispatcher, store.clone(), ai::PlanGate::new());
    let mut seen_heads = Vec::new();
    for turn in 0..2 {
        let head = store.lock().unwrap().head().unwrap();
        seen_heads.push(head);
        let r = agent
            .turn_with_context(
                format!("add a marker, turn {turn}"),
                Some(&ctx(&head.to_hex(), 1)),
                |_| {},
            )
            .await;
        assert!(r.is_ok(), "turn {turn}: {r:?}");
    }
    let end_head = store.lock().unwrap().head().unwrap();
    let log = std::mem::take(&mut *responder.log.lock().unwrap());
    // The tool really moved the head, twice per turn.
    assert_eq!(seen_heads[0], base, "turn 1 starts at the base node");
    assert_ne!(
        seen_heads[0], seen_heads[1],
        "turn 1's tools did not move the head"
    );
    assert_ne!(
        seen_heads[1], end_head,
        "turn 2's tools did not move the head"
    );
    assert!(log.calls.iter().all(|c| c.2 == "200"), "{:#?}", log.calls);
    // 2 turns x (2 + 4) thinking blocks: reasoning and update per tool step.
    assert_eq!(log.replayed_ok.len(), 12, "{:?}", log.replayed_ok);
    // Within each turn, system and tools were byte-identical on every step.
    let bodies = common::request_bodies(&server).await;
    let steps: Vec<&Value> = bodies
        .iter()
        .filter(|b| b["stream"] == json!(true))
        .collect();
    assert_eq!(steps.len(), 6);
    for t in 0..2 {
        let s = &steps[t * 3..t * 3 + 3];
        assert_eq!(s[0]["system"], s[1]["system"]);
        assert_eq!(s[1]["system"], s[2]["system"]);
        assert_eq!(s[0]["tools"], s[2]["tools"]);
    }
    assert_ne!(
        steps[0]["system"], steps[3]["system"],
        "turn 2 was meant to see the new head"
    );
}
