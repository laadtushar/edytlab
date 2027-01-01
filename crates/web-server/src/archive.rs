//! `GET /api/archive`: the open project as one ZIP (#1389).
//!
//! The archive itself is `app_core::archive`. This is the route around it
//! and its limits, as Tushar approved them on 23 Dec 2026:
//!
//! - **Same site only.** A GET passes the Origin check, and the session
//!   cookie (SameSite=Lax) rides a cross-site top-level navigation, so the
//!   route answers only when `Sec-Fetch-Site` is `same-origin` or `none`
//!   (typed into the address bar). Anything else, or no such header, is 403.
//! - **One per user, four on the server.** A second download of the same
//!   user's is 409; a fifth on the server is 503.
//! - **Bytes per day.** Each user's downloads (this route and
//!   `GET /api/exports/{name}`) count against [`Meter::Download`]. The
//!   archive's size is known before it starts, so one bigger than what is
//!   left is refused at the start (429) rather than cut halfway. The server
//!   as a whole sends at most [`DEFAULT_SERVER_GB_PER_DAY`], then 503. Both
//!   are held at the start ([`Reservation`]), so downloads started at once
//!   cannot together pass either, and what was not sent is given back: a
//!   client that stops at 99% pays for 99%.
//! - **Ends on its own.** A download stops when its client takes nothing for
//!   [`crate::files::UPLOAD_IDLE`] or reads slower than
//!   [`crate::files::MIN_UPLOAD_RATE`] (the upload rules in reverse; faster
//!   if the archive could not otherwise finish in time), after
//!   [`MAX_DOWNLOAD_TIME`], and
//!   at once when the project it reads, or the user's account, is deleted
//!   ([`Downloads::stop_project`], [`Downloads::stop`]), even while it is
//!   blocked on a client that stopped reading.
//! - **Holds nothing.** No registry lease, no lock: the plan's staged
//!   handle keeps the deleters of the project's audio away, and nothing
//!   that settles or evicts a workspace waits on a download.
//!
//! The answer is `application/zip` (the proxy compresses `text/*`, and
//! audio does not compress), `Cache-Control: no-store`, and an attachment
//! named after the project's safe name.

use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use chrono::{NaiveDate, Utc};

use crate::auth::User;
use crate::cmd::{error_body, refusal_answer};
use crate::usage::{Meter, OverBudget};
use crate::AppState;

/// GB (10⁹ bytes) the whole server may send as downloads a day unless the
/// operator sets another: three quarters of the free server's 10 TB a month
/// of outgoing data (about 333 GB a day; Oracle's Always Free resources
/// page), leaving room for everything else the server sends.
pub const DEFAULT_SERVER_GB_PER_DAY: u32 = 250;

/// Downloads that may run at once on the server.
pub const MAX_AT_ONCE: usize = 4;

/// The longest one download runs.
pub const MAX_DOWNLOAD_TIME: Duration = Duration::from_secs(2 * 60 * 60);

/// How often a send blocked on a slow client looks at the stop flag and
/// the time cap.
const STOP_POLL: Duration = Duration::from_millis(250);

/// What `Sec-Fetch-Site` may say.
const SAME_SITE: [&str; 2] = ["same-origin", "none"];

/// The process's downloads: who has one running, and what the server sent
/// today.
pub struct Downloads {
    inner: Mutex<Inner>,
    /// Bytes the server may send a day; `None` is no limit.
    server_bytes: Option<u64>,
    /// The most one download runs.
    max_time: Duration,
    /// How long a send may wait on a client that takes nothing
    /// ([`crate::files::UPLOAD_IDLE`], shorter in tests).
    idle: Duration,
}

struct Inner {
    /// Each user's running download: its stop flag and the project folder
    /// it reads.
    running: HashMap<String, (Arc<AtomicBool>, PathBuf)>,
    /// The UTC day `sent` counts.
    day: Option<NaiveDate>,
    /// Bytes sent as downloads today, all users.
    sent: u64,
}

impl Default for Downloads {
    fn default() -> Self {
        Self::new(
            Some(u64::from(DEFAULT_SERVER_GB_PER_DAY) * 1_000_000_000),
            MAX_DOWNLOAD_TIME,
        )
    }
}

