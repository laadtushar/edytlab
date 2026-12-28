//! The loopback media server: the mix player streams rendered audio from
//! `http://127.0.0.1:<port>` instead of fetching the whole file into the
//! webview (#1220).
//!
//! Why a server at all: WebKitGTK cannot play media from a custom URI
//! scheme, so on Linux an `asset:` URL fails with `MEDIA_ERR_SRC_NOT_SUPPORTED`
//! even when the scheme answers `Range` (tauri-apps/tauri#3725, WebKit bug
//! 146351; reproduced on WebKitGTK 2.52.6). The mix player therefore read the
//! file through WaveSurfer, which fetched it into a blob and decoded it as
//! well: a 60-minute stereo mix added about 4.4 GB at the peak and ten seconds
//! before the first sound. A media element pointed at a plain HTTP URL
//! streams it with byte ranges instead, about 30 MB whatever the length, on
//! WebKitGTK, WKWebView and WebView2 alike.
//!
//! What it serves, and to whom:
//!
//! - It binds `127.0.0.1` on a port the OS picks, with
//!   [`ai::oauth::loopback::listen_on`] (no `SO_REUSEADDR`, and
//!   `SO_EXCLUSIVEADDRUSE` on Windows), the same as the ChatGPT sign-in
//!   listener. It starts on the first [`media_server_url`] call, not at launch.
//! - Every URL starts with a token of 244 random bits made at start, so a
//!   page or a local process that does not have it gets a 404.
//! - It serves a file only when the app's read scope (`host::read_scope`)
//!   allows it: the projects, track sources and compare renders the app
//!   granted, and nothing more. The path is canonicalised first and must be
//!   a regular file. Since #1370 it is the window's only way to read a file.
//! - The `Host` header must name `127.0.0.1:<port>`, which turns away a page
//!   that rebinds its own name to the loopback address.
//! - `GET` and `HEAD` only, one byte range at most (several are answered
//!   with the whole file, as RFC 9110 allows), no body, the head capped at
//!   8 KiB and 10 seconds, at most 16 connections at once, `Connection: close`.
//! - CORS only for the app's own page (#1370): a request whose `Origin` is
//!   one of [`APP_ORIGINS`] gets that origin back in
//!   `Access-Control-Allow-Origin`, so the spectrogram lane can `fetch` the
//!   file to decode it. Any other origin gets no CORS header, so no other
//!   page can read the bytes with `fetch`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tauri::{AppHandle, Runtime};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OnceCell, Semaphore};

use super::*;

/// How long a connection has to send its request head.
const HEAD_TIMEOUT: Duration = Duration::from_secs(10);
/// Connections handled at once; a media element opens one or two.
const MAX_CONNECTIONS: usize = 16;
/// How much of the file is read and written at a time.
const CHUNK: usize = 64 * 1024;
/// The most one ranged reply carries, as Tauri's asset protocol does
/// (1000 KiB there). A reply may cover less than the range asked for (RFC
/// 9110 §14.4: `Content-Range` says what it holds), and every webview asks
/// again from where it ended. Sent whole, the rest of the file was read
/// ahead by WebKitGTK's GStreamer into about 100 MB of buffer; in 1 MiB
/// replies it holds about 26 MB, whatever the mix's length.
const MAX_RANGE: u64 = 1024 * 1024;

/// The origins the app's own page loads from: `tauri://localhost` on macOS
/// and Linux, `http(s)://tauri.localhost` on Windows, and the dev server in a
/// debug build (`build.devUrl` in `tauri.conf.json`).
const APP_ORIGINS: &[&str] = &[
    "tauri://localhost",
    "http://tauri.localhost",
    "https://tauri.localhost",
    #[cfg(debug_assertions)]
    "http://localhost:1420",
];

/// Which files may be served: the read scope's answer for a canonical path.
pub type Allowed = Arc<dyn Fn(&Path) -> bool + Send + Sync>;

