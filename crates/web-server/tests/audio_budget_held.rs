//! The shared audio budget (#1188) when another job already holds most of
//! it: an upload is refused as busy while the job runs and goes through once
//! it ends. Its own test binary, because the budget is set once per process.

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
async fn an_upload_waits_out_a_job_that_holds_the_budget() {
    assert!(tools::audio_budget::configure(4 * 1024 * 1024));
    let budget = tools::audio_budget::configured().unwrap();
    let (_dir, app, cookie) = app().await;

    // A model job holding all but 64 KiB; a 2 s file decodes to 64 KiB of
    // samples and also needs room for the file it reads.
    let mut job = budget.hold();
    assert!(job.grow_to(budget.limit() - 64 * 1024));
    // A hold grows by whole steps; keep exactly what the job needs.
    job.shrink_to(budget.limit() - 64 * 1024);
    let (status, text) = upload(&app, &cookie, "a.wav", wav_bytes(2)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{text}");
    assert!(text.starts_with("retry-after 60: "), "{text}");
    assert!(text.contains("short of memory"), "{text}");
    assert_eq!(
        budget.used(),
        budget.limit() - 64 * 1024,
        "the refused upload holds nothing"
    );

    drop(job);
    let (status, text) = upload(&app, &cookie, "a.wav", wav_bytes(2)).await;
    assert_eq!(status, StatusCode::CREATED, "{text}");
    assert_eq!(
        budget.used(),
        0,
        "the upload gives its room back once written"
    );
}
