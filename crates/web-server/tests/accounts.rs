//! Open sign-up's limits (#1194) and account deletion (#1195) over HTTP:
//! the account cap and waitlist, the server-wide disk mark, the per-address
//! sign-in limit, and deletion against a mock Supabase project.

#[path = "../../ai/tests/oauth_support/mod.rs"]
mod oauth_support;
mod support;

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use oauth_support::{jwt, TestRsaKey};
use serde_json::{json, Value};
use tower::ServiceExt;
use web_server::account::STILL_RUNNING;
use web_server::admission::{Admission, AdmissionSettings, Disk, DiskUsage};
use web_server::registry::{DataRoot, Limits, Refusal, SystemClock};
use web_server::supabase::Supabase;
use web_server::usage::Meter;
use web_server::{router, AppState, WorkspaceRegistry};
use wiremock::matchers::{header as has_header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const ANN: &str = "0b1f6c1e-0000-4000-8000-00000000000a";
const BOB: &str = "0b1f6c1e-0000-4000-8000-00000000000b";
const SECRET: &str = "sb_secret_test";

/// A volume whose fill the test sets.
#[derive(Default)]
struct FakeDisk(AtomicU64);

impl Disk for FakeDisk {
    fn usage(&self, _: &Path) -> io::Result<DiskUsage> {
        Ok(DiskUsage {
            total: 100,
            available: 100 - self.0.load(Ordering::SeqCst),
        })
    }
}

/// A state over a data root with `max_accounts` and the given disk.
fn state(root: &Path, max_accounts: usize, disk: Arc<FakeDisk>) -> AppState {
    let data = DataRoot::new(root);
    let settings = AdmissionSettings {
        max_accounts,
        disk_high_water: 85,
    };
    let admission = Admission::load_with(data.clone(), settings, disk, Arc::new(SystemClock))
        .expect("admission");
    let limits = Limits {
        max_workspaces_per_process: 4,
        ..Limits::default()
    };
    let registry = WorkspaceRegistry::new(limits, Some(data)).with_admission(Arc::new(admission));
    AppState::new(Arc::new(registry))
}

async fn send(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
    let res = app.clone().oneshot(req).await.expect("response");
    let status = res.status();
    let bytes = res.into_body().collect().await.expect("body").to_bytes();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("JSON")
    };
    (status, body)
}

async fn account(app: &Router, cookie: &str) -> (StatusCode, Value) {
    let req = Request::get("/api/account")
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .expect("request");
    send(app, req).await
}

async fn delete(app: &Router, cookie: &str) -> (StatusCode, Value) {
    let req = Request::post("/api/account/delete")
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .expect("request");
    send(app, req).await
}

#[tokio::test]
async fn past_the_cap_a_new_user_waits_and_every_command_is_refused() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = state(root.path(), 1, Arc::default());
    let ann = support::cookie_for(&state, "ann");
    let bob = support::cookie_for(&state, "bob");
    let app = router(state);

    assert_eq!(
        account(&app, &ann).await,
        (StatusCode::OK, json!({"status": "active"}))
    );
    assert_eq!(
        account(&app, &bob).await,
        (
            StatusCode::OK,
            json!({"status": "waitlisted", "position": 1})
        )
    );
    for name in [
        "get_session_head",
        "add_marker",
        "list_recent_projects",
        "workspace_status",
    ] {
        let (status, body) = support::invoke(&app, &bob, name, json!({})).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{name}: {body}");
    }
    assert!(!DataRoot::new(root.path()).user_dir("bob").exists());
    let (status, _) = support::invoke(&app, &ann, "get_session_head", json!({})).await;
    assert_ne!(status, StatusCode::FORBIDDEN, "ann has an account");
}