/// A running media server. Dropping it does not stop the listener; it lives
/// as long as the app.
pub struct MediaServer {
    base: String,
}

impl MediaServer {
    /// Binds, then serves on the async runtime until the app exits.
    pub async fn bind(allowed: Allowed) -> std::io::Result<Self> {
        let listener = ai::oauth::loopback::listen_on(0)?;
        let port = listener.local_addr()?.port();
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let base = format!("http://127.0.0.1:{port}/{token}");
        let ctx = Arc::new(Ctx {
            host: format!("127.0.0.1:{port}"),
            prefix: format!("/{token}/file?p="),
            allowed,
        });
        // Through the runtime handle, not the free function of the same
        // name: main_thread_commands.rs matches calls by name, and the
        // desktop has a free function of that name that takes a lock.
        tauri::async_runtime::handle().spawn(serve_media(listener, ctx));
        Ok(Self { base })
    }

    /// `http://127.0.0.1:<port>/<token>`; a file's URL is this plus
    /// `/file?p=` and its percent-encoded path.
    pub fn base(&self) -> &str {
        &self.base
    }
}

struct Ctx {
    host: String,
    prefix: String,
    allowed: Allowed,
}

async fn serve_media(listener: TcpListener, ctx: Arc<Ctx>) {
    let permits = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    loop {
        let Ok((stream, _peer)) = listener.accept().await else {
            // A persistent error (out of file descriptors) would otherwise
            // spin this loop at full CPU until one closes.
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        let Ok(permit) = Arc::clone(&permits).acquire_owned().await else {
            return;
        };
        let ctx = Arc::clone(&ctx);
        tauri::async_runtime::handle().spawn(async move {
            answer_request(stream, &ctx).await;
            drop(permit);
        });
    }
}

/// What a well-formed request asks for.
#[derive(Debug, PartialEq, Eq)]
struct Request {
    head_only: bool,
    path: PathBuf,
    range: Option<String>,
    /// The `Origin` header, when it names the app's own page.
    app_origin: Option<String>,
}

async fn answer_request(mut stream: TcpStream, ctx: &Ctx) {
    use ai::oauth::loopback::{read_head, HeadError};
    let head = match tokio::time::timeout(HEAD_TIMEOUT, read_head(&mut stream)).await {
        Ok(Ok(head)) => head,
        Ok(Err(HeadError::TooLarge)) => {
            return send_status(&mut stream, 431, "Request Header Fields Too Large").await
        }
        Ok(Err(HeadError::Closed)) | Err(_) => return,
    };
    let request = match parse_request(&head, &ctx.host, &ctx.prefix) {
        Ok(r) => r,
        Err(code) => return send_status(&mut stream, code, reason(code)).await,
    };
    let Some(path) = servable(&request.path, &ctx.allowed) else {
        return send_status(&mut stream, 404, "Not Found").await;
    };
    let _ = send_file(&mut stream, &path, &request).await;
}

/// Parses a request head strictly. Anything but a `GET` or `HEAD` of a
/// token URL, with exactly one `Host` naming this listener and no body, is
/// an error status.
fn parse_request(head: &[u8], host: &str, prefix: &str) -> Result<Request, u16> {
    let text = std::str::from_utf8(head).map_err(|_| 400u16)?;
    let text = text.strip_suffix("\r\n\r\n").ok_or(400u16)?;
    let mut lines = text.split("\r\n");
    let mut parts = lines.next().ok_or(400u16)?.split(' ');
    let (method, target, version) = (
        parts.next().ok_or(400u16)?,
        parts.next().ok_or(400u16)?,
        parts.next().ok_or(400u16)?,
    );
    if parts.next().is_some() || !version.starts_with("HTTP/1.") {
        return Err(400);
    }
    let head_only = match method {
        "GET" => false,
        "HEAD" => true,
        _ => return Err(405),
    };
    let mut hosts = 0;
    let mut range = None;
    let mut app_origin = None;
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(400u16)?;
        if name.is_empty()
            || name.contains(' ')
            || value.bytes().any(|b| b.is_ascii_control() && b != b'\t')
        {
            return Err(400);
        }
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "host" => {
                hosts += 1;
                if value != host {
                    return Err(400);
                }
            }
            "range" => range = Some(value.to_owned()),
            "origin" if APP_ORIGINS.contains(&value) => app_origin = Some(value.to_owned()),
            "content-length" if value != "0" => return Err(400),
            "transfer-encoding" => return Err(400),
            _ => {}
        }
    }
    if hosts != 1 {
        return Err(400);
    }
    let encoded = target.strip_prefix(prefix).ok_or(404u16)?;
    if encoded.contains(['&', '#']) {
        return Err(404);
    }
    let path = percent_encoding::percent_decode_str(encoded)
        .decode_utf8()
        .map_err(|_| 404u16)?;
    Ok(Request {
        head_only,
        path: PathBuf::from(path.as_ref()),
        range,
        app_origin,
    })
}

