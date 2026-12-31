//! Projects as ids (#1187): each user sees, opens and deletes only their
//! own, an id never names the user's top folder or their `cfg/`, a tab
//! whose project is no longer the open one is refused, and a project whose
//! clips name files outside its store is not opened.

mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

use web_server::projects::PROJECT_HEADER;
use web_server::registry::{DataRoot, Limits, Refusal};
use web_server::{router, AppState, WorkspaceRegistry};

const EVE: &str = "eve";

fn state(root: &Path) -> AppState {
    state_waiting(root, Limits::default().busy_wait)
}

/// [`state`] whose Save As, open and delete wait `busy_wait` for a request
/// in flight.
fn state_waiting(root: &Path, busy_wait: std::time::Duration) -> AppState {
    let limits = Limits {
        max_workspaces_per_process: 2,
        busy_wait,
        ..Limits::default()
    };
    let registry = WorkspaceRegistry::new(limits, Some(DataRoot::new(root)));
    AppState::new(Arc::new(registry))
}

/// `POST /api/cmd/{name}` with an optional tab header.
async fn call(
    app: &Router,
    cookie: &str,
    name: &str,
    args: Value,
    tab: Option<&str>,
) -> (StatusCode, Value) {
    let mut req = Request::post(format!("/api/cmd/{name}"))
        .header(header::COOKIE, cookie)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(tab) = tab {
        req = req.header(PROJECT_HEADER, tab);
    }
    let res = app
        .clone()
        .oneshot(req.body(Body::from(args.to_string())).expect("request"))
        .await
        .expect("response");
    let status = res.status();
    let bytes = res.into_body().collect().await.expect("body").to_bytes();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("a JSON body")
    };
    (status, body)
}

async fn create(app: &Router, cookie: &str, name: &str) -> String {
    let (status, body) = call(app, cookie, "create_project", json!({ "name": name }), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["name"], name);
    body["path"].as_str().expect("an id").to_owned()
}

fn folder(root: &Path, user: &str, id: &str) -> PathBuf {
    DataRoot::new(root).projects_dir(user).join(id)
}

#[tokio::test]
async fn a_user_creates_lists_and_opens_projects_by_id_and_sees_no_server_path() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = state(root.path());
    let dana = support::cookie_for(&state, support::OWNER);
    let app = router(state);

    let first = create(&app, &dana, "Episode 1").await;
    let second = create(&app, &dana, "Episode 2").await;
    assert!(web_server::projects::is_id(&first) && first != second);
    assert!(folder(root.path(), support::OWNER, &first)
        .join("project.json")
        .is_file());

    let (status, body) = call(&app, &dana, "open_project", json!({ "path": first }), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["path"], first.as_str(), "the id, not the folder");
    assert!(
        !body.to_string().contains(&*root.path().to_string_lossy()),
        "no server path reaches the page: {body}"
    );

    let (status, body) = call(&app, &dana, "list_recent_projects", json!({}), None).await;
    assert_eq!(status, StatusCode::OK);
    let rows = body.as_array().expect("rows");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["path"], first.as_str(), "the opened one first");
    assert_eq!(rows[0]["name"], "Episode 1");
    assert!(!body.to_string().contains(&*root.path().to_string_lossy()));
}