#[tokio::test]
async fn past_the_disk_mark_writes_stop_for_everyone_and_reads_go_on() {
    let root = tempfile::tempdir().expect("tempdir");
    let project = support::project();
    // dana's account is older than the full disk, which is measured once
    // for ten seconds, so it is full from the start here.
    std::fs::create_dir_all(DataRoot::new(root.path()).user_dir(support::OWNER)).expect("mkdir");
    let disk = Arc::new(FakeDisk(AtomicU64::new(90)));
    let state = state(root.path(), 10, disk);
    support::open(&state, support::OWNER, project.path());
    let dana = support::cookie_for(&state, support::OWNER);
    let eve = support::cookie_for(&state, "eve");
    let app = router(state);
    let (status, body) =
        support::invoke(&app, &dana, "add_marker", json!({"time": 1.0, "name": "x"})).await;
    assert_eq!(status, StatusCode::INSUFFICIENT_STORAGE, "{body}");
    let (status, _) = support::invoke(&app, &dana, "get_session_head", json!({})).await;
    assert_eq!(status, StatusCode::OK, "reads still work");
    assert_eq!(
        account(&app, &eve).await,
        (
            StatusCode::OK,
            json!({"status": "waitlisted", "position": 1})
        ),
        "no new account past the mark"
    );
    let upload = Request::put("/api/uploads/take.wav")
        .header(header::COOKIE, dana.as_str())
        .header(header::CONTENT_LENGTH, "4")
        .body(Body::from("RIFF"))
        .expect("request");
    let (status, body) = send(&app, upload).await;
    assert_eq!(
        status,
        StatusCode::INSUFFICIENT_STORAGE,
        "uploads stop too: {body}"
    );
    for (name, args) in [
        ("create_project", json!({"name": "new"})),
        ("save_project_as", json!({"dest": "copy"})),
    ] {
        let (status, body) = support::invoke(&app, &dana, name, args).await;
        assert_eq!(status, StatusCode::INSUFFICIENT_STORAGE, "{name}: {body}");
    }
}

fn rsa() -> &'static TestRsaKey {
    static KEY: OnceLock<TestRsaKey> = OnceLock::new();
    KEY.get_or_init(TestRsaKey::generate)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_secs()
}

/// A token for `user` whose last email-link sign-in was at `signed_in_at`.
fn token(server: &MockServer, user: &str, signed_in_at: u64) -> String {
    let claims = json!({
        "iss": format!("{}/auth/v1", server.uri()),
        "sub": user,
        "aud": "authenticated",
        "role": "authenticated",
        "exp": now() + 3600,
        "iat": now(),
        "amr": [
            {"method": "otp", "timestamp": signed_in_at},
            {"method": "token_refresh", "timestamp": now()},
        ],
        "is_anonymous": false,
    });
    let header = json!({"alg": "RS256", "typ": "JWT", "kid": "rsa1"});
    jwt(&header, &claims, |m| rsa().sign_rs256(m))
}

/// A mock project: its key set, and the Admin API answering `admin` to a
/// delete sent with the secret key.
async fn project(admin: u16) -> MockServer {
    project_answering(ResponseTemplate::new(admin)).await
}

/// Supabase Auth's own answer for a user it does not know
/// (supabase/auth `loadUser`, default API version).
fn no_such_user() -> ResponseTemplate {
    ResponseTemplate::new(404)
        .insert_header("x-sb-error-code", "user_not_found")
        .set_body_json(
            json!({"code": 404, "error_code": "user_not_found", "msg": "User not found"}),
        )
}

/// A mock project whose Admin API answers deletions with `answer`.
async fn project_answering(answer: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/auth/v1/.well-known/jwks.json"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"keys": [rsa().jwk("rsa1")]})),
        )
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(has_header("apikey", SECRET))
        .and(has_header(
            "authorization",
            format!("Bearer {SECRET}").as_str(),
        ))
        .respond_with(answer)
        .mount(&server)
        .await;
    server
}

fn hosted(root: &Path, server: &MockServer, secret: bool) -> AppState {
    let mut state = state(root, 10, Arc::default());
    let mut supabase = Supabase::new(&server.uri()).expect("loopback project");
    if secret {
        supabase = supabase.with_secret_key(SECRET.into());
    }
    state.supabase = Some(Arc::new(supabase));
    state
}

async fn sign_in(app: &Router, token: &str) -> (StatusCode, Option<String>) {
    let req = Request::post("/auth/session")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .expect("request");
    let res = app.clone().oneshot(req).await.expect("response");
    let cookie = res
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::to_owned);
    (res.status(), cookie)
}

/// Every file under `dir`, relative to it.
fn files_under(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            if entry.path().is_dir() {
                stack.push(entry.path());
            } else {
                let rel = entry.path().strip_prefix(dir).expect("under").to_owned();
                out.push(rel.display().to_string());
            }
        }
    }
    out.sort();
    out
}