/// The canonical path of a regular file the scope allows, or `None`.
fn servable(path: &Path, allowed: &Allowed) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let canonical = std::fs::canonicalize(path).ok()?;
    let meta = std::fs::metadata(&canonical).ok()?;
    (meta.is_file() && allowed(&canonical)).then_some(canonical)
}

/// One `bytes=` range against a file of `size` bytes, cut to at most
/// `max_len` bytes from its start: `Ok(None)` for the whole file (no range,
/// or several), `Err(())` when it cannot be satisfied.
fn byte_range(header: Option<&str>, size: u64, max_len: u64) -> Result<Option<(u64, u64)>, ()> {
    let Some(spec) = header.and_then(|h| h.strip_prefix("bytes=")) else {
        return Ok(None);
    };
    if spec.contains(',') {
        return Ok(None);
    }
    let (first, last) = spec.split_once('-').ok_or(())?;
    let (first, last) = (first.trim(), last.trim());
    let (start, end) = if first.is_empty() {
        let n: u64 = last.parse().map_err(|_| ())?;
        if n == 0 {
            return Err(());
        }
        (size.saturating_sub(n), size.checked_sub(1).ok_or(())?)
    } else {
        let start: u64 = first.parse().map_err(|_| ())?;
        let end = if last.is_empty() {
            size.checked_sub(1).ok_or(())?
        } else {
            last.parse::<u64>()
                .map_err(|_| ())?
                .min(size.saturating_sub(1))
        };
        (start, end)
    };
    if start >= size || start > end {
        return Err(());
    }
    Ok(Some((
        start,
        end.min(start.saturating_add(max_len.max(1) - 1)),
    )))
}

fn content_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("wav") => "audio/wav",
        Some("flac") => "audio/flac",
        Some("mp3") => "audio/mpeg",
        Some("ogg" | "opus") => "audio/ogg",
        Some("aif" | "aiff") => "audio/aiff",
        Some("m4a") => "audio/mp4",
        _ => "application/octet-stream",
    }
}

async fn send_file(stream: &mut TcpStream, path: &Path, request: &Request) -> std::io::Result<()> {
    let mut file = tokio::fs::File::open(path).await?;
    let size = file.metadata().await?.len();
    let (code, start, end) = match byte_range(request.range.as_deref(), size, MAX_RANGE) {
        Ok(Some((start, end))) => (206, start, end),
        Ok(None) => (200, 0, size.saturating_sub(1)),
        Err(()) => {
            let head = format!(
                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{size}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            return stream.write_all(head.as_bytes()).await;
        }
    };
    let length = if size == 0 { 0 } else { end - start + 1 };
    let mut head = format!(
        "HTTP/1.1 {code} {}\r\nContent-Type: {}\r\nContent-Length: {length}\r\nAccept-Ranges: bytes\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n",
        reason(code),
        content_type(path),
    );
    if code == 206 {
        head.push_str(&format!("Content-Range: bytes {start}-{end}/{size}\r\n"));
    }
    if let Some(origin) = &request.app_origin {
        head.push_str(&format!(
            "Access-Control-Allow-Origin: {origin}\r\nVary: Origin\r\n"
        ));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await?;
    if request.head_only || length == 0 {
        return stream.flush().await;
    }
    file.seek(std::io::SeekFrom::Start(start)).await?;
    let mut left = length;
    let mut buf = vec![0u8; CHUNK];
    while left > 0 {
        let want = usize::try_from(left.min(CHUNK as u64)).unwrap_or(CHUNK);
        let n = file.read(&mut buf[..want]).await?;
        if n == 0 {
            break;
        }
        stream.write_all(&buf[..n]).await?;
        left -= n as u64;
    }
    stream.flush().await
}

fn reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        206 => "Partial Content",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        416 => "Range Not Satisfiable",
        431 => "Request Header Fields Too Large",
        _ => "Error",
    }
}

