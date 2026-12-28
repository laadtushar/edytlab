//! Usage counts in the server's own log (#1358): which limits people hit
//! and how full the server is, as totals since the process started.
//!
//! Every count is kept under constant names in [`tools::counters`], so no
//! user id, email address, project or file name, track name or audio can
//! become a name: a command counts under its registry entry's own name, an
//! HTTP answer under its status code, and anything else under a fixed word.
//! Every `--counters-minutes` the server logs one line of them, beside a few
//! gauges read at that moment ([`summary`]). Nothing leaves the process
//! except through its log.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::Request;
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::Response;
use tools::counters;

use crate::auth::Sessions;
use crate::registry::{Refusal, WorkspaceRegistry};

/// `--counters-minutes` unless set: often enough that a restart loses
/// little, rarely enough to stay out of the way (96 lines a day).
pub const DEFAULT_MINUTES: u64 = 15;

/// The `tracing` target the summary line logs under, to find or filter it.
pub const TARGET: &str = "edytlab::counters";

/// Counts a registry refusal under its own word.
pub fn count_refusal(refusal: &Refusal) {
    counters::refused(match refusal {
        Refusal::Busy => "workspace_busy",
        Refusal::Full => "server_full",
        Refusal::NotOpen => "not_open",
        Refusal::TooManyStreams => "too_many_streams",
        Refusal::NoFolder => "no_folder",
        Refusal::Waitlisted => "waitlisted",
        Refusal::Deleted => "deleted",
    });
}

/// Counts one finished command under its registry name (a `&'static str`
/// from the registry's own table, never the name the request sent).
pub fn count_command(name: &'static str, ok: bool) {
    counters::bump(if ok { "command_ok" } else { "command_failed" }, name);
}

/// Counts a request refused at the point it is answered, in the family
/// `request_refused` (#1358): one per request, apart from the tool calls a
/// request may have made, which count as `tool_refused`.
pub fn count_request_refusal(why: &'static str) {
    counters::bump("request_refused", why);
}

/// Counts a failed command's request when the failure is a memory or
/// edit-slot refusal (see [`counters::budget_refusal`]).
pub fn count_failed_request(err: &app_core::registry::CallError) {
    if let Some(why) = counters::budget_refusal(&err.to_string()) {
        count_request_refusal(why);
    }
}

/// Middleware: counts every answer of 400 or more by its status code.
pub async fn count_status(req: Request, next: Next) -> Response {
    let response = next.run(req).await;
    if let Some(name) = status_name(response.status()) {
        counters::bump("http", name);
    }
    response
}

/// The count name of an error status; `None` below 400.
fn status_name(status: StatusCode) -> Option<&'static str> {
    if status.as_u16() < 400 {
        return None;
    }
    Some(match status.as_u16() {
        400 => "400",
        401 => "401",
        403 => "403",
        404 => "404",
        405 => "405",
        408 => "408",
        409 => "409",
        413 => "413",
        415 => "415",
        422 => "422",
        429 => "429",
        500 => "500",
        501 => "501",
        503 => "503",
        507 => "507",
        code if code < 500 => "4xx_other",
        _ => "5xx_other",
    })
}

/// What the summary line reads besides the counts.
pub struct Gauges {
    /// The workspaces and the accounts.
    pub registry: Arc<WorkspaceRegistry>,
    /// The sign-in sessions.
    pub sessions: Sessions,
    /// When the process started.
    pub started: Instant,
}

/// The summary line: gauges read now, then every count since start as
/// `group.name=n`, sorted.
pub fn summary(gauges: &Gauges) -> String {
    let admission = gauges.registry.admission();
    let mut parts = vec![
        format!("uptime_minutes={}", gauges.started.elapsed().as_secs() / 60),
        format!("workspaces_live={}", gauges.registry.live_count()),
        format!("sessions={}", gauges.sessions.count()),
        format!("accounts={}", admission.accounts()),
        format!("waitlist={}", admission.waiting()),
    ];
    if let Some(percent) = admission.disk_used_percent() {
        parts.push(format!("disk_used_percent={percent}"));
    }
    if let Some(budget) = tools::audio_budget::configured() {
        parts.push(format!("audio_memory_used_mib={}", budget.used() >> 20));
        parts.push(format!("audio_memory_limit_mib={}", budget.limit() >> 20));
    }
    if let Some(kib) = resident_kib() {
        parts.push(format!("process_memory_mib={}", kib >> 10));
    }
    for ((group, name), n) in counters::global().snapshot() {
        parts.push(format!("{group}.{name}={n}"));
    }
    parts.join(" ")
}

/// The process's resident memory, from `/proc/self/status` (Linux only).
fn resident_kib() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with("VmRSS:"))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

/// Logs [`summary`] every `period`, the first after one period.
pub fn spawn_logger(gauges: Gauges, period: Duration) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            tracing::info!(target: TARGET, counts = %summary(&gauges), "usage counts");
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_error_statuses_count_and_each_by_a_fixed_name() {
        assert_eq!(status_name(StatusCode::OK), None);
        assert_eq!(status_name(StatusCode::NOT_MODIFIED), None);
        assert_eq!(status_name(StatusCode::TOO_MANY_REQUESTS), Some("429"));
        assert_eq!(status_name(StatusCode::INSUFFICIENT_STORAGE), Some("507"));
        assert_eq!(status_name(StatusCode::IM_A_TEAPOT), Some("4xx_other"));
        assert_eq!(status_name(StatusCode::BAD_GATEWAY), Some("5xx_other"));
    }

    #[test]
    fn every_registry_refusal_counts_under_its_own_word() {
        let before = counters::global().get("refused", "waitlisted");
        count_refusal(&Refusal::Waitlisted);
        assert_eq!(counters::global().get("refused", "waitlisted"), before + 1);
    }
}
