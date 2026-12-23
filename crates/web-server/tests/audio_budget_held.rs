//! The shared audio budget (#1188) when another job already holds most of
//! it: an upload is refused as busy while the job runs and goes through once
//! it ends. Its own test binary, because the budget is set once per process.

mod support;

use axum::http::StatusCode;

#[tokio::test]
async fn an_upload_is_refused_while_a_job_holds_the_budget_and_goes_through_after() {
    assert!(tools::audio_budget::configure(4 * 1024 * 1024));
    let budget = tools::audio_budget::configured().unwrap();
    let (_dir, app, cookie) = support::upload_app().await;

    // A model job holding all but 64 KiB; a 2 s file decodes to 64 KiB of
    // samples and also needs room for the file it reads.
    let mut job = budget.hold();
    assert!(job.grow_to(budget.limit() - 64 * 1024));
    // A hold grows by whole steps; keep exactly what the job needs.
    job.shrink_to(budget.limit() - 64 * 1024);
    let (status, text) = support::upload(&app, &cookie, "a.wav", support::wav_bytes(2)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{text}");
    assert!(text.starts_with("retry-after 60: "), "{text}");
    assert!(text.contains("short of memory"), "{text}");
    assert_eq!(
        budget.used(),
        budget.limit() - 64 * 1024,
        "the refused upload holds nothing"
    );

    drop(job);
    let (status, text) = support::upload(&app, &cookie, "a.wav", support::wav_bytes(2)).await;
    assert_eq!(status, StatusCode::CREATED, "{text}");
    assert_eq!(
        budget.used(),
        0,
        "the upload gives its room back once written"
    );
}
