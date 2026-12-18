//! Tool progress as MCP `notifications/progress` (ADR 0010, "Dispatch").
//!
//! `tools::progress` has one process-wide sink, set once and first-wins, and
//! its events carry no call id. So the server sets a single router sink and
//! each in-flight call that came with a `progressToken` registers a channel
//! with it. An event goes to every registered call: with one call in flight
//! (the usual case) that is exact, and with overlapping long calls each
//! client hears the other's steps too, which the process-wide shape of the
//! sink cannot tell apart. A call without a token registers nothing.
//!
//! The channel is unbounded and ordered, so the sink (called from the
//! blocking thread that runs the tool) never waits and never reorders.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, Once, OnceLock};

use rmcp::model::{ProgressNotificationParam, ProgressToken};
use serde_json::Value;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

struct Router {
    calls: Mutex<HashMap<u64, UnboundedSender<Value>>>,
    next: AtomicU64,
}

fn router() -> &'static Router {
    static ROUTER: OnceLock<Router> = OnceLock::new();
    ROUTER.get_or_init(|| Router {
        calls: Mutex::new(HashMap::new()),
        next: AtomicU64::new(0),
    })
}

/// Register the router as `tools::progress`'s sink. Idempotent. Returns
/// `false` when another sink was registered first (the server then reports no
/// progress; calls still run).
pub fn install() -> bool {
    static ONCE: Once = Once::new();
    static OK: OnceLock<bool> = OnceLock::new();
    ONCE.call_once(|| {
        let ok = tools::progress::set_sink(|event| {
            let calls = router().calls.lock().unwrap_or_else(|e| e.into_inner());
            for tx in calls.values() {
                let _ = tx.send(event.clone());
            }
        });
        let _ = OK.set(ok);
    });
    *OK.get().unwrap_or(&false)
}

/// A call's registration; dropping it unregisters.
pub struct Subscription {
    id: u64,
    pub events: UnboundedReceiver<Value>,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        router()
            .calls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
    }
}

/// Start hearing progress events for one call.
pub fn subscribe() -> Subscription {
    let (tx, events) = unbounded_channel();
    let id = router().next.fetch_add(1, Ordering::Relaxed);
    router()
        .calls
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id, tx);
    Subscription { id, events }
}

/// One tool progress event as a `notifications/progress` body. MCP wants
/// `progress` to rise on every notification, so a step is "on item
/// `index` + 1" of `total`, the closing event is `total`, and anything that
/// would not rise is bumped by one past `last` (which this updates). A
/// `total` that the progress has passed is left out.
pub fn notification(
    token: &ProgressToken,
    last: &mut f64,
    event: &Value,
) -> ProgressNotificationParam {
    let kind = event.get("kind").and_then(Value::as_str).unwrap_or("tool");
    let done = event.get("done").and_then(Value::as_bool) == Some(true);
    let total = event.get("total").and_then(Value::as_f64);
    let wanted = if done {
        total.unwrap_or(*last + 1.0)
    } else {
        event.get("index").and_then(Value::as_f64).unwrap_or(*last) + 1.0
    };
    let progress = if wanted > *last { wanted } else { *last + 1.0 };
    *last = progress;
    let message = if done {
        let cancelled = event.get("cancelled").and_then(Value::as_bool) == Some(true);
        format!("{kind}: {}", if cancelled { "cancelled" } else { "done" })
    } else if let Some(file) = event.get("file").and_then(Value::as_str) {
        format!("{kind}: {file}")
    } else if kind == "selection" {
        format!(
            "selection: {:.3}-{:.3} s",
            event["start_sec"].as_f64().unwrap_or(0.0),
            event["end_sec"].as_f64().unwrap_or(0.0)
        )
    } else {
        kind.to_string()
    };
    let mut param = ProgressNotificationParam::new(token.clone(), progress);
    if let Some(total) = total.filter(|t| *t >= progress) {
        param = param.with_total(total);
    }
    param.with_message(message)
}
