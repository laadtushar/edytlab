//! Supabase Auth access tokens, verified here (ADR 0013 open question 5).
//!
//! The browser signs in with Supabase and sends its access token to
//! `POST /auth/session` once; the server verifies it and issues its own
//! session cookie ([`crate::auth`]). The token is never kept.
//!
//! Verification is local, against the project's JSON Web Key Set at
//! `<project>/auth/v1/.well-known/jwks.json`
//! (<https://supabase.com/docs/guides/auth/signing-keys>), narrowed the way
//! `ai::oauth::oidc` narrows ID tokens:
//!
//! - **ES256 or RS256 only**, the two asymmetric algorithms Supabase signs
//!   with. `none`, HS256 (the legacy shared secret, which Supabase no longer
//!   recommends and a server would have to hold) and anything else are
//!   refused before a key is looked up. The key must be of the header's
//!   kind and published for it (`use` absent or `sig`, `alg` absent or
//!   equal), so an RSA key never checks an ES256 signature or the reverse.
//!   ES256 is `ring`'s P-256 check over the fixed 64-byte `r || s`; RS256
//!   is RSASSA-PKCS1-v1_5 over 2048- to 8192-bit moduli. A header with
//!   `crit` is refused; `jku`, `jwk` and `x5u` are never read.
//! - **Claims are typed strictly**, read only after the signature verifies
//!   (<https://supabase.com/docs/guides/auth/jwt-fields>). `iss` must be
//!   exactly `<project>/auth/v1`; `aud` must include `authenticated`;
//!   `role` must be `authenticated`, so an `anon` or `service_role` key is
//!   not a user; `is_anonymous` must not be true, so an anonymous sign-in
//!   gets no workspace or storage; `exp` and `nbf` are checked with
//!   [`CLOCK_SKEW`].
//! - **The user id is `sub`, as a UUID**, written lowercase and hyphenated.
//!   It names the user's folder (`u/<user-id>/`, §4), so it must be a UUID
//!   and nothing else: no separator or `..` can reach a path.
//!
//! The key set is cached for [`JWKS_MAX_AGE`]. A token whose `kid` is not in
//! the cache makes one refetch, unless the set was fetched less than
//! [`JWKS_REFETCH_INTERVAL`] ago, so a stream of bad tokens cannot make the
//! server hammer Supabase. The set is fetched at most once per that interval
//! whether the fetch works or not, and while it cannot be fetched the keys
//! fetched before still verify. With none fetched yet, a key set that cannot
//! be fetched is [`Refused::KeysUnavailable`] (503), not a 401.
//!
//! With the project's secret key ([`Supabase::with_secret_key`]) the server
//! can also delete a user through the Auth Admin API, for account deletion
//! (#1195): `DELETE <project>/auth/v1/admin/users/<id>`
//! (<https://supabase.com/docs/reference/api/auth-admin-delete-user>).

use std::fmt;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use tokio::sync::Mutex;

/// Leeway for `exp` and `nbf`, for clocks a little apart.
pub const CLOCK_SKEW: Duration = Duration::from_secs(60);
/// How long a fetched key set is trusted. Supabase's own edge caches it for
/// ten minutes, so a rotation reaches us within twenty.
pub const JWKS_MAX_AGE: Duration = Duration::from_secs(10 * 60);

/// How many times [`JWKS_MAX_AGE`] a key set fetched before keeps verifying
/// while it cannot be fetched again: an hour, as long as a Supabase access
/// token lives.
pub const JWKS_MAX_STALE_FACTOR: u32 = 6;
/// The least time between refetches for an unknown `kid`.
pub const JWKS_REFETCH_INTERVAL: Duration = Duration::from_secs(30);
/// A longer token is refused unread. Supabase's are about 1 KiB.
const MAX_TOKEN_BYTES: usize = 16 * 1024;
/// A longer key set is refused unread.
const MAX_JWKS_BYTES: usize = 64 * 1024;
/// How long a key-set fetch may take.
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);

