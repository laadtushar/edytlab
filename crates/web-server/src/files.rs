//! Files over HTTP (ADR 0013 §2 "`fileUrl`" and "Dialogs and drops", §4
//! "Uploads are imported, not referenced", §7 "Uploads").
//!
//! - `GET /api/file?p=<path>`: a file the workspace's commands named,
//!   checked again at every request against the folders the workspace was
//!   granted ([`readable`]), served with byte ranges for WaveSurfer and
//!   `<audio>`.
//! - `PUT /api/uploads/{name}`: the body is staged with a size count, its
//!   header is read before any decode, and the audio is written into the
//!   open project's audio store ([`tools::tool::load::import_into_project`]),
//!   so the path handed back to `batch_load` is the store's own file.
//! - `GET /api/exports/{name}`: a file in the open project's `exports/`, as
//!   an attachment.

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Path as UrlPath, Query, Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::json;
use tokio::io::AsyncWriteExt;
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::auth::User;
use crate::cmd::{error_body, refusal_answer};
use crate::limits::{Ask, Exclusive};
use crate::quota::OVER_QUOTA;
use crate::registry::{Entry, Lease};
use crate::usage::{Meter, OverBudget, UsageLedger};
use crate::AppState;

/// Remove the staging files exports left in every project's `exports/`
/// folder when a server stopped mid-export (`tools::whole_file`), and
/// answer how many. Run at start, before any workspace exists, so no export
/// is writing one. Only a regular file named as a staging file goes; a link
/// is never followed, whether it is the file, the `exports/` folder or a
/// project folder.
pub fn clear_export_staging(root: &crate::registry::DataRoot) -> usize {
    let real_dir = |p: &Path| p.symlink_metadata().is_ok_and(|m| m.is_dir());
    let entries = |p: &Path| {
        std::fs::read_dir(p)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|e| e.path())
    };
    let mut cleared = 0;
    for user in entries(&root.users_dir()).filter(|p| real_dir(p)) {
        let projects = user.join(crate::projects::PROJECTS_DIR);
        if !real_dir(&projects) {
            continue;
        }
        for project in entries(&projects).filter(|p| real_dir(p)) {
            let exports = project.join(crate::policy::EXPORTS);
            if !real_dir(&exports) {
                continue;
            }
            for file in entries(&exports) {
                let staged = file
                    .file_name()
                    .is_some_and(tools::whole_file::is_staging_name)
                    && file.symlink_metadata().is_ok_and(|m| m.is_file());
                if staged && std::fs::remove_file(&file).is_ok() {
                    cleared += 1;
                }
            }
        }
    }
    cleared
}

/// The largest upload, in bytes (§7: about 47 minutes of 48 kHz stereo
/// 16-bit WAV). A starting value to tune.
pub const MAX_UPLOAD_BYTES: u64 = 512 * 1024 * 1024;

/// The sample rates an upload may have (§7, "sensible").
pub const UPLOAD_RATES: std::ops::RangeInclusive<u32> = 8_000..=384_000;

/// The channel counts an upload may have.
pub const UPLOAD_CHANNELS: std::ops::RangeInclusive<u16> = 1..=8;

/// The folders under a project's `.audiograph/` that the page may read: the
/// audio store's (clips play from them) and the preview caches. Everything
/// else there (the history, the head, locks, the model caches) is the
/// server's.
fn readable_store_folders() -> impl Iterator<Item = &'static str> {
    session::audio_store::AudioFolder::ALL
        .iter()
        .map(|f| f.name())
        .chain(tools::preview_cache::CACHE_DIRS)
}

/// Names whose bytes are a hash of their content, so a cached copy is never
/// stale: the audio store's folders and the preview caches.
fn content_named(real: &Path) -> bool {
    real.components().any(|c| {
        let name = c.as_os_str();
        readable_store_folders().any(|f| name == f)
    })
}

/// The real path of `path` if the page may read it: it canonicalises to a
/// file under a folder in `granted` (or is a granted file), and if it lies
/// in a project's `.audiograph/`, it is in one of
/// [`readable_store_folders`]. Judged by where the path lands, so `..`, an
/// encoded dot and a link out are refused by the same check.
pub fn readable(granted: &[PathBuf], path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || tools::confine::spelled_as_folder(&path.to_string_lossy()) {
        return None;
    }
    let real = path.canonicalize().ok()?;
    let under = granted.iter().find_map(|root| {
        let root = root.canonicalize().ok()?;
        real.strip_prefix(&root)
            .ok()
            .map(|rest| (root.clone(), rest.to_path_buf()))
    })?;
    let (root, rest) = under;
    // A project's exports are downloads, charged to the daily allowance
    // (`GET /api/exports/{name}`, #1389): not read here for nothing.
    if rest.components().next().map(Component::as_os_str) == Some(std::ffi::OsStr::new("exports")) {
        return None;
    }
    // A `.audiograph` anywhere from the granted root down: only the
    // store's audio and the caches. A root granted inside it (a preview
    // cache) is already one of those.
    let mut parts = root
        .components()
        .chain(rest.components())
        .map(Component::as_os_str)
        .skip_while(|c| *c != session::STORE_DIR);
    if parts.next().is_some() {
        let folder = parts.next()?;
        if !readable_store_folders().any(|f| folder == f) {
            return None;
        }
    }
    real.is_file().then_some(real)
}

/// Whether `path` names something under a granted folder, by its spelling
/// alone: a missing file there is a 404, anywhere else a 403, so the route
/// says nothing about what exists outside the user's folders.
fn spelled_under(granted: &[PathBuf], path: &Path) -> bool {
    path.is_absolute()
        && !path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        && granted.iter().any(|root| path.starts_with(root))
}

/// The user's live workspace, held busy, without making one: a read or an
/// upload needs a workspace a command already opened (`registry.existing`).
fn lease_of(state: &AppState, user: &str) -> Result<Lease, Response> {
    state
        .registry
        .existing(user)
        .map_err(|refusal| refusal_answer(&refusal))
}

