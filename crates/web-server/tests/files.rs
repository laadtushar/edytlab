//! ADR 0013 §9 row 5: the file route (ranges, cache headers, and a
//! traversal corpus that never reads outside the granted folders), uploads
//! imported into the project's audio store, and export downloads.

mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Request, Response, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use tower::ServiceExt;
use web_server::{router, AppState};

/// A signed-in app over a fresh project whose folders are granted, as
/// `open_project` grants them; the state is returned for its knobs.
async fn app() -> (tempfile::TempDir, Router, String, AppState) {
    let dir = support::project();
    // Opening through the registry grants the project's folders.
    let state = support::state_with(dir.path());
    let uploads = dir.path().parent().unwrap().join(format!(
        "uploads-{}",
        dir.path().file_name().unwrap().to_string_lossy()
    ));
    let mut state = state;
    state.uploads_dir = uploads;
    let app = router(state.clone());
    let cookie = support::sign_in(&app).await;
    (dir, app, cookie, state)
}

/// A GET from the site's own page, as the browser marks one.
fn get(uri: &str, cookie: &str) -> axum::http::request::Builder {
    Request::get(uri)
        .header(header::COOKIE, cookie)
        .header("sec-fetch-site", "same-origin")
}

fn file_uri(path: &Path) -> String {
    format!("/api/file?p={}", encode(&path.to_string_lossy()))
}

/// Percent-encodes everything but unreserved characters, as `encodeURIComponent` does.
fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

async fn send(app: &Router, req: axum::http::request::Builder, body: Body) -> Response<Body> {
    app.clone()
        .oneshot(req.body(body).expect("request"))
        .await
        .expect("response")
}

/// A symbolic link at `link` to the file `target`; false where the system
/// refuses one (Windows without the symlink privilege).
fn symlink(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(target, link);
    made.is_ok()
}

async fn bytes(res: Response<Body>) -> Vec<u8> {
    res.into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes()
        .to_vec()
}

fn header_of(res: &Response<Body>, name: header::HeaderName) -> &str {
    res.headers()
        .get(name)
        .map(|v| v.to_str().expect("ascii"))
        .unwrap_or("")
}