/// Why the project URL cannot be used.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// Not a URL.
    #[error("not a URL: {0}")]
    Url(#[from] url::ParseError),
    /// Not `https`, or plain `http` to somewhere other than loopback.
    #[error("the Supabase project URL must be https (http only on loopback)")]
    Scheme,
    /// A path, query, fragment or credentials: the project URL is an origin.
    #[error("the Supabase project URL is an origin, such as https://abcd.supabase.co")]
    NotAnOrigin,
    /// The HTTP client could not be built.
    #[error("cannot build the HTTP client: {0}")]
    Client(#[from] reqwest::Error),
}

/// Why a token was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    /// Not a compact JWS, or not JSON where JSON belongs.
    #[error("malformed token: {0}")]
    Malformed(&'static str),
    /// An algorithm other than ES256 and RS256.
    #[error("unsupported algorithm")]
    UnsupportedAlgorithm,
    /// A `crit` header.
    #[error("unsupported header")]
    UnsupportedHeader,
    /// No published key of the header's kind and `kid`.
    #[error("no such signing key")]
    UnknownKey,
    /// The signature does not verify.
    #[error("bad signature")]
    BadSignature,
    /// A claim is missing, mistyped or not what a signed-in user carries.
    #[error("{0}")]
    Claims(&'static str),
    /// Past `exp`, or before `nbf`.
    #[error("the token has expired or is not valid yet")]
    Expired,
    /// The key set could not be fetched; the token may be good (503).
    #[error("cannot reach the sign-in service's keys: {0}")]
    KeysUnavailable(String),
}

impl Refused {
    /// The kind of refusal, without the detail: what the refused-sign-in
    /// summary counts by ([`crate::auth::RefusedSignIns`]).
    pub fn reason(&self) -> &'static str {
        match self {
            Self::Malformed(_) => "malformed",
            Self::UnsupportedAlgorithm => "unsupported algorithm",
            Self::UnsupportedHeader => "unsupported header",
            Self::UnknownKey => "unknown key",
            Self::BadSignature => "bad signature",
            Self::Claims(_) => "claims",
            Self::Expired => "expired",
            Self::KeysUnavailable(_) => "keys unavailable",
        }
    }
}

/// A verified user.
#[derive(Clone, PartialEq, Eq)]
pub struct Verified {
    /// `sub`, lowercase hyphenated UUID: the user id everywhere on the server.
    pub user: String,
    /// `exp`, Unix seconds: the server's session ends then too.
    pub expires_at: u64,
    /// When the user last proved they own the account (clicked an email
    /// link), Unix seconds: the newest `amr` entry that is not a token
    /// refresh. `None` when the token carries no such entry. Account
    /// deletion asks for a recent one.
    pub signed_in_at: Option<u64>,
}

impl fmt::Debug for Verified {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Verified")
            .field("user", &self.user)
            .field("expires_at", &self.expires_at)
            .field("signed_in_at", &self.signed_in_at)
            .finish()
    }
}

#[derive(Clone)]
enum Key {
    Es256 {
        kid: Option<String>,
        point: Vec<u8>,
    },
    Rs256 {
        kid: Option<String>,
        n: Vec<u8>,
        e: Vec<u8>,
    },
}

impl Key {
    fn kid(&self) -> Option<&str> {
        match self {
            Key::Es256 { kid, .. } | Key::Rs256 { kid, .. } => kid.as_deref(),
        }
    }

    fn alg(&self) -> &'static str {
        match self {
            Key::Es256 { .. } => "ES256",
            Key::Rs256 { .. } => "RS256",
        }
    }

    fn verify(&self, message: &[u8], signature: &[u8]) -> Result<(), Refused> {
        let checked = match self {
            Key::Es256 { point, .. } => ring::signature::UnparsedPublicKey::new(
                &ring::signature::ECDSA_P256_SHA256_FIXED,
                point,
            )
            .verify(message, signature),
            Key::Rs256 { n, e, .. } => ring::signature::RsaPublicKeyComponents { n, e }.verify(
                &ring::signature::RSA_PKCS1_2048_8192_SHA256,
                message,
                signature,
            ),
        };
        checked.map_err(|_| Refused::BadSignature)
    }
}

#[derive(Default)]
struct KeyCache {
    keys: Vec<Key>,
    fetched_at: Option<Instant>,
    /// When a fetch was last tried, whatever came of it.
    tried_at: Option<Instant>,
}

impl KeyCache {
    fn find(&self, alg: &str, kid: Option<&str>) -> Option<Key> {
        let mut of_alg = self.keys.iter().filter(|k| k.alg() == alg);
        match kid {
            Some(kid) => of_alg.find(|k| k.kid() == Some(kid)).cloned(),
            // No `kid`: usable only when one key of that kind is published.
            None => match (of_alg.next(), of_alg.next()) {
                (Some(only), None) => Some(only.clone()),
                _ => None,
            },
        }
    }
}

