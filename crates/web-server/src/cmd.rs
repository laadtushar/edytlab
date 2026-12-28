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
use crate::limits::{Ask, Limited, TOO_MANY, TOO_MANY_KEY_TESTS};
use crate::policy::{policy, served, Policy};
use crate::queue::{JobQueue, Ticket};
use crate::quota::OVER_QUOTA;
use crate::registry::Refusal;
use crate::status::{is_server_command, workspace_status};
use crate::usage::{Meter, OverBudget, UsageLedger, LIMIT_REACHED};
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
    crate::counters::count_refusal(refusal);
    match refusal {
        Refusal::Busy => StatusCode::CONFLICT,
        Refusal::Full => StatusCode::SERVICE_UNAVAILABLE,
        Refusal::NotOpen => StatusCode::NOT_FOUND,
        Refusal::TooManyStreams => StatusCode::TOO_MANY_REQUESTS,
        Refusal::NoFolder => StatusCode::INTERNAL_SERVER_ERROR,
        Refusal::Waitlisted | Refusal::Deleted => StatusCode::FORBIDDEN,
    }
}

/// How long a person told the server is full is asked to wait: the room
/// comes back as someone's request ends, and the refusal says "a minute".
pub const FULL_RETRY_AFTER: u64 = 60;

/// The answer to a workspace refusal: [`refusal_status`] with the refusal's
/// text. A full server also sends `Retry-After` and `"full": true`, so the
/// page can say so above the app instead of leaving each read to fail
/// quietly (#1408).
pub fn refusal_answer(refusal: &Refusal) -> Response {
    let status = refusal_status(refusal);
    if !matches!(refusal, Refusal::Full) {
        return error_body(status, &refusal.to_string()).into_response();
    }
    let body = json!({ "error": refusal.to_string(), "full": true });
    let mut res = (status, Json(body)).into_response();
    res.headers_mut().insert(
        header::RETRY_AFTER,
        header::HeaderValue::from(FULL_RETRY_AFTER),
    );
    res
}

