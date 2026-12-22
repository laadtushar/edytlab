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

use crate::admission::DISK_FULL;
use crate::auth::User;
use crate::host::ServerHost;
use crate::limits::{Exclusive, Limited, TOO_MANY, TOO_MANY_KEY_TESTS};
use crate::policy::{check_args, policy, Policy};
use crate::queue::{JobQueue, Ticket};
use crate::quota::{allowed_over_quota, OVER_QUOTA};
use crate::registry::Refusal;
use crate::status::{is_server_command, workspace_status};
use crate::usage::{render_cost_up_front, rendered_secs, Meter, OverBudget, UsageLedger};
use crate::AppState;

/// The event a command answered with a job finishes with.
pub const JOB_DONE: &str = "job://done";

/// A failure as the page reads it: `{"error": text}` with `status`.
pub fn error_body(status: StatusCode, text: &str) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": text })))
}

/// The status a workspace refusal answers with (§1): 409 while the user's
/// other project works, 503 when the process is full, 404 when there is no
/// workspace to attach to, 403 for a user on the waitlist or a deleted
/// account.
pub fn refusal_status(refusal: &Refusal) -> StatusCode {
    match refusal {
        Refusal::Busy => StatusCode::CONFLICT,
        Refusal::Full => StatusCode::SERVICE_UNAVAILABLE,
        Refusal::NotOpen => StatusCode::NOT_FOUND,
        Refusal::TooManyStreams => StatusCode::TOO_MANY_REQUESTS,
        Refusal::NoFolder => StatusCode::INTERNAL_SERVER_ERROR,
        Refusal::Waitlisted | Refusal::Deleted => StatusCode::FORBIDDEN,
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
        // An import that cannot start was asked for nothing to load.
        CallError::Failed(CommandError::ImportFailed(_)) => StatusCode::BAD_REQUEST,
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
    answer_or_job_with(work, after, host, |_| {}).await
}

/// [`answer_or_job`], calling `on_job` with the job's id when the work
/// becomes a job, before its `job://done` can go out.
pub async fn answer_or_job_with<F, J>(
    work: F,
    after: Duration,
    host: Arc<dyn Host>,
    on_job: J,
) -> Answer
where
    F: Future<Output = Result<Value, CallError>> + Send + 'static,
    J: FnOnce(&str) + Send,
{
    let mut task = tokio::spawn(work);
    match tokio::time::timeout(after, &mut task).await {
        Ok(joined) => Answer::Done(flatten(joined)),
        Err(_) => {
            let id = uuid::Uuid::new_v4().simple().to_string();
            on_job(&id);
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
///
/// A render also needs render minutes left today (429 otherwise): a
/// selection's length is charged before it runs and given back if it
/// fails; a preview is checked first and charged what it rendered after.
/// It then waits its turn in the process's render line; once it is a job,
/// its place goes out as `job://queued`.
pub async fn invoke(
    State(state): State<AppState>,
    Extension(User(user)): Extension<User>,
    Path(name): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let mut args = match arguments(&headers, &body) {
        Ok(args) => args,
        Err(refused) => return refused.into_response(),
    };
    if is_server_command(&name) {
        // Answered before any lease, so the user's standing is checked here:
        // a waitlisted user gets the 403 every command gives them (#1194),
        // not their workspace's state.
        if let Err(refused) = state.registry.admission().admit(&user) {
            return error_body(refusal_status(&refused), &refused.to_string()).into_response();
        }
        return match state.limits.admit(&user, &name) {
            Ok(_) => (StatusCode::OK, Json(workspace_status(&state, &user))).into_response(),
            Err(limited) => limited_answer(&state, &user, limited),
        };
    }
    // Projects are ids on the web; these few run here, not in the registry.
    if let Some(answer) = crate::projects::server_command(&state, &user, &name, &args).await {
        return answer;
    }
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
    // A tab whose project is no longer the open one would act on another.
    let open = app_core::open_project::project_dir(lease.workspace()).ok();
    if let Err(text) =
        crate::projects::check_tab_project(state.registry.data(), &user, &headers, open.as_deref())
    {
        // `reload` lets the page offer a reload without matching the text.
        let body = json!({ "error": text, "reload": true });
        return (StatusCode::CONFLICT, Json(body)).into_response();
    }
    if let Err(why) = check_args(&name, &mut args, open.as_deref()) {
        return error_body(StatusCode::BAD_REQUEST, &why).into_response();
    }
    if lease.quota().is_over() && !allowed_over_quota(&name) {
        return error_body(StatusCode::INSUFFICIENT_STORAGE, OVER_QUOTA).into_response();
    }
    if !allowed_over_quota(&name) && !state.registry.admission().disk_ok() {
        return error_body(StatusCode::INSUFFICIENT_STORAGE, DISK_FULL).into_response();
    }
    let mut run = if Exclusive::of(&name) == Some(Exclusive::Render) {
        match RenderRun::begin(&state.usage, &state.renders, &user, &name, &args) {
            Ok(run) => Some(run),
            Err(over) => {
                let body = state.usage.refusal_body(&over);
                return (StatusCode::TOO_MANY_REQUESTS, Json(body)).into_response();
            }
        }
    } else {
        None
    };
    let place = run.as_ref().map(RenderRun::place);
    let host: Arc<dyn Host> = lease.host().clone();
    let (ws, call_host) = (lease.workspace().clone(), Arc::clone(&host));
    let on_job = job_hooks(Arc::clone(lease.host()), name.clone(), place);
    let work = async move {
        if let Some(run) = run.as_mut() {
            run.turn().await;
        }
        let since = std::time::SystemTime::now();
        let result = registry::call(&name, ws, call_host, args).await;
        if let Some(run) = run {
            run.finish(&result, since);
        }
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
    match answer_or_job_with(work, state.job_after, host, on_job).await {
        Answer::Done(Ok(result)) => (StatusCode::OK, Json(result)).into_response(),
        Answer::Done(Err(err)) => error_body(status_of(&err), &err.to_string()).into_response(),
        Answer::Job(id) => (StatusCode::ACCEPTED, Json(json!({ "job": id }))).into_response(),
    }
}

/// The place a job waits at: its line's name and a view of its position.
type Place = (&'static str, tokio::sync::watch::Receiver<usize>);

/// What happens when `command` becomes a job: it is listed on `host` for
/// `workspace_status`, and if it waits in a line, its place goes out as
/// `job://queued` until its turn.
fn job_hooks(
    host: Arc<ServerHost>,
    command: String,
    place: Option<Place>,
) -> impl FnOnce(&str) + Send {
    move |id: &str| {
        if let Some((kind, watch)) = &place {
            let to: Arc<dyn Host> = host.clone();
            crate::queue::announce(watch.clone(), id.to_owned(), to, kind);
        }
        host.track_job(id, &command, place);
    }
}

/// What a render command does around its call: the day's render budget and
/// its place in the process's render line.
struct RenderRun {
    usage: Arc<UsageLedger>,
    user: String,
    /// Seconds charged up front (a selection), or `None` for a render
    /// measured once done (a preview).
    charged: Option<f64>,
    ticket: Ticket,
    kind: &'static str,
}

impl RenderRun {
    /// Charges or checks the budget, then joins the line; nothing is charged
    /// or joined when the budget refuses.
    fn begin(
        usage: &Arc<UsageLedger>,
        renders: &JobQueue,
        user: &str,
        command: &str,
        args: &Value,
    ) -> Result<Self, OverBudget> {
        let charged = match render_cost_up_front(command, args) {
            Some(secs) => {
                usage.charge(user, Meter::Render, secs)?;
                Some(secs)
            }
            None => {
                usage.check(user, Meter::Render)?;
                None
            }
        };
        Ok(Self {
            usage: Arc::clone(usage),
            user: user.to_owned(),
            charged,
            ticket: renders.join(),
            kind: renders.kind(),
        })
    }

    /// The line's name and a view of this render's place in it.
    fn place(&self) -> Place {
        (self.kind, self.ticket.watch())
    }

    /// Waits for this render's turn.
    async fn turn(&mut self) {
        self.ticket.turn().await;
    }

    /// Leaves the line, gives back what a failed render was charged, and
    /// charges a measured one what it rendered since `since`.
    fn finish(self, result: &Result<Value, CallError>, since: std::time::SystemTime) {
        drop(self.ticket);
        match (result, self.charged) {
            (Err(_), Some(secs)) => self.usage.refund(&self.user, Meter::Render, secs),
            (Ok(value), None) => {
                self.usage
                    .record(&self.user, Meter::Render, rendered_secs(value, since));
            }
            _ => {}
        }
    }
}

/// The answer to a request the rate limits refused: 429 with `Retry-After`
/// when over the rate or past the day's key tests, 409 when the same kind of
/// work is already running.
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
        Limited::KeyTests => {
            let wait = state.limits.key_tests_retry_after(user).as_secs().max(1);
            let mut res =
                error_body(StatusCode::TOO_MANY_REQUESTS, TOO_MANY_KEY_TESTS).into_response();
            res.headers_mut()
                .insert(header::RETRY_AFTER, header::HeaderValue::from(wait));
            res
        }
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

    fn ledger(render_minutes: f64) -> Arc<UsageLedger> {
        Arc::new(UsageLedger::new(
            crate::usage::Budgets {
                render: Some(render_minutes * 60.0),
                ..crate::usage::Budgets::default()
            },
            None,
        ))
    }

    fn selection(secs: f64) -> Value {
        json!({"nodeId": "ab", "startSec": 0.0, "endSec": secs, "outPath": "x.wav"})
    }

    /// A selection is charged before it runs; one longer than what is left
    /// is refused with nothing charged and no place taken.
    #[test]
    fn a_selection_past_the_budget_is_refused_up_front() {
        let usage = ledger(1.0);
        let line = JobQueue::new("render", 1);
        let run = RenderRun::begin(&usage, &line, "dana", "render_range", &selection(45.0))
            .expect("in budget");
        assert_eq!(usage.left("dana", Meter::Render), Some(15.0));
        let over = RenderRun::begin(&usage, &line, "dana", "render_range", &selection(30.0))
            .err()
            .expect("past the budget");
        assert_eq!(over.left, 15.0);
        assert_eq!(line.waiting(), 0, "the refused one took no place");
        run.finish(&Ok(json!({"warnings": []})), std::time::SystemTime::now());
        assert_eq!(usage.used("dana", Meter::Render), 45.0);
    }

    /// A render that fails gives its charge back.
    #[test]
    fn a_failed_selection_is_refunded() {
        let usage = ledger(1.0);
        let line = JobQueue::new("render", 1);
        let run = RenderRun::begin(&usage, &line, "dana", "render_range", &selection(45.0))
            .expect("in budget");
        let failed = Err(CallError::Failed(app_core::error::CommandError::NoSession));
        run.finish(&failed, std::time::SystemTime::now());
        assert_eq!(usage.used("dana", Meter::Render), 0.0);
    }

    /// A preview is checked first and charged what it rendered; once
    /// nothing is left the next one is refused.
    #[test]
    fn a_preview_is_charged_what_it_rendered() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("mix.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 1000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let usage = ledger(1.0);
        let line = JobQueue::new("render", 1);
        let args = json!({"node": "ab"});
        let since = std::time::SystemTime::now() - Duration::from_secs(5);
        let run = RenderRun::begin(&usage, &line, "dana", "render_preview", &args).expect("left");
        let mut w = hound::WavWriter::create(&wav, spec).unwrap();
        for _ in 0..70_000 {
            w.write_sample(0i16).unwrap();
        }
        w.finalize().unwrap();
        run.finish(&Ok(json!(wav.to_string_lossy())), since);
        assert_eq!(
            usage.used("dana", Meter::Render),
            70.0,
            "past the line once"
        );
        assert!(RenderRun::begin(&usage, &line, "dana", "render_preview", &args).is_err());
    }

    /// A render behind another becomes a job that is listed with its place,
    /// sends `job://queued` with it, runs when the first is done, and leaves
    /// the list with its `job://done`.
    #[tokio::test]
    async fn a_queued_render_announces_its_place_then_finishes() {
        let usage = ledger(10.0);
        let line = JobQueue::new("render", 1);
        let first = line.join();
        let host = Arc::new(ServerHost::default());
        let start = host.events().latest_id();
        let mut run = RenderRun::begin(&usage, &line, "dana", "render_range", &selection(5.0))
            .expect("in budget");
        let on_job = job_hooks(Arc::clone(&host), "render_range".into(), Some(run.place()));
        let work = async move {
            run.turn().await;
            let result = Ok(json!({"warnings": []}));
            run.finish(&result, std::time::SystemTime::now());
            result
        };
        let to: Arc<dyn Host> = host.clone();
        let Answer::Job(id) = answer_or_job_with(work, Duration::from_millis(10), to, on_job).await
        else {
            panic!("expected a job");
        };
        tokio::time::sleep(Duration::from_millis(30)).await;
        let jobs = host.jobs();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0]["job"], id.as_str());
        assert_eq!(jobs[0]["command"], "render_range");
        assert_eq!(jobs[0]["queue"], json!({"kind": "render", "position": 1}));

        drop(first);
        for _ in 0..100 {
            if host.jobs().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(host.jobs().is_empty(), "job://done takes it off the list");
        let crate::events::Catchup::Replay(frames) = host.events().subscribe(Some(&start)).0 else {
            panic!("the ring holds every event since the start");
        };
        let names: Vec<_> = frames.iter().map(|f| f.event.as_str()).collect();
        assert_eq!(names, vec![crate::queue::JOB_QUEUED, JOB_DONE]);
        let data: Value = serde_json::from_str(&frames[0].data).unwrap();
        assert_eq!(data, json!({"job": id, "position": 1, "kind": "render"}));
    }
}