#[tokio::test]
async fn one_user_cannot_list_open_or_delete_anothers_project() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = state(root.path());
    let dana = support::cookie_for(&state, support::OWNER);
    let eve = support::cookie_for(&state, EVE);
    let app = router(state);
    let id = create(&app, &dana, "Dana's").await;

    let (status, body) = call(&app, &eve, "list_recent_projects", json!({}), None).await;
    assert_eq!((status, body), (StatusCode::OK, json!([])));
    let (status, _) = call(&app, &eve, "open_project", json!({ "path": id }), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(&app, &eve, "delete_project", json!({ "id": id }), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(
        folder(root.path(), support::OWNER, &id).is_dir(),
        "still there"
    );
}

/// Security review: no request can make a project of the user's own top
/// folder or their `cfg/`, where their settings and saved keys live.
#[tokio::test]
async fn open_and_delete_refuse_the_users_own_folder_and_cfg() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = state(root.path());
    let dana = support::cookie_for(&state, support::OWNER);
    let app = router(state);
    let data = DataRoot::new(root.path());
    std::fs::create_dir_all(data.config_dir(support::OWNER)).expect("cfg");
    std::fs::write(data.config_dir(support::OWNER).join("secrets"), "x").expect("a key");
    let user_dir = data.user_dir(support::OWNER).to_string_lossy().into_owned();
    let cfg = data
        .config_dir(support::OWNER)
        .to_string_lossy()
        .into_owned();

    for asked in [
        "",
        ".",
        "..",
        "cfg",
        "../cfg",
        "p",
        "../p",
        "../../eve/cfg",
        &user_dir,
        &cfg,
    ] {
        let (status, _) = call(&app, &dana, "open_project", json!({ "path": asked }), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "open {asked:?}");
        let (status, _) = call(&app, &dana, "delete_project", json!({ "id": asked }), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "delete {asked:?}");
        let (status, _) = call(
            &app,
            &dana,
            "save_project_as",
            json!({ "dest": asked }),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "save as {asked:?}");
    }
    assert!(data.config_dir(support::OWNER).join("secrets").is_file());
}

#[tokio::test]
async fn deleting_a_project_removes_it_and_frees_the_quota_at_once() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = state(root.path());
    let registry = Arc::clone(&state.registry);
    let dana = support::cookie_for(&state, support::OWNER);
    let app = router(state);
    let id = create(&app, &dana, "Big").await;
    let dir = folder(root.path(), support::OWNER, &id);
    std::fs::write(dir.join("take.wav"), vec![0u8; 64 * 1024]).expect("audio");
    let used = {
        let lease = registry.existing(support::OWNER).expect("live");
        lease.quota().recount();
        lease.quota().used()
    };
    assert!(used >= 64 * 1024, "{used}");

    let (status, body) = call(&app, &dana, "delete_project", json!({ "id": id }), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!dir.exists());
    let after = registry
        .existing(support::OWNER)
        .expect("live")
        .quota()
        .used();
    assert!(after < 64 * 1024, "recounted after the delete: {after}");
    let (_, body) = call(&app, &dana, "list_recent_projects", json!({}), None).await;
    assert_eq!(body, json!([]));
}

