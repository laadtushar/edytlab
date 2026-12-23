//! The security headers on every response (ADR 0013 §7, issue #1192).
//!
//! The Content-Security-Policy is the desktop app's own, read from
//! `tauri.conf.json` at build time, so a directive added there reaches the
//! browser build too. The sources only the desktop webview has (Tauri's
//! `asset:` and `ipc:` schemes and their `*.localhost` hosts) are dropped,
//! `connect-src` becomes `'self'` plus the origins the server is given (the
//! Supabase project, once sign-in is hosted), `frame-src` is added when the
//! page frames another origin (the bot-check page, which runs Cloudflare
//! Turnstile so the app's own origin never does), and `frame-ancestors 'none'`
//! is added, because the window has no reason to be framed. `style-src` loses
//! `'unsafe-inline'` (#1341): inline styles would let injected markup read the
//! page through attribute selectors. The one inline `<style>` the app makes
//! (WaveSurfer's, in each waveform's shadow root) is admitted by a nonce made
//! for each load of the page ([`Headers::page_csp`], `web::index`). The values follow
//! OWASP's HTTP Headers Cheat Sheet
//! (<https://cheatsheetseries.owasp.org/cheatsheets/HTTP_Headers_Cheat_Sheet.html>),
//! without HSTS `preload`: that puts the domain on a list browsers ship, which
//! is the owner's call once a domain is chosen.

use axum::extract::{Request, State};
use axum::http::{header, HeaderName, HeaderValue};
use axum::middleware::Next;
use axum::response::Response;

/// The desktop app's configuration, whose `app.security.csp` the browser
/// build's policy is made from.
const TAURI_CONF: &str = include_str!("../../../apps/desktop/src-tauri/tauri.conf.json");

/// Sources the browser build drops from `style-src`: the page's inline
/// `<style>` is admitted by a nonce instead (see the module docs).
const STYLE_DROPPED: [&str; 1] = ["'unsafe-inline'"];

/// Sources that exist only inside the Tauri webview.
const DESKTOP_ONLY: [&str; 5] = [
    "asset:",
    "http://asset.localhost",
    "ipc:",
    "http://ipc.localhost",
    // The desktop's loopback media server (#1220); the browser streams from
    // `/api/file`, which is 'self'.
    "http://127.0.0.1:*",
];

/// HSTS: two years, subdomains included, not preloaded (see the module docs).
pub const HSTS: &str = "max-age=63072000; includeSubDomains";

/// The headers [`add_headers`] sets, built once at start.
#[derive(Clone, Debug)]
pub struct Headers {
    csp: HeaderValue,
}

impl Headers {
    /// The headers for a server whose page may also connect to `connect`
    /// (origins such as `https://abc.supabase.co`).
    ///
    /// # Errors
    ///
    /// If `tauri.conf.json` has no CSP, or an origin is not a plain
    /// `scheme://host[:port]` (a space or `;` in one would add a directive).
    pub fn new(connect: &[String]) -> Result<Self, String> {
        Self::with_frames(connect, &[], None)
    }

    /// [`Headers::new`], and the page may also frame `frames` (the bot-check
    /// origin). `own` is the server's own origin (`--origin`), which may not
    /// be framed: the check page runs a third-party script, so it must live
    /// on another origin than the app.
    ///
    /// # Errors
    ///
    /// As [`Headers::new`], and if a frame origin is not a plain origin or is
    /// the server's own.
    pub fn with_frames(
        connect: &[String],
        frames: &[String],
        own: Option<&str>,
    ) -> Result<Self, String> {
        for origin in frames {
            if !is_origin(origin) {
                return Err(format!(
                    "{origin:?} is not an origin (scheme://host[:port], nothing else)"
                ));
            }
            if !is_secure_or_local(origin) {
                return Err(format!(
                    "{origin:?} must be https (plain http only on localhost or 127.0.0.1)"
                ));
            }
            if own.is_some_and(|own| same_origin(own, origin)) {
                return Err(format!(
                    "{origin:?} is this server's own origin; the framed page must live on another"
                ));
            }
        }
        let csp = csp(connect, frames)?;
        let csp = HeaderValue::from_str(&csp).map_err(|e| format!("CSP header: {e}"))?;
        Ok(Self { csp })
    }