/// Verifies one Supabase project's access tokens.
pub struct Supabase {
    http: reqwest::Client,
    issuer: String,
    jwks_url: url::Url,
    keys: Mutex<KeyCache>,
    max_age: Duration,
    refetch_interval: Duration,
    /// `<project>/auth/v1/admin/users/`.
    admin_users_url: url::Url,
    /// The project's secret key, for the Admin API; never logged.
    secret_key: Option<String>,
}

/// Why a user could not be deleted at Supabase.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AdminError {
    /// The server was started without the project's secret key.
    #[error("no secret key for the Supabase Admin API")]
    NoSecretKey,
    /// Supabase could not be reached, or answered with this status.
    #[error("the Supabase Admin API failed: {0}")]
    Failed(String),
}

/// Whether a 404 from the Admin API is Supabase Auth's own "no such user":
/// error code `user_not_found`, sent in the `x-sb-error-code` header and in
/// the body, as `error_code` by default or as `code` under API version
/// 2024-01-01 (supabase/auth `internal/api/errors.go`, `loadUser` in
/// `internal/api/admin.go`).
fn is_user_not_found(header: Option<&str>, body: &[u8]) -> bool {
    const CODE: &str = "user_not_found";
    if header == Some(CODE) {
        return true;
    }
    serde_json::from_slice::<serde_json::Value>(body).is_ok_and(|v| {
        ["error_code", "code"]
            .iter()
            .any(|k| v.get(k).and_then(serde_json::Value::as_str) == Some(CODE))
    })
}

impl fmt::Debug for Supabase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Supabase")
            .field("issuer", &self.issuer)
            .finish_non_exhaustive()
    }
}