/// The status a failed call answers with (§2): 404 for an unknown name, 501
/// for one not served here, 400 for arguments the command does not take or a
/// project name or detail it refuses, 500 for a command that ran and failed or
/// a result that would not encode.
pub fn status_of(err: &CallError) -> StatusCode {
    // The audio budget was full (`tools::audio_budget::BUSY`, which an edit,
    // a render or a decode answers with): busy, not broken, and the room
    // comes back as other work ends. The refusal reaches here as a command's
    // text, so it is known by the one sentence every refusal shares.
    if let CallError::Failed(failed) = err {
        let text = failed.to_string();
        // Every edit slot taken for longer than a call may wait (#1340):
        // busy the same way.
        if text.contains(tools::audio_budget::BUSY) || text.contains(tools::edit_slot::BUSY) {
            return StatusCode::SERVICE_UNAVAILABLE;
        }
        // Past the whole budget (#1309): no wait makes room, so it is a
        // refusal of this request, not busy, and carries no Retry-After.
        // A render that would hold more files it can only read from their
        // start than the server allows (`audio_engine::open_sources`): the
        // project's to fix, by importing those files again, whichever
        // command's error carries it (an export's is text).
        if text.contains(tools::audio_budget::TOO_LARGE)
            || text.contains(audio_engine::open_sources::IMPORT_AGAIN)
        {
            return StatusCode::UNPROCESSABLE_ENTITY;
        }
    }
    match err {
        CallError::Unknown(_) => StatusCode::NOT_FOUND,
        CallError::NotServed(_) => StatusCode::NOT_IMPLEMENTED,
        CallError::BadArgs(_) => StatusCode::BAD_REQUEST,
        // An import that cannot start was asked for nothing to load.
        CallError::Failed(CommandError::ImportFailed(_)) => StatusCode::BAD_REQUEST,
        // A project name or detail the window cannot keep is the caller's
        // mistake, not the server's.
        CallError::Failed(CommandError::InvalidProjectMeta(_)) => StatusCode::BAD_REQUEST,
        // A track control out of range (a clip start that is not a number) is
        // a bad argument too.
        CallError::Failed(CommandError::InvalidTrackControl(_)) => StatusCode::BAD_REQUEST,
        // An edit the tool refused (a result past the track ceiling, a range
        // the track does not have): understood, and not made. Logging it as a
        // server fault hid real faults among ordinary refusals.
        CallError::Failed(CommandError::EditFailed(_)) => StatusCode::UNPROCESSABLE_ENTITY,
        // No project open (which is also what a new project with nothing in
        // it answers: the window reads it by its text as an empty list), or
        // no assistant set up yet: the state the request found, not a fault
        // (#1360). The page reads the text either way.
        CallError::Failed(
            CommandError::NoSession
            | CommandError::NoAgent
            | CommandError::NoAgentKeychainRefused(_)
            | CommandError::NoAgentChatGpt,
        ) => StatusCode::CONFLICT,
        // An id, name, path or label in the arguments that is malformed:
        // the caller's mistake (#1362, #1365).
        CallError::Failed(
            CommandError::InvalidNodeId(_)
            | CommandError::InvalidPath(_)
            | CommandError::InvalidMarker(_)
            | CommandError::InvalidSkill(_)
            | CommandError::InvalidAgentProfile(_)
            | CommandError::InvalidMcpServer(_)
            | CommandError::InvalidMemoryScope(_),
        ) => StatusCode::BAD_REQUEST,
        // A node id the caller passed that the project does not have
        // (#1362). A node missing inside the store (a damaged project) is a
        // session error and stays a fault.
        CallError::Failed(CommandError::UnknownNode(_)) => StatusCode::NOT_FOUND,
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
    answer_or_job_with(work, after, host, |_| {}, |_| None).await
}

/// [`answer_or_job`], calling `on_job` with the job's id when the work
/// becomes a job, before its `job://done` can go out. A job that fails with
/// an error `refused` makes a body for (a daily budget's refusal, which the
/// direct answer gives as 429) sends that body as its `job://done`, with its
/// status, so the page shows it as it shows the direct answer.
pub async fn answer_or_job_with<F, J, R>(
    work: F,
    after: Duration,
    host: Arc<dyn Host>,
    on_job: J,
    refused: R,
) -> Answer
where
    F: Future<Output = Result<Value, CallError>> + Send + 'static,
    J: FnOnce(&str) + Send,
    R: FnOnce(&CallError) -> Option<(StatusCode, Value)> + Send + 'static,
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
                    Err(err) => match refused(&err) {
                        Some((status, mut body)) => {
                            body["job"] = Value::String(job);
                            body["status"] = json!(status.as_u16());
                            body
                        }
                        None => {
                            crate::counters::count_failed_request(&err);
                            json!({
                                "job": job,
                                "error": err.to_string(),
                                "status": status_of(&err).as_u16(),
                            })
                        }
                    },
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
/// A render also needs render time left today (429 otherwise): a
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
            return refusal_answer(&refused);
        }
        return match state.limits.admit(&user, Ask::Light) {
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
    let (command_name, served) = match registry::find(&name) {
        None => {
            let err = CallError::Unknown(name);
            return error_body(status_of(&err), &err.to_string()).into_response();
        }
        Some(command) => {
            // Refused unless the web serves it (§8), moved or not.
            let Some(served) = served(&name) else {
                let reason = match policy(&name) {
                    Policy::Off(reason) => reason,
                    Policy::Served => unreachable!("served() and policy() read one table"),
                };
                return error_body(StatusCode::NOT_IMPLEMENTED, reason).into_response();
            };
            if matches!(command.body, registry::Body::NotMoved) {
                let err = CallError::NotServed(registry::NOT_MOVED);
                return error_body(status_of(&err), &err.to_string()).into_response();
            }
            (command.name, served)
        }
    };
    let slot = match state.limits.admit(&user, served.ask()) {
        Ok(slot) => slot,
        Err(limited) => return limited_answer(&state, &user, limited),
    };
    let mut lease = match state.registry.lease(&user) {
        Ok(lease) => lease,
        Err(refusal) => return refusal_answer(&refusal),
    };
    let mut open = app_core::open_project::project_dir(lease.workspace()).ok();
    // No project open, from a tab that has one: its workspace was evicted
    // while it idled. Open the tab's project again so this edit goes through.
    if open.is_none() && headers.contains_key(crate::projects::PROJECT_HEADER) {
        drop(lease);
        crate::projects::reopen_for_evicted_tab(&state, &user, &headers).await;
        lease = match state.registry.lease(&user) {
            Ok(lease) => lease,
            Err(refusal) => return refusal_answer(&refusal),
        };
        open = app_core::open_project::project_dir(lease.workspace()).ok();
    }
    // A tab whose project is no longer the open one would act on another.
    if let Err(text) =
        crate::projects::check_tab_project(state.registry.data(), &user, &headers, open.as_deref())
    {
        // `reload` lets the page offer a reload without matching the text.
        let body = json!({ "error": text, "reload": true });
        return (StatusCode::CONFLICT, Json(body)).into_response();
    }
    if let Err(why) = served.check_args(&mut args, open.as_deref()) {
        return error_body(StatusCode::BAD_REQUEST, &why).into_response();
    }
    if lease.quota().is_over() && !served.runs_over_quota() {
        tools::counters::refused("quota_full");
        return error_body(StatusCode::INSUFFICIENT_STORAGE, OVER_QUOTA).into_response();
    }
    if !served.runs_over_quota() && !state.registry.admission().disk_ok() {
        tools::counters::refused("disk_mark");
        return error_body(StatusCode::INSUFFICIENT_STORAGE, DISK_FULL).into_response();
    }
    let user_for_answer = user.clone();
    let mut run = if served.renders() {
        match RenderRun::begin(&state.usage, &state.renders, &user) {
            Ok(run) => Some(run),
            Err(over) => {
                let body = state.usage.refusal_body(&user, &over);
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
        let result = registry::call(&name, ws, call_host, args).await;
        crate::counters::count_command(command_name, result.is_ok());
        drop(run);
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
    let refused = {
        let (state, user) = (state.clone(), user_for_answer.clone());
        move |err: &CallError| {
            over_budget_body(&state, &user, err).map(|b| (StatusCode::TOO_MANY_REQUESTS, b))
        }
    };
    match answer_or_job_with(work, state.job_after, host, on_job, refused).await {
        Answer::Done(Ok(result)) => (StatusCode::OK, Json(result)).into_response(),
        Answer::Done(Err(err)) => {
            over_budget(&state, &user_for_answer, &err).unwrap_or_else(|| {
                crate::counters::count_failed_request(&err);
                let status = status_of(&err);
                let mut res = error_body(status, &err.to_string()).into_response();
                if status == StatusCode::SERVICE_UNAVAILABLE {
                    res.headers_mut().insert(
                        header::RETRY_AFTER,
                        header::HeaderValue::from(retry_after(&err)),
                    );
                }
                res
            })
        }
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
    ticket: Ticket,
    kind: &'static str,
}

impl RenderRun {
    /// Refuses a user with no render time left today, then joins the
    /// line; a refused render takes no place. The render itself is charged
    /// where it happens, by the workspace's meter, clamped to the session.
    fn begin(usage: &UsageLedger, renders: &JobQueue, user: &str) -> Result<Self, OverBudget> {
        usage.check(user, Meter::Render)?;
        Ok(Self {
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
}

/// Seconds a busy answer tells the caller to wait: an edit slot frees in
/// seconds (most edits take under one, #1340), the audio budget in about a
/// minute.
pub const EDIT_SLOT_RETRY_AFTER: u64 = 5;

fn retry_after(err: &CallError) -> u64 {
    if err.to_string().contains(tools::edit_slot::BUSY) {
        EDIT_SLOT_RETRY_AFTER
    } else {
        crate::files::NO_ROOM_RETRY_AFTER
    }
}

/// A command that failed because its work went past one of the user's
/// daily budgets (the workspace's render meter refused it in the audio
/// engine, or its edit meter a tool it ran, #1340) answers like a refusal
/// before it ran: 429 with that meter's budget body. The meter is the one
/// the sentence names.
fn over_budget(state: &AppState, user: &str, err: &CallError) -> Option<Response> {
    let body = over_budget_body(state, user, err)?;
    Some((StatusCode::TOO_MANY_REQUESTS, Json(body)).into_response())
}

/// The 429 body of [`over_budget`]: the meter's budget body with the error's
/// own sentence. Also the `job://done` of a render that became a job and was
/// stopped partway when the day's time ran out.
fn over_budget_body(state: &AppState, user: &str, err: &CallError) -> Option<Value> {
    let text = err.to_string();
    let meter = Meter::ALL
        .into_iter()
        .find(|m| text.contains(&format!("{} {LIMIT_REACHED}", m.name())))?;
    let budget = state.usage.budgets().of(meter)?;
    let over = OverBudget {
        meter,
        left: state.usage.left(user, meter).unwrap_or(0.0),
        budget,
    };
    let mut body = state.usage.refusal_body(user, &over);
    body["error"] = Value::String(text);
    Some(body)
}

/// The answer to a request the rate limits refused: 429 with `Retry-After`
/// when over the rate or past the day's key tests, 409 when the same kind of
/// work is already running.
pub(crate) fn limited_answer(state: &AppState, user: &str, limited: Limited) -> Response {
    match limited {
        Limited::Rate => {
            tools::counters::refused("rate");
            let wait = state.limits.retry_after(user).as_secs().max(1);
            let mut res = error_body(StatusCode::TOO_MANY_REQUESTS, TOO_MANY).into_response();
            res.headers_mut()
                .insert(header::RETRY_AFTER, header::HeaderValue::from(wait));
            res
        }
        Limited::Busy(kind) => {
            tools::counters::bump("refused_one_at_a_time", kind.name());
            error_body(StatusCode::CONFLICT, kind.busy_text()).into_response()
        }
        Limited::KeyTests => {
            tools::counters::refused("key_tests");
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

    /// A refused edit is the caller's to act on: a track control out of range
    /// is a bad request, and an edit the tool would not make (one past the
    /// track ceiling) is 422, not a server fault.
    #[test]
    fn a_refused_edit_is_not_a_server_fault() {
        let control = CallError::Failed(CommandError::InvalidTrackControl("start".into()));
        assert_eq!(status_of(&control), StatusCode::BAD_REQUEST);
        let refused = CallError::Failed(CommandError::EditFailed("too long".into()));
        assert_eq!(status_of(&refused), StatusCode::UNPROCESSABLE_ENTITY);
        let too_many =
            CallError::Failed(CommandError::Engine(audio_engine::Error::TooManySources {
                max: 64,
            }));
        assert_eq!(status_of(&too_many), StatusCode::UNPROCESSABLE_ENTITY);
        let export = CallError::Failed(CommandError::RenderFailed(
            audio_engine::Error::TooManySources { max: 64 }.to_string(),
        ));
        assert_eq!(status_of(&export), StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[test]
    fn work_past_the_whole_audio_budget_is_refused_not_busy() {
        for err in [
            CommandError::EditFailed(tools::audio_budget::TOO_LARGE.into()),
            CommandError::Engine(audio_engine::Error::TooLarge),
            CommandError::MissingAudio(format!("track 0: {}", tools::audio_budget::TOO_LARGE)),
        ] {
            assert_eq!(
                status_of(&CallError::Failed(err)),
                StatusCode::UNPROCESSABLE_ENTITY
            );
        }
    }

    #[test]
    fn a_full_audio_budget_answers_busy_not_broken() {
        for err in [
            CommandError::EditFailed(tools::audio_budget::BUSY.into()),
            CommandError::Engine(audio_engine::Error::NoRoom),
        ] {
            assert_eq!(
                status_of(&CallError::Failed(err)),
                StatusCode::SERVICE_UNAVAILABLE
            );
        }
    }

    /// A busy edit slot answers 503 with a short Retry-After, as a slot
    /// frees in seconds; a full audio budget keeps its minute (#1340).
    #[test]
    fn a_busy_edit_slot_says_retry_in_seconds() {
        let slot = CallError::Failed(CommandError::EditFailed(format!(
            "drawing lane 1: {}; try again in a few seconds",
            tools::edit_slot::BUSY
        )));
        assert_eq!(status_of(&slot), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(retry_after(&slot), EDIT_SLOT_RETRY_AFTER);
        let budget = CallError::Failed(CommandError::Engine(audio_engine::Error::NoRoom));
        assert_eq!(retry_after(&budget), crate::files::NO_ROOM_RETRY_AFTER);
    }

    #[test]
    fn a_bad_id_name_or_path_is_the_callers_mistake_not_a_fault() {
        for err in [
            CommandError::InvalidNodeId("not-hex".into()),
            CommandError::InvalidPath("skill `x` not found".into()),
            CommandError::InvalidMarker("x".into()),
            CommandError::InvalidSkill("../x".into()),
            CommandError::InvalidAgentProfile("x".into()),
            CommandError::InvalidMcpServer("x".into()),
            CommandError::InvalidMemoryScope("x".into()),
        ] {
            let text = err.to_string();
            assert_eq!(
                status_of(&CallError::Failed(err)),
                StatusCode::BAD_REQUEST,
                "{text}"
            );
        }
        let unknown = CommandError::UnknownNode("00".into());
        assert_eq!(
            status_of(&CallError::Failed(unknown)),
            StatusCode::NOT_FOUND
        );
        // A node missing inside the store is damage: a fault, like every
        // other session error.
        let damaged = CommandError::Session(session::Error::NodeNotFound("00".into()));
        assert_eq!(
            status_of(&CallError::Failed(damaged)),
            StatusCode::INTERNAL_SERVER_ERROR
        );
        let io = CommandError::Session(session::Error::Io(std::io::Error::other("disk")));
        assert_eq!(
            status_of(&CallError::Failed(io)),
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }

    #[test]
    fn no_project_open_or_no_assistant_is_a_conflict_not_a_fault() {
        for err in [
            CommandError::NoSession,
            CommandError::NoAgent,
            CommandError::NoAgentChatGpt,
            CommandError::NoAgentKeychainRefused("locked".into()),
        ] {
            let text = err.to_string();
            let status = status_of(&CallError::Failed(err));
            assert_eq!(status, StatusCode::CONFLICT, "{text}");
        }
        // The text the window reads stays the error's own.
        assert_eq!(
            CallError::Failed(CommandError::NoSession).to_string(),
            "no session loaded; call open_project first"
        );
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

    /// A user with no render time left is refused before the render
    /// joins the line; with any left, it joins (the render is charged by
    /// the workspace's meter where it happens).
    #[test]
    fn a_user_with_nothing_left_is_refused_and_takes_no_place() {
        let usage = ledger(1.0);
        let line = JobQueue::new("render", 1);
        let run = RenderRun::begin(&usage, &line, "dana").expect("minutes left");
        assert_eq!(run.ticket.position(), 0);
        drop(run);
        usage.record("dana", Meter::Render, 60.0);
        let over = RenderRun::begin(&usage, &line, "dana")
            .err()
            .expect("none left");
        assert_eq!(over.left, 0.0);
        assert_eq!(line.waiting(), 0);
        assert!(RenderRun::begin(&usage, &line, "eve").is_ok(), "per user");
    }

    /// A render the meter refused mid-command answers 429 with the budget
    /// body; any other failure keeps its own status.
    #[test]
    fn a_render_refused_by_the_meter_answers_429() {
        let mut state = AppState::new(Arc::new(crate::WorkspaceRegistry::new(
            crate::registry::Limits::default(),
            None,
        )));
        state.usage = ledger(1.0);
        let meter = crate::usage::UserRenderMeter::new(Arc::clone(&state.usage), "dana");
        state.usage.record("dana", Meter::Render, 60.0);
        let refused = audio_engine::meter::RenderMeter::check(&meter).unwrap_err();
        // A render stopped partway says so, and answers the same way.
        let stopped = audio_engine::meter::RenderMeter::stopped(&meter, 12.0);
        for sentence in [refused, stopped] {
            let err = CallError::Failed(app_core::error::CommandError::Engine(
                audio_engine::Error::OverBudget(sentence),
            ));
            let res = over_budget(&state, "dana", &err).expect("a budget refusal");
            assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
        }
        let other = CallError::Failed(app_core::error::CommandError::NoSession);
        assert!(over_budget(&state, "dana", &other).is_none());
    }

    /// A render that outlived the answer window and was then stopped partway
    /// sends a `job://done` that answers as the direct refusal does: status
    /// 429 with the render budget's `limit` and `resetsAt`, not a 500.
    #[tokio::test]
    async fn a_job_stopped_partway_by_the_meter_is_done_with_429() {
        let mut state = AppState::new(Arc::new(crate::WorkspaceRegistry::new(
            crate::registry::Limits::default(),
            None,
        )));
        state.usage = ledger(1.0);
        let meter = crate::usage::UserRenderMeter::new(Arc::clone(&state.usage), "dana");
        state.usage.record("dana", Meter::Render, 60.0);
        let sentence = audio_engine::meter::RenderMeter::stopped(&meter, 12.0);
        let work = async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            Err(CallError::Failed(app_core::error::CommandError::Engine(
                audio_engine::Error::OverBudget(sentence),
            )))
        };
        let host = Arc::new(ServerHost::default());
        let start = host.events().latest_id();
        let to: Arc<dyn Host> = host.clone();
        let refused = {
            let state = state.clone();
            move |err: &CallError| {
                over_budget_body(&state, "dana", err).map(|b| (StatusCode::TOO_MANY_REQUESTS, b))
            }
        };
        let Answer::Job(id) =
            answer_or_job_with(work, Duration::from_millis(5), to, |_| {}, refused).await
        else {
            panic!("expected a job");
        };
        let mut done = None;
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(10)).await;
            let crate::events::Catchup::Replay(frames) = host.events().subscribe(Some(&start)).0
            else {
                panic!("the ring holds every event since the start");
            };
            if let Some(f) = frames.iter().find(|f| f.event == JOB_DONE) {
                done = Some(serde_json::from_str::<Value>(&f.data).unwrap());
                break;
            }
        }
        let done = done.expect("job://done");
        assert_eq!(done["job"], id.as_str());
        assert_eq!(done["status"], 429, "{done}");
        assert_eq!(done["limit"], "render", "{done}");
        assert!(done["resetsAt"].is_string(), "{done}");
        let error = done["error"].as_str().expect("the sentence");
        assert!(error.contains(LIMIT_REACHED), "{error}");
    }

    /// A window edit whose tool the editing meter refused (#1340) answers
    /// 429 with the editing budget's body, not the render meter's.
    #[tokio::test]
    async fn an_edit_refused_by_the_editing_meter_answers_429_naming_it() {
        let mut state = AppState::new(Arc::new(crate::WorkspaceRegistry::new(
            crate::registry::Limits::default(),
            None,
        )));
        state.usage = Arc::new(UsageLedger::new(
            crate::usage::Budgets {
                edit: Some(60.0),
                download: None,
                ..crate::usage::Budgets::default()
            },
            None,
        ));
        state.usage.record("dana", Meter::Edit, 60.0);
        let meter = crate::usage::UserEditMeter::new(Arc::clone(&state.usage), "dana");
        let sentence = tools::edit_slot::EditMeter::check(&meter).unwrap_err();
        assert!(sentence.contains("resets at midnight UTC"), "{sentence}");
        let err = CallError::Failed(app_core::error::CommandError::EditFailed(sentence));
        let res = over_budget(&state, "dana", &err).expect("a budget refusal");
        assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
        let body: Value = serde_json::from_slice(
            &axum::body::to_bytes(res.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(body["limit"], "editing");
        assert!(body["resetsAt"].is_string(), "{body}");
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
        let mut run = RenderRun::begin(&usage, &line, "dana").expect("in budget");
        let on_job = job_hooks(Arc::clone(&host), "render_range".into(), Some(run.place()));
        let work = async move {
            run.turn().await;
            drop(run);
            Ok(json!({"warnings": []}))
        };
        let to: Arc<dyn Host> = host.clone();
        let Answer::Job(id) =
            answer_or_job_with(work, Duration::from_millis(10), to, on_job, |_| None).await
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