    /// [`Self::new`] for a server that signs users in through Supabase at
    /// `sign_in` (its project URL): the page's sign-in calls go to that
    /// origin, so it joins `connect` when the operator left it out, which
    /// would otherwise leave every sign-in blocked by the browser.
    ///
    /// # Errors
    ///
    /// As [`Self::new`], naming the flag the bad origin came from:
    /// `--connect-src`, or `--supabase-url` for the sign-in origin.
    pub fn with_sign_in(connect: &[String], sign_in: Option<&str>) -> Result<Self, String> {
        Self::for_server(connect, sign_in, &[], None)
    }

    /// The server's headers from its flags: [`Self::with_sign_in`] for
    /// `connect` and `sign_in`, and [`Self::with_frames`] for `frames` and
    /// `own` (the bot-check origin and `--origin`).
    ///
    /// # Errors
    ///
    /// As those two, naming the flag the bad origin came from:
    /// `--connect-src`, `--supabase-url` or `--frame-src`.
    pub fn for_server(
        connect: &[String],
        sign_in: Option<&str>,
        frames: &[String],
        own: Option<&str>,
    ) -> Result<Self, String> {
        csp(connect, &[]).map_err(|e| format!("--connect-src: {e}"))?;
        let mut connect = connect.to_vec();
        if let Some(origin) = sign_in.map(|url| url.trim_end_matches('/')) {
            if !connect.iter().any(|c| c.trim_end_matches('/') == origin) {
                connect.push(origin.to_owned());
                csp(&connect, &[]).map_err(|e| format!("--supabase-url: {e}"))?;
            }
        }
        Self::with_frames(&connect, frames, own).map_err(|e| format!("--frame-src: {e}"))
    }

    /// The Content-Security-Policy this server sends.
    pub fn csp(&self) -> &str {
        self.csp.to_str().unwrap_or_default()
    }