/// As [`lease_of`], let go at once: a read only needs the folders granted
/// now, and a long download must not keep the user's next `open_project`
/// or project delete waiting.
fn entry_of(state: &AppState, user: &str) -> Result<std::sync::Arc<Entry>, Response> {
    lease_of(state, user).map(|lease| lease.handle())
}

fn open_project_dir(entry: &Entry) -> Option<PathBuf> {
    entry
        .workspace()
        .project_dir
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// `?p=` of the file route.
#[derive(Deserialize)]
pub struct FileQuery {
    p: String,
}

/// `GET /api/file?p=<path>`.
pub async fn file(
    State(state): State<AppState>,
    Extension(User(user)): Extension<User>,
    Query(FileQuery { p }): Query<FileQuery>,
    req: Request,
) -> Response {
    let entry = match entry_of(&state, &user) {
        Ok(entry) => entry,
        Err(refused) => return refused,
    };
    if p.contains('\0') {
        return error_body(StatusCode::BAD_REQUEST, "the path holds a NUL").into_response();
    }
    let granted = entry.host().granted();
    drop(entry);
    let path = PathBuf::from(&p);
    // Canonicalising touches the disk: off the async workers.
    let found = tokio::task::spawn_blocking(move || match readable(&granted, &path) {
        Some(real) => Ok(real),
        None if spelled_under(&granted, &path) && !path.exists() => Err(StatusCode::NOT_FOUND),
        None => Err(StatusCode::FORBIDDEN),
    })
    .await
    .unwrap_or(Err(StatusCode::INTERNAL_SERVER_ERROR));
    let real = match found {
        Ok(real) => real,
        Err(StatusCode::NOT_FOUND) => {
            return error_body(StatusCode::NOT_FOUND, "no such file").into_response()
        }
        Err(StatusCode::FORBIDDEN) => {
            return error_body(StatusCode::FORBIDDEN, "this file is not in your projects")
                .into_response()
        }
        Err(status) => return error_body(status, "the file lookup failed").into_response(),
    };
    let cache = if content_named(&real) {
        "private, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    serve(&real, req, cache, None).await
}

/// Serves `real` for `req`, with its `Range` and `If-Range` honoured.
///
/// `ServeFile` answers `Range` (206, 416, `Accept-Ranges`) but ignores
/// `If-Range`, so that is done here (RFC 9110 §13.1.5): the range is served
/// only when the validator is the file's `Last-Modified` exactly; this route
/// sends no `ETag`, so an entity tag never matches and the whole file is
/// sent, which is what a client holding a stale copy needs.
async fn serve(
    real: &Path,
    mut req: Request,
    cache: &str,
    disposition: Option<String>,
) -> Response {
    if let Some(validator) = req.headers().get(header::IF_RANGE).cloned() {
        let current = tokio::fs::metadata(real)
            .await
            .and_then(|m| m.modified())
            .map(httpdate::fmt_http_date)
            .ok();
        if current.as_deref() != validator.to_str().ok() {
            req.headers_mut().remove(header::RANGE);
        }
    }
    let res = match ServeFile::new(real).oneshot(req).await {
        Ok(res) => res.map(Body::new),
        Err(e) => match e {},
    };
    let mut res = res.into_response();
    let headers = res.headers_mut();
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_str(cache).expect("ascii"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if let Some(d) = disposition.and_then(|d| HeaderValue::from_str(&d).ok()) {
        headers.insert(header::CONTENT_DISPOSITION, d);
    }
    res
}

/// `name` if it is one plain file name: no folder, no `.` or `..`, no NUL
/// or separator of either platform, at most 255 bytes.
pub fn plain_name(name: &str) -> Option<&str> {
    let ok = !name.is_empty()
        && name.len() <= 255
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', '\0', ':']);
    ok.then_some(name)
}

/// `GET /api/exports/{name}`: a file in the open project's `exports/`,
/// downloaded (`transport.reveal` on the web, §2).
pub async fn export(
    State(state): State<AppState>,
    Extension(User(user)): Extension<User>,
    UrlPath(name): UrlPath<String>,
    req: Request,
) -> Response {
    // Charged to the daily download allowance, and the session cookie rides
    // a cross-site top-level navigation: only this site's page (or a typed
    // address) may start one, as for the whole-project download.
    if !crate::archive::same_site(&req) {
        tools::counters::refused("export_cross_site");
        return error_body(
            StatusCode::FORBIDDEN,
            "download the export from its own page",
        )
        .into_response();
    }
    let entry = match entry_of(&state, &user) {
        Ok(entry) => entry,
        Err(refused) => return refused,
    };
    let Some(name) = plain_name(&name) else {
        return error_body(StatusCode::BAD_REQUEST, "not a file name").into_response();
    };
    let project = open_project_dir(&entry);
    drop(entry);
    let Some(project) = project else {
        return error_body(StatusCode::CONFLICT, "open a project first").into_response();
    };
    // A link from a tab whose project is no longer the open one would
    // download another project's export of that name.
    if let Some(sent) = tab_project(&req) {
        if let Err(text) =
            crate::projects::check_tab_id(state.registry.data(), &user, Some(&sent), Some(&project))
        {
            return stale_tab(text);
        }
    }
    let exports = project.join("exports");
    let wanted = exports.join(name);
    // Canonicalising touches the disk: off the async workers.
    let found = tokio::task::spawn_blocking(move || {
        // The folder itself must be the project's own, as `export_only`
        // requires when it writes there: a link to elsewhere reads nothing.
        let home = project.canonicalize().ok()?;
        let root = exports.canonicalize().ok()?;
        if root.parent() != Some(home.as_path()) {
            return None;
        }
        let real = wanted.canonicalize().ok()?;
        (real.starts_with(&root) && real.is_file()).then_some(real)
    })
    .await
    .ok()
    .flatten();
    let Some(real) = found else {
        return error_body(StatusCode::NOT_FOUND, "no such export").into_response();
    };
    // The quoted form takes ASCII only; anything else becomes `_` there and
    // is kept whole in the RFC 5987 form.
    let ascii: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && c != '"' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let encoded: String = name
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    let disposition = format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{encoded}");
    let res = serve(&real, req, "no-cache", Some(disposition)).await;
    charged_download(&state, &user, res)
}

/// The `?project=` a tab puts on a link it opens, if any.
fn tab_project(req: &Request) -> Option<String> {
    let query = req.uri().query()?;
    url::form_urlencoded::parse(query.as_bytes())
        .find(|(k, _)| k == "project")
        .map(|(_, v)| v.into_owned())
}

/// The answer to a tab whose project is no longer the open one, as a
/// command's (`reload` lets the page offer a reload).
fn stale_tab(text: &str) -> Response {
    (
        StatusCode::CONFLICT,
        Json(json!({ "error": text, "reload": true })),
    )
        .into_response()
}

/// `res`, a download's answer, counted against the user's daily download
/// allowance and the server's (#1389, shared with `GET /api/archive`): one
/// that would not fit what is left is refused before a byte is sent (429,
/// or 503 for the server). Its length is held at the start, so exports
/// fetched at once cannot together pass either, and what a client did not
/// take is given back ([`crate::archive::Reservation`]).
fn charged_download(state: &AppState, user: &str, res: Response) -> Response {
    if !res.status().is_success() {
        return res;
    }
    let length = res
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    let mut reservation = match crate::archive::Reservation::take(state, user, length) {
        Ok(r) => r,
        Err(refused) => return refused,
    };
    let (parts, body) = res.into_parts();
    let counted = futures_util::StreamExt::map(body.into_data_stream(), move |chunk| {
        if let Ok(bytes) = &chunk {
            reservation.sent(bytes.len() as u64);
        }
        chunk
    });
    Response::from_parts(parts, Body::from_stream(counted))
}

/// `PUT /api/uploads/{name}`: stage, check, import; answers `201
/// {"path": <the store's file>}`.
pub async fn upload(
    State(state): State<AppState>,
    Extension(User(user)): Extension<User>,
    UrlPath(name): UrlPath<String>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let mut body = body.into_data_stream();
    let answer = receive(&state, user.clone(), name, &parts.headers, &mut body).await;
    // A refusal answered before the whole body arrived: the answer goes now,
    // and the rest of the body is read and dropped beside it. A stalled
    // sender (408) is not waited on again, and past the caps on lingers the
    // body is dropped unread, as it was before #1407.
    if answer.status() != StatusCode::REQUEST_TIMEOUT
        && (answer.status().is_client_error() || answer.status().is_server_error())
    {
        if let Some(ticket) = Lingers::server().try_start(&user) {
            tokio::spawn(async move {
                linger(&mut body, REFUSED_LINGER, REFUSED_LINGER_BYTES).await;
                drop(ticket);
            });
        }
    }
    answer
}

/// At most this many refused uploads are lingered at once on the server, and
/// at most [`MAX_LINGERS_PER_USER`] of them one person's. A refusal from the
/// rate limiter lingers too, so without a cap a person over their rate could
/// keep any number of reads going (security, #1407).
pub const MAX_LINGERS: usize = 64;
/// See [`MAX_LINGERS`]. An honest person sends one upload at a time.
pub const MAX_LINGERS_PER_USER: usize = 2;

/// Counts the lingers running, in all and per person.
pub struct Lingers {
    total: usize,
    per_user: usize,
    held: std::sync::Mutex<(usize, std::collections::HashMap<String, usize>)>,
}

/// One running linger; gives its place back when dropped.
pub struct LingerTicket {
    lingers: std::sync::Arc<Lingers>,
    user: String,
}

impl Lingers {
    pub fn new(total: usize, per_user: usize) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            total,
            per_user,
            held: std::sync::Mutex::new((0, std::collections::HashMap::new())),
        })
    }

    /// The server's one count, [`MAX_LINGERS`] and [`MAX_LINGERS_PER_USER`].
    pub fn server() -> std::sync::Arc<Self> {
        static SERVER: std::sync::LazyLock<std::sync::Arc<Lingers>> =
            std::sync::LazyLock::new(|| Lingers::new(MAX_LINGERS, MAX_LINGERS_PER_USER));
        SERVER.clone()
    }

    /// A place for one more linger of `user`'s, or `None` when the server's
    /// or the person's count is full.
    pub fn try_start(self: &std::sync::Arc<Self>, user: &str) -> Option<LingerTicket> {
        let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        let mine = held.1.get(user).copied().unwrap_or(0);
        if held.0 >= self.total || mine >= self.per_user {
            return None;
        }
        held.0 += 1;
        held.1.insert(user.to_owned(), mine + 1);
        Some(LingerTicket {
            lingers: self.clone(),
            user: user.to_owned(),
        })
    }
}

