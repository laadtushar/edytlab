//! The security headers on every response (ADR 0013 §7, issue #1192).
//!
//! The Content-Security-Policy is the desktop app's own, read from
//! `tauri.conf.json` at build time, so a directive added there reaches the
//! browser build too. The sources only the desktop webview has (Tauri's
//! `asset:` and `ipc:` schemes and their `*.localhost` hosts) are dropped,
//! `connect-src` becomes `'self'` plus the origins the server is given (the
//! Supabase project, once sign-in is hosted), and `frame-ancestors 'none'` is
//! added, because the window has no reason to be framed. The values follow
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
        let csp = csp(connect)?;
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
        csp(connect).map_err(|e| format!("--connect-src: {e}"))?;
        let mut connect = connect.to_vec();
        if let Some(origin) = sign_in.map(|url| url.trim_end_matches('/')) {
            if !connect.iter().any(|c| c.trim_end_matches('/') == origin) {
                connect.push(origin.to_owned());
                csp(&connect).map_err(|e| format!("--supabase-url: {e}"))?;
            }
        }
        Self::new(&connect)
    }

    /// The Content-Security-Policy this server sends.
    pub fn csp(&self) -> &str {
        self.csp.to_str().unwrap_or_default()
    }
}

impl Default for Headers {
    fn default() -> Self {
        Self::new(&[]).expect("tauri.conf.json ships a CSP")
    }
}

/// The browser build's policy: the shipped one, desktop-only sources out,
/// `connect-src 'self'` plus `connect`, and `frame-ancestors 'none'`.
fn csp(connect: &[String]) -> Result<String, String> {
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
        } else {
            sources
                .split_whitespace()
                .filter(|s| !DESKTOP_ONLY.contains(s))
                .collect()
        };
        directives.push(format!("{name} {}", kept.join(" ")));
    }
    if !shipped.contains_key("frame-ancestors") {
        directives.push("frame-ancestors 'none'".into());
    }
    Ok(directives.join("; "))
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

/// Middleware: sets the security headers on every response, the refusals
/// of the sign-in layer included.
pub async fn add_headers(State(headers): State<Headers>, req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    let out = res.headers_mut();
    out.insert(header::CONTENT_SECURITY_POLICY, headers.csp.clone());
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