    /// The policy for one load of the page: [`Self::csp`] with
    /// `'nonce-<nonce>'` added to `style-src`, so the page's inline `<style>`
    /// carrying that nonce applies and no other does. `nonce` is base64, so
    /// it cannot add a source or a directive.
    pub fn page_csp(&self, nonce: &str) -> HeaderValue {
        let csp = self
            .csp()
            .split("; ")
            .map(|d| {
                if d.split(' ').next() == Some("style-src") {
                    format!("{d} 'nonce-{nonce}'")
                } else {
                    d.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("; ");
        HeaderValue::from_str(&csp).unwrap_or_else(|_| self.csp.clone())
    }
}

impl Default for Headers {
    fn default() -> Self {
        Self::new(&[]).expect("tauri.conf.json ships a CSP")
    }
}

/// The browser build's policy: the shipped one, desktop-only sources out,
/// `connect-src 'self'` plus `connect`, and `frame-ancestors 'none'`.
fn csp(connect: &[String], frames: &[String]) -> Result<String, String> {
    for origin in connect {
        if !is_origin(origin) {
            return Err(format!(
                "{origin:?} is not an origin (scheme://host[:port], nothing else)"
            ));
        }
    }
    let conf: serde_json::Value =
        serde_json::from_str(TAURI_CONF).map_err(|e| format!("tauri.conf.json: {e}"))?;
    let shipped = conf
        .pointer("/app/security/csp")
        .and_then(serde_json::Value::as_object)
        .ok_or("tauri.conf.json ships no CSP")?;
    let mut directives = Vec::with_capacity(shipped.len() + 1);
    for (name, sources) in shipped {
        let sources = sources
            .as_str()
            .ok_or_else(|| format!("CSP directive {name} is not a string"))?;
        let kept: Vec<&str> = if name == "connect-src" {
            std::iter::once("'self'")
                .chain(connect.iter().map(String::as_str))
                .collect()
        } else if name == "frame-src" {
            frames.iter().map(String::as_str).collect()
        } else if name == "style-src" {
            sources
                .split_whitespace()
                .filter(|s| !STYLE_DROPPED.contains(s))
                .collect()
        } else {
            sources
                .split_whitespace()
                .filter(|s| !DESKTOP_ONLY.contains(s))
                .collect()
        };
        directives.push(format!("{name} {}", kept.join(" ")));
    }
    if !frames.is_empty() && !shipped.contains_key("frame-src") {
        directives.push(format!("frame-src {}", frames.join(" ")));
    }
    if !shipped.contains_key("frame-ancestors") {
        directives.push("frame-ancestors 'none'".into());
    }
    Ok(directives.join("; "))
}

/// Whether two origins are the same, ignoring case and a trailing slash.
fn same_origin(a: &str, b: &str) -> bool {
    /// Lowercased, without a trailing slash or the scheme's default port.
    fn normal(s: &str) -> String {
        let s = s.trim_end_matches('/').to_ascii_lowercase();
        let default = if s.starts_with("https://") {
            ":443"
        } else {
            ":80"
        };
        s.strip_suffix(default).map(str::to_owned).unwrap_or(s)
    }
    normal(a) == normal(b)
}

/// Whether `s` is `http(s)://host[:port]` with nothing after it.
fn is_origin(s: &str) -> bool {
    let Some(rest) = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))
    else {
        return false;
    };
    !rest.is_empty()
        && rest
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'))
}

/// Whether `origin` is https, or plain http on this machine (local tests).
fn is_secure_or_local(origin: &str) -> bool {
    let lower = origin.to_ascii_lowercase();
    lower.starts_with("https://")
        || ["http://localhost", "http://127.0.0.1"]
            .iter()
            .any(|local| {
                lower
                    .strip_prefix(local)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
            })
}

/// Middleware: sets the security headers on every response, the refusals
/// of the sign-in layer included. A response that set its own policy (the
/// page, with its style nonce: [`Headers::page_csp`]) keeps it.
pub async fn add_headers(State(headers): State<Headers>, req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    let out = res.headers_mut();
    if !out.contains_key(header::CONTENT_SECURITY_POLICY) {
        out.insert(header::CONTENT_SECURITY_POLICY, headers.csp.clone());
    }
    out.insert(
        header::STRICT_TRANSPORT_SECURITY,
        HeaderValue::from_static(HSTS),
    );
    out.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_origins_may_join_connect_src() {
        assert!(is_origin("https://abc.supabase.co"));
        assert!(is_origin("http://127.0.0.1:54321"));
        for bad in [
            "abc.supabase.co",
            "https://",
            "https://a.co/path",
            "https://a.co; script-src *",
            "https://a.co *",
        ] {
            assert!(!is_origin(bad), "{bad}");
            assert!(Headers::new(&[bad.to_string()]).is_err(), "{bad}");
        }
    }

    fn connect_src(headers: &Headers) -> String {
        headers
            .csp()
            .split("; ")
            .find(|d| d.starts_with("connect-src"))
            .expect("connect-src")
            .to_owned()
    }

    #[test]
    fn the_sign_in_origin_joins_connect_src_once() {
        let url = "https://abcd.supabase.co/";
        let alone = Headers::with_sign_in(&[], Some(url)).unwrap();
        assert_eq!(
            connect_src(&alone),
            "connect-src 'self' https://abcd.supabase.co"
        );
        let given = Headers::with_sign_in(&["https://abcd.supabase.co".into()], Some(url)).unwrap();
        assert_eq!(connect_src(&given), connect_src(&alone), "not twice");
        let other = Headers::with_sign_in(&["https://o.example".into()], Some(url)).unwrap();
        assert_eq!(
            connect_src(&other),
            "connect-src 'self' https://o.example https://abcd.supabase.co"
        );
        let none = Headers::with_sign_in(&[], None).unwrap();
        assert_eq!(connect_src(&none), "connect-src 'self'");
    }

    #[test]
    fn a_bad_origin_is_blamed_on_the_flag_it_came_from() {
        for url in [
            "https://abcd.supabase.co/.",
            "https://ab\tcd.supabase.co",
            "http://[::1]",
        ] {
            let err = Headers::with_sign_in(&[], Some(url)).unwrap_err();
            assert!(err.starts_with("--supabase-url: "), "{url}: {err}");
        }
        let err = Headers::with_sign_in(
            &["https://a.co/path".into()],
            Some("https://abcd.supabase.co"),
        )
        .unwrap_err();
        assert!(err.starts_with("--connect-src: "), "{err}");
    }
}