impl Drop for LingerTicket {
    fn drop(&mut self) {
        let mut held = self.lingers.held.lock().unwrap_or_else(|e| e.into_inner());
        held.0 = held.0.saturating_sub(1);
        if let Some(n) = held.1.get_mut(&self.user) {
            *n -= 1;
            if *n == 0 {
                held.1.remove(&self.user);
            }
        }
    }
}

/// How long, and how much of, a refused upload's body is read and dropped
/// after its answer (#1407).
pub const REFUSED_LINGER: Duration = Duration::from_secs(10);
/// See [`REFUSED_LINGER`].
pub const REFUSED_LINGER_BYTES: u64 = 64 * 1024 * 1024;

/// Reads and drops what is left of a refused upload's body, for at most
/// `time` and `bytes`, before the connection goes. Closed with bytes still
/// unread, the connection is reset, and the reset can reach the proxy in
/// front before the answer does: the proxy then answers a blank 502 and the
/// person never sees why the upload was refused (#1407). nginx does the same
/// for the same reason (`lingering_close`, `lingering_time`).
async fn linger(body: &mut axum::body::BodyDataStream, time: Duration, bytes: u64) {
    use futures_util::StreamExt as _;
    let mut read: u64 = 0;
    let _ = tokio::time::timeout(time, async {
        while read <= bytes {
            match body.next().await {
                Some(Ok(chunk)) => read += chunk.len() as u64,
                _ => break,
            }
        }
    })
    .await;
}

