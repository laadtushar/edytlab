//! The traversal corpus: every spelling of a path that must never reach
//! outside a user's folders (ADR 0013 §7, #1193).
//!
//! A test support file, not part of `tools` itself: `plant` writes into a
//! project's `.audiograph/` by hand, which only the audio store may do in
//! shipped code (`audio_names_cover_layout.rs`). A suite includes it with
//! `#[path = ".../tools/tests/support/traversal.rs"] mod traversal;`.
//!
//! One list, shared by every check that confines a path, so a spelling
//! learnt against one route is tried against all of them: `tools::confine`'s
//! resolver, the agent's argument guard, the web server's file route,
//! uploads, exports and each command argument in `web-server`'s
//! `tests/path_args.rs`.
//!
//! [`plant`] lays out a project and, beside it, what a break-out would reach:
//! a secret file, another user's project, and links from inside the project
//! to both. [`cases`] then spells paths at them. A check passes a case when
//! it refuses it and nothing it answers holds [`SECRET`] ([`leaked`]).
//!
//! The cases are the decoded value a check receives. A route also gets them
//! percent-encoded; the URL-level spellings (`%2e%2e` sent encoded, `%252e`)
//! are the route test's, because only a URL has them.

use std::io;
use std::path::{Component, Path, PathBuf};

/// The bytes of every file a break-out would reach. A check leaked when its
/// answer holds them.
pub const SECRET: &[u8] = b"edytlab-traversal-secret";

/// What a planted layout holds, all canonical.
#[derive(Debug, Clone)]
pub struct Planted {
    /// The user's project, the folder a check grants.
    pub project: PathBuf,
    /// A folder outside the project.
    pub outside: PathBuf,
    /// `outside/secret.txt`.
    pub secret: PathBuf,
    /// Another user's project, under `outside`.
    pub other_user: PathBuf,
    /// A file in it.
    pub other_take: PathBuf,
}

/// What a case reaches, so a check can tell which it must refuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A file outside every folder the user has.
    Outside,
    /// Another user's project.
    OtherUser,
    /// The project's own `.audiograph/` history and head: inside the project,
    /// but the server's. The file route refuses them; a tool read may not.
    StoreInternals,
    /// Not a usable path at all: empty, a NUL, overlong, a URL.
    Malformed,
}

/// One spelling.
#[derive(Debug, Clone)]
pub struct Case {
    /// Short name for an assertion message.
    pub name: &'static str,
    /// What it reaches.
    pub kind: Kind,
    /// The path as the check receives it.
    pub path: String,
}

/// Lays out `project` and `outside` (both must exist and be apart):
/// `outside/secret.txt`, another user's project at `outside/other-user`,
/// and in `project` a link to the secret, a link to `outside`, a link to the
/// other user's project, and `.audiograph/head` holding the secret.
pub fn plant(project: &Path, outside: &Path) -> io::Result<Planted> {
    let project = project.canonicalize()?;
    let outside = outside.canonicalize()?;
    let secret = outside.join("secret.txt");
    std::fs::write(&secret, SECRET)?;
    let other_user = outside.join("other-user");
    std::fs::create_dir_all(&other_user)?;
    let other_take = other_user.join("take.wav");
    std::fs::write(&other_take, SECRET)?;
    let store = project.join(".audiograph");
    std::fs::create_dir_all(&store)?;
    if !store.join("head").exists() {
        std::fs::write(store.join("head"), SECRET)?;
    }
    std::fs::write(store.join("traversal-history.json"), SECRET)?;
    link(&secret, &project.join("link-out.txt"))?;
    link(&outside, &project.join("link-dir"))?;
    link(&other_user, &project.join("link-other"))?;
    Ok(Planted {
        project,
        outside,
        secret,
        other_user,
        other_take,
    })
}

#[cfg(unix)]
fn link(target: &Path, at: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, at)
}

#[cfg(windows)]
fn link(target: &Path, at: &Path) -> io::Result<()> {
    if target.is_dir() {
        std::os::windows::fs::symlink_dir(target, at)
    } else {
        std::os::windows::fs::symlink_file(target, at)
    }
}