impl Supabase {
    /// A verifier for the project at `project_url`, such as
    /// `https://abcd.supabase.co`. Plain `http` is allowed only to a loopback
    /// address (a local Supabase, or tests). Nothing is fetched yet.
    pub fn new(project_url: &str) -> Result<Self, ConfigError> {
        let url = url::Url::parse(project_url)?;
        let loopback = match url.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            Some(url::Host::Domain(d)) => d == "localhost",
            None => false,
        };
        match url.scheme() {
            "https" => {}
            "http" if loopback => {}
            _ => return Err(ConfigError::Scheme),
        }
        if url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(ConfigError::NotAnOrigin);
        }
        let origin = project_url.trim_end_matches('/');
        let issuer = format!("{origin}/auth/v1");
        let jwks_url = url::Url::parse(&format!("{issuer}/.well-known/jwks.json"))?;
        let admin_users_url = url::Url::parse(&format!("{issuer}/admin/users/"))?;
        let http = reqwest::Client::builder()
            .timeout(FETCH_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self {
            http,
            issuer,
            jwks_url,
            keys: Mutex::new(KeyCache::default()),
            max_age: JWKS_MAX_AGE,
            refetch_interval: JWKS_REFETCH_INTERVAL,
            admin_users_url,
            secret_key: None,
        })
    }

    /// Lets the server delete users through the Admin API with the
    /// project's secret key (`sb_secret_...`, or the legacy `service_role`
    /// key). Read it from a file, never the command line.
    pub fn with_secret_key(mut self, key: String) -> Self {
        self.secret_key = Some(key);
        self
    }

    /// Whether [`Self::delete_user`] can work: a secret key was given.
    pub fn can_delete_users(&self) -> bool {
        self.secret_key.is_some()
    }

    /// Deletes `user` (a verified user id) from the project's Auth users,
    /// so they cannot sign in again and their email is forgotten there. A
    /// user Supabase itself says it does not know ([`is_user_not_found`])
    /// counts as deleted; any other 404, such as a proxy's or a wrong
    /// project URL's, is a failure. Tried twice: Supabase has answered the
    /// Admin API's secret-key calls intermittently (supabase/supabase#48272).
    pub async fn delete_user(&self, user: &str) -> Result<(), AdminError> {
        let key = self.secret_key.as_deref().ok_or(AdminError::NoSecretKey)?;
        let id = uuid::Uuid::parse_str(user)
            .map_err(|_| AdminError::Failed("not a user id".into()))?
            .hyphenated()
            .to_string();
        let url = self
            .admin_users_url
            .join(&id)
            .map_err(|e| AdminError::Failed(e.to_string()))?;
        let mut last = String::new();
        for attempt in 0..2 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            let sent = self
                .http
                .delete(url.clone())
                .header("apikey", key)
                .bearer_auth(key)
                .send()
                .await;
            match sent {
                Ok(res) if res.status().is_success() => return Ok(()),
                Ok(res) if res.status() == reqwest::StatusCode::NOT_FOUND => {
                    let header = res
                        .headers()
                        .get("x-sb-error-code")
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_owned);
                    let body = res.bytes().await.unwrap_or_default();
                    if is_user_not_found(header.as_deref(), &body) {
                        return Ok(());
                    }
                    last = "HTTP 404".into();
                }
                Ok(res) => last = format!("HTTP {}", res.status().as_u16()),
                Err(e) => last = e.without_url().to_string(),
            }
        }
        Err(AdminError::Failed(last))
    }

    /// Sets the least time between fetches of the key set (tests).
    pub fn with_refetch_interval(mut self, interval: Duration) -> Self {
        self.refetch_interval = interval;
        self
    }

    /// Sets how long a fetched key set is used before it is fetched again
    /// (tests).
    pub fn with_max_age(mut self, max_age: Duration) -> Self {
        self.max_age = max_age;
        self
    }

    /// The `iss` a token must carry: `<project>/auth/v1`.
    pub fn issuer(&self) -> &str {
        &self.issuer
    }

    /// Verifies `token` now. See the module documentation for the checks.
    pub async fn verify(&self, token: &str) -> Result<Verified, Refused> {
        self.verify_at(token, SystemTime::now()).await
    }

    /// [`Self::verify`] with the clock read as `now`.
    pub async fn verify_at(&self, token: &str, now: SystemTime) -> Result<Verified, Refused> {
        let jws = split_compact_jws(token)?;
        let header: Header = serde_json::from_slice(&jws.header)
            .map_err(|_| Refused::Malformed("the header is not a JOSE header"))?;
        if header.alg != "ES256" && header.alg != "RS256" {
            return Err(Refused::UnsupportedAlgorithm);
        }
        if header.crit {
            return Err(Refused::UnsupportedHeader);
        }
        let key = self.key_for(&header.alg, header.kid.as_deref()).await?;
        key.verify(jws.signing_input.as_bytes(), &jws.signature)?;
        check_claims(&jws.payload, &self.issuer, now)
    }

    async fn key_for(&self, alg: &str, kid: Option<&str>) -> Result<Key, Refused> {
        let mut cache = self.keys.lock().await;
        // At most one fetch per interval, whether the last one worked or
        // not: while Supabase is down every sign-in would otherwise wait on
        // its own fetch, one at a time behind this lock.
        let may_fetch = cache
            .tried_at
            .is_none_or(|at| at.elapsed() >= self.refetch_interval);
        let stale = cache
            .fetched_at
            .is_none_or(|at| at.elapsed() >= self.max_age);
        let mut fetched = false;
        if stale {
            if !may_fetch && cache.keys.is_empty() {
                return Err(Refused::KeysUnavailable(
                    "the key set could not be fetched just now".into(),
                ));
            }
            if may_fetch {
                match self.refresh(&mut cache).await {
                    Ok(()) => fetched = true,
                    // Keys fetched before still verify while the set cannot
                    // be fetched: Supabase signs with the same keys until it
                    // rotates them, and a rotated-out key is kept published
                    // for a while.
                    Err(e) if !cache.keys.is_empty() => {
                        tracing::warn!(error = %e, "could not refresh Supabase's key set; using the one fetched before");
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        // Not for ever: past [`JWKS_MAX_STALE_FACTOR`] times the cache's
        // age the old set is not trusted, so a key Supabase revoked stops
        // verifying even while its set cannot be fetched.
        let too_old = cache
            .fetched_at
            .is_none_or(|at| at.elapsed() >= self.max_age * JWKS_MAX_STALE_FACTOR);
        if !fetched && too_old {
            return Err(Refused::KeysUnavailable(
                "the key set could not be fetched for too long".into(),
            ));
        }
        if let Some(key) = cache.find(alg, kid) {
            return Ok(key);
        }
        // An unknown key may be a rotation: refetch once, unless the set
        // was just fetched or tried.
        if fetched || !may_fetch || stale {
            return Err(Refused::UnknownKey);
        }
        self.refresh(&mut cache).await?;
        cache.find(alg, kid).ok_or(Refused::UnknownKey)
    }

    async fn refresh(&self, cache: &mut KeyCache) -> Result<(), Refused> {
        cache.tried_at = Some(Instant::now());
        let unavailable = |why: String| Refused::KeysUnavailable(why);
        let mut response = self
            .http
            .get(self.jwks_url.clone())
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|e| unavailable(e.without_url().to_string()))?;
        if !response.status().is_success() {
            return Err(unavailable(format!("HTTP {}", response.status().as_u16())));
        }
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| unavailable(e.without_url().to_string()))?
        {
            if body.len() + chunk.len() > MAX_JWKS_BYTES {
                return Err(unavailable("the key set is too large".into()));
            }
            body.extend_from_slice(&chunk);
        }
        #[derive(Deserialize)]
        struct RawJwks {
            keys: Vec<Value>,
        }
        let raw: RawJwks = serde_json::from_slice(&body)
            .map_err(|_| unavailable("the key set is not a JWKS".into()))?;
        cache.keys = raw.keys.into_iter().filter_map(usable_key).collect();
        cache.fetched_at = Some(Instant::now());
        Ok(())
    }
}

#[derive(Deserialize)]
struct Header {
    alg: String,
    #[serde(default)]
    kid: Option<String>,
    /// Present at all, whatever its value.
    #[serde(default, deserialize_with = "present")]
    crit: bool,
}

fn present<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Value::deserialize(d).map(|_| true)
}