/// The upload itself: every refusal, then the body staged and imported.
/// `body` is read in place, so what a refusal leaves unread can be drained.
async fn receive(
    state: &AppState,
    user: String,
    name: String,
    headers: &axum::http::HeaderMap,
    body: &mut axum::body::BodyDataStream,
) -> Response {
    // Charged to the user's rate, and one of the few uploads a user may have
    // in flight at once; held until the import is in.
    let user_slot = match state.limits.admit(&user, Ask::Exclusive(Exclusive::Upload)) {
        Ok(slot) => slot,
        Err(limited) => return crate::cmd::limited_answer(state, &user, limited),
    };
    // Past the server's disk high-water mark nothing new is written (#1194),
    // checked before a byte of the body is read.
    if !state.registry.admission().disk_ok() {
        tools::counters::refused("disk_mark");
        return error_body(
            StatusCode::INSUFFICIENT_STORAGE,
            crate::admission::DISK_FULL,
        )
        .into_response();
    }
    // Out of import time today: refused before the body is read (#1286).
    if let Err(over) = state.usage.check(&user, Meter::Import) {
        return over_import_time(&state.usage, &user, &over);
    }
    // Held busy until the import is in, so the sweeper cannot evict the
    // workspace, nor a project or account delete go ahead, while the file is
    // on its way into the project.
    let lease = match lease_of(state, &user) {
        Ok(lease) => lease,
        Err(refused) => return refused,
    };
    // Outlives the lease, for the reservation and the recount after it.
    let entry = lease.handle();
    let Some(name) = plain_name(&name).map(str::to_owned) else {
        return error_body(StatusCode::BAD_REQUEST, "not a file name").into_response();
    };
    let Some(project) = open_project_dir(&entry) else {
        return error_body(StatusCode::CONFLICT, "open a project first").into_response();
    };
    // From a tab whose project is no longer the open one, the file would
    // land in another project.
    if let Err(text) =
        crate::projects::check_tab_project(state.registry.data(), &user, headers, Some(&project))
    {
        return stale_tab(text);
    }
    let limit = state.max_upload_bytes;
    let too_big = || {
        tools::counters::refused("upload_too_big");
        error_body(
            StatusCode::PAYLOAD_TOO_LARGE,
            &format!("an upload is at most {} MiB", limit / (1024 * 1024)),
        )
        .into_response()
    };
    let too_slow = || {
        tools::counters::refused("upload_stalled");
        error_body(
            StatusCode::REQUEST_TIMEOUT,
            "the upload stalled or arrived too slowly; send it again",
        )
        .into_response()
    };
    let declared = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if declared.is_some_and(|n| n > limit) {
        return too_big();
    }
    // The upload holds the space it may take until the import is counted, so
    // two uploads at once cannot each pass a check the pair would fail. With
    // no Content-Length, it holds the most an upload may be.
    let held = match entry.quota().reserve(declared.unwrap_or(limit)) {
        Ok(held) => held,
        Err(_) => {
            tools::counters::refused("quota_full");
            return error_body(StatusCode::INSUFFICIENT_STORAGE, OVER_QUOTA).into_response();
        }
    };

    // One folder per upload, so two uploads of one name never meet, and the
    // whole folder goes when the import is done or refused.
    let Some(user_dir) = plain_name(&user) else {
        return internal("this user's name cannot be a folder name");
    };
    let staging = state
        .uploads_dir
        .join(user_dir)
        .join(uuid::Uuid::new_v4().simple().to_string());
    // Staged under a fixed name that keeps only the extension the decoder
    // reads, so the name the user gave the file is in no path a log line or
    // an error can show (#1361).
    let staged = staging.join(staged_name(&name));
    // Removed however the upload ends, a dropped connection included.
    let staging = Staging(Some(staging));
    let arrived = async {
        tokio::fs::create_dir_all(staging.path())
            .await
            .map_err(|_| internal("could not stage the upload"))?;
        // The staged file is closed at the end of this block, before the
        // import opens it again.
        let sent = {
            let mut file = tokio::fs::File::create(&staged)
                .await
                .map_err(|_| internal("could not stage the upload"))?;
            let stream = &mut *body;
            let mut count: u64 = 0;
            let started = tokio::time::Instant::now();
            use futures_util::StreamExt as _;
            // A body that stalls, or trickles slower than MIN_UPLOAD_RATE, is
            // dropped, so a connection cannot hold a staging folder open
            // for ever.
            loop {
                let next = tokio::time::timeout(state.upload_idle, stream.next())
                    .await
                    .map_err(|_| too_slow())?;
                let Some(chunk) = next else { break };
                let chunk = chunk.map_err(|_| {
                    error_body(StatusCode::BAD_REQUEST, "the upload was cut off").into_response()
                })?;
                count += chunk.len() as u64;
                if count > limit {
                    return Err(too_big());
                }
                if below_min_rate(started.elapsed(), count) {
                    return Err(too_slow());
                }
                file.write_all(&chunk)
                    .await
                    .map_err(|_| internal("could not stage the upload"))?;
            }
            file.flush()
                .await
                .map_err(|_| internal("could not stage the upload"))?;
            count
        };
        Ok(sent)
    }
    .await;
    let sent = match arrived {
        Ok(sent) => sent,
        Err(refused) => {
            staging.remove().await;
            return refused;
        }
    };
    let max_samples = decoded_limit(sent, limit);
    // One import at a time in the process: a decode can hold up to
    // `max_samples` in memory, so parallel uploads must not multiply it.
    // The slot is taken only now, after the body is on disk, so a slow
    // sender holds nobody else up; waiters are served in order, and a
    // decode's own time is bounded by `max_samples`. A client that goes while
    // it waits gives its place up, as nothing has started.
    let Ok(import_slot) = state.upload_slot.clone().acquire_owned().await else {
        staging.remove().await;
        return internal("the import stopped");
    };
    // From here the import runs to its end in a task of its own, which owns
    // everything the upload holds. A client that disconnects drops only this
    // handler: the user's upload slot, the import slot, the workspace lease
    // (so the sweeper cannot evict it, nor a project or account delete go
    // ahead) and the space reserved are let go when the import really ends,
    // not while it is still writing into the project (#1250).
    // The import may hold the slot no longer than the user's import time
    // left today (#1286), so one user cannot keep everyone else's uploads
    // waiting for more than their day's allowance. Checked again now: another
    // of their uploads may have used it up while this one waited its turn.
    if let Err(over) = state.usage.check(&user, Meter::Import) {
        staging.remove().await;
        return over_import_time(&state.usage, &user, &over);
    }
    let allowance = state
        .usage
        .left(&user, Meter::Import)
        .map(Duration::from_secs_f64);
    let max_decode_time = state.max_decode_time;
    let usage = std::sync::Arc::clone(&state.usage);
    // The decode's memory is counted to the uploader on the shared budget,
    // so one user's uploads cannot crowd the rest out (#1309).
    let audio_user: std::sync::Arc<str> = std::sync::Arc::from(&*user);
    // What the file takes once written may be far more than was sent (a
    // compressed file is stored decoded), so the hold grows to it, and the
    // disk mark is asked again, before a byte is written.
    let held = std::sync::Arc::new(held);
    let room = {
        let held = std::sync::Arc::clone(&held);
        let entry = std::sync::Arc::clone(&entry);
        let admission = std::sync::Arc::clone(state.registry.admission());
        move |bytes: u64| -> Result<(), Response> {
            if !admission.disk_ok() {
                tools::counters::refused("disk_mark");
                return Err(error_body(
                    StatusCode::INSUFFICIENT_STORAGE,
                    crate::admission::DISK_FULL,
                )
                .into_response());
            }
            entry.quota().grow(&held, bytes).map_err(|_| {
                tools::counters::refused("quota_full");
                error_body(StatusCode::INSUFFICIENT_STORAGE, OVER_QUOTA).into_response()
            })
        }
    };
    let finished = tokio::spawn(async move {
        let started = std::time::Instant::now();
        let imported = tokio::task::spawn_blocking(move || {
            tools::audio_budget::as_user(&audio_user, || {
                import(
                    &project,
                    &staged,
                    max_samples,
                    max_decode_time,
                    allowance,
                    room,
                )
            })
        })
        .await;
        // Every second the slot was held counts, the import refused or not.
        usage.record(&user, Meter::Import, started.elapsed().as_secs_f64());
        let outcome = match imported {
            Ok(Ok(path)) => {
                // Its first load is charged editing time but never refused
                // for want of it, so a user out of time still sees the file
                // they just uploaded (#1356).
                tools::edit_slot::grant_first_load(&user, &path);
                Ok(path)
            }
            Ok(Err(Refused::Answer(refused))) => Err(refused),
            Ok(Err(Refused::OutOfImportTime)) => Err(match usage.check(&user, Meter::Import) {
                Err(over) => over_import_time(&usage, &user, &over),
                // Not expected: the allowance was what stopped it.
                Ok(()) => internal("the import ran out of time"),
            }),
            Err(_) => Err(internal("the import stopped")),
        };
        // Best effort: a leftover staging folder holds nothing a clip names.
        staging.remove().await;
        // The workspace may idle again: the import is in.
        drop(lease);
        if outcome.is_ok() {
            // Counted before the reservation is given back, so the new file
            // is never in neither figure.
            let counted = std::sync::Arc::clone(&entry);
            let _ = tokio::task::spawn_blocking(move || counted.quota().recount()).await;
        }
        drop(held);
        drop(import_slot);
        drop(user_slot);
        outcome
    });
    match finished.await {
        Ok(Ok(path)) => (StatusCode::CREATED, Json(json!({ "path": path }))).into_response(),
        Ok(Err(refused)) => refused,
        Err(_) => internal("the import stopped"),
    }
}