#[tokio::test]
async fn a_project_file_is_served_with_byte_ranges() {
    let (dir, app, cookie, _) = app().await;
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, "0123456789").unwrap();

    let res = send(&app, get(&file_uri(&file), &cookie), Body::empty()).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(header_of(&res, header::ACCEPT_RANGES), "bytes");
    assert_eq!(header_of(&res, header::CACHE_CONTROL), "no-cache");
    assert_eq!(header_of(&res, header::X_CONTENT_TYPE_OPTIONS), "nosniff");
    assert_eq!(bytes(res).await, b"0123456789");

    let res = send(
        &app,
        get(&file_uri(&file), &cookie).header(header::RANGE, "bytes=2-5"),
        Body::empty(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(header_of(&res, header::CONTENT_RANGE), "bytes 2-5/10");
    assert_eq!(bytes(res).await, b"2345");

    let res = send(
        &app,
        get(&file_uri(&file), &cookie).header(header::RANGE, "bytes=20-30"),
        Body::empty(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::RANGE_NOT_SATISFIABLE);

    // A stale `If-Range` asks for the whole, current file.
    let res = send(
        &app,
        get(&file_uri(&file), &cookie)
            .header(header::RANGE, "bytes=2-5")
            .header(header::IF_RANGE, "Tue, 01 Jan 2002 00:00:00 GMT"),
        Body::empty(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(bytes(res).await, b"0123456789");

    // The file's own `Last-Modified` keeps the range.
    let res = send(&app, get(&file_uri(&file), &cookie), Body::empty()).await;
    let modified = header_of(&res, header::LAST_MODIFIED).to_owned();
    assert!(!modified.is_empty());
    let res = send(
        &app,
        get(&file_uri(&file), &cookie)
            .header(header::RANGE, "bytes=2-5")
            .header(header::IF_RANGE, modified),
        Body::empty(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::PARTIAL_CONTENT);
}

/// A granted file spelled as a folder (`notes.txt/`) is refused on every platform, as the
/// path checks of `batch_load` and the agent's tools refuse it: macOS would resolve it to the
/// file, Linux would not.
#[tokio::test]
async fn a_file_spelled_as_a_folder_is_not_served() {
    let (dir, app, cookie, _) = app().await;
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, "0123456789").unwrap();
    for suffix in ["/", "/."] {
        let uri = format!("{}{}", file_uri(&file), encode(suffix));
        let res = send(&app, get(&uri, &cookie), Body::empty()).await;
        assert!(!res.status().is_success(), "{suffix}: {}", res.status());
    }
}

#[tokio::test]
async fn content_named_audio_is_cached_for_good() {
    let (dir, app, cookie, _) = app().await;
    let derived = dir.path().join(".audiograph").join("derived");
    std::fs::create_dir_all(&derived).unwrap();
    let file = derived.join("abc.wav");
    std::fs::write(&file, b"RIFF").unwrap();
    let res = send(&app, get(&file_uri(&file), &cookie), Body::empty()).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        header_of(&res, header::CACHE_CONTROL),
        "private, max-age=31536000, immutable"
    );
}

/// Every spelling of a path outside what was granted is refused, and none
/// is ever read (§9 row 5's traversal corpus).
#[tokio::test]
async fn no_spelling_of_a_path_reads_outside_the_granted_folders() {
    let (dir, app, cookie, _) = app().await;
    let outside = tempfile::tempdir().unwrap();
    let secret = outside.path().join("secret.txt");
    std::fs::write(&secret, "secret").unwrap();
    std::fs::write(dir.path().join("ok.txt"), "ok").unwrap();
    let link = dir.path().join("link.txt");
    let linked = symlink(&secret, &link);
    let store_record = dir.path().join(".audiograph").join("record.json");
    std::fs::write(&store_record, "{}").unwrap();
    let climbing = dir
        .path()
        .join("..")
        .join(outside.path().file_name().unwrap())
        .join("secret.txt");

    let project = dir.path().to_string_lossy().into_owned();
    let outside_name = outside
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let mut corpus: Vec<(String, StatusCode)> = vec![
        (file_uri(&secret), StatusCode::FORBIDDEN),
        (file_uri(&climbing), StatusCode::FORBIDDEN),
        // `..` sent with its dots encoded.
        (
            format!(
                "/api/file?p={}%2F%2e%2e%2F{outside_name}%2Fsecret.txt",
                encode(&project)
            ),
            StatusCode::FORBIDDEN,
        ),
        (file_uri(&store_record), StatusCode::FORBIDDEN),
        (file_uri(Path::new("/etc/passwd")), StatusCode::FORBIDDEN),
        ("/api/file?p=ok.txt".into(), StatusCode::FORBIDDEN),
        (
            format!("/api/file?p={}", encode(r"\\server\share\secret.txt")),
            StatusCode::FORBIDDEN,
        ),
        (
            format!("/api/file?p={}%00", encode(&format!("{project}/ok.txt"))),
            StatusCode::BAD_REQUEST,
        ),
        (
            file_uri(&dir.path().join("missing.wav")),
            StatusCode::NOT_FOUND,
        ),
        (file_uri(dir.path()), StatusCode::FORBIDDEN),
    ];
    if linked {
        corpus.push((file_uri(&link), StatusCode::FORBIDDEN));
    }
    for (uri, want) in corpus {
        let res = send(&app, get(&uri, &cookie), Body::empty()).await;
        let status = res.status();
        let body = bytes(res).await;
        assert_eq!(status, want, "{uri}");
        assert!(
            !body.windows(6).any(|w| w == b"secret"),
            "{uri} read the file"
        );
    }
}

#[tokio::test]
async fn another_users_session_reads_nothing() {
    let (dir, app, _, state) = app().await;
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, "mine").unwrap();
    let theirs = format!(
        "{}={}",
        web_server::auth::COOKIE,
        state.sessions.start("eve")
    );
    for req in [
        get(&file_uri(&file), &theirs),
        get("/api/exports/notes.txt", &theirs),
        Request::put("/api/uploads/take.wav").header(header::COOKIE, theirs.as_str()),
    ] {
        // Each user reaches only their own workspace, and eve has none: the
        // owner's is never looked at, and none is made for her.
        let res = send(&app, req, Body::empty()).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
    }
    assert_eq!(state.registry.users(), vec![support::OWNER.to_owned()]);
}

fn wav_bytes(rate: u32, channels: u16) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.wav");
    let samples: Vec<f32> = (0..rate as usize / 10 * channels as usize)
        .map(|i| (i as f32 * 0.01).sin() * 0.5)
        .collect();
    audio_engine::write_wav(&samples, rate, channels, &path).unwrap();
    std::fs::read(path).unwrap()
}

/// A well-formed WAV that holds no audio.
fn empty_wav() -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.wav");
    audio_engine::write_wav(&[], 48_000, 1, &path).unwrap();
    std::fs::read(path).unwrap()
}

fn files_in(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .map(|d| d.map(|e| e.unwrap().path()).collect())
        .unwrap_or_default()
}

fn put(uri: &str, cookie: &str) -> axum::http::request::Builder {
    Request::put(uri).header(header::COOKIE, cookie)
}

