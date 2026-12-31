//! Sign-in through Supabase Auth (ADR 0013 §9 row 10): `POST /auth/session`
//! against a mock Supabase project.
//!
//! Every token is signed at test time by a key generated at test time: a
//! P-256 key from `ring`, and the RSA key `ai`'s ID-token tests generate
//! (`oauth_support`, shared by path). The project serves their JWKS at
//! Supabase's path. Each refusal has a token that fails only that check.

#[path = "../../ai/tests/oauth_support/mod.rs"]
mod oauth_support;
mod support;

use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use oauth_support::{jwt, TestRsaKey};
use ring::rand::SystemRandom;
use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_FIXED_SIGNING};
use serde_json::{json, Value};
use tower::ServiceExt;
use web_server::registry::Limits;
use web_server::supabase::{Refused, Supabase};
use web_server::{router, AppState, WorkspaceRegistry};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const JWKS_PATH: &str = "/auth/v1/.well-known/jwks.json";
const USER: &str = "123e4567-e89b-12d3-a456-426614174000";

struct EcKey {
    pair: EcdsaKeyPair,
}

impl EcKey {
    fn generate() -> Self {
        let rng = SystemRandom::new();
        let pkcs8 =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).expect("generate");
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng)
            .expect("parse");
        Self { pair }
    }

    fn jwk(&self, kid: &str) -> Value {
        let point = self.pair.public_key().as_ref();
        json!({
            "kty": "EC", "crv": "P-256", "kid": kid, "use": "sig", "alg": "ES256",
            "x": URL_SAFE_NO_PAD.encode(&point[1..33]),
            "y": URL_SAFE_NO_PAD.encode(&point[33..65]),
        })
    }

    fn sign(&self, message: &[u8]) -> Vec<u8> {
        self.pair
            .sign(&SystemRandom::new(), message)
            .expect("sign")
            .as_ref()
            .to_vec()
    }
}

fn ec() -> &'static EcKey {
    static KEY: OnceLock<EcKey> = OnceLock::new();
    KEY.get_or_init(EcKey::generate)
}

fn other_ec() -> &'static EcKey {
    static KEY: OnceLock<EcKey> = OnceLock::new();
    KEY.get_or_init(EcKey::generate)
}

fn rsa() -> &'static TestRsaKey {
    static KEY: OnceLock<TestRsaKey> = OnceLock::new();
    KEY.get_or_init(TestRsaKey::generate)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_secs()
}

/// A mock project serving `jwks`.
async fn project(jwks: Value) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(JWKS_PATH))
        .respond_with(ResponseTemplate::new(200).set_body_json(jwks))
        .mount(&server)
        .await;
    server
}

/// A project publishing the P-256 key as `ec1` and the RSA key as `rsa1`.
async fn both_keys() -> MockServer {
    project(json!({ "keys": [ec().jwk("ec1"), rsa().jwk("rsa1")] })).await
}

/// An authenticated user's claims, as Supabase issues them.
fn claims(server: &MockServer) -> Value {
    let now = now();
    json!({
        "iss": format!("{}/auth/v1", server.uri()),
        "sub": USER,
        "aud": "authenticated",
        "role": "authenticated",
        "exp": now + 3600,
        "iat": now,
        "aal": "aal1",
        "session_id": "a9c1f2a0-0000-4000-8000-000000000000",
        "email": "person@example.com",
        "phone": "",
        "is_anonymous": false,
    })
}

fn es256(kid: &str, claims: &Value) -> String {
    let header = json!({ "alg": "ES256", "typ": "JWT", "kid": kid });
    jwt(&header, claims, |m| ec().sign(m))
}

fn rs256(kid: &str, claims: &Value) -> String {
    let header = json!({ "alg": "RS256", "typ": "JWT", "kid": kid });
    jwt(&header, claims, |m| rsa().sign_rs256(m))
}

fn verifier(server: &MockServer) -> Supabase {
    Supabase::new(&server.uri()).expect("a loopback project")
}

fn app(server: &MockServer) -> Router {
    let mut state = AppState::new(Arc::new(WorkspaceRegistry::new(Limits::default(), None)));
    state.supabase = Some(Arc::new(verifier(server)));
    state.origin = Some("https://app.example".into());
    router(state)
}