#[tokio::test]
async fn deleting_an_account_removes_everything_and_the_old_token_cannot_return() {
    let root = tempfile::tempdir().expect("tempdir");
    let server = project(200).await;
    let mut state = hosted(root.path(), &server, true);
    state.uploads_dir = root.path().join("staging");
    let staged = state.uploads_dir.join(ANN).join("half-sent");
    std::fs::create_dir_all(&staged).expect("mkdir");
    std::fs::write(staged.join("take.wav"), b"RIFF").expect("write");
    let registry = state.registry.clone();
    let usage = state.usage.clone();
    usage.record(ANN, Meter::Render, 30.0);
    usage.record(BOB, Meter::Render, 30.0);
    let app = router(state);
    let ann_token = token(&server, ANN, now() - 60);
    let (status, ann) = sign_in(&app, &ann_token).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let ann = ann.expect("cookie");
    let (_, bob) = sign_in(&app, &token(&server, BOB, now())).await;
    let bob = bob.expect("cookie");
    assert_eq!(account(&app, &ann).await.0, StatusCode::OK);
    assert_eq!(account(&app, &bob).await.0, StatusCode::OK);
    // A live workspace with a config folder, and files like a user's.
    drop(registry.lease(ANN).expect("lease"));
    let data = DataRoot::new(root.path());
    std::fs::create_dir_all(data.user_dir(ANN).join("p/x/derived")).expect("mkdir");
    std::fs::write(data.user_dir(ANN).join("cfg/secrets.json"), b"sealed").expect("write");
    std::fs::write(data.user_dir(ANN).join("p/x/derived/a.wav"), b"audio").expect("write");
    // Today's usage counts, kept outside the user's folder (#1262).
    std::fs::create_dir_all(data.usage_file(ANN).parent().expect("parent")).expect("mkdir");
    std::fs::write(data.usage_file(ANN), b"{}").expect("write");
    // A save cut short leaves its temporary copy beside it.
    std::fs::write(data.usage_file(ANN).with_extension("json.tmp"), b"{}").expect("write");
    std::fs::write(data.usage_file(BOB), b"{}").expect("write");

    let (status, body) = delete(&app, &ann).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    assert!(
        !root.path().join("staging").join(ANN).exists(),
        "a half-sent upload goes too"
    );
    assert!(
        !data.user_dir(ANN).exists(),
        "left: {:?}",
        files_under(&data.user_dir(ANN))
    );
    assert!(
        !data.usage_file(ANN).exists(),
        "the day's usage counts go too (#1262)"
    );
    assert!(data.usage_file(BOB).exists(), "another user's counts stay");
    assert_eq!(usage.used(ANN, Meter::Render), 0.0, "and none in memory");
    assert_eq!(usage.used(BOB, Meter::Render), 30.0);
    // Nothing named for the deleted user is left under the data root, but
    // the tombstone that keeps their old tokens refused.
    let left: Vec<_> = files_under(root.path())
        .into_iter()
        .filter(|f| f.contains(ANN))
        .collect();
    let tombstone = data
        .tombstone(ANN)
        .strip_prefix(root.path())
        .expect("under")
        .display()
        .to_string();
    assert_eq!(left, vec![tombstone], "only the tombstone stays");
    assert_eq!(
        files_under(&data.users_dir())
            .iter()
            .filter(|f| f.contains(ANN))
            .count(),
        0
    );
    let deletes: Vec<_> = server
        .received_requests()
        .await
        .expect("recorded")
        .into_iter()
        .filter(|r| r.method.as_str() == "DELETE")
        .collect();
    assert_eq!(deletes.len(), 1);
    assert_eq!(deletes[0].url.path(), format!("/auth/v1/admin/users/{ANN}"));
    let tombstone = std::fs::read_to_string(data.tombstone(ANN)).expect("tombstone");
    assert!(
        tombstone.trim().parse::<u64>().is_ok(),
        "the sign-in is deleted, so the tombstone owes nothing: {tombstone}"
    );
    assert!(
        !registry.users().contains(&ANN.to_owned()),
        "workspace closed"
    );

    let (status, _) = support::invoke(&app, &ann, "get_session_head", json!({})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "every session ended");
    let (status, cookie) = sign_in(&app, &ann_token).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "a token from before cannot sign back in"
    );
    assert!(cookie.is_none());
    assert!(!data.user_dir(ANN).exists(), "and makes no new folder");
    assert_eq!(
        account(&app, &bob).await,
        (StatusCode::OK, json!({"status": "active"}))
    );
}