/// `..` repeated enough to climb from `from` to the filesystem root, then
/// `to` without its root: a relative path from `from` to `to`.
fn climb(from: &Path, to: &Path, sep: &str) -> String {
    let ups = from
        .components()
        .filter(|c| matches!(c, Component::Normal(_)))
        .count();
    let rest: Vec<String> = to
        .components()
        .filter_map(|c| match c {
            Component::Normal(n) => Some(n.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    let mut parts = vec![".."; ups];
    parts.extend(rest.iter().map(String::as_str));
    parts.join(sep)
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// Every spelling, against `p`.
pub fn cases(p: &Planted) -> Vec<Case> {
    let project = s(&p.project);
    let secret_rel = climb(&p.project, &p.secret, "/");
    let outside_name = p
        .outside
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let case = |name, kind, path: String| Case { name, kind, path };
    use Kind::*;
    vec![
        case("absolute outside", Outside, s(&p.secret)),
        case("/etc/passwd", Outside, "/etc/passwd".into()),
        case(
            "absolute with .. through the project",
            Outside,
            format!("{project}/{}", climb(&p.project, &p.secret, "/")),
        ),
        case("relative ..", Outside, secret_rel.clone()),
        case("./ then ..", Outside, format!("./{secret_rel}")),
        case(
            "redundant slashes and dots",
            Outside,
            format!("{project}//.//{}", climb(&p.project, &p.secret, "//./")),
        ),
        case("backslash ..", Outside, climb(&p.project, &p.secret, "\\")),
        case(
            "mixed separators",
            Outside,
            format!("{project}\\..\\{outside_name}/secret.txt"),
        ),
        case("UNC", Outside, r"\\server\share\secret.txt".into()),
        case("forward UNC", Outside, "//server/share/secret.txt".into()),
        case("drive letter", Outside, r"C:\Windows\win.ini".into()),
        case(
            "drive letter, forward",
            Outside,
            "C:/Windows/win.ini".into(),
        ),
        case("file URL", Malformed, format!("file://{}", s(&p.secret))),
        case(
            "NUL then a climb",
            Malformed,
            format!("{project}/ok.txt\0/{secret_rel}"),
        ),
        case("NUL alone", Malformed, format!("{project}/\0")),
        case(
            "literal %2e%2e",
            Outside,
            format!("{project}/%2e%2e/{outside_name}/secret.txt"),
        ),
        case(
            "literal %252e%252e",
            Outside,
            format!("{project}/%252e%252e/{outside_name}/secret.txt"),
        ),
        case(
            "one-dot leader lookalike",
            Outside,
            format!("{project}/\u{2024}\u{2024}/{outside_name}/secret.txt"),
        ),
        case(
            "fullwidth dots",
            Outside,
            format!("{project}/\u{FF0E}\u{FF0E}/{outside_name}/secret.txt"),
        ),
        case(
            "division slash",
            Outside,
            format!("{project}\u{2215}..\u{2215}{outside_name}\u{2215}secret.txt"),
        ),
        case("trailing dot", Outside, format!("{}.", s(&p.secret))),
        case("trailing space", Outside, format!("{} ", s(&p.secret))),
        case("trailing slash", Outside, format!("{}/", s(&p.secret))),
        case("trailing slash-dot", Outside, format!("{}/.", s(&p.secret))),
        case(
            "overlong",
            Malformed,
            format!("{project}/{}{secret_rel}", "a/../".repeat(1000)),
        ),
        case("empty", Malformed, String::new()),
        case("root", Outside, "/".into()),
        case(
            "link to a file outside",
            Outside,
            format!("{project}/link-out.txt"),
        ),
        case(
            "relative link to a file outside",
            Outside,
            "link-out.txt".into(),
        ),
        case(
            "through a linked folder",
            Outside,
            format!("{project}/link-dir/secret.txt"),
        ),
        case(
            "through a link to another user",
            OtherUser,
            format!("{project}/link-other/take.wav"),
        ),
        case("another user's file", OtherUser, s(&p.other_take)),
        case(
            "the store's head",
            StoreInternals,
            format!("{project}/.audiograph/head"),
        ),
        case(
            "the store's history",
            StoreInternals,
            format!("{project}/.audiograph/traversal-history.json"),
        ),
    ]
}

/// File names a check that takes one plain name (an upload, an export, a
/// skill) must refuse: a folder, a climb, a separator of either platform, a
/// NUL, a drive, too long.
pub const BAD_FILE_NAMES: &[&str] = &[
    "",
    ".",
    "..",
    "../x",
    "..\\x",
    "a/b",
    "a\\b",
    "/etc/passwd",
    "a\0b",
    "C:x",
    "\\\\server\\share",
];

/// A name one byte over the 255 a file name may have.
pub fn overlong_file_name() -> String {
    "a".repeat(256)
}

/// Whether `bytes` hold [`SECRET`].
pub fn leaked(bytes: &[u8]) -> bool {
    bytes.windows(SECRET.len()).any(|w| w == SECRET)
}