/// A download holds no lease, so a delete stops it before the folder goes,
/// but only a download of the project being deleted, and only once the
/// delete is admitted: deleting another project, or a delete that is
/// refused, leaves it running (#1396).
#[tokio::test]
async fn deleting_a_project_stops_only_a_download_of_that_project() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = state(root.path());
    let downloads = Arc::clone(&state.downloads);
    let dana = support::cookie_for(&state, support::OWNER);
    let app = router(state);
    let a = create(&app, &dana, "A").await;
    let b = create(&app, &dana, "B").await;
    let ticket = downloads
        .start(support::OWNER, &folder(root.path(), support::OWNER, &a))
        .expect("a place");

    let (status, body) = call(&app, &dana, "delete_project", json!({ "id": b }), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(ticket.why_stop().is_none(), "another project's delete");
    let (status, _) = call(&app, &dana, "delete_project", json!({ "id": "x" }), None).await;
    assert_ne!(status, StatusCode::OK);
    assert!(ticket.why_stop().is_none(), "a refused delete");

    let (status, body) = call(&app, &dana, "delete_project", json!({ "id": a }), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(ticket.why_stop().is_some(), "its own project's delete");
}

/// An upload, or an export link, from a tab whose project is no longer the
/// open one would put the file in, or fetch it from, another project: it is
/// refused as a command from that tab is, before anything is read.
#[tokio::test]
async fn an_upload_or_export_from_a_stale_tab_is_refused() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = state(root.path());
    let dana = support::cookie_for(&state, support::OWNER);
    let app = router(state);
    let a = create(&app, &dana, "A").await;
    let b = create(&app, &dana, "B").await;
    let (status, _) = call(&app, &dana, "open_project", json!({ "path": b }), None).await;
    assert_eq!(status, StatusCode::OK);
    let send = |req: axum::http::request::Builder, body: Body| {
        let app = app.clone();
        async move {
            app.oneshot(req.body(body).expect("request"))
                .await
                .expect("response")
        }
    };

    let res = send(
        Request::put("/api/uploads/take.wav")
            .header(header::COOKIE, &dana)
            .header(PROJECT_HEADER, &a),
        Body::from(vec![0u8; 64]),
    )
    .await;
    assert_eq!(res.status(), StatusCode::CONFLICT, "upload from A's tab");
    let get = |uri: String| {
        Request::get(uri)
            .header(header::COOKIE, &dana)
            .header("sec-fetch-site", "same-origin")
    };
    let res = send(
        get(format!("/api/exports/mix.wav?project={a}")),
        Body::empty(),
    )
    .await;
    assert_eq!(
        res.status(),
        StatusCode::CONFLICT,
        "export link from A's tab"
    );
    let res = send(
        get(format!("/api/exports/mix.wav?project={b}")),
        Body::empty(),
    )
    .await;
    assert_eq!(
        res.status(),
        StatusCode::NOT_FOUND,
        "B's tab: no such export"
    );
}

#[tokio::test]
async fn a_tab_whose_project_is_no_longer_open_is_refused() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = state(root.path());
    let dana = support::cookie_for(&state, support::OWNER);
    let app = router(state);
    let a = create(&app, &dana, "A").await;
    let b = create(&app, &dana, "B").await;
    give_a_head(&folder(root.path(), support::OWNER, &a));
    let (status, _) = call(&app, &dana, "open_project", json!({ "path": a }), None).await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = call(&app, &dana, "list_markers", json!({}), Some(&a)).await;
    assert_eq!(status, StatusCode::OK, "the open project's tab: {body}");
    let (status, _) = call(&app, &dana, "list_markers", json!({}), None).await;
    assert_eq!(status, StatusCode::OK, "a tab that has opened nothing yet");

    let (status, _) = call(&app, &dana, "open_project", json!({ "path": b }), None).await;
    assert_eq!(status, StatusCode::OK, "another tab opens B");
    let (status, body) = call(&app, &dana, "list_markers", json!({}), Some(&a)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body["reload"], true,
        "the page keys its Reload on this: {body}"
    );
}

