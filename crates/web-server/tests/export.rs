//! `render_range` on the web writes only into the open project's exports
//! folder (ADR 0013 §2): the page names `exports/<file name>`, the server
//! turns that into `<project>/exports/<file name>`, and refuses any other
//! spelling with `400` before anything renders.

mod support;

use axum::http::StatusCode;
use serde_json::{json, Value};
use web_server::policy::UPLOADED;
use web_server::routes::router;

/// Loads a one-second tone as a track, as an upload would, so there is
/// something to render.
async fn with_a_track(app: &axum::Router, cookie: &str, project: &std::path::Path) -> String {
    let store = project.join(UPLOADED);
    std::fs::create_dir_all(&store).unwrap();
    let wav = store.join("tone.wav");
    let samples: Vec<f32> = (0..48_000).map(|i| (i as f32 * 0.01).sin() * 0.5).collect();
    audio_engine::write_wav(&samples, 48_000, 1, &wav).unwrap();
    let (status, body) = support::invoke(
        app,
        cookie,
        "batch_load",
        json!({ "paths": [wav.to_str().unwrap()] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["last_node_id"]
        .as_str()
        .expect("the new head")
        .to_owned()
}

async fn head(app: &axum::Router, cookie: &str) -> String {
    let (status, body) = support::invoke(app, cookie, "get_session_head", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["id"]
        .as_str()
        .or(body.as_str())
        .expect("a head id")
        .to_owned()
}

fn export(node: &str, out: &str) -> Value {
    json!({ "nodeId": node, "startSec": 0.0, "endSec": 1.0, "outPath": out })
}

#[tokio::test]
async fn an_export_lands_in_the_projects_exports_folder() {
    let project = support::project();
    let app = router(support::state_with(project.path()));
    let cookie = support::sign_in(&app).await;
    let node = with_a_track(&app, &cookie, project.path()).await;
    let (status, body) = support::invoke(
        &app,
        &cookie,
        "render_range",
        export(&node, "exports/mix.wav"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let written = project.path().join("exports").join("mix.wav");
    assert!(written.is_file(), "{body}");
}

#[tokio::test]
async fn no_other_spelling_writes() {
    let project = support::project();
    let elsewhere = tempfile::tempdir().unwrap();
    let app = router(support::state_with(project.path()));
    let cookie = support::sign_in(&app).await;
    let node = head(&app, &cookie).await;
    let outside = elsewhere.path().join("x.wav");
    let refused = [
        outside.to_str().unwrap().to_owned(),
        "mix.wav".into(),
        "exports/".into(),
        "exports/.".into(),
        "exports/..".into(),
        "exports/../mix.wav".into(),
        "exports/../../x.wav".into(),
        "exports/sub/mix.wav".into(),
        "exports\\..\\mix.wav".into(),
        "exports/a\\b.wav".into(),
        "exports/c:x.wav".into(),
        "./exports/mix.wav".into(),
        "/exports/mix.wav".into(),
        format!("exports/{}", "a".repeat(256)),
        String::new(),
    ];
    for out in &refused {
        let (status, body) =
            support::invoke(&app, &cookie, "render_range", export(&node, out)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{out:?}: {body}");
    }
    let (status, _) = support::invoke(
        &app,
        &cookie,
        "render_range",
        json!({ "nodeId": node, "startSec": 0.0, "endSec": 1.0, "outPath": 7 }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(!outside.exists());
    let exports = project.path().join("exports");
    let left: Vec<_> = std::fs::read_dir(&exports)
        .map(|d| d.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    assert!(left.is_empty(), "nothing written: {left:?}");
}

/// An exports folder that is a link out of the project is not written
/// through.
#[cfg(unix)]
#[tokio::test]
async fn a_linked_exports_folder_is_refused() {
    let project = support::project();
    let elsewhere = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), project.path().join("exports")).unwrap();
    let app = router(support::state_with(project.path()));
    let cookie = support::sign_in(&app).await;
    let node = head(&app, &cookie).await;
    let (status, body) = support::invoke(
        &app,
        &cookie,
        "render_range",
        export(&node, "exports/mix.wav"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(!elsewhere.path().join("mix.wav").exists());
}

/// A folder where the file would go is not replaced.
#[tokio::test]
async fn a_folder_in_the_way_is_refused() {
    let project = support::project();
    std::fs::create_dir_all(project.path().join("exports/mix.wav")).unwrap();
    let app = router(support::state_with(project.path()));
    let cookie = support::sign_in(&app).await;
    let node = head(&app, &cookie).await;
    let (status, _) = support::invoke(
        &app,
        &cookie,
        "render_range",
        export(&node, "exports/mix.wav"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// A range that ends at or before its start is the request's mistake.
#[tokio::test]
async fn an_empty_or_reversed_range_is_a_bad_request() {
    let project = support::project();
    let app = router(support::state_with(project.path()));
    let cookie = support::sign_in(&app).await;
    let node = with_a_track(&app, &cookie, project.path()).await;
    for (start, end) in [(1.0, 1.0), (1.0, 0.5)] {
        let (status, body) = support::invoke(
            &app,
            &cookie,
            "render_range",
            json!({ "nodeId": node, "startSec": start, "endSec": end, "outPath": "exports/mix.wav" }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{start}..{end}: {body}");
    }
    assert!(!project.path().join("exports/mix.wav").exists());
}

/// A name shaped like an export's staging file is refused: the server
/// clears those from exports folders at start (#1378), so the export would
/// not survive a restart.
#[tokio::test]
async fn a_name_the_start_up_sweep_would_clear_is_refused() {
    let project = support::project();
    let app = router(support::state_with(project.path()));
    let cookie = support::sign_in(&app).await;
    let node = with_a_track(&app, &cookie, project.path()).await;
    let (status, body) = support::invoke(
        &app,
        &cookie,
        "render_range",
        export(&node, "exports/.edytlab-export-mine.partial"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["error"]
            .as_str()
            .is_some_and(|e| e.contains("keeps for exports still being written")),
        "{body}"
    );
    assert!(!project
        .path()
        .join("exports")
        .join(".edytlab-export-mine.partial")
        .exists());
    // A name that only starts or only ends that way is the person's own.
    for name in ["exports/.edytlab-export-mine.wav", "exports/mine.partial"] {
        let (status, body) =
            support::invoke(&app, &cookie, "render_range", export(&node, name)).await;
        assert_eq!(status, StatusCode::OK, "{name}: {body}");
    }
}
