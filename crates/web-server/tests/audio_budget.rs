//! The shared audio budget (#1188) as an upload meets it. Its own test
//! binary, because the budget is set once per process.

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use tower::ServiceExt;
use web_server::router;

/// 0.1 s of 48 kHz stereo: a 19 KiB file that decodes to 38 KiB.
fn wav_bytes() -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.wav");
    let samples: Vec<f32> = (0..4_800 * 2)
        .map(|i| (i as f32 * 0.01).sin() * 0.5)
        .collect();
    audio_engine::write_wav(&samples, 48_000, 2, &path).unwrap();
    std::fs::read(path).unwrap()
}

#[tokio::test]
async fn an_upload_larger_than_the_whole_budget_is_too_large_and_gives_everything_back() {
    // Smaller than the file itself: no decode ever fits.
    assert!(tools::audio_budget::configure(16 * 1024));
    let budget = tools::audio_budget::configured().unwrap();

    let dir = support::project();
    let mut state = support::state_with(dir.path());
    state.uploads_dir = dir.path().parent().unwrap().join(format!(
        "uploads-{}",
        dir.path().file_name().unwrap().to_string_lossy()
    ));
    let app = router(state.clone());
    let cookie = support::sign_in(&app).await;

    let res = app
        .clone()
        .oneshot(
            Request::put("/api/uploads/take.wav")
                .header(header::COOKIE, &cookie)
                .body(Body::from(wav_bytes()))
                .unwrap(),
        )
        .await
        .unwrap();
    // More than the whole budget: no wait makes room, so it is refused as
    // too large for this server, with no Retry-After (#1309).
    assert_eq!(res.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert!(res.headers().get(header::RETRY_AFTER).is_none());
    let body = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&body);
    assert!(
        text.contains("more memory for audio than this server has"),
        "{text}"
    );
    assert!(!text.contains("try again"), "{text}");

    assert_eq!(budget.used(), 0, "the refused decode holds nothing");
    assert_eq!(
        state.upload_slot.available_permits(),
        1,
        "the import slot is back"
    );
    let staged = state.uploads_dir.join(support::OWNER);
    // The upload was staged (the refusal came from its import), in a folder
    // of its own under the user's, which went with the refusal.
    let mut left = std::fs::read_dir(&staged).expect("the upload was staged in the user's folder");
    assert!(left.next().is_none(), "staging is cleared");
    assert!(
        !dir.path().join(".audiograph").join("derived").exists()
            || std::fs::read_dir(dir.path().join(".audiograph").join("derived"))
                .unwrap()
                .next()
                .is_none(),
        "nothing was added to the project"
    );
}