#[tokio::test]
async fn an_upload_lands_in_the_audio_store_and_nothing_stays_staged() {
    let (dir, app, cookie, state) = app().await;
    let wav = wav_bytes(48_000, 2);
    let res = send(
        &app,
        put("/api/uploads/take%201.wav", &cookie),
        Body::from(wav.clone()),
    )
    .await;
    assert_eq!(res.status(), StatusCode::CREATED);
    let body: serde_json::Value = serde_json::from_slice(&bytes(res).await).unwrap();
    let path = PathBuf::from(body["path"].as_str().expect("a path"));
    let derived = dir.path().join(".audiograph").join("derived");
    assert_eq!(path.parent().unwrap(), derived);
    assert_eq!(
        std::fs::read(&path).unwrap(),
        wav,
        "the WAV's bytes are kept"
    );
    assert!(
        files_in(&state.uploads_dir.join(support::OWNER)).is_empty(),
        "staging is cleared"
    );

    // The page can play what it uploaded.
    let res = send(&app, get(&file_uri(&path), &cookie), Body::empty()).await;
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn an_upload_that_is_not_sensible_audio_is_refused_before_import() {
    let (dir, app, cookie, state) = app().await;
    let derived = dir.path().join(".audiograph").join("derived");
    for (body, why) in [
        (b"not audio at all".to_vec(), "garbage"),
        (wav_bytes(4_000, 1), "4 kHz"),
        (wav_bytes(48_000, 9), "9 channels"),
        (empty_wav(), "no samples"),
    ] {
        let res = send(&app, put("/api/uploads/x.wav", &cookie), Body::from(body)).await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "{why}");
        assert!(files_in(&derived).is_empty(), "{why}: nothing imported");
    }
    assert!(
        files_in(&state.uploads_dir.join(support::OWNER)).is_empty(),
        "staging is cleared"
    );
}

#[tokio::test]
async fn an_upload_over_the_limit_is_refused_declared_or_streamed() {
    let (dir, _, _, mut state) = app().await;
    state.max_upload_bytes = 10;
    let app = router(state.clone());
    let cookie = support::sign_in(&app).await;
    let res = send(
        &app,
        put("/api/uploads/x.wav", &cookie).header(header::CONTENT_LENGTH, "11"),
        Body::from(vec![0u8; 11]),
    )
    .await;
    assert_eq!(res.status(), StatusCode::PAYLOAD_TOO_LARGE);
    // No length declared: counted while streaming.
    let stream =
        futures_util::stream::iter([vec![0u8; 6], vec![0u8; 6]].map(Ok::<_, std::io::Error>));
    let res = send(
        &app,
        put("/api/uploads/x.wav", &cookie),
        Body::from_stream(stream),
    )
    .await;
    assert_eq!(res.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert!(files_in(&state.uploads_dir.join(support::OWNER)).is_empty());
    assert!(files_in(&dir.path().join(".audiograph").join("derived")).is_empty());
}

/// The security review's file: 60 s of digital silence, 8 channels at
/// 192 kHz, in 31 KB of FLAC. Decoded it is 92 million samples (368 MB as
/// `f32`); it took a server from 37 MB to 401 MB before this was bounded.
const SILENCE_BOMB: &[u8] = include_bytes!("fixtures/silence_8ch_192k_60s.flac");

/// What an upload decodes to is bounded by its size: the review's
/// compressed silence is refused at the default limits, quickly, and nothing
/// is imported.
#[tokio::test]
async fn compressed_silence_is_refused_before_it_decodes() {
    let (dir, app, cookie, state) = app().await;
    let derived = dir.path().join(".audiograph").join("derived");
    let started = std::time::Instant::now();
    let res = send(
        &app,
        put("/api/uploads/silence.flac", &cookie),
        Body::from(SILENCE_BOMB),
    )
    .await;
    assert_eq!(res.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert!(files_in(&derived).is_empty(), "nothing imported");
    assert!(files_in(&state.uploads_dir.join(support::OWNER)).is_empty());
    // The decode stops at 256 samples per byte (8 MB here), so it is quick;
    // a whole decode takes several seconds in a debug build.
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "took {:?}",
        started.elapsed()
    );
}

/// The two bounds: samples per byte sent, and the limit's worth of 16-bit
/// PCM.
#[test]
fn the_decoded_limit_is_the_smaller_bound() {
    use web_server::files::{decoded_limit, SAMPLES_PER_BYTE};
    assert_eq!(
        decoded_limit(1_000, 1 << 30),
        1_000 * SAMPLES_PER_BYTE as usize
    );
    assert_eq!(decoded_limit(1 << 29, 1 << 29), 1 << 28);
}

/// While one upload imports, another is answered 429.
#[tokio::test]
async fn one_upload_imports_at_a_time_and_the_next_waits_its_turn() {
    let (_dir, app, cookie, state) = app().await;
    let held = state.upload_slot.clone().try_acquire_owned().unwrap();
    let waiting = tokio::spawn({
        let app = app.clone();
        async move {
            send(
                &app,
                put("/api/uploads/x.wav", &cookie),
                Body::from(wav_bytes(48_000, 1)),
            )
            .await
            .status()
        }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!waiting.is_finished(), "imported while the slot was held");
    drop(held);
    assert_eq!(waiting.await.unwrap(), StatusCode::CREATED);
}

/// A body that stalls is dropped, and while it trickles the import slot is
/// free: another user's upload is not held up (the security review's
/// slow-sender finding).
#[tokio::test]
async fn a_stalled_upload_holds_up_no_one_and_is_dropped() {
    let (_dir, _, cookie, mut state) = app().await;
    state.upload_idle = Duration::from_secs(2);
    let app = router(state.clone());
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<axum::body::Bytes, std::io::Error>>(1);
    let stalled = tokio::spawn({
        let app = app.clone();
        let cookie = cookie.clone();
        async move {
            let body = Body::from_stream(futures_util::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|chunk| (chunk, rx))
            }));
            send(
                &app,
                put("/api/uploads/slow.wav", &cookie).header(header::CONTENT_LENGTH, "1000000"),
                body,
            )
            .await
            .status()
        }
    });
    tx.send(Ok(axum::body::Bytes::from_static(b"RIFF")))
        .await
        .unwrap();
    // The stalled upload is inside its handler, holding what it holds.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let res = send(
        &app,
        put("/api/uploads/x.wav", &cookie),
        Body::from(wav_bytes(48_000, 1)),
    )
    .await;
    assert_eq!(res.status(), StatusCode::CREATED);
    assert!(
        !stalled.is_finished(),
        "the other upload waited for the stall"
    );
    assert_eq!(stalled.await.unwrap(), StatusCode::REQUEST_TIMEOUT);
    drop(tx);
    let staged: Vec<_> = std::fs::read_dir(state.uploads_dir.join(support::OWNER))
        .map(|d| d.collect())
        .unwrap_or_default();
    assert!(staged.is_empty(), "{staged:?}");
}