/// Why a download may not start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Busy {
    /// The user has one running.
    Mine,
    /// The server has [`MAX_AT_ONCE`] running.
    Server,
}

impl Downloads {
    /// Downloads with `server_bytes` a day for the whole server and
    /// `max_time` for each.
    pub fn new(server_bytes: Option<u64>, max_time: Duration) -> Self {
        Self {
            inner: Mutex::new(Inner {
                running: HashMap::new(),
                day: None,
                sent: 0,
            }),
            server_bytes,
            max_time,
            idle: crate::files::UPLOAD_IDLE,
        }
    }

    /// The same, giving up on a client that takes nothing for `idle`.
    pub fn with_idle(mut self, idle: Duration) -> Self {
        self.idle = idle;
        self
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let today = Utc::now().date_naive();
        if inner.day != Some(today) {
            inner.day = Some(today);
            inner.sent = 0;
        }
        inner
    }

    /// A place for `user`'s download of the project in `project`, held until
    /// the ticket is dropped.
    pub fn start(self: &Arc<Self>, user: &str, project: &Path) -> Result<Ticket, Busy> {
        let mut inner = self.lock();
        if inner.running.contains_key(user) {
            return Err(Busy::Mine);
        }
        if inner.running.len() >= MAX_AT_ONCE {
            return Err(Busy::Server);
        }
        let stop = Arc::new(AtomicBool::new(false));
        inner
            .running
            .insert(user.to_owned(), (Arc::clone(&stop), project.to_owned()));
        Ok(Ticket {
            downloads: Arc::clone(self),
            user: user.to_owned(),
            stop,
            deadline: Instant::now() + self.max_time,
            idle: self.idle,
        })
    }

    /// Stop `user`'s running download, if any: their account is being
    /// deleted.
    pub fn stop(&self, user: &str) {
        if let Some((stop, _)) = self.lock().running.get(user) {
            stop.store(true, Ordering::SeqCst);
        }
    }

    /// Stop `user`'s running download if it reads the project in `project`,
    /// which is being deleted; a download of another project goes on (#1396).
    pub fn stop_project(&self, user: &str, project: &Path) {
        if let Some((stop, _)) = self
            .lock()
            .running
            .get(user)
            .filter(|(_, reading)| reading == project)
        {
            stop.store(true, Ordering::SeqCst);
        }
    }

    /// Hold `bytes` of today's server allowance, or refuse if they do not
    /// fit. Checked and taken under one lock, so downloads started at once
    /// cannot together pass a check each passes alone.
    fn reserve(&self, bytes: u64) -> bool {
        let mut inner = self.lock();
        if self
            .server_bytes
            .is_some_and(|cap| inner.sent.saturating_add(bytes) > cap)
        {
            return false;
        }
        inner.sent = inner.sent.saturating_add(bytes);
        true
    }

    /// Count `bytes` sent past a reservation, cap or not.
    fn reserve_anyway(&self, bytes: u64) {
        let mut inner = self.lock();
        inner.sent = inner.sent.saturating_add(bytes);
    }

    /// Give back `bytes` held and not sent, if still the same day.
    fn release(&self, bytes: u64, day: NaiveDate) {
        let mut inner = self.lock();
        if inner.day == Some(day) {
            inner.sent = inner.sent.saturating_sub(bytes);
        }
    }

    /// Bytes the server sent or holds for running downloads today, all users.
    pub fn sent_today(&self) -> u64 {
        self.lock().sent
    }
}

/// One user's running download. Dropping it frees the place.
pub struct Ticket {
    downloads: Arc<Downloads>,
    user: String,
    stop: Arc<AtomicBool>,
    deadline: Instant,
    idle: Duration,
}

impl Ticket {
    /// Why the download must end now, if it must.
    pub fn why_stop(&self) -> Option<&'static str> {
        if self.stop.load(Ordering::SeqCst) {
            Some("the download was stopped: the project or account is being deleted")
        } else if Instant::now() >= self.deadline {
            Some("the download ran past its time limit")
        } else {
            None
        }
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let mut inner = self.downloads.lock();
        // Only this ticket's own entry: a newer download of the user's
        // cannot have started while this one held the place.
        if inner
            .running
            .get(&self.user)
            .is_some_and(|(s, _)| Arc::ptr_eq(s, &self.stop))
        {
            inner.running.remove(&self.user);
        }
    }
}