async fn post(
    app: &Router,
    uri: &str,
    headers: &[(header::HeaderName, &str)],
) -> axum::response::Response {
    let mut req = Request::post(uri);
    for (name, value) in headers {
        req = req.header(name, *value);
    }
    app.clone()
        .oneshot(req.body(Body::empty()).expect("request"))
        .await
        .expect("response")
}

async fn sign_in(app: &Router, token: &str) -> axum::response::Response {
    post(
        app,
        "/auth/session",
        &[(header::AUTHORIZATION, &format!("Bearer {token}"))],
    )
    .await
}

fn set_cookie(res: &axum::response::Response) -> Option<String> {
    res.headers()
        .get(header::SET_COOKIE)
        .map(|v| v.to_str().expect("ascii").to_owned())
}

#[tokio::test]
async fn a_good_token_starts_a_session_that_sign_out_ends() {
    let server = both_keys().await;
    let app = app(&server);
    let res = sign_in(&app, &es256("ec1", &claims(&server))).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let set = set_cookie(&res).expect("a session cookie");
    for part in ["HttpOnly", "Secure", "SameSite=Lax", "Path=/", "Max-Age="] {
        assert!(set.contains(part), "{set}");
    }
    let max_age: u64 = set
        .split("Max-Age=")
        .nth(1)
        .and_then(|v| v.split(';').next())
        .and_then(|v| v.parse().ok())
        .expect("a Max-Age");
    assert!(
        (3500..=3600).contains(&max_age),
        "the session ends with the token: {max_age}"
    );
    let cookie = set.split(';').next().expect("name=value").to_owned();

    let out = post(&app, "/api/sign-out", &[(header::COOKIE, &cookie)]).await;
    assert_eq!(out.status(), StatusCode::NO_CONTENT);
    assert!(set_cookie(&out)
        .expect("a deleting cookie")
        .contains("Max-Age=0"));
    let again = post(&app, "/api/sign-out", &[(header::COOKIE, &cookie)]).await;
    assert_eq!(
        again.status(),
        StatusCode::UNAUTHORIZED,
        "the session is over"
    );
}

