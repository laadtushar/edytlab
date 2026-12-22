//! `batch_load` on the web loads only files uploaded into the open project
//! (ADR 0013 §5, #1218): an upload lands in the project's store, and the
//! path it answers is the one `batch_load` accepts. Any other path, however
//! it is spelled, is refused with `400` before anything loads.

mod support;

use std::path::{Path, PathBuf};

use axum::http::StatusCode;
use serde_json::json;
use web_server::policy::UPLOADED;
use web_server::routes::router;

/// A one-second mono WAV at 48 kHz, as an upload would leave it.
fn wav(path: &Path) {
    let samples: Vec<f32> = (0..48_000).map(|i| (i as f32 * 0.01).sin() * 0.5).collect();
    audio_engine::write_wav(&samples, 48_000, 1, path).unwrap();
}

/// A project with one file in its store, and a WAV outside the project.
fn fixture() -> (tempfile::TempDir, tempfile::TempDir, PathBuf, PathBuf) {
    let project = support::project();
    let store = project.path().join(UPLOADED);
    std::fs::create_dir_all(&store).unwrap();
    let uploaded = store.join("8d95ed78b.wav");
    wav(&uploaded);
    let elsewhere = tempfile::tempdir().unwrap();
    let outside = elsewhere.path().join("someone-else.wav");
    wav(&outside);
    (project, elsewhere, uploaded, outside)
}

fn tracks(dir: &Path) -> usize {
    let store = session::Store::open(dir).unwrap();
    let head = store.head().expect("a head");
    store.get(head).unwrap().state.tracks.len()
}

#[tokio::test]
async fn an_uploaded_file_loads_as_a_track() {
    let (project, _elsewhere, uploaded, _) = fixture();
    let app = router(support::state_with(project.path()));
    let cookie = support::sign_in(&app).await;
    let (status, body) = support::invoke(
        &app,
        &cookie,
        "batch_load",
        json!({ "paths": [uploaded.to_str().unwrap()] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["failures"], json!([]), "{body}");
    assert_eq!(tracks(project.path()), 1);
}

#[tokio::test]
async fn no_other_path_loads() {
    let (project, elsewhere, uploaded, outside) = fixture();
    let store = project.path().join(UPLOADED);
    // A link inside the store that leads out of it.
    let link = store.join("link.wav");
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&outside, &link).is_ok();
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_file(&outside, &link).is_ok();
    // A file in the project, but not in the store.
    let beside = project.path().join("beside.wav");
    wav(&beside);
    std::fs::create_dir_all(store.join("sub")).unwrap();
    let nested = store.join("sub").join("deeper.wav");
    wav(&nested);

    let up = uploaded.to_str().unwrap();
    let store_s = store.to_str().unwrap().to_owned();
    let mut refused: Vec<String> = vec![
        outside.to_str().unwrap().into(),
        beside.to_str().unwrap().into(),
        nested.to_str().unwrap().into(),
        format!("{store_s}/../../beside.wav"),
        format!(
            "{store_s}/../../../{}",
            outside.file_name().unwrap().to_str().unwrap()
        ),
        format!("{store_s}/missing.wav"),
        store_s.clone(),
        "8d95ed78b.wav".into(),
        ".audiograph/derived/8d95ed78b.wav".into(),
        "/etc/passwd".into(),
        String::new(),
    ];
    if linked {
        refused.push(link.to_str().unwrap().into());
    }
    let app = router(support::state_with(project.path()));
    let cookie = support::sign_in(&app).await;
    for path in &refused {
        // Alone, and beside a good one: a single bad path refuses the call.
        for paths in [json!([path]), json!([up, path])] {
            let (status, body) =
                support::invoke(&app, &cookie, "batch_load", json!({ "paths": paths })).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{path:?}: {body}");
        }
    }
    for args in [json!({}), json!({ "paths": "x" }), json!({ "paths": [1] })] {
        let (status, _) = support::invoke(&app, &cookie, "batch_load", args.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{args}");
    }
    assert_eq!(tracks(project.path()), 0, "nothing loaded");
    drop(elsewhere);
}

#[tokio::test]
async fn an_empty_list_is_a_bad_request() {
    let (project, _elsewhere, ..) = fixture();
    let app = router(support::state_with(project.path()));
    let cookie = support::sign_in(&app).await;
    let (status, _) = support::invoke(&app, &cookie, "batch_load", json!({ "paths": [] })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn nothing_loads_before_a_project_is_open() {
    let (_project, _elsewhere, uploaded, _) = fixture();
    let app = router(support::state(web_server::registry::Limits::default()));
    let cookie = support::sign_in(&app).await;
    let (status, body) = support::invoke(
        &app,
        &cookie,
        "batch_load",
        json!({ "paths": [uploaded.to_str().unwrap()] }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.to_string().contains("open a project first"), "{body}");
}
