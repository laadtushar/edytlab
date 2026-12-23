//! Refused sign-ins are summarised, at most one line a minute, so a burst
//! of bad tokens cannot crowd real warnings out of a capped log (#1366).
//!
//! Its own test binary: `tracing` caches whether a call site has a
//! subscriber, and a test on another thread of the same binary can cache
//! "none" before this one installs its capturing subscriber.

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use tower::ServiceExt;
use web_server::registry::Limits;
use web_server::supabase::Supabase;
use web_server::{router, AppState, WorkspaceRegistry};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const JWKS_PATH: &str = "/auth/v1/.well-known/jwks.json";

/// A writer that keeps every log line.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Captured {
    fn lines(&self) -> Vec<String> {
        String::from_utf8_lossy(&self.0.lock().unwrap())
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Captured {
    type Writer = Captured;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

fn state(server: &MockServer) -> AppState {
    let mut state = AppState::new(Arc::new(WorkspaceRegistry::new(Limits::default(), None)));
    state.supabase = Some(Arc::new(
        Supabase::new(&server.uri()).expect("a loopback project"),
    ));
    state.origin = Some("https://app.example".into());
    // One proxy in front, so each request can come from its own address.
    state.proxy_hops = 1;
    state
}

async fn sign_in(app: &Router, token: &str, from: &str) -> StatusCode {
    let req = Request::post("/auth/session")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header("x-forwarded-for", from)
        .body(Body::empty())
        .expect("request");
    app.clone().oneshot(req).await.expect("response").status()
}

fn refused_lines(logs: &Captured) -> Vec<String> {
    logs.lines()
        .into_iter()
        .filter(|l| l.contains("sign-in refused") || l.contains("refused sign-in"))
        .collect()
}

#[tokio::test]
async fn a_burst_of_refused_sign_ins_logs_a_bounded_summary_and_warnings_still_show() {
    let logs = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .finish();
    tracing::subscriber::set_global_default(subscriber).unwrap();

    // Keys that cannot be fetched: a real problem, a warning each time.
    let broken = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(JWKS_PATH))
        .respond_with(ResponseTemplate::new(500))
        .mount(&broken)
        .await;
    let state = state(&broken);
    let app = router(state.clone());

    // 300 refusals from 30 addresses, each inside the per-address limit.
    // A token that is not a JWT is refused before any key is needed.
    for i in 0..300 {
        let from = format!("203.0.113.{}", i % 30);
        assert_eq!(
            sign_in(&app, "not-a-token", &from).await,
            StatusCode::UNAUTHORIZED
        );
    }
    // Mid-burst, a well-formed token meets the broken key set: 503 and a warning.
    let header = r#"{"alg":"ES256","kid":"ec1","typ":"JWT"}"#;
    let b64 = |s: &str| {
        use base64::Engine as _;
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(s)
    };
    let token = format!("{}.{}.{}", b64(header), b64("{}"), b64("sig"));
    assert_eq!(
        sign_in(&app, &token, "198.51.100.7").await,
        StatusCode::SERVICE_UNAVAILABLE
    );

    let refused = refused_lines(&logs);
    assert!(
        refused.len() <= 1,
        "a burst inside one minute logs at most one line, got {}: {:?}",
        refused.len(),
        refused.iter().take(3).collect::<Vec<_>>()
    );
    let warnings: Vec<_> = logs
        .lines()
        .into_iter()
        .filter(|l| l.contains("WARN") && l.contains("sign-in"))
        .collect();
    assert_eq!(
        warnings.len(),
        1,
        "the real problem is still logged: {warnings:?}"
    );

    // A minute on, the summary counts every refusal and address, and names none.
    let summary = state
        .refused_sign_ins
        .take_due(Instant::now() + Duration::from_secs(61))
        .expect("a summary once the minute is up");
    assert!(
        summary.starts_with("300 refused sign-in(s) from 30 address(es)"),
        "{summary}"
    );
    assert!(summary.contains("(malformed 300)"), "{summary}");
    assert!(
        !summary.contains("203.0.113"),
        "no address in the log: {summary}"
    );
    // The 503 is a warning, not a refusal, so it is not counted.
    assert!(state
        .refused_sign_ins
        .take_due(Instant::now() + Duration::from_secs(200))
        .is_none());
}