#[tokio::test]
async fn an_open_event_stream_ends_when_the_account_is_deleted() {
    let root = tempfile::tempdir().expect("tempdir");
    let server = project(200).await;
    let state = hosted(root.path(), &server, true);
    let registry = state.registry.clone();
    let app = router(state);
    let (_, ann) = sign_in(&app, &token(&server, ANN, now() - 60)).await;
    let ann = ann.expect("cookie");
    // A live workspace, as an open tab has.
    drop(registry.lease(ANN).expect("lease"));
    let req = Request::get("/api/events")
        .header(header::COOKIE, ann.as_str())
        .body(Body::empty())
        .expect("request");
    let res = app.clone().oneshot(req).await.expect("response");
    assert_eq!(res.status(), StatusCode::OK);
    let mut stream = res.into_body();

    let (status, body) = delete(&app, &ann).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let ended = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while let Some(Ok(_)) = stream.frame().await {}
    })
    .await;
    assert!(ended.is_ok(), "the deleted user's event stream stayed open");
}

#[tokio::test]
async fn deletion_needs_an_email_link_sign_in_from_the_last_ten_minutes() {
    let root = tempfile::tempdir().expect("tempdir");
    let server = project(200).await;
    let app = router(hosted(root.path(), &server, true));
    let (_, ann) = sign_in(&app, &token(&server, ANN, now() - 11 * 60)).await;
    let ann = ann.expect("cookie");
    assert_eq!(account(&app, &ann).await.0, StatusCode::OK);
    let (status, body) = delete(&app, &ann).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["signInAgain"], json!(true));
    assert!(
        DataRoot::new(root.path()).user_dir(ANN).is_dir(),
        "nothing deleted"
    );
}

/// The Supabase client for `server`, with the secret key.
fn admin(server: &MockServer) -> Supabase {
    Supabase::new(&server.uri())
        .expect("loopback project")
        .with_secret_key(SECRET.into())
}

/// The DELETEs `server` received, by path.
async fn deletes(server: &MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .expect("recorded")
        .into_iter()
        .filter(|r| r.method.as_str() == "DELETE")
        .map(|r| r.url.path().to_owned())
        .collect()
}

/// A process that stops after the tombstone and before the Supabase call
/// still deletes the user at Supabase: the next start removes the files and
/// the sweep deletes the sign-in, retrying while Supabase cannot be reached
/// and taking "no such user" as done (#1195's rule: a deletion that has
/// started always finishes everywhere).
#[tokio::test]
async fn a_deletion_cut_short_before_supabase_finishes_there_after_a_restart() {
    let root = tempfile::tempdir().expect("tempdir");
    let data = DataRoot::new(root.path());
    {
        let state = state(root.path(), 10, Arc::default());
        let admission = state.registry.admission().clone();
        admission.admit(ANN).expect("room");
        admission.admit(BOB).expect("room");
        admission.begin_delete(ANN).expect("tombstone");
        // The process stops here.
    }
    let state = state(root.path(), 10, Arc::default());
    let admission = state.registry.admission().clone();
    assert!(!data.user_dir(ANN).exists(), "the start removed the files");
    assert!(admission.is_deleted(ANN));
    assert_eq!(admission.owed_sign_ins(), vec![ANN.to_owned()]);

    // Supabase cannot be reached: still owed, tried again next sweep.
    let down = project(503).await;
    web_server::account::finish_sign_in_deletions(&admission, Some(&admin(&down))).await;
    assert_eq!(deletes(&down).await.len(), 2, "tried twice");
    assert_eq!(admission.owed_sign_ins(), vec![ANN.to_owned()]);
    admission.finish_deletions();
    assert!(admission.is_deleted(ANN), "an owed tombstone stays");

    // Back up and deleting: one call, and nothing is owed any more.
    let up = project(200).await;
    web_server::account::finish_sign_in_deletions(&admission, Some(&admin(&up))).await;
    assert_eq!(
        deletes(&up).await,
        vec![format!("/auth/v1/admin/users/{ANN}")]
    );
    assert!(admission.owed_sign_ins().is_empty());
    let saved = std::fs::read_to_string(data.tombstone(ANN)).expect("tombstone");
    assert!(saved.trim().parse::<u64>().is_ok(), "{saved}");
    assert!(data.user_dir(BOB).is_dir(), "bob is untouched");

    // A user Supabase no longer has (the process stopped after the call)
    // counts as deleted.
    admission.begin_delete(BOB).expect("tombstone");
    drop(state);
    let state = self::state(root.path(), 10, Arc::default());
    let admission = state.registry.admission().clone();
    // Without Supabase this server cannot finish it: still owed.
    web_server::account::finish_sign_in_deletions(&admission, None).await;
    assert_eq!(admission.owed_sign_ins(), vec![BOB.to_owned()]);
    // A 404 that is not Supabase's own "no such user" (a proxy's, a wrong
    // project URL's) is a failure.
    let bare = project(404).await;
    web_server::account::finish_sign_in_deletions(&admission, Some(&admin(&bare))).await;
    assert_eq!(admission.owed_sign_ins(), vec![BOB.to_owned()]);
    let gone = project_answering(no_such_user()).await;
    web_server::account::finish_sign_in_deletions(&admission, Some(&admin(&gone))).await;
    assert!(admission.owed_sign_ins().is_empty());
    assert!(!data.user_dir(BOB).exists());
}