async fn send_status(stream: &mut TcpStream, code: u16, text: &str) {
    let head = format!("HTTP/1.1 {code} {text}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    let _ = stream.write_all(head.as_bytes()).await;
}

static SERVER: OnceCell<MediaServer> = OnceCell::const_new();

/// The base URL of the loopback media server, started on the first call.
/// The mix player plays `<base>/file?p=<percent-encoded path>` (#1220).
#[tauri::command]
pub async fn media_server_url<R: Runtime>(app: AppHandle<R>) -> CmdResult<String> {
    let server = SERVER
        .get_or_try_init(|| async {
            let scope = crate::host::read_scope(&app);
            let allowed: Allowed = Arc::new(move |p: &Path| scope.is_allowed(p));
            MediaServer::bind(allowed).await
        })
        .await
        .map_err(CommandError::Io)?;
    Ok(server.base().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::SocketAddr;

    /// The listener's address, from a base URL.
    fn local_addr_of(base: &str) -> SocketAddr {
        let rest = base.strip_prefix("http://").expect("http base");
        rest.split('/').next().unwrap().parse().expect("addr")
    }

    fn ctx_host() -> (&'static str, &'static str) {
        ("127.0.0.1:5000", "/tok/file?p=")
    }

    fn req(lines: &str) -> Vec<u8> {
        format!("{lines}\r\n\r\n").into_bytes()
    }

    #[test]
    fn a_get_of_a_token_url_names_its_path_and_range() {
        let (host, prefix) = ctx_host();
        let r = parse_request(
            &req("GET /tok/file?p=%2Ftmp%2Fa%20b.wav HTTP/1.1\r\nHost: 127.0.0.1:5000\r\nRange: bytes=10-"),
            host,
            prefix,
        )
        .unwrap();
        assert_eq!(r.path, PathBuf::from("/tmp/a b.wav"));
        assert_eq!(r.range.as_deref(), Some("bytes=10-"));
        assert!(!r.head_only);
    }

    #[test]
    fn only_the_app_page_origin_is_kept() {
        let (host, prefix) = ctx_host();
        let origin = |line: &str| {
            parse_request(
                &req(&format!(
                    "GET /tok/file?p=%2Fa.wav HTTP/1.1\r\nHost: 127.0.0.1:5000{line}"
                )),
                host,
                prefix,
            )
            .unwrap()
            .app_origin
        };
        assert_eq!(
            origin("\r\nOrigin: tauri://localhost").as_deref(),
            Some("tauri://localhost")
        );
        assert_eq!(
            origin("\r\nOrigin: http://tauri.localhost").as_deref(),
            Some("http://tauri.localhost")
        );
        for other in [
            "\r\nOrigin: https://evil.example",
            "\r\nOrigin: null",
            "\r\nOrigin: tauri://localhost.evil.example",
            "\r\nOrigin: http://tauri.localhost:8080",
            "",
        ] {
            assert_eq!(origin(other), None, "{other:?}");
        }
    }

    #[test]
    fn a_wrong_host_token_or_method_is_refused() {
        let (host, prefix) = ctx_host();
        let p = |s: &str| parse_request(&req(s), host, prefix).unwrap_err();
        // A page that rebinds its own name to 127.0.0.1 sends its own name.
        assert_eq!(
            p("GET /tok/file?p=%2Fa.wav HTTP/1.1\r\nHost: evil.example:5000"),
            400
        );
        assert_eq!(p("GET /tok/file?p=%2Fa.wav HTTP/1.1"), 400, "no Host");
        assert_eq!(
            p("GET /tok/file?p=%2Fa.wav HTTP/1.1\r\nHost: 127.0.0.1:5000\r\nHost: 127.0.0.1:5000"),
            400,
            "two Hosts"
        );
        assert_eq!(
            p("GET /other/file?p=%2Fa.wav HTTP/1.1\r\nHost: 127.0.0.1:5000"),
            404,
            "wrong token"
        );
        assert_eq!(
            p("POST /tok/file?p=%2Fa.wav HTTP/1.1\r\nHost: 127.0.0.1:5000"),
            405
        );
        assert_eq!(
            p("GET /tok/file?p=%2Fa.wav HTTP/1.1\r\nHost: 127.0.0.1:5000\r\nContent-Length: 4"),
            400,
            "a body"
        );
    }

    #[test]
    fn ranges_follow_rfc_9110() {
        assert_eq!(byte_range(None, 100, 1000), Ok(None));
        assert_eq!(byte_range(Some("bytes=0-9"), 100, 1000), Ok(Some((0, 9))));
        assert_eq!(byte_range(Some("bytes=90-"), 100, 1000), Ok(Some((90, 99))));
        assert_eq!(byte_range(Some("bytes=-10"), 100, 1000), Ok(Some((90, 99))));
        assert_eq!(
            byte_range(Some("bytes=50-500"), 100, 1000),
            Ok(Some((50, 99)))
        );
        assert_eq!(
            byte_range(Some("bytes=0-1,5-6"), 100, 1000),
            Ok(None),
            "several: the whole file"
        );
        assert_eq!(byte_range(Some("bytes=100-"), 100, 1000), Err(()));
        assert_eq!(byte_range(Some("bytes=9-3"), 100, 1000), Err(()));
        assert_eq!(byte_range(Some("bytes=-0"), 100, 1000), Err(()));
        // A reply carries at most `max_len` bytes from the range's start.
        assert_eq!(byte_range(Some("bytes=10-"), 100, 25), Ok(Some((10, 34))));
        assert_eq!(byte_range(Some("bytes=-50"), 100, 25), Ok(Some((50, 74))));
    }

    #[test]
    fn only_a_regular_file_the_scope_allows_is_served() {
        let dir = tempfile::tempdir().unwrap();
        let inside = dir.path().join("in.wav");
        std::fs::write(&inside, b"x").unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let allowed: Allowed = Arc::new(move |p: &Path| p.starts_with(&root));
        assert!(servable(&inside, &allowed).is_some());
        assert!(servable(dir.path(), &allowed).is_none(), "a folder");
        assert!(
            servable(Path::new("in.wav"), &allowed).is_none(),
            "relative"
        );
        let other = tempfile::NamedTempFile::new().unwrap();
        assert!(
            servable(other.path(), &allowed).is_none(),
            "outside the scope"
        );
        // `..` cannot climb out: the path is canonicalised before the scope
        // is asked.
        let climb = dir
            .path()
            .join("sub")
            .join("..")
            .join("..")
            .join(other.path().file_name().unwrap());
        assert!(servable(&climb, &allowed).is_none());
    }

    async fn roundtrip(addr: SocketAddr, head: String) -> String {
        let mut s = TcpStream::connect(addr).await.unwrap();
        s.write_all(head.as_bytes()).await.unwrap();
        let mut out = Vec::new();
        s.read_to_end(&mut out).await.unwrap();
        String::from_utf8_lossy(&out).into_owned()
    }

    #[tokio::test]
    async fn the_server_streams_a_range_and_refuses_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mix.wav");
        std::fs::File::create(&file)
            .unwrap()
            .write_all(b"0123456789")
            .unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let server = MediaServer::bind(Arc::new(move |p: &Path| p.starts_with(&root)))
            .await
            .unwrap();
        let addr = local_addr_of(server.base());
        assert!(addr.ip().is_loopback());
        let path_q = percent_encoding::utf8_percent_encode(
            file.to_str().unwrap(),
            percent_encoding::NON_ALPHANUMERIC,
        )
        .to_string();
        let token_path = format!(
            "{}/file?p={path_q}",
            server
                .base()
                .strip_prefix(&format!("http://{addr}"))
                .unwrap()
        );

        let got = roundtrip(
            addr,
            format!("GET {token_path} HTTP/1.1\r\nHost: {addr}\r\nRange: bytes=2-5\r\n\r\n"),
        )
        .await;
        assert!(got.starts_with("HTTP/1.1 206 "), "{got}");
        assert!(got.contains("Content-Range: bytes 2-5/10"), "{got}");
        assert!(got.contains("Content-Type: audio/wav"), "{got}");
        assert!(
            !got.to_ascii_lowercase().contains("access-control"),
            "no CORS: {got}"
        );
        assert!(got.ends_with("\r\n\r\n2345"), "{got}");

        // The app's own page may read the whole file, to decode a lane
        // (#1370); any other page gets the bytes it cannot read.
        let got = roundtrip(
            addr,
            format!(
                "GET {token_path} HTTP/1.1\r\nHost: {addr}\r\nOrigin: tauri://localhost\r\n\r\n"
            ),
        )
        .await;
        assert!(got.starts_with("HTTP/1.1 200 "), "{got}");
        assert!(
            got.contains("Access-Control-Allow-Origin: tauri://localhost\r\n"),
            "{got}"
        );
        assert!(got.contains("Vary: Origin\r\n"), "{got}");
        assert!(got.ends_with("\r\n\r\n0123456789"), "{got}");
        let got = roundtrip(
            addr,
            format!(
                "GET {token_path} HTTP/1.1\r\nHost: {addr}\r\nOrigin: https://evil.example\r\n\r\n"
            ),
        )
        .await;
        assert!(got.starts_with("HTTP/1.1 200 "), "{got}");
        assert!(
            !got.to_ascii_lowercase().contains("access-control"),
            "no CORS for another page: {got}"
        );

        let got = roundtrip(
            addr,
            format!("HEAD {token_path} HTTP/1.1\r\nHost: {addr}\r\n\r\n"),
        )
        .await;
        assert!(
            got.starts_with("HTTP/1.1 200 ")
                && got.contains("Content-Length: 10")
                && got.ends_with("\r\n\r\n"),
            "{got}"
        );

        let got = roundtrip(
            addr,
            format!("GET {token_path} HTTP/1.1\r\nHost: {addr}\r\nRange: bytes=20-\r\n\r\n"),
        )
        .await;
        assert!(
            got.starts_with("HTTP/1.1 416 ") && got.contains("bytes */10"),
            "{got}"
        );

        let outside = tempfile::NamedTempFile::new().unwrap();
        let q = percent_encoding::utf8_percent_encode(
            outside.path().to_str().unwrap(),
            percent_encoding::NON_ALPHANUMERIC,
        );
        let got = roundtrip(
            addr,
            format!(
                "GET {}/file?p={q} HTTP/1.1\r\nHost: {addr}\r\n\r\n",
                token_path.split("/file").next().unwrap()
            ),
        )
        .await;
        assert!(got.starts_with("HTTP/1.1 404 "), "outside the scope: {got}");

        let got = roundtrip(
            addr,
            format!(
                "GET {token_path} HTTP/1.1\r\nHost: localhost:{}\r\n\r\n",
                addr.port()
            ),
        )
        .await;
        assert!(got.starts_with("HTTP/1.1 400 "), "wrong Host: {got}");
    }
}