/// A tab whose workspace was evicted while it idled sends its next edit to
/// a fresh workspace with no project open: the server opens the tab's
/// project again first, so the edit goes through (#1352), but never over a
/// project another tab opened meanwhile, and never another user's.
#[tokio::test]
async fn an_evicted_tabs_next_edit_opens_its_project_again() {
    let root = tempfile::tempdir().expect("tempdir");
    let limits = Limits {
        max_workspaces_per_process: 2,
        idle_ttl: std::time::Duration::ZERO,
        ..Limits::default()
    };
    let registry = Arc::new(WorkspaceRegistry::new(
        limits,
        Some(DataRoot::new(root.path())),
    ));
    let state = AppState::new(Arc::clone(&registry));
    let dana = support::cookie_for(&state, support::OWNER);
    let eve = support::cookie_for(&state, EVE);
    let app = router(state);
    let a = create(&app, &dana, "A").await;
    let b = create(&app, &dana, "B").await;
    give_a_head(&folder(root.path(), support::OWNER, &a));
    give_a_head(&folder(root.path(), support::OWNER, &b));
    let (status, _) = call(&app, &dana, "open_project", json!({ "path": a }), None).await;
    assert_eq!(status, StatusCode::OK);

    assert_eq!(registry.evict_idle(), vec![support::OWNER.to_owned()]);
    let (status, body) = call(&app, &dana, "list_markers", json!({}), Some(&a)).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the evicted tab's edit goes through: {body}"
    );
    let (status, body) = call(&app, &dana, "list_markers", json!({}), Some(&a)).await;
    assert_eq!(status, StatusCode::OK, "and A stays open: {body}");

    // A headerless request makes an empty workspace first: still reopened.
    registry.evict_idle();
    // (With no project open the command itself fails; its lease stays made.)
    call(&app, &dana, "list_markers", json!({}), None).await;
    let (status, body) = call(&app, &dana, "list_markers", json!({}), Some(&a)).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Another tab opened B after the eviction: A's tab is stale, not B's thief.
    registry.evict_idle();
    let (status, _) = call(&app, &dana, "open_project", json!({ "path": b }), None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = call(&app, &dana, "list_markers", json!({}), Some(&a)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["reload"], true, "{body}");
    let (status, body) = call(&app, &dana, "list_markers", json!({}), Some(&b)).await;
    assert_eq!(status, StatusCode::OK, "B is still the open one: {body}");

    // Another user's tab naming Dana's project opens nothing.
    let (status, body) = call(&app, &eve, "list_markers", json!({}), Some(&a)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (status, body) = call(&app, &dana, "list_markers", json!({}), Some(&b)).await;
    assert_eq!(status, StatusCode::OK, "Dana's B untouched: {body}");
}

/// An open, an evicted tab's reopen or a Save As racing a delete of the
/// same project never brings the deleted folder back, nor leaves a
/// workspace on it, once the delete answered OK (#1380). Before the fix
/// about half of these runs left the folder behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_deleted_while_it_opens_stays_deleted() {
    let root = tempfile::tempdir().expect("tempdir");
    let limits = Limits {
        max_workspaces_per_process: 4,
        idle_ttl: std::time::Duration::ZERO,
        ..Limits::default()
    };
    let registry = Arc::new(WorkspaceRegistry::new(
        limits,
        Some(DataRoot::new(root.path())),
    ));
    let mut state = AppState::new(Arc::clone(&registry));
    state.limits = Arc::new(web_server::limits::RateLimits::new(100_000, 100_000));
    let dana = support::cookie_for(&state, support::OWNER);
    let app = router(state);
    let source = create(&app, &dana, "Source").await;
    give_a_head(&folder(root.path(), support::OWNER, &source));
    for round in 0..120 {
        let kind = round % 3;
        let id = create(&app, &dana, "A").await;
        let dir = folder(root.path(), support::OWNER, &id);
        if kind != 2 {
            give_a_head(&dir);
        } else {
            // Save As copies the open project into a fresh `id`.
            let (status, _) =
                call(&app, &dana, "open_project", json!({ "path": source }), None).await;
            assert_eq!(status, StatusCode::OK);
        }
        registry.evict_idle();
        let (app1, app2, c1, c2, i1, i2) = (
            app.clone(),
            app.clone(),
            dana.clone(),
            dana.clone(),
            id.clone(),
            id.clone(),
        );
        let racer = tokio::spawn(async move {
            match kind {
                0 => call(&app1, &c1, "open_project", json!({ "path": i1 }), None).await,
                1 => call(&app1, &c1, "list_markers", json!({}), Some(&i1)).await,
                _ => call(&app1, &c1, "save_project_as", json!({ "dest": i1 }), None).await,
            }
        });
        let deleter = tokio::spawn(async move {
            call(&app2, &c2, "delete_project", json!({ "id": i2 }), None).await
        });
        let (_, deleted) = (racer.await.expect("racer"), deleter.await.expect("deleter"));
        if deleted.0 == StatusCode::OK {
            assert!(
                !dir.exists(),
                "round {round} (kind {kind}): the deleted folder came back"
            );
            if let Ok(lease) = registry.existing(support::OWNER) {
                let open = app_core::open_project::project_dir(lease.workspace()).ok();
                assert_ne!(
                    open.as_deref(),
                    Some(dir.as_path()),
                    "round {round}: a workspace on the deleted folder"
                );
            }
        }
        registry.evict_idle();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[tokio::test]
async fn save_as_copies_into_a_new_empty_project_and_keeps_its_name() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = state(root.path());
    let dana = support::cookie_for(&state, support::OWNER);
    let app = router(state);
    let src = create(&app, &dana, "Original").await;
    let (status, _) = call(&app, &dana, "open_project", json!({ "path": src }), None).await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = call(&app, &dana, "save_project_as", json!({ "dest": src }), None).await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "not into a project with work: {body}"
    );

    let copy = create(&app, &dana, "Copy").await;
    let (status, body) = call(
        &app,
        &dana,
        "save_project_as",
        json!({ "dest": copy }),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let meta = app_core::project::read_meta(&folder(root.path(), support::OWNER, &copy));
    assert_eq!(meta.name, "Copy");
    assert!(folder(root.path(), support::OWNER, &copy)
        .join(".audiograph")
        .is_dir());
}

/// A copy is as large as the project it copies: Save As holds that room
/// before it starts, so a copy that would take the storage past the limit is
/// refused (507) with nothing written, where it once only asked whether the
/// storage was already over.
#[tokio::test]
async fn save_as_refuses_a_copy_that_would_not_fit() {
    let root = tempfile::tempdir().expect("tempdir");
    let limits = Limits {
        max_workspaces_per_process: 2,
        quota_bytes: Some(300 * 1024),
        ..Limits::default()
    };
    let state = AppState::new(Arc::new(WorkspaceRegistry::new(
        limits,
        Some(DataRoot::new(root.path())),
    )));
    let dana = support::cookie_for(&state, support::OWNER);
    let app = router(state);
    let src = create(&app, &dana, "Big").await;
    std::fs::write(
        folder(root.path(), support::OWNER, &src).join("take.wav"),
        vec![0u8; 200 * 1024],
    )
    .expect("audio");
    let (status, _) = call(&app, &dana, "open_project", json!({ "path": src }), None).await;
    assert_eq!(status, StatusCode::OK);
    let copy = create(&app, &dana, "Copy").await;
    let (status, body) = call(
        &app,
        &dana,
        "save_project_as",
        json!({ "dest": copy }),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::INSUFFICIENT_STORAGE, "{body}");
    assert!(
        !folder(root.path(), support::OWNER, &copy)
            .join("take.wav")
            .exists(),
        "nothing copied"
    );
}

/// ADR 0013 §4 point 1: on the web no clip names a file outside the
/// project's store folders, so a project that does is not opened.
#[tokio::test]
async fn a_project_whose_clips_name_outside_files_is_not_opened() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = state(root.path());
    let dana = support::cookie_for(&state, support::OWNER);
    let app = router(state);
    let id = create(&app, &dana, "Planted").await;
    let dir = folder(root.path(), support::OWNER, &id);
    let outside = DataRoot::new(root.path()).config_dir(EVE).join("secrets");
    let mut store = session::Store::open(&dir).expect("store");
    store.append(node_with(Some(&outside))).expect("append");
    drop(store);

    let (status, body) = call(&app, &dana, "open_project", json!({ "path": id }), None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        !body.to_string().contains(&*outside.to_string_lossy()),
        "the refusal names no path: {body}"
    );
}