#[tokio::test]
async fn a_refreshed_token_replaces_the_session_it_comes_with() {
    let server = both_keys().await;
    let app = app(&server);
    let first = sign_in(&app, &es256("ec1", &claims(&server))).await;
    let old = set_cookie(&first).expect("cookie");
    let old = old.split(';').next().expect("name=value");
    let res = post(
        &app,
        "/auth/session",
        &[
            (
                header::AUTHORIZATION,
                &format!("Bearer {}", es256("ec1", &claims(&server))),
            ),
            (header::COOKIE, old),
        ],
    )
    .await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let stale = post(&app, "/api/sign-out", &[(header::COOKIE, old)]).await;
    assert_eq!(stale.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_user_id_is_the_subject_in_lowercase() {
    let server = both_keys().await;
    let mut c = claims(&server);
    c["sub"] = USER.to_uppercase().into();
    let verified = verifier(&server)
        .verify(&rs256("rsa1", &c))
        .await
        .expect("an RS256 token verifies too");
    assert_eq!(verified.user, USER);
    assert_eq!(verified.expires_at, c["exp"].as_u64().expect("exp"));
}

/// A token that should be refused, and how.
type Case = (&'static str, String, fn(&Refused) -> bool);

#[tokio::test]
async fn each_failed_check_refuses_the_token() {
    let server = both_keys().await;
    let good = claims(&server);
    let with = |key: &str, value: Value| {
        let mut c = good.clone();
        c[key] = value;
        c
    };
    let without = |key: &str| {
        let mut c = good.clone();
        c.as_object_mut().expect("object").remove(key);
        c
    };
    let claims_refused = |r: &Refused| matches!(r, Refused::Claims(_));
    let cases: Vec<Case> = vec![
        (
            "expired",
            es256("ec1", &with("exp", json!(now() - 120))),
            |r| *r == Refused::Expired,
        ),
        (
            "not yet valid",
            es256("ec1", &with("nbf", json!(now() + 600))),
            |r| *r == Refused::Expired,
        ),
        (
            "exp as a string",
            es256("ec1", &with("exp", json!("soon"))),
            claims_refused,
        ),
        (
            "another project",
            es256(
                "ec1",
                &with("iss", json!("https://other.supabase.co/auth/v1")),
            ),
            claims_refused,
        ),
        (
            "anon audience",
            es256("ec1", &with("aud", json!("anon"))),
            claims_refused,
        ),
        (
            "service role",
            es256("ec1", &with("role", json!("service_role"))),
            claims_refused,
        ),
        (
            "anonymous user",
            es256("ec1", &with("is_anonymous", json!(true))),
            claims_refused,
        ),
        ("no subject", es256("ec1", &without("sub")), claims_refused),
        (
            "a path for a subject",
            es256("ec1", &with("sub", json!("../other"))),
            claims_refused,
        ),
        ("no role", es256("ec1", &without("role")), claims_refused),
        (
            "signed by an unpublished key",
            jwt(&json!({ "alg": "ES256", "kid": "ec1" }), &good, |m| {
                other_ec().sign(m)
            }),
            |r| *r == Refused::BadSignature,
        ),
        ("an unknown kid", es256("nope", &good), |r| {
            *r == Refused::UnknownKey
        }),
        (
            "an RSA kid named by an ES256 header",
            es256("rsa1", &good),
            |r| *r == Refused::UnknownKey,
        ),
        (
            "HS256",
            jwt(&json!({ "alg": "HS256", "kid": "ec1" }), &good, |_| {
                vec![1; 32]
            }),
            |r| *r == Refused::UnsupportedAlgorithm,
        ),
        (
            "alg none",
            jwt(&json!({ "alg": "none" }), &good, |_| vec![0]),
            |r| *r == Refused::UnsupportedAlgorithm,
        ),
        (
            "a crit header",
            jwt(
                &json!({ "alg": "ES256", "kid": "ec1", "crit": ["b64"] }),
                &good,
                |m| ec().sign(m),
            ),
            |r| *r == Refused::UnsupportedHeader,
        ),
        ("not a JWS", "abc.def".into(), |r| {
            matches!(r, Refused::Malformed(_))
        }),
    ];
    let supabase = verifier(&server).with_refetch_interval(Duration::from_secs(3600));
    for (name, token, expected) in cases {
        let refused = supabase.verify(&token).await.expect_err(name);
        assert!(expected(&refused), "{name}: {refused:?}");
    }
    // And over HTTP: 401, and no cookie.
    let res = sign_in(&app(&server), &es256("ec1", &with("role", json!("anon")))).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert!(set_cookie(&res).is_none());
}

#[tokio::test]
async fn a_rotated_key_is_fetched_once_and_bad_kids_do_not_refetch() {
    let server = MockServer::start().await;
    // First the old key only, then both.
    Mock::given(method("GET"))
        .and(path(JWKS_PATH))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "keys": [rsa().jwk("rsa1")] })),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(JWKS_PATH))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "keys": [rsa().jwk("rsa1"), ec().jwk("ec2")] })),
        )
        .mount(&server)
        .await;
    let supabase = verifier(&server).with_refetch_interval(Duration::ZERO);
    let good = claims(&server);
    supabase
        .verify(&rs256("rsa1", &good))
        .await
        .expect("old key");
    supabase
        .verify(&es256("ec2", &good))
        .await
        .expect("the new key, after one refetch");
    let fetches = || async { server.received_requests().await.expect("recorded").len() };
    assert_eq!(fetches().await, 2);

    let slow = verifier(&server).with_refetch_interval(Duration::from_secs(3600));
    slow.verify(&rs256("rsa1", &good))
        .await
        .expect("first fetch");
    for _ in 0..5 {
        assert_eq!(
            slow.verify(&es256("bad", &good)).await,
            Err(Refused::UnknownKey)
        );
    }
    assert_eq!(
        fetches().await,
        3,
        "unknown kids within the interval fetch nothing"
    );
}

#[tokio::test]
async fn keys_that_cannot_be_fetched_answer_503() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(JWKS_PATH))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    let res = sign_in(&app(&server), &es256("ec1", &claims(&server))).await;
    assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(set_cookie(&res).is_none());
}