#[test]
fn a_trickle_below_the_minimum_rate_is_too_slow() {
    use web_server::files::{below_min_rate, MIN_UPLOAD_RATE, RATE_GRACE};
    assert!(!below_min_rate(RATE_GRACE, 0));
    let later = RATE_GRACE + Duration::from_secs(10);
    assert!(below_min_rate(later, 10 * MIN_UPLOAD_RATE - 1));
    assert!(!below_min_rate(later, 10 * MIN_UPLOAD_RATE));
}

#[tokio::test]
async fn an_upload_name_is_one_file_name() {
    let (_dir, app, cookie, _) = app().await;
    for name in ["%2E%2E", "a%2Fb", "a%5Cb", "a%00b", "."] {
        let res = send(
            &app,
            put(&format!("/api/uploads/{name}"), &cookie),
            Body::from(wav_bytes(48_000, 1)),
        )
        .await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "{name}");
    }
}

#[tokio::test]
async fn an_upload_needs_an_open_project() {
    let state = support::state(web_server::registry::Limits::default());
    let app = router(state.clone());
    let cookie = support::sign_in(&app).await;
    // No workspace yet: nothing to upload into, and none is made for it.
    let res = send(
        &app,
        put("/api/uploads/x.wav", &cookie),
        Body::from(wav_bytes(48_000, 1)),
    )
    .await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert!(
        state.registry.users().is_empty(),
        "an upload made a workspace"
    );
    // A workspace with no project open.
    drop(state.registry.lease(support::OWNER).expect("room"));
    let res = send(
        &app,
        put("/api/uploads/x.wav", &cookie),
        Body::from(wav_bytes(48_000, 1)),
    )
    .await;
    assert_eq!(res.status(), StatusCode::CONFLICT);
    let res = send(&app, get("/api/exports/mix.wav", &cookie), Body::empty()).await;
    assert_eq!(
        res.status(),
        StatusCode::CONFLICT,
        "an export needs one too"
    );
}

#[tokio::test]
async fn an_export_downloads_as_an_attachment_and_only_from_exports() {
    let (dir, app, cookie, _) = app().await;
    let exports = dir.path().join("exports");
    std::fs::create_dir_all(&exports).unwrap();
    std::fs::write(exports.join("mix é.wav"), "mix").unwrap();
    std::fs::write(dir.path().join("project.txt"), "not an export").unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), "secret").unwrap();
    // Without a link (Windows without the privilege) `link.txt` is simply
    // missing, which answers the same 404.
    symlink(
        &outside.path().join("secret.txt"),
        &exports.join("link.txt"),
    );

    let res = send(
        &app,
        get("/api/exports/mix%20%C3%A9.wav", &cookie),
        Body::empty(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        header_of(&res, header::CONTENT_DISPOSITION),
        "attachment; filename=\"mix _.wav\"; filename*=UTF-8''mix%20%C3%A9.wav"
    );
    assert_eq!(bytes(res).await, b"mix");

    for (name, want) in [
        ("..%2Fproject.txt", StatusCode::BAD_REQUEST),
        ("%2E%2E", StatusCode::BAD_REQUEST),
        ("missing.wav", StatusCode::NOT_FOUND),
        ("link.txt", StatusCode::NOT_FOUND),
    ] {
        let res = send(
            &app,
            get(&format!("/api/exports/{name}"), &cookie),
            Body::empty(),
        )
        .await;
        assert_eq!(res.status(), want, "{name}");
    }
}

