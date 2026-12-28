//! An upload longer than the server's track ceiling (`--max-track-minutes`,
//! `tools::output_size`) is refused at import: it could be loaded but never
//! edited. Its own test binary, because the ceiling is set once per process.

mod support;

use axum::http::StatusCode;

#[tokio::test]
async fn an_upload_longer_than_the_ceiling_is_refused_and_one_at_it_is_not() {
    tools::output_size::configure(5.0);
    let (_dir, app, cookie) = support::upload_app().await;

    let (status, text) = support::upload(&app, &cookie, "long.wav", support::wav_bytes(6)).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{text}");
    assert!(
        text.contains("this audio is 6.0 s long; the longest track this editor works on is 5.0 s"),
        "{text}"
    );

    let (status, text) = support::upload(&app, &cookie, "edge.wav", support::wav_bytes(5)).await;
    assert_eq!(status, StatusCode::CREATED, "{text}");
}