/// Removes everything in the staging folder `dir`, keeping `dir` itself:
/// the half-sent uploads of a server that was stopped mid-upload, whose own
/// clean-up never ran (#1353). Only for start-up, with the data root locked
/// ([`crate::registry::DataRoot::lock`]) and before the server listens, when
/// no upload can be running. Answers how many entries it removed.
pub fn clear_staging(dir: &Path) -> std::io::Result<usize> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    let mut removed = 0;
    for entry in entries {
        let entry = entry?;
        // Not followed: a link is removed, never what it points at.
        if entry.file_type()?.is_dir() {
            std::fs::remove_dir_all(entry.path())?;
        } else {
            std::fs::remove_file(entry.path())?;
        }
        removed += 1;
    }
    Ok(removed)
}

/// An upload's staging folder, removed when the upload ends: by
/// [`Staging::remove`], awaited before the answer, or on drop if the
/// connection goes first.
struct Staging(Option<PathBuf>);

impl Staging {
    fn path(&self) -> &Path {
        self.0
            .as_deref()
            .expect("a staging folder until it is removed")
    }

    async fn remove(mut self) {
        if let Some(dir) = self.0.take() {
            let _ = tokio::fs::remove_dir_all(dir).await;
        }
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let Some(dir) = self.0.take() else { return };
        // Off the async workers where there are any: a folder of one file,
        // but still disk work.
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn_blocking(move || {
                    let _ = std::fs::remove_dir_all(dir);
                });
            }
            Err(_) => {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }
}

/// How long an upload may go without sending a byte.
pub const UPLOAD_IDLE: Duration = Duration::from_secs(30);

/// The slowest an upload may arrive, on average, once [`RATE_GRACE`] has
/// passed: 32 KiB/s, a quarter of a poor mobile link, so a 512 MiB upload
/// has over four hours.
pub const MIN_UPLOAD_RATE: u64 = 32 * 1024;

/// How long an upload may run before [`MIN_UPLOAD_RATE`] applies.
pub const RATE_GRACE: Duration = Duration::from_secs(30);

/// Whether `count` bytes in `elapsed` is slower than [`MIN_UPLOAD_RATE`]
/// after [`RATE_GRACE`].
pub fn below_min_rate(elapsed: Duration, count: u64) -> bool {
    let Some(after) = elapsed.checked_sub(RATE_GRACE) else {
        return false;
    };
    let owed = after.as_secs().saturating_mul(MIN_UPLOAD_RATE);
    count < owed
}

fn internal(text: &str) -> Response {
    error_body(StatusCode::INTERNAL_SERVER_ERROR, text).into_response()
}