/// An export is a download, charged to the daily allowance: the file route,
/// which charges nothing, does not read it (#1389).
#[tokio::test]
async fn an_export_is_not_read_through_the_file_route() {
    let (dir, app, cookie, _state) = app().await;
    let exports = dir.path().join("exports");
    std::fs::create_dir_all(&exports).unwrap();
    std::fs::write(exports.join("mix.wav"), "mix").unwrap();
    let res = send(
        &app,
        get(&file_uri(&exports.join("mix.wav")), &cookie),
        Body::empty(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let res = send(&app, get("/api/exports/mix.wav", &cookie), Body::empty()).await;
    assert_eq!(res.status(), StatusCode::OK, "downloaded the charged way");
}

/// An exports folder that is a link out of the project serves nothing, as
/// an export refuses to write through one.
#[tokio::test]
async fn an_exports_folder_linked_elsewhere_serves_nothing() {
    let (dir, app, cookie, _) = app().await;
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.wav"), "secret").unwrap();
    if !symlink(outside.path(), &dir.path().join("exports")) {
        return; // no links here (Windows without the privilege)
    }
    let res = send(&app, get("/api/exports/secret.wav", &cookie), Body::empty()).await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn an_upload_past_the_storage_quota_is_refused_before_it_is_read() {
    let dir = support::project();
    let state = support::state(web_server::registry::Limits {
        quota_bytes: Some(1024),
        ..Default::default()
    });
    support::open(&state, support::OWNER, dir.path());
    let mut state = state;
    state.uploads_dir = dir.path().parent().unwrap().join(format!(
        "uploads-q-{}",
        dir.path().file_name().unwrap().to_string_lossy()
    ));
    let app = router(state.clone());
    let cookie = support::sign_in(&app).await;
    let body = wav_bytes(48_000, 1);
    assert!(body.len() > 1024);
    let res = send(&app, put("/api/uploads/big.wav", &cookie), Body::from(body)).await;
    assert_eq!(res.status(), StatusCode::INSUFFICIENT_STORAGE);
    assert!(files_in(&state.uploads_dir.join(support::OWNER)).is_empty());
}

/// One second of a 48 kHz mono sine as FLAC: about 21 KB sent, 96 KB once
/// stored as a 16-bit WAV.
const SINE_FLAC: &[u8] = include_bytes!("fixtures/sine_1s_48k_mono.flac");

/// A compressed upload is stored decoded, so the space it holds grows to
/// what it will write before anything is written: one that fits the quota
/// as sent but not as stored is refused, and nothing is imported.
#[tokio::test]
async fn a_compressed_upload_that_fits_only_as_sent_is_refused() {
    let dir = support::project();
    let state = support::state(web_server::registry::Limits {
        quota_bytes: Some(60_000),
        ..Default::default()
    });
    support::open(&state, support::OWNER, dir.path());
    let mut state = state;
    state.uploads_dir = dir.path().parent().unwrap().join(format!(
        "uploads-grow-{}",
        dir.path().file_name().unwrap().to_string_lossy()
    ));
    let app = router(state.clone());
    let cookie = support::sign_in(&app).await;
    assert!(SINE_FLAC.len() < 60_000, "fits as sent");
    let res = send(
        &app,
        put("/api/uploads/sine.flac", &cookie).header(header::CONTENT_LENGTH, SINE_FLAC.len()),
        Body::from(SINE_FLAC),
    )
    .await;
    assert_eq!(res.status(), StatusCode::INSUFFICIENT_STORAGE);
    let derived = dir.path().join(".audiograph").join("derived");
    assert!(files_in(&derived).is_empty(), "nothing imported");
    assert!(files_in(&state.uploads_dir.join(support::OWNER)).is_empty());

    // With room for the decoded file it goes in, and its size is what the
    // hold grew to cover.
    let dir = support::project();
    let state = support::state(web_server::registry::Limits {
        quota_bytes: Some(200_000),
        ..Default::default()
    });
    support::open(&state, support::OWNER, dir.path());
    let app = router(state.clone());
    let cookie = support::sign_in(&app).await;
    let res = send(
        &app,
        put("/api/uploads/sine.flac", &cookie).header(header::CONTENT_LENGTH, SINE_FLAC.len()),
        Body::from(SINE_FLAC),
    )
    .await;
    assert_eq!(res.status(), StatusCode::CREATED);
    let body: serde_json::Value = serde_json::from_slice(&bytes(res).await).unwrap();
    let stored = std::fs::metadata(body["path"].as_str().expect("a path"))
        .unwrap()
        .len();
    assert!(
        stored > SINE_FLAC.len() as u64 * 3,
        "stored decoded: {stored}"
    );
}

#[tokio::test]
async fn an_upload_keeps_its_workspace_busy_until_the_import_is_in() {
    let dir = support::project();
    let state = support::state(web_server::registry::Limits {
        idle_ttl: Duration::ZERO,
        ..Default::default()
    });
    support::open(&state, support::OWNER, dir.path());
    let mut state = state;
    state.uploads_dir = dir.path().parent().unwrap().join(format!(
        "uploads-busy-{}",
        dir.path().file_name().unwrap().to_string_lossy()
    ));
    let app = router(state.clone());
    let cookie = support::sign_in(&app).await;
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Vec<u8>, std::io::Error>>(1);
    let body = Body::from_stream(futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|chunk| (chunk, rx))
    }));
    let req = put("/api/uploads/slow.wav", &cookie);
    let upload = tokio::spawn({
        let app = app.clone();
        async move { send(&app, req, body).await }
    });
    tx.send(Ok(vec![0u8; 16])).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        state.registry.evict_idle().is_empty(),
        "a workspace was evicted while an upload was arriving"
    );
    drop(tx);
    let _ = upload.await.unwrap();
    assert_eq!(state.registry.evict_idle(), vec![support::OWNER.to_owned()]);
}