/// A download's bytes, held against the user's daily allowance and the
/// server's before a byte is sent, so downloads started at once cannot
/// together go past either. What was not sent is given back when it is
/// dropped: a client that stops at 99% pays for 99%.
pub struct Reservation {
    usage: Arc<crate::usage::UsageLedger>,
    downloads: Arc<Downloads>,
    user: String,
    held: u64,
    sent: u64,
    at: chrono::DateTime<Utc>,
}

impl Reservation {
    /// Hold `bytes` for `user`, or the answer that refuses the download:
    /// 429 past their allowance, 503 past the server's.
    pub fn take(state: &AppState, user: &str, bytes: u64) -> Result<Self, Response> {
        let at = Utc::now();
        if let Err(over) = state.usage.charge(user, Meter::Download, bytes as f64) {
            return Err(over_allowance(state, user, &over));
        }
        if !state.downloads.reserve(bytes) {
            state
                .usage
                .refund_charged_at(user, Meter::Download, bytes as f64, at);
            return Err(server_busy());
        }
        Ok(Self {
            usage: Arc::clone(&state.usage),
            downloads: Arc::clone(&state.downloads),
            user: user.to_owned(),
            held: bytes,
            sent: 0,
            at,
        })
    }

    /// Count `n` bytes sent. Past what was held (never, for a length known
    /// up front), the rest is charged as it goes.
    pub fn sent(&mut self, n: u64) {
        let before = self.sent;
        self.sent = self.sent.saturating_add(n);
        let over = self.sent.saturating_sub(self.held.max(before));
        if over > 0 {
            self.usage.record(&self.user, Meter::Download, over as f64);
            self.downloads.reserve_anyway(over);
        }
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let unsent = self.held.saturating_sub(self.sent);
        if unsent > 0 {
            self.usage
                .refund_charged_at(&self.user, Meter::Download, unsent as f64, self.at);
            self.downloads.release(unsent, self.at.date_naive());
        }
    }
}

/// Whether the request came from this site's own page, or was typed in.
pub fn same_site(req: &Request) -> bool {
    req.headers()
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| SAME_SITE.contains(&v))
}

