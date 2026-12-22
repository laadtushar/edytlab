//! An upload longer than the server's track ceiling (`--max-track-minutes`,
//! `tools::output_size`) is refused at import: it could be loaded but never
//! edited. Its own test binary, because the ceiling is set once per process.

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use tower::ServiceExt;
use web_server::router;

/// `seconds` of 8 kHz mono as a WAV file's bytes.
fn wav_bytes(seconds: usize) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.wav");
    let samples: Vec<f32> = (0..8_000 * seconds)
        .map(|i| (i as f32 * 0.01).sin() * 0.5)
        .collect();
    audio_engine::write_wav(&samples, 8_000, 1, &path).unwrap();
    std::fs::read(path).unwrap()
}

async fn upload(
    app: &axum::Router,
    cookie: &str,
    name: &str,
    bytes: Vec<u8>,
) -> (StatusCode, String) {
    let res = app
        .clone()
        .oneshot(
            Request::put(format!("/api/uploads/{name}"))
                .header(header::COOKIE, cookie)
                .body(Body::from(bytes))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = res.status();
    let retry = res
        .headers()
        .get(header::RETRY_AFTER)
        .map(|v| v.to_str().unwrap().to_owned());
    let body = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&body).into_owned();
    (
        status,
        retry.map_or(text.clone(), |r| format!("retry-after {r}: {text}")),
    )
}

async fn app() -> (tempfile::TempDir, axum::Router, String) {
    let dir = support::project();
    let mut state = support::state_with(dir.path());
    state.uploads_dir = dir.path().parent().unwrap().join(format!(
        "uploads-{}",
        dir.path().file_name().unwrap().to_string_lossy()
    ));
    let app = router(state);
    let cookie = support::sign_in(&app).await;
    (dir, app, cookie)
}

#[tokio::test]
async fn an_upload_longer_than_the_ceiling_is_refused_and_one_at_it_is_not() {
    tools::output_size::configure(5.0);
    let (_dir, app, cookie) = app().await;

    let (status, text) = upload(&app, &cookie, "long.wav", wav_bytes(6)).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{text}");
    assert!(
        text.contains("this audio is 6.0 s long; the longest track this editor works on is 5.0 s"),
        "{text}"
    );

    let (status, text) = upload(&app, &cookie, "edge.wav", wav_bytes(5)).await;
    assert_eq!(status, StatusCode::CREATED, "{text}");
}