/// A user has at most two uploads in flight: a third is refused with 409
/// before its body is read, and once one ends the next is let in.
#[tokio::test]
async fn a_third_upload_at_once_is_refused_until_one_ends() {
    let (_dir, app, cookie, _state) = app().await;
    let mut held = Vec::new();
    for i in 0..2 {
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<Vec<u8>, std::io::Error>>(1);
        let body = Body::from_stream(futures_util::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|chunk| (chunk, rx))
        }));
        let req = put(&format!("/api/uploads/slow{i}.wav"), &cookie)
            .header(header::CONTENT_LENGTH, "1000000");
        let upload = tokio::spawn({
            let app = app.clone();
            async move { send(&app, req, body).await.status() }
        });
        tx.send(Ok(b"RIFF".to_vec())).await.unwrap();
        held.push((tx, upload));
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let res = send(
        &app,
        put("/api/uploads/third.wav", &cookie),
        Body::from(wav_bytes(48_000, 1)),
    )
    .await;
    assert_eq!(res.status(), StatusCode::CONFLICT);
    // Cutting one off ends it and frees its place.
    let (tx, upload) = held.pop().unwrap();
    drop(tx);
    assert_ne!(upload.await.unwrap(), StatusCode::CREATED);
    let res = send(
        &app,
        put("/api/uploads/third.wav", &cookie),
        Body::from(wav_bytes(48_000, 1)),
    )
    .await;
    assert_eq!(res.status(), StatusCode::CREATED);
    for (tx, upload) in held {
        drop(tx);
        let _ = upload.await;
    }
}

/// Polls `done` every 20 ms for up to 10 s. Only the FIFO test below uses
/// it, and that test needs `mkfifo`, so Unix only.
#[cfg(unix)]
async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    let give_up = tokio::time::Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(tokio::time::Instant::now() < give_up, "{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A client that disconnects while its upload imports drops only the
/// request: until the import really ends, the workspace stays busy (the
/// sweeper evicts nothing), the import slot stays taken, the upload still
/// counts against the user's two at once, and its staging folder stays put
/// (#1250). The import is held by swapping its staged file for a FIFO, so it
/// blocks inside its first read until the test writes the audio.
#[cfg(unix)]
#[tokio::test]
async fn a_dropped_connection_holds_everything_until_its_import_ends() {
    use std::io::Write as _;
    let dir = support::project();
    let state = support::state(web_server::registry::Limits {
        idle_ttl: Duration::ZERO,
        ..Default::default()
    });
    support::open(&state, support::OWNER, dir.path());
    let mut state = state;
    state.uploads_dir = dir.path().parent().unwrap().join(format!(
        "uploads-drop-{}",
        dir.path().file_name().unwrap().to_string_lossy()
    ));
    let app = router(state.clone());
    let cookie = support::sign_in(&app).await;
    let wav = wav_bytes(48_000, 1);

    // The body lands while the import slot is held, so the staged file can
    // be swapped before the import opens it.
    let slot = state.upload_slot.clone().try_acquire_owned().unwrap();
    let upload = tokio::spawn({
        let (app, cookie, wav) = (app.clone(), cookie.clone(), wav.clone());
        async move { send(&app, put("/api/uploads/held.wav", &cookie), Body::from(wav)).await }
    });
    let user_dir = state.uploads_dir.join(support::OWNER);
    let staged = || -> Option<PathBuf> {
        let folder = files_in(&user_dir).into_iter().next()?;
        // Staged under a fixed name, never the one the user sent (#1361).
        let file = folder.join("upload.wav");
        (std::fs::metadata(&file).ok()?.len() == wav.len() as u64).then_some(file)
    };
    eventually("the upload was never staged", || staged().is_some()).await;
    let staged = staged().unwrap();
    std::fs::remove_file(&staged).unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(&staged)
        .status()
        .expect("run mkfifo");
    assert!(made.success(), "mkfifo {}", staged.display());
    drop(slot);

    // Opening the FIFO to write returns once the import has opened it to read.
    let writer = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::task::spawn_blocking({
            let staged = staged.clone();
            move || std::fs::OpenOptions::new().write(true).open(staged)
        }),
    )
    .await
    .expect("the import never opened the staged file")
    .unwrap()
    .unwrap();

    // The client goes away mid-import.
    upload.abort();
    let _ = upload.await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        state.registry.evict_idle().is_empty(),
        "the workspace was evicted while its import was still writing"
    );
    assert_eq!(
        state.upload_slot.available_permits(),
        0,
        "the import slot was given back while the import ran"
    );
    assert!(staged.parent().unwrap().exists(), "staging went mid-import");
    // One more upload in flight makes two: a third is refused.
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Vec<u8>, std::io::Error>>(1);
    let body = Body::from_stream(futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|chunk| (chunk, rx))
    }));
    let second = tokio::spawn({
        let (app, cookie) = (app.clone(), cookie.clone());
        let req = put("/api/uploads/slow.wav", &cookie).header(header::CONTENT_LENGTH, "1000000");
        async move { send(&app, req, body).await.status() }
    });
    tx.send(Ok(b"RIFF".to_vec())).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let third = send(
        &app,
        put("/api/uploads/third.wav", &cookie),
        Body::from(wav.clone()),
    )
    .await;
    assert_eq!(
        third.status(),
        StatusCode::CONFLICT,
        "the dropped upload stopped counting before its import ended"
    );

    // Let the import finish: a plain copy takes the path for the decode's
    // own open, then the probe reading the FIFO gets its bytes.
    let plain = staged.with_extension("wav.part");
    std::fs::write(&plain, &wav).unwrap();
    std::fs::rename(&plain, &staged).unwrap();
    // The probe may stop reading once it has the header and close its end,
    // so a broken pipe means the reader is done, not a failure. (macOS's
    // 16 KiB pipe buffer shows it; Linux's 64 KiB one usually hides it.)
    let wrote = tokio::task::spawn_blocking(move || {
        let mut writer = writer;
        writer.write_all(&wav)
    })
    .await
    .unwrap();
    if let Err(e) = wrote {
        assert_eq!(e.kind(), std::io::ErrorKind::BrokenPipe, "{e}");
    }
    eventually("the import slot was never given back", || {
        state.upload_slot.available_permits() == 1
    })
    .await;
    let folder = staged.parent().unwrap().to_path_buf();
    eventually("the staging folder stayed", || !folder.exists()).await;
    assert!(
        !files_in(&dir.path().join(".audiograph").join("derived")).is_empty(),
        "the import did not land"
    );
    drop(tx);
    let _ = second.await;
    eventually("the workspace never idled", || {
        state.registry.evict_idle() == vec![support::OWNER.to_owned()]
    })
    .await;
}