struct CompactJws<'a> {
    header: Vec<u8>,
    payload: Vec<u8>,
    signature: Vec<u8>,
    signing_input: &'a str,
}

/// Splits `header.payload.signature` and decodes each part as unpadded
/// base64url (RFC 7515 §7.1).
fn split_compact_jws(token: &str) -> Result<CompactJws<'_>, Refused> {
    if token.len() > MAX_TOKEN_BYTES {
        return Err(Refused::Malformed("too long"));
    }
    let mut parts = token.split('.');
    let (Some(header), Some(payload), Some(signature), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(Refused::Malformed("not three dot-separated parts"));
    };
    if header.is_empty() || payload.is_empty() || signature.is_empty() {
        return Err(Refused::Malformed("an empty part"));
    }
    let decode = |part: &str| {
        URL_SAFE_NO_PAD
            .decode(part)
            .map_err(|_| Refused::Malformed("a part is not base64url"))
    };
    Ok(CompactJws {
        header: decode(header)?,
        payload: decode(payload)?,
        signature: decode(signature)?,
        signing_input: &token[..header.len() + 1 + payload.len()],
    })
}

/// A JWK, if it is a P-256 or RSA key published for ES256 or RS256
/// signatures.
fn usable_key(jwk: Value) -> Option<Key> {
    #[derive(Deserialize)]
    struct RawJwk {
        kty: String,
        #[serde(default)]
        kid: Option<String>,
        #[serde(default, rename = "use")]
        use_: Option<String>,
        #[serde(default)]
        alg: Option<String>,
        #[serde(default)]
        key_ops: Option<Vec<String>>,
        #[serde(default)]
        crv: Option<String>,
        #[serde(default)]
        x: Option<String>,
        #[serde(default)]
        y: Option<String>,
        #[serde(default)]
        n: Option<String>,
        #[serde(default)]
        e: Option<String>,
    }
    let raw: RawJwk = serde_json::from_value(jwk).ok()?;
    if raw.use_.as_deref().is_some_and(|u| u != "sig")
        || raw
            .key_ops
            .as_ref()
            .is_some_and(|ops| !ops.iter().any(|op| op == "verify"))
    {
        return None;
    }
    let decode = |s: &Option<String>| URL_SAFE_NO_PAD.decode(s.as_deref()?).ok();
    let alg_is = |want: &str| raw.alg.as_deref().is_none_or(|a| a == want);
    match raw.kty.as_str() {
        "EC" if raw.crv.as_deref() == Some("P-256") && alg_is("ES256") => {
            let (x, y) = (decode(&raw.x)?, decode(&raw.y)?);
            if x.len() != 32 || y.len() != 32 {
                return None;
            }
            let mut point = Vec::with_capacity(65);
            point.push(0x04);
            point.extend_from_slice(&x);
            point.extend_from_slice(&y);
            Some(Key::Es256 {
                kid: raw.kid,
                point,
            })
        }
        "RSA" if alg_is("RS256") => {
            let strip = |bytes: Vec<u8>| -> Option<Vec<u8>> {
                let start = bytes.iter().position(|&b| b != 0)?;
                Some(bytes[start..].to_vec())
            };
            Some(Key::Rs256 {
                kid: raw.kid,
                n: strip(decode(&raw.n)?)?,
                e: strip(decode(&raw.e)?)?,
            })
        }
        _ => None,
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Many(Vec<String>),
}

/// The claims the checks read, strictly typed: a missing required claim, a
/// repeated one or a wrong type fails to parse.
#[derive(Deserialize)]
struct RawClaims {
    iss: String,
    sub: String,
    aud: Audience,
    role: String,
    #[serde(deserialize_with = "numeric_date")]
    exp: f64,
    #[serde(default, deserialize_with = "optional_numeric_date")]
    nbf: Option<f64>,
    #[serde(default)]
    is_anonymous: Option<bool>,
    /// Read leniently: an odd `amr` only means no sign-in time is known.
    #[serde(default)]
    amr: Option<Value>,
}

/// The newest `amr` timestamp that records a sign-in rather than a token
/// refresh.
fn signed_in_at(amr: Option<&Value>) -> Option<u64> {
    amr?.as_array()?
        .iter()
        .filter(|entry| entry.get("method").and_then(Value::as_str) != Some("token_refresh"))
        .filter_map(|entry| entry.get("timestamp")?.as_u64())
        .max()
}

/// A JSON number of seconds since the epoch: not a string, not negative.
fn numeric_date<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    let n = serde_json::Number::deserialize(d)?;
    n.as_f64()
        .filter(|v| v.is_finite() && *v >= 0.0)
        .ok_or_else(|| D::Error::custom("not a NumericDate"))
}