/// The most samples (frames times channels) one uploaded byte may decode
/// to. Real codecs stay far below it: Opus at 6 kbps stereo is 128, MP3 and
/// FLAC are under 10. Digital silence in FLAC is about 12 000, which is what
/// this refuses.
pub const SAMPLES_PER_BYTE: u64 = 256;

/// The header of the WAV an import writes, with room for the chunks a
/// writer may add.
const WAV_HEADER_BYTES: u64 = 1024;

/// The most samples an upload of `bytes` may decode to, when the limit is
/// `max_bytes`: no more than `max_bytes` of 16-bit PCM holds, and no more
/// than [`SAMPLES_PER_BYTE`] per byte sent. A compressed file of a few
/// kilobytes can decode to gigabytes, so what an upload costs is bounded by
/// its size, not by what it decodes to.
pub fn decoded_limit(bytes: u64, max_bytes: u64) -> usize {
    let samples = (max_bytes / 2).min(bytes.saturating_mul(SAMPLES_PER_BYTE));
    usize::try_from(samples).unwrap_or(usize::MAX)
}

/// The longest any upload's decode may run. The import task holds the
/// process's one import slot and the user's workspace until the decode ends
/// (#1250), so a decode that never ends would hold both until a restart.
/// Two hours covers the longest audio an upload may hold
/// ([`decoded_limit`]: about 46 minutes of 48 kHz stereo) at
/// [`DECODE_SECONDS_PER_AUDIO_SECOND`].
pub const MAX_DECODE_TIME: Duration = Duration::from_secs(2 * 60 * 60);

/// What every decode gets before its length counts: opening the file and the
/// first packets.
pub const DECODE_BASE_TIME: Duration = Duration::from_secs(60);

/// Decode time allowed per second of audio the upload may hold. Opus is the
/// slowest format here by far: 0.54 s per audio second on one x86-64 core
/// (5 minutes of 48 kHz stereo in 162 s; FLAC, MP3 and WAV take under 0.4 s
/// for the same 5 minutes). Allowing twice that again over 1.08 s covers a
/// slower Arm core and a heavy job beside it.
pub const DECODE_SECONDS_PER_AUDIO_SECOND: u64 = 2;

/// How long a decode of at most `max_samples` samples of `rate` Hz audio in
/// `channels` channels may run: [`DECODE_BASE_TIME`] plus
/// [`DECODE_SECONDS_PER_AUDIO_SECOND`] for each second it could hold, at
/// most `ceiling`.
pub fn decode_budget(max_samples: usize, rate: u32, channels: u16, ceiling: Duration) -> Duration {
    // A header's own figures, clamped to what an upload may have: a file
    // claiming 1 Hz is sized as 8 kHz, not given the ceiling. (`import`
    // refuses rates and channels outside these before it gets here.)
    let rate = rate.clamp(*UPLOAD_RATES.start(), *UPLOAD_RATES.end());
    let channels = channels.clamp(*UPLOAD_CHANNELS.start(), *UPLOAD_CHANNELS.end());
    let per_second = u64::from(rate) * u64::from(channels);
    let audio_seconds = (max_samples as u64).div_ceil(per_second);
    let budget = DECODE_BASE_TIME.saturating_add(Duration::from_secs(
        audio_seconds.saturating_mul(DECODE_SECONDS_PER_AUDIO_SECOND),
    ));
    budget.min(ceiling)
}

/// The header first (rate and, where it says, channels, without decoding a
/// packet), then the decode, stopped at `max_samples` or at its
/// [`decode_budget`], then the store's copy.
fn import(
    project: &Path,
    staged: &Path,
    max_samples: usize,
    max_decode_time: Duration,
    allowance: Option<Duration>,
    room: impl FnOnce(u64) -> Result<(), Response>,
) -> Result<PathBuf, Refused> {
    let refuse = |text: String| -> Refused {
        Refused::Answer(error_body(StatusCode::BAD_REQUEST, &text).into_response())
    };
    let layout = audio_decoder::probe_layout(staged)
        .map_err(|e| refuse(format!("not audio this app reads: {e}")))?;
    let rate = layout.sample_rate;
    if !UPLOAD_RATES.contains(&rate) {
        return Err(refuse(format!(
            "a sample rate of {rate} Hz is outside {} to {} Hz",
            UPLOAD_RATES.start(),
            UPLOAD_RATES.end()
        )));
    }
    // Unknown channels count as one, which allows the most time.
    let budget = decode_budget(
        max_samples,
        rate,
        layout.channels.unwrap_or(1),
        max_decode_time,
    );
    // The user's import time left today may cut it shorter (#1286).
    let cut_short = allowance.is_some_and(|left| left < budget);
    let budget = allowance.map_or(budget, |left| budget.min(left));
    let deadline = std::time::Instant::now() + budget;
    // The decode takes its memory from the process's audio budget, shared
    // with model jobs (#1188); `_held` keeps it until the import is written.
    let (decoded, _held) = tools::audio_budget::decode(staged, max_samples, Some(deadline))
        .inspect_err(|e| {
            if let Some(why) = decode_refusal(e, cut_short) {
                crate::counters::count_request_refusal(why);
            }
        })
        .map_err(|e| match e {
            audio_decoder::DecodeError::TooLong { .. } => Refused::Answer(
                error_body(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "the audio decodes to more than an upload may hold",
                )
                .into_response(),
            ),
            audio_decoder::DecodeError::TooSlow if cut_short => Refused::OutOfImportTime,
            audio_decoder::DecodeError::TooSlow => Refused::Answer(
                error_body(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    &format!(
                        "this file took longer than {} to read, so it was not added; \
                         convert it to WAV or FLAC and upload that",
                        crate::usage::minutes(budget.as_secs().div_ceil(60) as f64)
                    ),
                )
                .into_response(),
            ),
            audio_decoder::DecodeError::NoRoom => Refused::Answer(no_room()),
            // More than the server's whole audio budget: no wait helps, so
            // no Retry-After (#1309).
            audio_decoder::DecodeError::TooLarge => Refused::Answer(
                error_body(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "this file needs more memory for audio than this server has in all, so it \
                     was not added; upload a shorter file or one at a lower sample rate",
                )
                .into_response(),
            ),
            e => refuse(format!("not audio this app reads: {e}")),
        })?;
    if !UPLOAD_CHANNELS.contains(&decoded.channels) || decoded.samples.is_empty() {
        return Err(refuse(format!(
            "{} channels and {} samples: an upload has 1 to {} channels and some audio",
            decoded.channels,
            decoded.samples.len(),
            UPLOAD_CHANNELS.end()
        )));
    }
    // A track longer than the server's track ceiling could be loaded but
    // not edited, since every edit lays the track out end to end
    // (`tools::output_size`): refused here, before anything is stored.
    let frames = (decoded.samples.len() / usize::from(decoded.channels)) as u64;
    tools::output_size::check_loaded(frames, decoded.sample_rate).map_err(|text| {
        crate::counters::count_request_refusal("track_too_long");
        Refused::Answer(error_body(StatusCode::PAYLOAD_TOO_LARGE, &text).into_response())
    })?;
    // The most the stored file can be: the bytes sent (kept as they are) or
    // the audio written again as a 16-bit WAV with its header.
    let sent = std::fs::metadata(staged).map_or(0, |m| m.len());
    let written = (decoded.samples.len() as u64)
        .saturating_mul(2)
        .saturating_add(WAV_HEADER_BYTES);
    room(sent.max(written)).map_err(Refused::Answer)?;
    tools::tool::load::import_into_project(project, staged, &decoded)
        .map_err(|e| Refused::Answer(internal(&format!("could not import the upload: {e}"))))
}