/// A decode that runs past its time is refused with a message that says
/// what to do, and the upload gives back everything it held: the import
/// slot, the workspace and its staging folder (#1250).
#[tokio::test]
async fn a_decode_past_its_time_is_refused_and_gives_everything_back() {
    let dir = support::project();
    let state = support::state(web_server::registry::Limits {
        idle_ttl: Duration::ZERO,
        ..Default::default()
    });
    support::open(&state, support::OWNER, dir.path());
    let mut state = state;
    state.uploads_dir = dir.path().parent().unwrap().join(format!(
        "uploads-slow-{}",
        dir.path().file_name().unwrap().to_string_lossy()
    ));
    state.max_decode_time = Duration::ZERO;
    let app = router(state.clone());
    let cookie = support::sign_in(&app).await;
    let res = send(
        &app,
        put("/api/uploads/slow.wav", &cookie),
        Body::from(wav_bytes(48_000, 1)),
    )
    .await;
    assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body: serde_json::Value = serde_json::from_slice(&bytes(res).await).unwrap();
    let text = body["error"].as_str().expect("an error");
    assert!(text.contains("convert it to WAV or FLAC"), "{text}");
    assert_eq!(state.upload_slot.available_permits(), 1);
    assert!(files_in(&state.uploads_dir.join(support::OWNER)).is_empty());
    assert!(files_in(&dir.path().join(".audiograph").join("derived")).is_empty());
    assert_eq!(state.registry.evict_idle(), vec![support::OWNER.to_owned()]);
}

/// A state whose users may spend `secs` of import time a day (#1286).
fn with_import_allowance(state: &mut AppState, secs: f64) {
    state.usage = std::sync::Arc::new(web_server::usage::UsageLedger::new(
        web_server::usage::Budgets {
            import: Some(secs),
            ..web_server::usage::Budgets::default()
        },
        None,
    ));
}

/// Each upload's import time is counted against the user's day, and once it
/// is used up the next upload is refused with the daily-limit answer before
/// its body is read (#1286).
#[tokio::test]
async fn import_time_is_counted_and_a_user_out_of_it_is_refused() {
    let (_dir, _, _, mut state) = app().await;
    with_import_allowance(&mut state, 3600.0);
    let app = router(state.clone());
    let cookie = support::sign_in(&app).await;
    let meter = web_server::usage::Meter::Import;
    let res = send(
        &app,
        put("/api/uploads/one.wav", &cookie),
        Body::from(wav_bytes(48_000, 1)),
    )
    .await;
    assert_eq!(res.status(), StatusCode::CREATED);
    let used = state.usage.used(support::OWNER, meter);
    assert!(used > 0.0, "the import's time was not counted");

    state.usage.record(support::OWNER, meter, 3600.0);
    let res = send(
        &app,
        put("/api/uploads/two.wav", &cookie),
        Body::from(wav_bytes(48_000, 1)),
    )
    .await;
    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(res.headers().get(header::RETRY_AFTER).is_none());
    let body: serde_json::Value = serde_json::from_slice(&bytes(res).await).unwrap();
    assert_eq!(body["limit"], "import");
    assert!(body["resetsAt"].is_string());
}