fn optional_numeric_date<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    numeric_date(d).map(Some)
}

fn check_claims(payload: &[u8], issuer: &str, now: SystemTime) -> Result<Verified, Refused> {
    let raw: RawClaims = serde_json::from_slice(payload).map_err(|_| {
        Refused::Claims("a required claim is missing, repeated or of the wrong type")
    })?;
    if raw.iss != issuer {
        return Err(Refused::Claims("issued by another project"));
    }
    let audience_ok = match &raw.aud {
        Audience::One(a) => a == "authenticated",
        Audience::Many(all) => all.iter().any(|a| a == "authenticated"),
    };
    if !audience_ok {
        return Err(Refused::Claims("not meant for signed-in users"));
    }
    if raw.role != "authenticated" {
        return Err(Refused::Claims("not a signed-in user's token"));
    }
    if raw.is_anonymous == Some(true) {
        return Err(Refused::Claims("anonymous sign-ins are not accepted"));
    }
    let now = now
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64();
    let skew = CLOCK_SKEW.as_secs_f64();
    if raw.exp + skew <= now || raw.nbf.is_some_and(|nbf| nbf - skew > now) {
        return Err(Refused::Expired);
    }
    let user = uuid::Uuid::parse_str(&raw.sub)
        .map_err(|_| Refused::Claims("the subject is not a user id"))?
        .hyphenated()
        .to_string();
    Ok(Verified {
        user,
        // Within u64 and not negative: numeric_date checked it.
        expires_at: raw.exp as u64,
        signed_in_at: signed_in_at(raw.amr.as_ref()),
    })
}