/// The count word for an upload's decode refusal (#1358); `None` for a
/// file that is simply not audio, and for running out of today's import
/// time, which the daily limit counts when it answers.
fn decode_refusal(e: &audio_decoder::DecodeError, cut_short: bool) -> Option<&'static str> {
    match e {
        audio_decoder::DecodeError::TooLong { .. } => Some("upload_too_long"),
        audio_decoder::DecodeError::TooSlow if cut_short => None,
        audio_decoder::DecodeError::TooSlow => Some("upload_too_slow"),
        audio_decoder::DecodeError::NoRoom => Some("budget_busy"),
        audio_decoder::DecodeError::TooLarge => Some("too_large"),
        _ => None,
    }
}

/// The file name an upload is staged under: `upload`, with the uploaded
/// name's extension when it is a short plain one (the decoder reads it as a
/// hint), lowercased. Nothing else of the user's name is kept (#1361).
fn staged_name(name: &str) -> String {
    let ext = std::path::Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| (1..=8).contains(&e.len()) && e.bytes().all(|b| b.is_ascii_alphanumeric()));
    match ext {
        Some(ext) => format!("upload.{}", ext.to_ascii_lowercase()),
        None => "upload".to_owned(),
    }
}

/// How long a refused upload is told to wait before it tries again when the
/// audio budget was full: about how long the largest upload takes to import.
pub const NO_ROOM_RETRY_AFTER: u64 = 60;

/// The answer to an upload the audio budget had no room for (#1188): 503
/// with `Retry-After`, because the room comes back as other imports and
/// audio jobs end.
fn no_room() -> Response {
    let mut res = error_body(
        StatusCode::SERVICE_UNAVAILABLE,
        "the server is short of memory for audio right now, because other uploads and audio \
         jobs are using it; nothing was added, try again in a minute",
    )
    .into_response();
    res.headers_mut().insert(
        axum::http::header::RETRY_AFTER,
        axum::http::HeaderValue::from(NO_ROOM_RETRY_AFTER),
    );
    res
}

/// Why [`import`] did not import.
enum Refused {
    /// The answer to give.
    Answer(Response),
    /// The decode ran into the end of the user's import time for today.
    OutOfImportTime,
}