/// A client that hangs up while the server waits on Supabase does not cut
/// the deletion short: it finishes everywhere, as if the client had stayed.
#[tokio::test]
async fn a_deletion_finishes_when_the_client_hangs_up_halfway() {
    let root = tempfile::tempdir().expect("tempdir");
    let server =
        project_answering(ResponseTemplate::new(200).set_delay(Duration::from_millis(600))).await;
    let state = hosted(root.path(), &server, true);
    let admission = state.registry.admission().clone();
    let app = router(state);
    let (_, ann) = sign_in(&app, &token(&server, ANN, now())).await;
    let ann = ann.expect("cookie");
    assert_eq!(account(&app, &ann).await.0, StatusCode::OK);
    let req = Request::post("/api/account/delete")
        .header(header::COOKIE, &ann)
        .body(Body::empty())
        .expect("request");
    let data = DataRoot::new(root.path());
    let client = tokio::spawn(app.clone().oneshot(req));
    // Hang up once the deletion has started and waits on Supabase: the
    // server drops the request's handler, as hyper does for a closed
    // connection.
    while !data.tombstone(ANN).exists() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    client.abort();
    assert!(
        client.await.is_err_and(|e| e.is_cancelled()),
        "the client left before the answer"
    );
    let finished = async {
        while data.user_dir(ANN).exists() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), finished)
        .await
        .expect("the files went");
    assert_eq!(deletes(&server).await.len(), 1);
    let saved = std::fs::read_to_string(data.tombstone(ANN)).expect("tombstone");
    assert!(saved.trim().parse::<u64>().is_ok(), "nothing owed: {saved}");
    assert!(admission.owed_sign_ins().is_empty());
    assert_eq!(account(&app, &ann).await.0, StatusCode::UNAUTHORIZED);
}