/// `GET /api/archive`.
pub async fn download(
    State(state): State<AppState>,
    Extension(User(user)): Extension<User>,
    req: Request,
) -> Response {
    if !same_site(&req) {
        tools::counters::refused("archive_cross_site");
        return error_body(
            StatusCode::FORBIDDEN,
            "download the project from its own page",
        )
        .into_response();
    }
    // Let go at once: a download holds no lease (module docs).
    let entry = match state.registry.existing(&user) {
        Ok(lease) => lease.handle(),
        Err(refusal) => return refusal_answer(&refusal),
    };
    let workspace = entry.workspace();
    let (Some(store), Some(dir)) = (
        workspace.store_handle(),
        workspace
            .project_dir
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone(),
    ) else {
        return error_body(StatusCode::CONFLICT, "open a project first").into_response();
    };
    drop(entry);
    if let Err(over) = state.usage.check(&user, Meter::Download) {
        return over_allowance(&state, &user, &over);
    }
    let ticket = match state.downloads.start(&user, &dir) {
        Ok(ticket) => ticket,
        Err(Busy::Mine) => {
            tools::counters::refused("archive_running");
            return error_body(
                StatusCode::CONFLICT,
                "a download of yours is already running; wait for it to finish",
            )
            .into_response();
        }
        Err(Busy::Server) => return server_busy(),
    };

    let planned = tokio::task::spawn_blocking(move || {
        let name = app_core::project::read_meta(&dir).name;
        app_core::archive::plan_archive(&store, &name)
    })
    .await;
    let plan = match planned {
        Ok(Ok(plan)) => plan,
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "could not plan a project archive");
            return error_body(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not put the project together for download",
            )
            .into_response();
        }
        Err(e) => {
            tracing::error!(error = %e, "a project archive's plan failed");
            return error_body(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not put the project together for download",
            )
            .into_response();
        }
    };
    let reservation = match Reservation::take(&state, &user, plan.bytes()) {
        Ok(r) => r,
        Err(refused) => return refused,
    };

    let disposition = format!("attachment; filename=\"{}.zip\"", plan.top());
    let floor =
        crate::files::MIN_UPLOAD_RATE.max(plan.bytes() / state.downloads.max_time.as_secs().max(1));
    let (tx, rx) = tokio::sync::mpsc::channel::<io::Result<Bytes>>(4);
    // How a stopped archive ends the body: never by a send that could wait on
    // a client that stopped reading, but by this, which the body checks
    // before anything queued (Tushar's limits: a stalled client must give its
    // place back).
    let (abort, aborted) = tokio::sync::oneshot::channel::<io::Error>();
    let handle = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let mut reservation = reservation;
        let mut out = Sender {
            tx,
            handle,
            ticket: &ticket,
            started: Instant::now(),
            written: 0,
            floor,
        };
        let result = plan.write_to(&mut out, |n| {
            reservation.sent(n);
            Ok(())
        });
        // The places and the bytes are given back first, whatever the
        // client does next: the bytes before the place, so a download
        // started the moment the place is free sees the allowance already
        // refunded.
        drop(out);
        drop(reservation);
        drop(ticket);
        match result {
            Ok(report) => tracing::info!(
                files = report.files,
                bytes = report.bytes,
                "project archive sent"
            ),
            Err(e) => {
                tracing::info!(error = %e, "a project archive stopped");
                // The body ends with an error, so the browser shows a failed
                // download rather than a short ZIP. Never blocks.
                let _ = abort.send(e);
            }
        }
    });

    let stream = futures_util::stream::unfold(BodyState::Live(rx, aborted), |state| async move {
        match state {
            BodyState::Live(mut rx, mut aborted) => tokio::select! {
                biased;
                stopped = &mut aborted => match stopped {
                    // Stopped: end the body with the error, ahead of anything queued.
                    Ok(e) => Some((Err(e), BodyState::Done)),
                    // Finished: the abort was dropped unsent; send what is queued.
                    Err(_) => rx.recv().await.map(|item| (item, BodyState::Draining(rx))),
                },
                item = rx.recv() => match item {
                    Some(item) => Some((item, BodyState::Live(rx, aborted))),
                    // The writer let go: it either finished or sends its error now.
                    None => aborted.await.ok().map(|e| (Err(e), BodyState::Done)),
                },
            },
            BodyState::Draining(mut rx) => {
                rx.recv().await.map(|item| (item, BodyState::Draining(rx)))
            }
            BodyState::Done => None,
        }
    });
    let mut res = Response::new(Body::from_stream(stream));
    let headers = res.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/zip"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if let Ok(d) = HeaderValue::from_str(&disposition) {
        headers.insert(header::CONTENT_DISPOSITION, d);
    }
    res
}

/// Where a download's body is: still being written, finished with chunks
/// still queued, or ended.
enum BodyState {
    Live(
        tokio::sync::mpsc::Receiver<io::Result<Bytes>>,
        tokio::sync::oneshot::Receiver<io::Error>,
    ),
    Draining(tokio::sync::mpsc::Receiver<io::Result<Bytes>>),
    Done,
}

/// 429 with the download meter's body.
pub fn over_allowance(state: &AppState, user: &str, over: &OverBudget) -> Response {
    tools::counters::refused("download_allowance");
    (
        StatusCode::TOO_MANY_REQUESTS,
        Json(state.usage.refusal_body(user, over)),
    )
        .into_response()
}

/// 503: the server's downloads are full for now or for today.
pub fn server_busy() -> Response {
    tools::counters::refused("download_server_busy");
    let mut res = error_body(
        StatusCode::SERVICE_UNAVAILABLE,
        "the server is sending as many downloads as it can; try again later",
    )
    .into_response();
    res.headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("600"));
    res
}