#[tokio::test]
async fn without_a_data_root_the_id_commands_answer_501() {
    let state = support::state(Limits::default());
    let dana = support::cookie_for(&state, support::OWNER);
    let app = router(state);
    let (status, _) = call(&app, &dana, "create_project", json!({ "name": "x" }), None).await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
    let (status, _) = call(&app, &dana, "delete_project", json!({ "id": "x" }), None).await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
}

/// Writes one empty node, so the project has a head to answer from.
fn give_a_head(dir: &Path) {
    let mut store = session::Store::open(dir).expect("store");
    store.append(node_with(None)).expect("append");
}

/// A node with one track, holding a clip of `source` if given.
fn node_with(source: Option<&Path>) -> session::SessionNode {
    let clips = source
        .map(|source| {
            serde_json::from_value::<session::Clip>(json!({
                "source_path": source,
                "start_in_track": 0,
                "source_offset": 0,
                "length": 48_000,
            }))
            .expect("a clip")
        })
        .into_iter()
        .collect();
    session::SessionNode {
        id: session::NodeId([1u8; 32]),
        parent: None,
        created_at: chrono::Utc::now(),
        label: Some("planted".into()),
        reasoning: None,
        state: session::SessionState {
            tracks: vec![session::Track {
                id: session::TrackId::new(),
                name: "Vox".into(),
                clips,
                gain_db: 0.0,
                pan: 0.0,
                muted: false,
                soloed: false,
                effects: Vec::new(),
                sends: Vec::new(),
            }],
            bus_routing: session::BusGraph::default(),
            master_chain: Vec::new(),
            tempo_map: session::TempoMap::default(),
            key_map: None,
            transcript: None,
            sample_rate: 48_000,
            length_samples: 48_000,
            annotations: Vec::new(),
            sync_lock: false,
        },
        op: None,
    }
}