/// When Supabase fails and the tombstone cannot be taken back, the server
/// does not claim nothing was deleted: the deletion goes ahead (202), the
/// session ends, and the sweep owes the sign-in.
#[tokio::test]
async fn a_deletion_whose_tombstone_cannot_be_taken_back_goes_ahead() {
    let root = tempfile::tempdir().expect("tempdir");
    let server =
        project_answering(ResponseTemplate::new(500).set_delay(Duration::from_millis(400))).await;
    let state = hosted(root.path(), &server, true);
    let admission = state.registry.admission().clone();
    let app = router(state);
    let (_, ann) = sign_in(&app, &token(&server, ANN, now())).await;
    let ann = ann.expect("cookie");
    assert_eq!(account(&app, &ann).await.0, StatusCode::OK);
    let data = DataRoot::new(root.path());
    let stone = data.tombstone(ANN);
    let swap = {
        let stone = stone.clone();
        tokio::spawn(async move {
            while !stone.exists() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            // A folder in its place cannot be removed as a file.
            std::fs::remove_file(&stone).expect("remove");
            std::fs::create_dir_all(stone.join("stuck")).expect("folder");
        })
    };
    let (status, _) = delete(&app, &ann).await;
    swap.await.expect("swapped");
    assert_eq!(status, StatusCode::ACCEPTED);
    assert!(admission.is_deleted(ANN));
    assert_eq!(admission.owed_sign_ins(), vec![ANN.to_owned()]);
    assert_eq!(account(&app, &ann).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn when_supabase_refuses_nothing_is_deleted() {
    let root = tempfile::tempdir().expect("tempdir");
    let server = project(500).await;
    let app = router(hosted(root.path(), &server, true));
    let (_, ann) = sign_in(&app, &token(&server, ANN, now())).await;
    let ann = ann.expect("cookie");
    assert_eq!(account(&app, &ann).await.0, StatusCode::OK);
    let (status, _) = delete(&app, &ann).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(DataRoot::new(root.path()).user_dir(ANN).is_dir());
    assert_eq!(
        account(&app, &ann).await,
        (StatusCode::OK, json!({"status": "active"})),
        "the account stands and the session still works"
    );
}

#[tokio::test]
async fn without_the_secret_key_deletion_is_refused_before_anything_changes() {
    let root = tempfile::tempdir().expect("tempdir");
    let server = project(200).await;
    let app = router(hosted(root.path(), &server, false));
    let (_, ann) = sign_in(&app, &token(&server, ANN, now())).await;
    let ann = ann.expect("cookie");
    assert_eq!(account(&app, &ann).await.0, StatusCode::OK);
    assert_eq!(delete(&app, &ann).await.0, StatusCode::SERVICE_UNAVAILABLE);
    assert!(DataRoot::new(root.path()).user_dir(ANN).is_dir());
}

#[tokio::test]
async fn deletion_waits_while_the_users_work_is_running() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = state(root.path(), 10, Arc::default());
    let dana = support::cookie_for(&state, support::OWNER);
    let registry = state.registry.clone();
    let limits = state.limits.clone();
    let app = router(state);
    assert_eq!(account(&app, &dana).await.0, StatusCode::OK);

    let lease = registry.lease(support::OWNER).expect("lease");
    // Said for a deletion, not as the busy project a lease refusal names.
    assert_eq!(
        delete(&app, &dana).await,
        (StatusCode::CONFLICT, json!({ "error": STILL_RUNNING }))
    );
    drop(lease);
    let upload = limits
        .admit(
            support::OWNER,
            web_server::limits::Ask::Exclusive(web_server::limits::Exclusive::Upload),
        )
        .expect("slot");
    assert_eq!(delete(&app, &dana).await.0, StatusCode::CONFLICT);
    drop(upload);
    assert_eq!(
        account(&app, &dana).await,
        (StatusCode::OK, json!({"status": "active"})),
        "a refused deletion changes nothing"
    );
    assert_eq!(
        delete(&app, &dana).await.0,
        StatusCode::NO_CONTENT,
        "dev mode: no Supabase"
    );
    assert!(!DataRoot::new(root.path()).user_dir(support::OWNER).exists());
}

/// #1336: a request the page has in flight as the person deletes their
/// account (a view save, a read) ends in a moment, so the deletion waits for
/// it instead of refusing.
#[tokio::test]
async fn deletion_waits_briefly_for_a_short_request_in_flight() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = state(root.path(), 10, Arc::default());
    let dana = support::cookie_for(&state, support::OWNER);
    let registry = state.registry.clone();
    let app = router(state);
    assert_eq!(account(&app, &dana).await.0, StatusCode::OK);

    let held = registry.lease(support::OWNER).expect("lease");
    let deleting = {
        let (app, dana) = (app.clone(), dana.clone());
        tokio::spawn(async move { delete(&app, &dana).await })
    };
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    assert!(
        !deleting.is_finished(),
        "the deletion waits instead of refusing"
    );
    // It waits behind the tombstone: no new request starts meanwhile, or
    // a steady stream of them would keep the deletion from ever running.
    let during = registry.lease(support::OWNER);
    assert_eq!(during.as_ref().err(), Some(&Refusal::Deleted));
    drop(during);
    drop(held);
    assert_eq!(deleting.await.expect("join").0, StatusCode::NO_CONTENT);
    assert!(!DataRoot::new(root.path()).user_dir(support::OWNER).exists());
}

#[tokio::test]
async fn sign_in_is_limited_per_client_address() {
    let root = tempfile::tempdir().expect("tempdir");
    let server = project(200).await;
    let mut state = hosted(root.path(), &server, true);
    state.sign_in_limits = Arc::new(web_server::limits::RateLimits::new(2, 1));
    state.proxy_hops = 1;
    let app = router(state);
    let attempt = |ip: &'static str| {
        Request::post("/auth/session")
            .header("x-forwarded-for", ip)
            .header(header::AUTHORIZATION, "Bearer not-a-token")
            .body(Body::empty())
            .expect("request")
    };
    for _ in 0..2 {
        assert_eq!(
            send(&app, attempt("203.0.113.7")).await.0,
            StatusCode::UNAUTHORIZED
        );
    }
    let res = app
        .clone()
        .oneshot(attempt("203.0.113.7"))
        .await
        .expect("response");
    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(res.headers().contains_key(header::RETRY_AFTER));
    assert_eq!(
        send(&app, attempt("198.51.100.1")).await.0,
        StatusCode::UNAUTHORIZED,
        "another address has its own allowance"
    );
}