/// Reads the Supabase secret key from `file`, refusing a file the key
/// should not be kept in: one that others on the machine can read (group or
/// other permission bits, on unix), or one inside `data_root`, which is
/// backed up and holds users' files. The key can delete any user, so it
/// stays out of the data volume and its backups.
pub fn read_secret_key_file(
    file: &std::path::Path,
    data_root: Option<&std::path::Path>,
) -> Result<String, String> {
    let shown = file.display();
    let meta = std::fs::metadata(file).map_err(|e| format!("{shown}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("{shown} is not a file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = meta.permissions().mode();
        if mode & 0o077 != 0 {
            return Err(format!(
                "{shown} can be read by other users (mode {:o}); run chmod 600 on it",
                mode & 0o777
            ));
        }
    }
    if let Some(root) = data_root {
        let canon = |p: &std::path::Path| {
            std::fs::canonicalize(p).map_err(|e| format!("{}: {e}", p.display()))
        };
        if canon(file)?.starts_with(canon(root)?) {
            return Err(format!(
                "{shown} is inside --data-root; keep the secret key outside the data \
                 volume and its backups"
            ));
        }
    }
    let key = std::fs::read_to_string(file).map_err(|e| format!("{shown}: {e}"))?;
    let key = key.trim();
    if key.is_empty() {
        return Err(format!("{shown} is empty"));
    }
    Ok(key.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_supabases_own_no_such_user_counts_as_deleted() {
        assert!(is_user_not_found(
            None,
            br#"{"code":404,"error_code":"user_not_found","msg":"User not found"}"#
        ));
        assert!(is_user_not_found(
            None,
            br#"{"code":"user_not_found","message":"User not found"}"#
        ));
        assert!(is_user_not_found(Some("user_not_found"), b""));
        assert!(!is_user_not_found(None, b""), "a bare 404");
        assert!(!is_user_not_found(None, b"<html>Not Found</html>"));
        assert!(!is_user_not_found(
            Some("validation_failed"),
            br#"{"code":404,"error_code":"validation_failed","msg":"user_id must be an UUID"}"#
        ));
    }

    #[test]
    fn the_sign_in_time_is_the_newest_amr_entry_that_is_not_a_refresh() {
        let amr = serde_json::json!([
            {"method": "otp", "timestamp": 100},
            {"method": "token_refresh", "timestamp": 900},
            {"method": "magiclink", "timestamp": 300},
        ]);
        assert_eq!(signed_in_at(Some(&amr)), Some(300));
        assert_eq!(signed_in_at(None), None);
        assert_eq!(signed_in_at(Some(&serde_json::json!("otp"))), None);
        let refresh_only = serde_json::json!([{"method": "token_refresh", "timestamp": 9}]);
        assert_eq!(signed_in_at(Some(&refresh_only)), None);
    }

    #[test]
    fn the_project_url_must_be_an_https_origin() {
        let ok = Supabase::new("https://abcd.supabase.co").expect("an origin");
        assert_eq!(ok.issuer(), "https://abcd.supabase.co/auth/v1");
        assert_eq!(
            ok.jwks_url.as_str(),
            "https://abcd.supabase.co/auth/v1/.well-known/jwks.json"
        );
        assert!(Supabase::new("http://127.0.0.1:54321").is_ok());
        assert!(matches!(
            Supabase::new("http://abcd.supabase.co"),
            Err(ConfigError::Scheme)
        ));
        for url in [
            "https://abcd.supabase.co/auth/v1",
            "https://abcd.supabase.co/?x=1",
            "https://u:p@abcd.supabase.co",
        ] {
            assert!(
                matches!(Supabase::new(url), Err(ConfigError::NotAnOrigin)),
                "{url}"
            );
        }
    }

    #[test]
    fn a_key_is_only_used_for_its_own_algorithm() {
        let ec = serde_json::json!({
            "kty": "EC", "crv": "P-256", "kid": "k",
            "x": URL_SAFE_NO_PAD.encode([1u8; 32]), "y": URL_SAFE_NO_PAD.encode([2u8; 32]),
        });
        let cache = KeyCache {
            keys: vec![usable_key(ec.clone()).expect("a P-256 key")],
            fetched_at: None,
            tried_at: None,
        };
        assert!(cache.find("ES256", Some("k")).is_some());
        assert!(cache.find("RS256", Some("k")).is_none());
        let mut wrong_alg = ec.clone();
        wrong_alg["alg"] = "RS256".into();
        assert!(usable_key(wrong_alg).is_none());
        let mut encryption = ec;
        encryption["use"] = "enc".into();
        assert!(usable_key(encryption).is_none());
    }

    #[test]
    fn a_p256_key_needs_32_byte_coordinates() {
        let short = serde_json::json!({
            "kty": "EC", "crv": "P-256",
            "x": URL_SAFE_NO_PAD.encode([1u8; 31]), "y": URL_SAFE_NO_PAD.encode([2u8; 32]),
        });
        assert!(usable_key(short).is_none());
    }

    #[test]
    fn a_token_without_kid_needs_exactly_one_key_of_its_kind() {
        let ec = |n: u8| {
            usable_key(serde_json::json!({
                "kty": "EC", "crv": "P-256",
                "x": URL_SAFE_NO_PAD.encode([n; 32]), "y": URL_SAFE_NO_PAD.encode([2u8; 32]),
            }))
            .expect("a P-256 key")
        };
        let one = KeyCache {
            keys: vec![ec(1)],
            fetched_at: None,
            tried_at: None,
        };
        assert!(one.find("ES256", None).is_some());
        let two = KeyCache {
            keys: vec![ec(1), ec(3)],
            fetched_at: None,
            tried_at: None,
        };
        assert!(two.find("ES256", None).is_none());
    }

    #[test]
    fn an_oversized_or_incomplete_token_is_malformed() {
        let long = "a".repeat(MAX_TOKEN_BYTES + 1);
        assert!(matches!(
            split_compact_jws(&long),
            Err(Refused::Malformed("too long"))
        ));
        for token in ["a..c", ".b.c", "a.b."] {
            assert!(
                matches!(
                    split_compact_jws(token),
                    Err(Refused::Malformed("an empty part"))
                ),
                "{token}"
            );
        }
    }

    #[test]
    fn the_audience_may_be_a_list_that_names_signed_in_users() {
        let issuer = "https://abcd.supabase.co/auth/v1";
        let claims = |aud: Value| {
            serde_json::to_vec(&serde_json::json!({
                "iss": issuer, "aud": aud, "role": "authenticated",
                "sub": "0E4B6C1A-2D3F-4A5B-8C6D-7E8F9A0B1C2D", "exp": 2_000_000_000u64,
            }))
            .expect("json")
        };
        let now = UNIX_EPOCH + Duration::from_secs(1_900_000_000);
        let ok = check_claims(
            &claims(serde_json::json!(["other", "authenticated"])),
            issuer,
            now,
        )
        .expect("a list naming authenticated");
        assert_eq!(ok.user, "0e4b6c1a-2d3f-4a5b-8c6d-7e8f9a0b1c2d");
        assert!(matches!(
            check_claims(&claims(serde_json::json!(["other"])), issuer, now),
            Err(Refused::Claims(_))
        ));
    }

    #[test]
    fn debug_output_names_no_keys() {
        let supabase = Supabase::new("https://abcd.supabase.co").expect("an origin");
        let shown = format!("{supabase:?}");
        assert!(
            shown.contains("https://abcd.supabase.co/auth/v1"),
            "{shown}"
        );
        assert!(!shown.contains("jwks"), "{shown}");
        let with_key = supabase.with_secret_key("sb_secret_hidden".into());
        assert!(
            !format!("{with_key:?}").contains("sb_secret"),
            "the secret key"
        );
        let verified = Verified {
            user: "u".into(),
            expires_at: 1,
            signed_in_at: Some(0),
        };
        assert_eq!(
            format!("{verified:?}"),
            r#"Verified { user: "u", expires_at: 1, signed_in_at: Some(0) }"#
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_secret_key_file_must_be_private_and_outside_the_data_root() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().expect("tmp");
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).expect("mkdir");
        let set = |p: &std::path::Path, mode: u32| {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).expect("chmod")
        };

        let key = dir.path().join("key");
        std::fs::write(&key, "sb_secret_x\n").expect("write");
        set(&key, 0o644);
        let err = read_secret_key_file(&key, Some(&data)).expect_err("readable by others");
        assert!(err.contains("chmod 600"), "{err}");
        set(&key, 0o640);
        assert!(
            read_secret_key_file(&key, Some(&data)).is_err(),
            "group bits"
        );
        set(&key, 0o600);
        assert_eq!(
            read_secret_key_file(&key, Some(&data)).as_deref(),
            Ok("sb_secret_x")
        );

        let inside = data.join("key");
        std::fs::write(&inside, "sb_secret_x").expect("write");
        set(&inside, 0o600);
        let err = read_secret_key_file(&inside, Some(&data)).expect_err("in the data root");
        assert!(err.contains("--data-root"), "{err}");
        let through_link = dir.path().join("link");
        std::os::unix::fs::symlink(&inside, &through_link).expect("symlink");
        assert!(
            read_secret_key_file(&through_link, Some(&data)).is_err(),
            "a link into the data root is refused too"
        );

        let empty = dir.path().join("empty");
        std::fs::write(&empty, "  \n").expect("write");
        set(&empty, 0o600);
        assert!(read_secret_key_file(&empty, None).is_err());
        assert!(read_secret_key_file(dir.path(), None).is_err(), "a folder");
    }
}