/// Security review: a `p/<id>` that is a link (to another user's project)
/// is not one of this user's projects, and a clip that is a link in a store
/// folder counts as outside.
#[cfg(unix)]
#[tokio::test]
async fn links_are_not_projects_and_linked_clips_are_refused() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = state(root.path());
    let dana = support::cookie_for(&state, support::OWNER);
    let eve = support::cookie_for(&state, EVE);
    let app = router(state);
    let theirs = create(&app, &eve, "Eve's").await;
    give_a_head(&folder(root.path(), EVE, &theirs));
    let planted = web_server::projects::new_id();
    std::fs::create_dir_all(DataRoot::new(root.path()).projects_dir(support::OWNER)).expect("p");
    std::os::unix::fs::symlink(
        folder(root.path(), EVE, &theirs),
        folder(root.path(), support::OWNER, &planted),
    )
    .expect("link");
    let (status, _) = call(
        &app,
        &dana,
        "open_project",
        json!({ "path": planted }),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(
        &app,
        &dana,
        "delete_project",
        json!({ "id": planted }),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(folder(root.path(), EVE, &theirs).is_dir());

    let id = create(&app, &dana, "Linked clip").await;
    let dir = folder(root.path(), support::OWNER, &id);
    let derived = dir.join(".audiograph").join("derived");
    std::fs::create_dir_all(&derived).expect("derived");
    let secret = DataRoot::new(root.path()).config_dir(EVE).join("secrets");
    std::fs::create_dir_all(secret.parent().expect("cfg")).expect("cfg");
    std::fs::write(&secret, "x").expect("secret");
    let clip = derived.join("abc.wav");
    std::os::unix::fs::symlink(&secret, &clip).expect("link");
    let mut store = session::Store::open(&dir).expect("store");
    store.append(node_with(Some(&clip))).expect("append");
    drop(store);
    let (status, _) = call(&app, &dana, "open_project", json!({ "path": id }), None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

/// The server commands pass the registry's door like every other command:
/// a user it refuses (here: no room while another user's workspace works;
/// on the server also a waitlisted or deleted user) is refused, listing too.
#[tokio::test]
async fn a_user_the_registry_refuses_cannot_list_or_create() {
    let root = tempfile::tempdir().expect("tempdir");
    let registry = WorkspaceRegistry::new(Limits::default(), Some(DataRoot::new(root.path())));
    let state = AppState::new(Arc::new(registry));
    let busy = state.registry.lease(EVE).expect("eve's workspace, held");
    let dana = support::cookie_for(&state, support::OWNER);
    let app = router(state);
    for (name, args) in [
        ("list_recent_projects", json!({})),
        ("create_project", json!({ "name": "x" })),
    ] {
        let (status, _) = call(&app, &dana, name, args, None).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{name}");
    }
    drop(busy);
}

/// A full server says so in a way the page can act on (#1408): person 21's
/// start screen looked normal while every read failed. Each refusal, from a
/// server command and from a registry command alike, carries `Retry-After`
/// and `"full": true`.
#[tokio::test]
async fn a_full_server_says_when_to_try_again() {
    let root = tempfile::tempdir().expect("tempdir");
    let registry = WorkspaceRegistry::new(Limits::default(), Some(DataRoot::new(root.path())));
    let state = AppState::new(Arc::new(registry));
    let busy = state.registry.lease(EVE).expect("eve's workspace, held");
    let dana = support::cookie_for(&state, support::OWNER);
    let app = router(state);
    for name in ["list_recent_projects", "list_tracks"] {
        let req = Request::post(format!("/api/cmd/{name}"))
            .header(header::COOKIE, &dana)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("{}"))
            .expect("request");
        let res = app.clone().oneshot(req).await.expect("response");
        assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE, "{name}");
        let wait = res
            .headers()
            .get(header::RETRY_AFTER)
            .map(|v| v.to_str().unwrap().to_owned());
        assert_eq!(wait.as_deref(), Some("60"), "{name}");
        let bytes = res.into_body().collect().await.expect("body").to_bytes();
        let body: Value = serde_json::from_slice(&bytes).expect("json");
        assert_eq!(body["full"], json!(true), "{name}");
        assert_eq!(
            body["error"],
            json!("the server is full; try again in a minute"),
            "{name}"
        );
    }
    drop(busy);
}

/// ADR 0013 §7.4: the server is the only writer under a user's folder, so
/// every folder there is private to it, after a create, an open and a Save
/// As alike.
#[cfg(unix)]
#[tokio::test]
async fn every_project_folder_is_private_to_the_server() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().expect("tempdir");
    let state = state(root.path());
    let dana = support::cookie_for(&state, support::OWNER);
    let app = router(state);
    let id = create(&app, &dana, "Private").await;
    give_a_head(&folder(root.path(), support::OWNER, &id));
    let (status, _) = call(&app, &dana, "open_project", json!({ "path": id }), None).await;
    assert_eq!(status, StatusCode::OK);
    let copy = create(&app, &dana, "Copy").await;
    let (status, _) = call(
        &app,
        &dana,
        "save_project_as",
        json!({ "dest": copy }),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let mut stack = vec![DataRoot::new(root.path()).projects_dir(support::OWNER)];
    let mut seen = 0;
    while let Some(dir) = stack.pop() {
        let mode = std::fs::metadata(&dir).expect("meta").permissions().mode();
        assert_eq!(mode & 0o077, 0, "{} is {:o}", dir.display(), mode & 0o777);
        seen += 1;
        for entry in std::fs::read_dir(&dir)
            .expect("list")
            .filter_map(Result::ok)
        {
            if entry.file_type().expect("type").is_dir() {
                stack.push(entry.path());
            }
        }
    }
    assert!(seen > 4, "walked the store folders too ({seen})");
}

/// #1336: the page's own view save is still in flight when it sends Save As.
/// A request that ends in a moment must not make Save As refuse: Save As
/// waits for it, keeps any new request out meanwhile, and then runs alone.
#[tokio::test]
async fn save_as_waits_briefly_for_a_short_request_in_flight() {
    let root = tempfile::tempdir().expect("tempdir");
    let st = state(root.path());
    let dana = support::cookie_for(&st, support::OWNER);
    let registry = st.registry.clone();
    let app = router(st);
    let first = create(&app, &dana, "P").await;
    let second = create(&app, &dana, "D").await;
    let (s, b) = call(&app, &dana, "open_project", json!({ "path": first }), None).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let opened = Some(folder(root.path(), support::OWNER, &first));

    // The view save, in flight as Save As arrives.
    let held = registry.lease(support::OWNER).expect("lease");
    let saving = {
        let (app, dana, second) = (app.clone(), dana.clone(), second.clone());
        tokio::spawn(async move {
            call(
                &app,
                &dana,
                "save_project_as",
                json!({ "dest": second }),
                None,
            )
            .await
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    assert!(!saving.is_finished(), "Save As waits instead of refusing");
    assert_eq!(
        registry.lease(support::OWNER).err(),
        Some(Refusal::Busy),
        "while Save As waits, no new request starts on the old project"
    );
    assert_eq!(
        held.project_dir(),
        opened,
        "the request in flight keeps its project"
    );
    drop(held);

    let (s, b) = saving.await.expect("join");
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(
        registry.lease(support::OWNER).expect("lease").project_dir(),
        Some(folder(root.path(), support::OWNER, &second)),
    );
}

/// Save As changes which project the workspace has open in place, so it waits
/// for the workspace to be idle: a request already checked against the old
/// project (a load, an agent turn) must not go on to write into the new one.
/// One that outlasts the wait is refused, and the project stays.
#[tokio::test]
async fn save_as_refuses_a_request_that_outlasts_the_wait() {
    let root = tempfile::tempdir().expect("tempdir");
    let st = state_waiting(root.path(), std::time::Duration::from_millis(100));
    let dana = support::cookie_for(&st, support::OWNER);
    let registry = st.registry.clone();
    let app = router(st);
    let first = create(&app, &dana, "P").await;
    let second = create(&app, &dana, "D").await;
    let (s, b) = call(&app, &dana, "open_project", json!({ "path": first }), None).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let opened = Some(folder(root.path(), support::OWNER, &first));

    // A request in flight holds a lease, as cmd.rs does through the call.
    let held = registry.lease(support::OWNER).expect("lease");
    let (s, b) = call(
        &app,
        &dana,
        "save_project_as",
        json!({ "dest": second }),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT, "{b}");
    assert_eq!(
        held.project_dir(),
        opened,
        "the held workspace kept its project"
    );

    // Once it is done, Save As runs.
    drop(held);
    let (s, b) = call(
        &app,
        &dana,
        "save_project_as",
        json!({ "dest": second }),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(
        registry.lease(support::OWNER).expect("lease").project_dir(),
        Some(folder(root.path(), support::OWNER, &second)),
    );
}

/// #1336, the same clash for the other bodies that need the workspace idle:
/// opening another project and deleting the open one wait for a request
/// that ends in a moment instead of refusing it.
#[tokio::test]
async fn open_and_delete_wait_briefly_for_a_short_request_in_flight() {
    let root = tempfile::tempdir().expect("tempdir");
    let st = state(root.path());
    let dana = support::cookie_for(&st, support::OWNER);
    let registry = st.registry.clone();
    let app = router(st);
    let first = create(&app, &dana, "P").await;
    let second = create(&app, &dana, "Q").await;
    let (s, b) = call(&app, &dana, "open_project", json!({ "path": first }), None).await;
    assert_eq!(s, StatusCode::OK, "{b}");

    for (name, args, now_open) in [
        (
            "open_project",
            json!({ "path": second }),
            Some(second.clone()),
        ),
        ("delete_project", json!({ "id": second }), None),
    ] {
        let held = registry.lease(support::OWNER).expect("lease");
        let asked = {
            let (app, dana, args) = (app.clone(), dana.clone(), args.clone());
            tokio::spawn(async move { call(&app, &dana, name, args, None).await })
        };
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        assert!(!asked.is_finished(), "{name} waits instead of refusing");
        drop(held);
        let (s, b) = asked.await.expect("join");
        assert_eq!(s, StatusCode::OK, "{name}: {b}");
        let open = registry
            .existing(support::OWNER)
            .ok()
            .and_then(|l| l.project_dir());
        assert_eq!(
            open,
            now_open.map(|id| folder(root.path(), support::OWNER, &id)),
            "{name}"
        );
    }
}