/// Once the key set has been fetched, a Supabase that cannot answer does
/// not stop sign-ins: the keys fetched before still verify. And while it
/// cannot answer, the set is fetched at most once per interval, not once
/// per sign-in.
#[tokio::test]
async fn keys_fetched_before_still_verify_while_supabase_is_down() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(JWKS_PATH))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "keys": [ec().jwk("ec1")] })),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(JWKS_PATH))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    let fetches = || async { server.received_requests().await.expect("recorded").len() };
    let good = claims(&server);

    // Stale after 100 ms, and every sign-in may try again.
    let age = Duration::from_millis(100);
    let eager = verifier(&server)
        .with_max_age(age)
        .with_refetch_interval(Duration::ZERO);
    eager.verify(&es256("ec1", &good)).await.expect("fetched");
    tokio::time::sleep(age + Duration::from_millis(20)).await;
    eager
        .verify(&es256("ec1", &good))
        .await
        .expect("the fetch failed, the key fetched before still verifies");
    assert_eq!(fetches().await, 2);
    // But not for ever: past JWKS_MAX_STALE_FACTOR times the age, a set
    // that still cannot be fetched no longer verifies.
    tokio::time::sleep(age * web_server::supabase::JWKS_MAX_STALE_FACTOR).await;
    assert!(matches!(
        eager.verify(&es256("ec1", &good)).await,
        Err(Refused::KeysUnavailable(_))
    ));

    // Fetched at most once per interval: a stale set is used as it is
    // until the interval has passed.
    let patient = |server: &MockServer| {
        verifier(server)
            .with_max_age(Duration::from_millis(100))
            .with_refetch_interval(Duration::from_secs(3600))
    };
    let once = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(JWKS_PATH))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "keys": [ec().jwk("ec1")] })),
        )
        .mount(&once)
        .await;
    let verifies = patient(&once);
    let good = claims(&once);
    verifies
        .verify(&es256("ec1", &good))
        .await
        .expect("fetched");
    tokio::time::sleep(Duration::from_millis(120)).await;
    for _ in 0..5 {
        verifies
            .verify(&es256("ec1", &good))
            .await
            .expect("verified");
    }
    assert_eq!(once.received_requests().await.expect("recorded").len(), 1);

    // With nothing fetched yet and Supabase down, each sign-in is refused
    // at once instead of waiting on a fetch of its own.
    let down = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(JWKS_PATH))
        .respond_with(ResponseTemplate::new(500))
        .mount(&down)
        .await;
    let refuses = patient(&down);
    let good = claims(&down);
    for _ in 0..5 {
        assert!(matches!(
            refuses.verify(&es256("ec1", &good)).await,
            Err(Refused::KeysUnavailable(_))
        ));
    }
    assert_eq!(down.received_requests().await.expect("recorded").len(), 1);
}

#[tokio::test]
async fn an_oversized_key_set_is_not_read_and_answers_503() {
    // Past the 64 KiB cap: the server stops reading rather than buffer it.
    let padding = "x".repeat(70 * 1024);
    let mut jwks = json!({ "keys": [ec().jwk("ec1")] });
    jwks["padding"] = padding.into();
    let server = project(jwks).await;
    let res = sign_in(&app(&server), &es256("ec1", &claims(&server))).await;
    assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(set_cookie(&res).is_none());
}

#[tokio::test]
async fn a_sign_in_from_another_site_or_without_a_token_is_refused() {
    let server = both_keys().await;
    let app = app(&server);
    let token = format!("Bearer {}", es256("ec1", &claims(&server)));
    let res = post(
        &app,
        "/auth/session",
        &[
            (header::AUTHORIZATION, &token),
            (header::ORIGIN, "https://evil.example"),
        ],
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert!(set_cookie(&res).is_none());
    let res = post(
        &app,
        "/auth/session",
        &[
            (header::AUTHORIZATION, &token),
            (header::ORIGIN, "https://app.example"),
        ],
    )
    .await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let res = post(&app, "/auth/session", &[]).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn without_a_supabase_project_the_route_is_not_there() {
    let dir = support::project();
    let res = sign_in(&router(support::state_with(dir.path())), "a.b.c").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}