/// The archive's writer: each write goes to the response body. A send that
/// waits on a client that stopped reading still ends when the download is
/// stopped or runs out of time, and a client that went away ends it.
struct Sender<'a> {
    tx: tokio::sync::mpsc::Sender<io::Result<Bytes>>,
    handle: tokio::runtime::Handle,
    ticket: &'a Ticket,
    started: Instant,
    written: u64,
    /// The slowest average read allowed after the grace, in bytes a second:
    /// [`crate::files::MIN_UPLOAD_RATE`], or whatever finishes this archive
    /// within its time limit if that is more, so slow readers cannot hold
    /// the server's places for the whole limit.
    floor: u64,
}

impl Sender<'_> {
    fn too_slow(&self) -> bool {
        let Some(after) = self.started.elapsed().checked_sub(crate::files::RATE_GRACE) else {
            return false;
        };
        self.written < after.as_secs().saturating_mul(self.floor)
    }
}

impl Write for Sender<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // The upload rules in reverse: a client that takes nothing for
        // `UPLOAD_IDLE`, or reads slower than `MIN_UPLOAD_RATE` on average,
        // gives its place back.
        let waiting = Instant::now();
        loop {
            if let Some(why) = self.ticket.why_stop() {
                return Err(io::Error::other(why));
            }
            if waiting.elapsed() >= self.ticket.idle || self.too_slow() {
                tools::counters::refused("download_stalled");
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the client stopped reading or read too slowly",
                ));
            }
            let poll = STOP_POLL.min(self.ticket.idle);
            let reserved = self
                .handle
                .block_on(async { tokio::time::timeout(poll, self.tx.reserve()).await });
            match reserved {
                Ok(Ok(permit)) => {
                    permit.send(Ok(Bytes::copy_from_slice(buf)));
                    self.written += buf.len() as u64;
                    return Ok(buf.len());
                }
                Ok(Err(_)) => {
                    return Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "the client went away",
                    ))
                }
                Err(_) => continue,
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_per_user_and_four_on_the_server() {
        let d = Arc::new(Downloads::default());
        let a = d.start("ann", Path::new("/p")).unwrap();
        assert_eq!(d.start("ann", Path::new("/p")).err(), Some(Busy::Mine));
        let _b = d.start("bo", Path::new("/p")).unwrap();
        let _c = d.start("cy", Path::new("/p")).unwrap();
        let _e = d.start("di", Path::new("/p")).unwrap();
        assert_eq!(d.start("ed", Path::new("/p")).err(), Some(Busy::Server));
        drop(a);
        assert!(
            d.start("ed", Path::new("/p")).is_ok(),
            "a finished download frees its place"
        );
    }

    #[test]
    fn stop_ends_only_that_users_download() {
        let d = Arc::new(Downloads::default());
        let a = d.start("ann", Path::new("/p")).unwrap();
        let b = d.start("bo", Path::new("/p")).unwrap();
        d.stop("ann");
        assert!(a.why_stop().is_some());
        assert!(b.why_stop().is_none());
    }

    #[test]
    fn deleting_a_project_stops_only_a_download_of_that_project() {
        let d = Arc::new(Downloads::default());
        let a = d.start("ann", Path::new("/u/ann/p/one")).unwrap();
        let b = d.start("bo", Path::new("/u/ann/p/two")).unwrap();
        d.stop_project("ann", Path::new("/u/ann/p/two"));
        assert!(a.why_stop().is_none(), "another project of hers goes on");
        assert!(b.why_stop().is_none(), "another user's goes on");
        d.stop_project("ann", Path::new("/u/ann/p/one"));
        assert!(a.why_stop().is_some());
    }

    #[test]
    fn a_download_ends_at_its_time_limit() {
        let d = Arc::new(Downloads::new(None, Duration::ZERO));
        let a = d.start("ann", Path::new("/p")).unwrap();
        assert_eq!(a.why_stop(), Some("the download ran past its time limit"));
    }

    #[test]
    fn the_server_cap_holds_every_users_bytes() {
        let d = Downloads::new(Some(100), MAX_DOWNLOAD_TIME);
        assert!(d.reserve(60));
        assert!(d.reserve(30));
        assert!(!d.reserve(11), "past the cap");
        assert!(d.reserve(10));
        d.release(40, Utc::now().date_naive());
        assert_eq!(d.sent_today(), 60);
    }
}