/// A decode that would outlast the user's import time left today stops when
/// it runs out and answers with the daily limit, giving everything back: one
/// user cannot hold the only import slot past their allowance (#1286).
#[tokio::test]
async fn an_import_stops_when_the_users_import_time_runs_out() {
    let (dir, _, _, mut state) = app().await;
    with_import_allowance(&mut state, 1e-6);
    let app = router(state.clone());
    let cookie = support::sign_in(&app).await;
    let res = send(
        &app,
        put("/api/uploads/long.wav", &cookie),
        Body::from(wav_bytes(48_000, 1)),
    )
    .await;
    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
    let body: serde_json::Value = serde_json::from_slice(&bytes(res).await).unwrap();
    assert_eq!(body["limit"], "import");
    assert_eq!(state.upload_slot.available_permits(), 1);
    assert!(files_in(&state.uploads_dir.join(support::OWNER)).is_empty());
    assert!(files_in(&dir.path().join(".audiograph").join("derived")).is_empty());
}

/// An upload refused before its body is read still reaches the client over
/// a real connection (#1407). Answered and closed with the body unread, the
/// connection was reset, and the reset beat the answer to the proxy in
/// front: Caddy answered a blank 502. The server now reads and drops the rest
/// (within a cap) before closing, so the client reads the refusal.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_upload_answer_survives_a_large_body_on_a_real_connection() {
    use std::net::SocketAddr;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let (_dir, _app, cookie, mut state) = app().await;
    state.max_upload_bytes = 1024;
    let app = router(state).into_make_service_with_connect_info::<SocketAddr>();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    const BODY: usize = 8 * 1024 * 1024;
    let stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let (mut rx, mut tx) = stream.into_split();
    let head = format!(
        "PUT /api/uploads/x.wav HTTP/1.1\r\nhost: {addr}\r\ncookie: {cookie}\r\n\
         origin: http://{addr}\r\ncontent-length: {BODY}\r\n\r\n"
    );
    // Written as a proxy does: the whole body, whatever comes back meanwhile.
    let writer = tokio::spawn(async move {
        tx.write_all(head.as_bytes()).await?;
        let chunk = vec![0u8; 64 * 1024];
        for _ in 0..BODY / chunk.len() {
            tx.write_all(&chunk).await?;
        }
        tx.flush().await?;
        // Kept open: a client that half-closes gets no answer from hyper.
        Ok::<_, std::io::Error>(tx)
    });
    let mut answer = Vec::new();
    // One whole answer: its head and as many bytes as it says it has.
    let read = tokio::time::timeout(Duration::from_secs(20), async {
        let mut chunk = [0u8; 4096];
        loop {
            let n = rx.read(&mut chunk).await?;
            if n == 0 {
                return Ok::<_, std::io::Error>(());
            }
            answer.extend_from_slice(&chunk[..n]);
            let text = String::from_utf8_lossy(&answer).to_lowercase();
            if let Some(end) = text.find("\r\n\r\n") {
                let length = text[..end]
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length: "))
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                if answer.len() >= end + 4 + length {
                    return Ok(());
                }
            }
        }
    })
    .await;
    let wrote = writer.await.unwrap().map(drop);
    let text = String::from_utf8_lossy(&answer);
    assert!(read.is_ok(), "no answer in 20 s");
    assert!(
        text.starts_with("HTTP/1.1 413"),
        "read {read:?}, wrote {wrote:?}, got {text:?}"
    );
    assert!(text.contains("an upload is at most"), "{text}");
    assert!(wrote.is_ok(), "the body could not be sent whole: {wrote:?}");
}

/// An export is charged to the daily download allowance, and the session
/// cookie rides a cross-site top-level navigation: a link on another site
/// would spend the person's allowance, so only the site's own page (or a
/// typed address) starts one.
#[tokio::test]
async fn an_export_link_from_another_site_is_refused() {
    let (dir, app, cookie, _state) = app().await;
    std::fs::create_dir_all(dir.path().join("exports")).unwrap();
    std::fs::write(dir.path().join("exports").join("mix.wav"), b"RIFF").unwrap();
    for site in [Some("cross-site"), Some("same-site"), None] {
        let mut req = Request::get("/api/exports/mix.wav").header(header::COOKIE, &cookie);
        if let Some(site) = site {
            req = req.header("sec-fetch-site", site);
        }
        let res = send(&app, req, Body::empty()).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{site:?}");
    }
    for site in ["same-origin", "none"] {
        let req = Request::get("/api/exports/mix.wav")
            .header(header::COOKIE, &cookie)
            .header("sec-fetch-site", site);
        let res = send(&app, req, Body::empty()).await;
        assert_eq!(res.status(), StatusCode::OK, "{site}");
    }
}
