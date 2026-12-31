//! `GET /api/archive`: the open project as one ZIP, and the limits around
//! it (#1389).

mod support;

use std::io::Cursor;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use tower::ServiceExt;
use web_server::archive::{Downloads, MAX_DOWNLOAD_TIME};
use web_server::usage::{Budgets, Meter, UsageLedger};
use web_server::{router, AppState};

async fn app_with(
    tweak: impl FnOnce(&mut AppState),
) -> (tempfile::TempDir, Router, String, AppState) {
    let dir = support::project();
    std::fs::write(
        dir.path().join("project.json"),
        "{\"name\":\"Episode 12: a/b\"}",
    )
    .unwrap();
    let mut state = support::state_with(dir.path());
    tweak(&mut state);
    let app = router(state.clone());
    let cookie = support::sign_in(&app).await;
    (dir, app, cookie, state)
}

async fn fetch(
    app: &Router,
    cookie: &str,
    site: Option<&str>,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let mut req = Request::get("/api/archive").header(header::COOKIE, cookie);
    if let Some(site) = site {
        req = req.header("sec-fetch-site", site);
    }
    let res = app
        .clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let body = res.into_body().collect().await.unwrap().to_bytes().to_vec();
    (status, headers, body)
}

fn budget(bytes: f64) -> Arc<UsageLedger> {
    Arc::new(UsageLedger::new(
        Budgets {
            download: Some(bytes),
            ..Budgets::default()
        },
        None,
    ))
}

#[tokio::test]
async fn the_open_project_downloads_as_a_zip_from_its_own_page() {
    let (dir, app, cookie, state) = app_with(|_| {}).await;
    std::fs::create_dir_all(dir.path().join("exports")).unwrap();
    // `#` is allowed in a file name on every platform and is made safe in the
    // archive; `?` would be, but Windows refuses to create such a file.
    std::fs::write(dir.path().join("exports").join("mix#.wav"), b"RIFF").unwrap();

    let (status, headers, body) = fetch(&app, &cookie, Some("same-origin")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "application/zip");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(
        headers[header::CONTENT_DISPOSITION],
        "attachment; filename=\"Episode 12_ a_b.zip\""
    );
    let archive = zip::ZipArchive::new(Cursor::new(&body)).expect("a whole ZIP");
    let names: Vec<String> = archive
        .file_names()
        .map(|n| n.unwrap().to_string())
        .collect();
    assert!(
        names.contains(&"Episode 12_ a_b/README.txt".to_string()),
        "{names:?}"
    );
    assert!(
        names.contains(&"Episode 12_ a_b/project.json".to_string()),
        "{names:?}"
    );
    assert!(
        names.contains(&"Episode 12_ a_b/exports/mix_.wav".to_string()),
        "{names:?}"
    );
    assert!(
        names
            .iter()
            .any(|n| n.starts_with("Episode 12_ a_b/.audiograph/nodes/")),
        "{names:?}"
    );
    assert_eq!(
        state.usage.used(support::OWNER, Meter::Download),
        body.len() as f64,
        "every byte sent is charged"
    );
    assert_eq!(state.downloads.sent_today(), body.len() as u64);
}