/// The daily-limit answer (429, no `Retry-After`) for a user out of import
/// time (#1286).
fn over_import_time(usage: &UsageLedger, user: &str, over: &OverBudget) -> Response {
    (
        StatusCode::TOO_MANY_REQUESTS,
        Json(usage.refusal_body(user, over)),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    #[test]
    fn lingers_are_capped_in_all_and_per_person() {
        use super::Lingers;
        let lingers = Lingers::new(3, 2);
        let a1 = lingers.try_start("a").expect("first of a's");
        let a2 = lingers.try_start("a").expect("second of a's");
        assert!(
            lingers.try_start("a").is_none(),
            "a third of one person's is refused"
        );
        let b1 = lingers.try_start("b").expect("another person's");
        assert!(
            lingers.try_start("c").is_none(),
            "past the server's cap nothing lingers"
        );
        drop(a1);
        let c1 = lingers
            .try_start("c")
            .expect("a place given back is free again");
        drop((a2, b1, c1));
        assert!(
            lingers.held.lock().unwrap().1.is_empty(),
            "no person is left counted"
        );
        assert_eq!(lingers.held.lock().unwrap().0, 0);
    }

    use super::*;

    /// An endless body, counting what is read of it.
    fn endless(read: std::sync::Arc<std::sync::atomic::AtomicU64>) -> axum::body::BodyDataStream {
        let chunks = futures_util::stream::repeat_with(move || {
            read.fetch_add(1024, std::sync::atomic::Ordering::SeqCst);
            Ok::<_, std::io::Error>(axum::body::Bytes::from(vec![0u8; 1024]))
        });
        Body::from_stream(chunks).into_data_stream()
    }

    /// What is read of a refused upload is capped (#1407): a sender that
    /// never stops costs at most the byte cap.
    #[tokio::test]
    async fn a_refused_body_is_read_no_further_than_its_cap() {
        let read = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let mut body = endless(std::sync::Arc::clone(&read));
        linger(&mut body, Duration::from_secs(30), 64 * 1024).await;
        let n = read.load(std::sync::atomic::Ordering::SeqCst);
        assert!((64 * 1024..=66 * 1024).contains(&n), "{n}");
    }

    /// ... and at most the time cap, for a sender that trickles.
    #[tokio::test]
    async fn a_refused_body_is_read_no_longer_than_its_time() {
        let trickle = futures_util::stream::unfold((), |()| async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            Some((
                Ok::<_, std::io::Error>(axum::body::Bytes::from_static(b"x")),
                (),
            ))
        });
        let mut body = Body::from_stream(trickle).into_data_stream();
        let started = std::time::Instant::now();
        linger(&mut body, Duration::from_millis(200), u64::MAX).await;
        let took = started.elapsed();
        assert!(
            took >= Duration::from_millis(200) && took < Duration::from_secs(2),
            "{took:?}"
        );
    }

    /// Clearing staging removes a link in it, never what the link points at
    /// (#1353): staging is the server's own, but a removal must not follow.
    #[cfg(unix)]
    #[test]
    fn clearing_staging_does_not_follow_links() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let outside = tmp.path().join("outside");
        std::fs::create_dir(&outside).expect("mkdir");
        std::fs::write(outside.join("keep.wav"), b"x").expect("write");
        let staging = tmp.path().join("staging");
        std::fs::create_dir_all(staging.join("ann").join("up")).expect("mkdir");
        std::fs::write(staging.join("ann").join("up").join("half.wav"), b"x").expect("write");
        std::os::unix::fs::symlink(&outside, staging.join("link")).expect("link");
        assert_eq!(clear_staging(&staging).expect("clear"), 2);
        assert!(staging.is_dir(), "staging itself stays");
        assert_eq!(std::fs::read_dir(&staging).expect("read").count(), 0);
        assert!(outside.join("keep.wav").exists(), "followed the link");
    }

    #[test]
    fn clearing_a_staging_folder_that_is_not_there_is_nothing_to_do() {
        let tmp = tempfile::tempdir().expect("tempdir");
        assert_eq!(clear_staging(&tmp.path().join("none")).expect("clear"), 0);
    }

    #[test]
    fn an_upload_is_staged_under_a_fixed_name_with_only_its_extension() {
        assert_eq!(staged_name("Dana's voice memo 3.M4A"), "upload.m4a");
        assert_eq!(staged_name("track.flac"), "upload.flac");
        assert_eq!(staged_name("no extension"), "upload");
        assert_eq!(staged_name("odd.ex t"), "upload");
        assert_eq!(staged_name("long.abcdefghij"), "upload");
    }

    /// What a stopped export left in a project's `exports/` goes at start:
    /// only regular files named as staging files, and never through a link.
    #[cfg(unix)]
    #[test]
    fn start_clears_what_stopped_exports_left_and_nothing_else() {
        let tmp = tempfile::tempdir().unwrap();
        let root = crate::registry::DataRoot::new(tmp.path().join("root"));
        let exports = root.projects_dir("user-a").join("p1").join("exports");
        std::fs::create_dir_all(&exports).unwrap();
        let left = exports.join(".edytlab-export-AbC123.partial");
        std::fs::write(&left, b"half").unwrap();
        let export = exports.join("mix.wav");
        std::fs::write(&export, b"whole").unwrap();
        // A folder and a link named as staging files stay, and so does the
        // file the link names.
        std::fs::create_dir(exports.join(".edytlab-export-dir.partial")).unwrap();
        let outside = tmp.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        let theirs = outside.join(".edytlab-export-x.partial");
        std::fs::write(&theirs, b"not ours").unwrap();
        std::os::unix::fs::symlink(&theirs, exports.join(".edytlab-export-ln.partial")).unwrap();
        // An exports folder that is a link is not read.
        let linked = root.projects_dir("user-a").join("p2");
        std::fs::create_dir_all(&linked).unwrap();
        std::os::unix::fs::symlink(&outside, linked.join("exports")).unwrap();

        assert_eq!(clear_export_staging(&root), 1);
        assert!(!left.exists());
        assert_eq!(std::fs::read(&export).unwrap(), b"whole");
        assert!(exports.join(".edytlab-export-dir.partial").is_dir());
        assert!(exports
            .join(".edytlab-export-ln.partial")
            .symlink_metadata()
            .is_ok());
        assert_eq!(std::fs::read(&theirs).unwrap(), b"not ours");
        // A root with no users yet clears nothing.
        let empty = crate::registry::DataRoot::new(tmp.path().join("empty"));
        assert_eq!(clear_export_staging(&empty), 0);
    }

    #[test]
    fn a_decode_gets_time_for_the_audio_it_may_hold_up_to_the_ceiling() {
        let hour = Duration::from_secs(3600);
        // Ten seconds of 48 kHz stereo: the base and two seconds per second.
        assert_eq!(
            decode_budget(960_000, 48_000, 2, hour),
            DECODE_BASE_TIME + Duration::from_secs(20)
        );
        // Unknown channels count as one: twice the time.
        assert_eq!(
            decode_budget(960_000, 48_000, 1, hour),
            DECODE_BASE_TIME + Duration::from_secs(40)
        );
        // The largest upload, as mono, is capped.
        let most = decoded_limit(MAX_UPLOAD_BYTES, MAX_UPLOAD_BYTES);
        assert_eq!(
            decode_budget(most, 8_000, 1, MAX_DECODE_TIME),
            MAX_DECODE_TIME
        );
        // The longest 48 kHz stereo upload fits under the ceiling.
        assert!(decode_budget(most, 48_000, 2, MAX_DECODE_TIME) < MAX_DECODE_TIME);
        // A header claiming 1 Hz or no channels is sized as the smallest
        // upload may be, not given the ceiling.
        assert_eq!(
            decode_budget(960_000, 1, 0, hour),
            decode_budget(960_000, 8_000, 1, hour)
        );
        assert_eq!(
            decode_budget(960_000, 8_000, 1, hour),
            DECODE_BASE_TIME + Duration::from_secs(240)
        );
    }

    #[test]
    fn a_plain_name_is_one_file_name_and_nothing_else() {
        for ok in ["take.wav", "my take (2).flac", "été.mp3", "..x"] {
            assert_eq!(plain_name(ok), Some(ok), "{ok}");
        }
        for bad in [
            "",
            ".",
            "..",
            "a/b",
            "a\\b",
            "../x",
            "a\0b",
            "C:x",
            &"a".repeat(256),
        ] {
            assert_eq!(plain_name(bad), None, "{bad:?}");
        }
    }
}
