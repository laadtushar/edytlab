//! `POST /api/cmd/:name` (ADR 0013 §2, "`invoke`").
//!
//! The body is the JSON object the frontend hands `invoke`; the command runs
//! through [`app_core::registry::call`]. A success is 200 and the JSON
//! result. A failure is `{"error": "<text>"}` with the status of its kind,
//! and the text is the desktop's own error string, which `HttpTransport`
//! rejects with. A command that has not answered within the job threshold is
//! answered 202 `{"job": id}` and its outcome is sent as `job://done`.
//! A command the web does not serve ([`crate::policy`]) is answered 501 with
//! the reason before it runs.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use app_core::error::CommandError;
use app_core::host::Host;
use app_core::registry::{self, CallError};
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde_json::{json, Value};

use crate::auth::User;
use crate::limits::{Limited, TOO_MANY};
use crate::policy::{policy, Policy};
use crate::quota::{allowed_over_quota, OVER_QUOTA};
use crate::registry::Refusal;
use crate::AppState;

/// The event a command answered with a job finishes with.
pub const JOB_DONE: &str = "job://done";

/// A failure as the page reads it: `{"error": text}` with `status`.
pub fn error_body(status: StatusCode, text: &str) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": text })))
}

/// The status a workspace refusal answers with (§1): 409 while the user's
/// other project works, 503 when the process is full, 404 when there is no
/// workspace to attach to.
pub fn refusal_status(refusal: &Refusal) -> StatusCode {
    match refusal {
        Refusal::Busy => StatusCode::CONFLICT,
        Refusal::Full => StatusCode::SERVICE_UNAVAILABLE,
        Refusal::NotOpen => StatusCode::NOT_FOUND,
        Refusal::TooManyStreams => StatusCode::TOO_MANY_REQUESTS,
        Refusal::NoFolder => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

/// The status a failed call answers with (§2): 404 for an unknown name, 501
/// for one not served here, 400 for arguments the command does not take or a
/// project name or detail it refuses, 500 for a command that ran and failed or
/// a result that would not encode.
pub fn status_of(err: &CallError) -> StatusCode {
    match err {
        CallError::Unknown(_) => StatusCode::NOT_FOUND,
        CallError::NotServed(_) => StatusCode::NOT_IMPLEMENTED,
        CallError::BadArgs(_) => StatusCode::BAD_REQUEST,
        // A project name or detail the window cannot keep is the caller's
        // mistake, not the server's.
        CallError::Failed(CommandError::InvalidProjectMeta(_)) => StatusCode::BAD_REQUEST,
        CallError::Failed(_) | CallError::BadReply(_) => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

/// How a command's request was answered.
#[derive(Debug)]
pub enum Answer {
    /// It finished in time.
    Done(Result<Value, CallError>),
    /// It is still running; its outcome will be sent as [`JOB_DONE`] with
    /// this id.
    Job(String),
}

/// Runs `work` and waits up to `after` for it. If it takes longer, it keeps
/// running and its outcome is sent through `host` as [`JOB_DONE`]:
/// `{"job": id, "result": value}` or `{"job": id, "error": text, "status": code}`.
pub async fn answer_or_job<F>(work: F, after: Duration, host: Arc<dyn Host>) -> Answer
where
    F: Future<Output = Result<Value, CallError>> + Send + 'static,
{
    let mut task = tokio::spawn(work);
    match tokio::time::timeout(after, &mut task).await {
        Ok(joined) => Answer::Done(flatten(joined)),
        Err(_) => {
            let id = uuid::Uuid::new_v4().simple().to_string();
            let job = id.clone();
            tokio::spawn(async move {
                let payload = match flatten(task.await) {
                    Ok(result) => json!({ "job": job, "result": result }),
                    Err(err) => json!({
                        "job": job,
                        "error": err.to_string(),
                        "status": status_of(&err).as_u16(),
                    }),
                };
                host.emit(JOB_DONE, payload);
            });
            Answer::Job(id)
        }
    }
}

/// A command task that panicked answers as the desktop's `blocking` helper
/// does.
fn flatten(
    joined: Result<Result<Value, CallError>, tokio::task::JoinError>,
) -> Result<Value, CallError> {
    joined.unwrap_or_else(|e| Err(CallError::Failed(CommandError::TaskFailed(e.to_string()))))
}

/// Reads the request body as a command's arguments: JSON only (a page on
/// another site cannot send that without a CORS preflight, §2), and an empty
/// body is no arguments.
fn arguments(headers: &HeaderMap, body: &Bytes) -> Result<Value, (StatusCode, Json<Value>)> {
    if body.is_empty() {
        return Ok(Value::Null);
    }
    let json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(';')
                .next()
                .is_some_and(|t| t.trim() == "application/json")
        });
    if !json {
        return Err(error_body(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "send the arguments as application/json",
        ));
    }
    serde_json::from_slice(body)
        .map_err(|e| error_body(StatusCode::BAD_REQUEST, &format!("invalid arguments: {e}")))
}

/// The command route. The command runs on the caller's own workspace, which
/// it holds busy until it finishes, even when the request was answered 202.
/// Over the storage quota only commands that read or delete run (507
/// otherwise), and the folder is summed again after each command. Over the
/// user's request rate it is 429 with `Retry-After`, and a second turn or
/// render while one runs is 409. A command the web does not serve (§8)
/// answers 501 before any of these, so it never costs the rate.
pub async fn invoke(
    State(state): State<AppState>,
    Extension(User(user)): Extension<User>,
    Path(name): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let args = match arguments(&headers, &body) {
        Ok(args) => args,
        Err(refused) => return refused.into_response(),
    };
    // An unknown, unserved or not-yet-moved name answers before the rate is
    // charged: the answer costs a table lookup, and the app's boot still asks
    // for commands this server does not serve, which must not eat a reload's
    // tokens.
    match registry::find(&name) {
        None => {
            let err = CallError::Unknown(name);
            return error_body(status_of(&err), &err.to_string()).into_response();
        }
        Some(command) => {
            // Refused unless the web serves it (§8), moved or not.
            if let Policy::Off(reason) = policy(&name) {
                return error_body(StatusCode::NOT_IMPLEMENTED, reason).into_response();
            }
            if matches!(command.body, registry::Body::NotMoved) {
                let err = CallError::NotServed(registry::NOT_MOVED);
                return error_body(status_of(&err), &err.to_string()).into_response();
            }
        }
    }
    let slot = match state.limits.admit(&user, &name) {
        Ok(slot) => slot,
        Err(limited) => return limited_answer(&state, &user, limited),
    };
    let lease = match state.registry.lease(&user) {
        Ok(lease) => lease,
        Err(refusal) => {
            return error_body(refusal_status(&refusal), &refusal.to_string()).into_response()
        }
    };
    if lease.quota().is_over() && !allowed_over_quota(&name) {
        return error_body(StatusCode::INSUFFICIENT_STORAGE, OVER_QUOTA).into_response();
    }
    let host: Arc<dyn Host> = lease.host().clone();
    let (ws, call_host) = (lease.workspace().clone(), Arc::clone(&host));
    let work = async move {
        let result = registry::call(&name, ws, call_host, args).await;
        drop(slot);
        // Summed after the answer, not before it: about 60 ms for a
        // 20,000-file folder (measured on a stand-in), which the reply need
        // not wait for. The lease is let go first: a count in flight must
        // not answer the user's next open_project with "busy".
        let entry = lease.handle();
        drop(lease);
        tokio::task::spawn_blocking(move || entry.quota().recount());
        result
    };
    match answer_or_job(work, state.job_after, host).await {
        Answer::Done(Ok(result)) => (StatusCode::OK, Json(result)).into_response(),
        Answer::Done(Err(err)) => error_body(status_of(&err), &err.to_string()).into_response(),
        Answer::Job(id) => (StatusCode::ACCEPTED, Json(json!({ "job": id }))).into_response(),
    }
}

/// The answer to a request the rate limits refused: 429 with `Retry-After`
/// when over the rate, 409 when the same kind of work is already running.
pub(crate) fn limited_answer(state: &AppState, user: &str, limited: Limited) -> Response {
    match limited {
        Limited::Rate => {
            let wait = state.limits.retry_after(user).as_secs().max(1);
            let mut res = error_body(StatusCode::TOO_MANY_REQUESTS, TOO_MANY).into_response();
            res.headers_mut()
                .insert(header::RETRY_AFTER, header::HeaderValue::from(wait));
            res
        }
        Limited::Busy(kind) => error_body(StatusCode::CONFLICT, kind.busy_text()).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use app_core::host::test_support::CollectingHost;

    use super::*;

    /// A project name the window cannot keep answers 400, like other bad
    /// arguments; a command that ran and failed for any other reason stays 500.
    #[test]
    fn a_refused_project_name_is_a_bad_request() {
        let refused = CallError::Failed(CommandError::InvalidProjectMeta("name is blank".into()));
        assert_eq!(status_of(&refused), StatusCode::BAD_REQUEST);
        let failed = CallError::Failed(CommandError::PlanUsage("x".into()));
        assert_eq!(status_of(&failed), StatusCode::INTERNAL_SERVER_ERROR);
    }

    /// A command that is still running when the threshold passes is answered
    /// with a job, and its result arrives later as `job://done` with that id.
    #[tokio::test]
    async fn a_slow_command_becomes_a_job_that_finishes_as_an_event() {
        let host = Arc::new(CollectingHost::default());
        let work = async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            Ok(json!({"head": "abc"}))
        };
        let answer = answer_or_job(work, Duration::from_millis(10), host.clone()).await;
        let Answer::Job(id) = answer else {
            panic!("expected a job, got {answer:?}");
        };
        for _ in 0..100 {
            if !host.events().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(
            host.events(),
            vec![(
                JOB_DONE.to_owned(),
                json!({"job": id, "result": {"head": "abc"}})
            )]
        );
    }

    /// A job that fails carries the error text and the status it would have
    /// answered with.
    #[tokio::test]
    async fn a_slow_command_that_fails_sends_its_error_and_status() {
        let host = Arc::new(CollectingHost::default());
        let work = async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            Err(CallError::BadArgs("missing field `time`".into()))
        };
        let Answer::Job(id) = answer_or_job(work, Duration::from_millis(10), host.clone()).await
        else {
            panic!("expected a job");
        };
        for _ in 0..100 {
            if !host.events().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(
            host.events(),
            vec![(
                JOB_DONE.to_owned(),
                json!({"job": id, "error": "invalid arguments: missing field `time`", "status": 400})
            )]
        );
    }

    /// A command that answers in time is answered directly and sends nothing.
    #[tokio::test]
    async fn a_quick_command_is_answered_directly() {
        let host = Arc::new(CollectingHost::default());
        let answer =
            answer_or_job(async { Ok(json!(1)) }, Duration::from_secs(5), host.clone()).await;
        assert!(
            matches!(answer, Answer::Done(Ok(ref v)) if *v == json!(1)),
            "{answer:?}"
        );
        assert!(host.events().is_empty());
    }
}