#[tokio::test]
async fn typed_into_the_address_bar_is_allowed_too() {
    let (_dir, app, cookie, _) = app_with(|_| {}).await;
    let (status, _, _) = fetch(&app, &cookie, Some("none")).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn a_cross_site_or_unmarked_request_is_refused() {
    let (_dir, app, cookie, state) = app_with(|_| {}).await;
    for site in [Some("cross-site"), Some("same-site"), None] {
        let (status, _, _) = fetch(&app, &cookie, site).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{site:?}");
    }
    assert_eq!(state.usage.used(support::OWNER, Meter::Download), 0.0);
}

#[tokio::test]
async fn a_second_download_of_the_same_user_waits_for_the_first() {
    let (_dir, app, cookie, state) = app_with(|_| {}).await;
    let running = state
        .downloads
        .start(support::OWNER, std::path::Path::new("/any"))
        .unwrap();
    let (status, _, _) = fetch(&app, &cookie, Some("same-origin")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    drop(running);
    let (status, _, _) = fetch(&app, &cookie, Some("same-origin")).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn a_download_bigger_than_what_is_left_is_refused_before_a_byte() {
    let (_dir, app, cookie, state) = app_with(|s| s.usage = budget(100.0)).await;
    let (status, _, body) = fetch(&app, &cookie, Some("same-origin")).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["limit"], "download");
    assert_eq!(state.usage.used(support::OWNER, Meter::Download), 0.0);
}

#[tokio::test]
async fn an_export_counts_against_the_same_allowance() {
    let (dir, app, cookie, state) = app_with(|s| s.usage = budget(10.0)).await;
    std::fs::create_dir_all(dir.path().join("exports")).unwrap();
    std::fs::write(dir.path().join("exports").join("small.wav"), b"RIFF").unwrap();
    std::fs::write(dir.path().join("exports").join("big.wav"), vec![0u8; 64]).unwrap();
    let get = |name: &str| {
        Request::get(format!("/api/exports/{name}"))
            .header(header::COOKIE, &cookie)
            .header("sec-fetch-site", "same-origin")
            .body(Body::empty())
            .unwrap()
    };
    let res = app.clone().oneshot(get("small.wav")).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let sent = res.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&sent[..], b"RIFF");
    assert_eq!(state.usage.used(support::OWNER, Meter::Download), 4.0);

    let res = app.clone().oneshot(get("big.wav")).await.unwrap();
    assert_eq!(
        res.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "64 bytes, 6 left"
    );
    // And the archive, far bigger, is refused too.
    let (status, _, _) = fetch(&app, &cookie, Some("same-origin")).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn the_server_cap_answers_503() {
    let (_dir, app, cookie, _) = app_with(|s| {
        s.downloads = Arc::new(Downloads::new(Some(10), MAX_DOWNLOAD_TIME));
    })
    .await;
    let (status, headers, _) = fetch(&app, &cookie, Some("same-origin")).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(headers.contains_key(header::RETRY_AFTER));
}

#[tokio::test]
async fn a_stopped_download_ends_with_an_error_not_a_short_zip() {
    let (_dir, app, cookie, _) = app_with(|s| {
        s.downloads = Arc::new(Downloads::new(None, std::time::Duration::ZERO));
    })
    .await;
    let res = app
        .clone()
        .oneshot(
            Request::get("/api/archive")
                .header(header::COOKIE, &cookie)
                .header("sec-fetch-site", "same-origin")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK, "the headers went first");
    assert!(
        res.into_body().collect().await.is_err(),
        "the body must fail, so the browser shows a failed download"
    );
}

#[tokio::test]
async fn no_open_project_is_a_conflict() {
    let state = support::state(web_server::registry::Limits::default());
    drop(state.registry.lease(support::OWNER).expect("room"));
    let app = router(state);
    let cookie = support::sign_in(&app).await;
    let (status, _, _) = fetch(&app, &cookie, Some("same-origin")).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn exports_fetched_at_once_cannot_together_pass_the_allowance() {
    let (dir, app, cookie, state) = app_with(|s| s.usage = budget(10.0)).await;
    std::fs::create_dir_all(dir.path().join("exports")).unwrap();
    std::fs::write(dir.path().join("exports").join("four.wav"), b"RIFF").unwrap();
    let mut asks = Vec::new();
    for _ in 0..20 {
        let app = app.clone();
        let cookie = cookie.clone();
        asks.push(tokio::spawn(async move {
            let res = app
                .oneshot(
                    Request::get("/api/exports/four.wav")
                        .header(header::COOKIE, &cookie)
                        .header("sec-fetch-site", "same-origin")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let ok = res.status() == StatusCode::OK;
            let body = res.into_body().collect().await.unwrap().to_bytes();
            (ok, body.len())
        }));
    }
    let mut sent = 0;
    let mut served = 0;
    for ask in asks {
        let (ok, len) = ask.await.unwrap();
        if ok {
            served += 1;
            sent += len;
        }
    }
    assert_eq!(served, 2, "two 4-byte exports fit a 10-byte allowance");
    assert_eq!(sent, 8);
    assert_eq!(state.usage.used(support::OWNER, Meter::Download), 8.0);
}

#[tokio::test]
async fn the_server_cap_holds_across_users_at_once() {
    let (dir, app, cookie, state) = app_with(|s| {
        s.downloads = Arc::new(Downloads::new(Some(10), MAX_DOWNLOAD_TIME));
    })
    .await;
    std::fs::create_dir_all(dir.path().join("exports")).unwrap();
    std::fs::write(dir.path().join("exports").join("four.wav"), b"RIFF").unwrap();
    // A second user with a project of their own and the same 4-byte export.
    let other_dir = support::project();
    std::fs::create_dir_all(other_dir.path().join("exports")).unwrap();
    std::fs::write(other_dir.path().join("exports").join("four.wav"), b"RIFF").unwrap();
    support::open(&state, "eve", other_dir.path());
    let other = support::cookie_for(&state, "eve");
    let mut asks = Vec::new();
    for i in 0..10 {
        let app = app.clone();
        let cookie = if i % 2 == 0 {
            cookie.clone()
        } else {
            other.clone()
        };
        asks.push(tokio::spawn(async move {
            let res = app
                .oneshot(
                    Request::get("/api/exports/four.wav")
                        .header(header::COOKIE, &cookie)
                        .header("sec-fetch-site", "same-origin")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = res.status();
            // Taken whole, so nothing is given back.
            res.into_body().collect().await.unwrap();
            status
        }));
    }
    let mut ok = 0;
    for ask in asks {
        if ask.await.unwrap() == StatusCode::OK {
            ok += 1;
        }
    }
    assert_eq!(
        ok, 2,
        "two 4-byte exports fit the server's 10 bytes, whoever asks"
    );
    assert_eq!(state.downloads.sent_today(), 8);
    let used = state.usage.used(support::OWNER, Meter::Download)
        + state.usage.used("eve", Meter::Download);
    assert_eq!(used, 8.0, "each byte is charged to the user who took it");
}

#[tokio::test]
async fn a_body_nobody_reads_gives_its_places_back() {
    let (dir, app, cookie, state) = app_with(|s| {
        s.downloads = Arc::new(
            Downloads::new(None, MAX_DOWNLOAD_TIME)
                .with_idle(std::time::Duration::from_millis(200)),
        );
    })
    .await;
    // Enough entries that the body's queue fills while nobody reads.
    std::fs::create_dir_all(dir.path().join("exports")).unwrap();
    for i in 0..40 {
        std::fs::write(
            dir.path().join("exports").join(format!("{i}.wav")),
            vec![0u8; 70_000],
        )
        .unwrap();
    }
    let res = app
        .clone()
        .oneshot(
            Request::get("/api/archive")
                .header(header::COOKIE, &cookie)
                .header("sec-fetch-site", "same-origin")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    // Not read: the writer must give up on its own and let go of its place.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if let Ok(again) = state
            .downloads
            .start(support::OWNER, std::path::Path::new("/any"))
        {
            drop(again);
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the place is still taken"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(
        state.usage.used(support::OWNER, Meter::Download) < 40.0 * 70_000.0,
        "what was not sent was given back"
    );
    // And the body, read now, ends with an error, not a short ZIP.
    assert!(res.into_body().collect().await.is_err());
}
