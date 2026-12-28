//! No path a user sends reaches outside their folders (ADR 0013 §7 point 3,
//! §9 row 5's guard; #1193).
//!
//! Two scans, and the traversal corpus (`tools/tests/support/traversal.rs`) run against
//! what they find.
//!
//! **Commands.** Every command whose body has moved into
//! `app_core::registry` is read from `registry.rs`, where `blocking!(name =
//! family(arg: Type, ..))` declares its arguments. An argument counts as a
//! path when its type names `PathBuf`, `Path`, `OsString` or `OsStr`, or its
//! name is one of [`PATH_NAMES`] or ends in one of [`PATH_SUFFIXES`]; the
//! fields of a struct or enum it takes are read the same way, as deep as they
//! go, by finding the type's definition in the workspace's sources. Each such
//! argument must be in [`PATH_ARGS`], whose entries run the corpus through
//! the registry and must refuse every case, or its command must be off on the
//! web (`policy::OFF`). The scan covers moved commands whether or not the web
//! serves them yet, so a path argument is caught the moment its body moves,
//! before anyone can add it to `COMMANDS`.
//!
//! An argument named `name` that becomes a file name (a skill, an agent
//! profile, a memory) cannot be told from a label by its name, so those are
//! listed by hand in [`FILE_NAME_ARGS`] and run against the bad names and the
//! corpus; [`NAME_TO_FILE_COMMANDS`] fails when one of them moves without
//! joining it.
//!
//! **Routes.** Every route in `routes::ROUTES` whose path has a `{param}`, or
//! whose handler reads a query, a body, the headers or the request, must be in
//! [`ROUTE_INPUTS`], saying whether it takes a file path, one file name, or
//! no path at all (and why). The path and name routes then get the corpus,
//! percent-encoded and with the URL-only spellings (`%2e%2e`, `%252e`).
//!
//! What this does not see: a path taken from inside a JSON `Value` argument
//! (no type to read), or built by a body from an argument that is neither
//! path-typed nor path-named. Those are why `PATH_ARGS` entries are run, not
//! only listed.
//!
//! Adding to `PATH_ARGS`, `FILE_NAME_ARGS` or `ROUTE_INPUTS`, or changing
//! the rule, needs the owner's approval (CLAUDE.md: guard lists).
#![cfg(unix)]

mod support;
#[allow(dead_code)]
#[path = "../../tools/tests/support/traversal.rs"]
mod traversal;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use app_core::host::Host;
use app_core::registry::{self, Body as CmdBody, CallError};
use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;
use traversal::Planted;
use web_server::policy::OFF;
use web_server::routes::ROUTES;
use web_server::{router, AppState};

// ---------------------------------------------------------------- tables

/// Whether a path argument is read from or written to.
#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
enum Access {
    Read,
    Write,
}

/// A command argument that takes a path, and how to call the command with a
/// given path in it (the other arguments filled in).
#[allow(dead_code)]
struct PathArg {
    command: &'static str,
    /// The argument, or `arg.field` for a field of a struct argument.
    arg: &'static str,
    access: Access,
    args: fn(&str) -> Value,
    /// Whether a 2xx answer shows the path was used (a file loaded, read or
    /// written), which a refusal never does.
    used: fn(&Value) -> bool,
}

/// Every moved command argument that takes a path. Each runs the corpus
/// through `POST /api/cmd/{name}`, as a browser sends it, so the web's own
/// checks before the registry are what is tested.
const PATH_ARGS: &[PathArg] = &[
    // Only a file already uploaded into the open project (#1218).
    PathArg {
        command: "batch_load",
        arg: "paths",
        access: Access::Read,
        args: |p| json!({ "paths": [p] }),
        used: |v| v["tracks_loaded"].as_u64().unwrap_or(0) > 0,
    },
    // Only `exports/<file name>`, which becomes the open project's exports
    // folder (`policy::export_only`); no corpus spelling has that form.
    PathArg {
        command: "render_range",
        arg: "out_path",
        access: Access::Write,
        args: |p| json!({ "nodeId": "0".repeat(64), "startSec": 0.0, "endSec": 1.0, "outPath": p }),
        used: |_| true,
    },
];

/// An argument that the body turns into a file name: a skill's or an agent
/// profile's `name`, or memory's `scope`.
struct FileNameArg {
    command: &'static str,
    arg: &'static str,
    args: fn(&str) -> Value,
}

fn skill(n: &str) -> Value {
    json!({ "name": n, "description": "traversal", "trigger": "always", "body": "x" })
}

fn profile(n: &str) -> Value {
    json!({ "name": n, "description": "traversal", "model": null, "tools": null, "body": "x" })
}

const FILE_NAME_ARGS: &[FileNameArg] = &[
    FileNameArg {
        command: "upsert_skill",
        arg: "name",
        args: |n| json!({ "name": n, "content": skill(n) }),
    },
    FileNameArg {
        command: "read_skill",
        arg: "name",
        args: |n| json!({ "name": n }),
    },
    FileNameArg {
        command: "delete_skill",
        arg: "name",
        args: |n| json!({ "name": n }),
    },
    FileNameArg {
        command: "upsert_agent_profile",
        arg: "name",
        args: |n| json!({ "name": n, "content": profile(n) }),
    },
    FileNameArg {
        command: "read_agent_profile",
        arg: "name",
        args: |n| json!({ "name": n }),
    },
    FileNameArg {
        command: "set_active_agent_profile",
        arg: "name",
        args: |n| json!({ "name": n }),
    },
    FileNameArg {
        command: "delete_agent_profile",
        arg: "name",
        args: |n| json!({ "name": n }),
    },
    FileNameArg {
        command: "write_memory",
        arg: "scope",
        args: |n| json!({ "scope": n, "contents": "x" }),
    },
    FileNameArg {
        command: "read_memory",
        arg: "scope",
        args: |n| json!({ "scope": n }),
    },
];

/// The commands ADR 0013 §7 names as building a file name from `name`; each
/// that has moved must be in [`FILE_NAME_ARGS`].
const NAME_TO_FILE_COMMANDS: &[&str] = &[
    "read_skill",
    "upsert_skill",
    "delete_skill",
    "read_agent_profile",
    "upsert_agent_profile",
    "delete_agent_profile",
    "read_memory",
    "write_memory",
];

/// What a route's input is.
enum Input {
    /// A file path in this query parameter.
    FilePath { query: &'static str },
    /// One file name in the `{name}` segment.
    FileName,
    /// A path under a folder the server serves, in a `{*wildcard}` segment.
    /// A name that does not exist there may be answered with the app's page,
    /// so this is judged by what the answer holds, never by its status.
    ServedFile,
    /// No path, and why.
    NotAPath(&'static str),
}

const ROUTE_INPUTS: &[(&str, &str, Input)] = &[
    (
        "POST",
        "/api/cmd/{name}",
        Input::NotAPath(
            "a command name looked up in the registry; its JSON arguments are the command scan's",
        ),
    ),
    ("GET", "/api/file", Input::FilePath { query: "p" }),
    ("PUT", "/api/uploads/{name}", Input::FileName),
    ("GET", "/api/exports/{name}", Input::FileName),
    (
        "GET",
        "/api/archive",
        Input::NotAPath("the open project as a ZIP; takes no argument (#1389)"),
    ),
    ("GET", "/assets/{*file}", Input::ServedFile),
    (
        "GET",
        "/",
        Input::NotAPath("the app's page; reads only the request's headers"),
    ),
    (
        "POST",
        "/auth/session",
        Input::NotAPath("a Supabase access token, verified, never used as a path"),
    ),
    (
        "POST",
        "/api/sign-out",
        Input::NotAPath("the session cookie only"),
    ),
    (
        "GET",
        "/api/events",
        Input::NotAPath("reads only the Last-Event-ID header, a number"),
    ),
    (
        "POST",
        "/api/account/delete",
        Input::NotAPath("deletes the signed-in user's own data; takes no path"),
    ),
];

/// Argument and field names that mean a path.
const PATH_NAMES: &[&str] = &["path", "paths", "dir", "folder", "file", "dest", "source"];
const PATH_SUFFIXES: &[&str] = &["_path", "_paths", "_dir", "_file", "_folder"];
const PATH_TYPES: &[&str] = &["PathBuf", "Path", "OsString", "OsStr"];

/// Type names the scan does not need to look inside.
const LEAF_TYPES: &[&str] = &[
    "String", "Option", "Vec", "Box", "Arc", "HashMap", "BTreeMap", "HashSet", "BTreeSet", "Value",
    "Self",
];

// ---------------------------------------------------------------- source scan

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("the workspace root")
        .to_path_buf()
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .replace("\r\n", "\n")
}

/// `text` without comments and `#[..]` attributes, and with the inside of
/// every string and char literal blanked, so a `//`, a bracket or a quote in
/// a literal (`#[error("such as https://x")]`) cannot be read as code.
fn strip(text: &str) -> String {
    let b: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let next = b.get(i + 1).copied();
        if c == '/' && next == Some('/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && next == Some('*') {
            let mut depth = 0;
            while i < b.len() {
                if b[i] == '/' && b.get(i + 1) == Some(&'*') {
                    depth += 1;
                    i += 2;
                } else if b[i] == '*' && b.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            out.push(' ');
        } else if c == 'r'
            && matches!(next, Some('"') | Some('#'))
            && !b[..i]
                .last()
                .is_some_and(|p| p.is_alphanumeric() || *p == '_')
            && {
                let mut k = i + 1;
                while b.get(k) == Some(&'#') {
                    k += 1;
                }
                b.get(k) == Some(&'"')
            }
        {
            // A raw string: r"..", r#".."#.
            let mut k = i + 1;
            let mut hashes = 0;
            while b[k] == '#' {
                hashes += 1;
                k += 1;
            }
            k += 1;
            loop {
                if k >= b.len() {
                    break;
                }
                if b[k] == '"' && (0..hashes).all(|h| b.get(k + 1 + h) == Some(&'#')) {
                    k += 1 + hashes;
                    break;
                }
                k += 1;
            }
            out.push_str("\"\"");
            i = k;
        } else if c == '"' {
            i += 1;
            while i < b.len() && b[i] != '"' {
                if b[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            i += 1;
            out.push_str("\"\"");
        } else if c == '\'' {
            // A char literal ('x', '\n', '\u{..}'), not a lifetime ('a).
            let close = if next == Some('\\') {
                (i + 2..b.len().min(i + 12)).find(|&k| b[k] == '\'')
            } else if b.get(i + 2) == Some(&'\'') {
                Some(i + 2)
            } else {
                None
            };
            match close {
                Some(k) => {
                    out.push_str("' '");
                    i = k + 1;
                }
                None => {
                    out.push(c);
                    i += 1;
                }
            }
        } else {
            out.push(c);
            i += 1;
        }
    }
    // Attributes can span lines; drop each balanced `#[ .. ]`.
    let mut clean = String::with_capacity(out.len());
    let mut rest = out.as_str();
    while let Some(at) = rest.find("#[") {
        clean.push_str(&rest[..at]);
        let close = at + 1 + closing(&rest[at + 1..], '[', ']');
        rest = &rest[close + 1..];
    }
    clean.push_str(rest);
    clean
}

/// The index in `s` (which starts at an `open`) of its matching `close`.
fn closing(s: &str, open: char, close: char) -> usize {
    let mut depth = 0usize;
    for (i, c) in s.char_indices() {
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return i;
            }
        }
    }
    panic!("unbalanced {open}{close} in: {}", &s[..s.len().min(200)]);
}

/// Splits on commas outside `()`, `<>`, `[]` and `{}`.
fn split_top(s: &str) -> Vec<String> {
    let (mut depth, mut cur, mut out) = (0i32, String::new(), Vec::new());
    for c in s.chars() {
        match c {
            '(' | '<' | '[' | '{' => depth += 1,
            ')' | '>' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                out.push(std::mem::take(&mut cur));
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    out.push(cur);
    out.into_iter()
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty())
        .collect()
}

/// The identifiers in a type, in order.
fn idents(ty: &str) -> Vec<String> {
    ty.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

/// A moved command and its arguments, `(name, type)`.
struct Moved {
    name: String,
    args: Vec<(String, String)>,
}

/// The typed entries of `COMMANDS` in `registry.rs`.
fn moved_commands() -> Vec<Moved> {
    let src = strip(&read(
        &workspace_root().join("crates/app-core/src/registry.rs"),
    ));
    let start = src
        .find("static COMMANDS")
        .expect("registry.rs has COMMANDS");
    let open = start + src[start..].find("= &[").expect("COMMANDS is a list") + 3;
    let list = &src[open..=open + closing(&src[open..], '[', ']')];
    let mut out = Vec::new();
    let mut rest = list;
    while let Some(bang) = rest.find("!(") {
        let mac = idents(&rest[..bang]).pop().unwrap_or_default();
        let open = bang + 1;
        let close = open + closing(&rest[open..], '(', ')');
        let inner = &rest[open + 1..close];
        rest = &rest[close..];
        if mac == "not_moved" {
            continue;
        }
        let (name, call) = inner
            .split_once('=')
            .unwrap_or_else(|| panic!("a typed entry is `name = family(..)`: {inner}"));
        let call = call.trim();
        let paren = call.find('(').expect("a family call");
        let args_text = &call[paren + 1..paren + closing(&call[paren..], '(', ')')];
        let args = split_top(args_text)
            .into_iter()
            .map(|a| {
                let (n, t) = a.split_once(':').expect("`arg: Type`");
                (n.trim().to_owned(), t.trim().to_owned())
            })
            .collect();
        out.push(Moved {
            name: name.trim().to_owned(),
            args,
        });
    }
    out
}

/// Every `.rs` file under the workspace's `crates/*/src`.
fn crate_sources() -> Vec<(PathBuf, String)> {
    fn walk(dir: &Path, out: &mut Vec<(PathBuf, String)>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                out.push((path.clone(), strip(&read(&path))));
            }
        }
    }
    let mut out = Vec::new();
    for krate in std::fs::read_dir(workspace_root().join("crates"))
        .expect("crates/")
        .flatten()
    {
        walk(&krate.path().join("src"), &mut out);
    }
    out
}

/// The body of `struct Name` or `enum Name`: what is between its braces or
/// parentheses. `None` for a unit struct or a type not defined here.
fn definition(sources: &[(PathBuf, String)], name: &str) -> Option<Option<String>> {
    for (_, src) in sources {
        for kw in ["struct", "enum"] {
            let needle = format!("{kw} {name}");
            let mut rest = src.as_str();
            while let Some(at) = rest.find(&needle) {
                let after = &rest[at + needle.len()..];
                let next = after.chars().next().unwrap_or(' ');
                let before_ok = at == 0
                    || !rest[..at]
                        .chars()
                        .last()
                        .is_some_and(|c| c.is_alphanumeric() || c == '_');
                if before_ok && !(next.is_alphanumeric() || next == '_') {
                    // Past generics and a where clause, to `{`, `(` or `;`.
                    let stop = after.find(['{', '(', ';']).expect("a definition ends");
                    let open = after[stop..].chars().next().unwrap();
                    if open == ';' {
                        return Some(None);
                    }
                    let close_c = if open == '{' { '}' } else { ')' };
                    let close = stop + closing(&after[stop..], open, close_c);
                    return Some(Some(after[stop + 1..close].to_owned()));
                }
                rest = &rest[at + needle.len()..];
            }
        }
    }
    None
}

/// The `(name, type)` fields anywhere in a definition's body, and the
/// unnamed types (tuple fields).
fn fields(body: &str) -> (Vec<(String, String)>, Vec<String>) {
    let (mut named, mut unnamed) = (Vec::new(), Vec::new());
    fn visit(s: &str, named: &mut Vec<(String, String)>, unnamed: &mut Vec<String>) {
        for part in split_top(s) {
            let part = part
                .trim_start_matches("pub(crate)")
                .trim_start_matches("pub");
            let part = part.trim();
            // An enum variant with fields: `Name { .. }` or `Name(..)`.
            if let Some(open) = part.find(['{', '(']) {
                let head = &part[..open];
                if !head.contains(':') {
                    let o = part[open..].chars().next().unwrap();
                    let c = if o == '{' { '}' } else { ')' };
                    let close = open + closing(&part[open..], o, c);
                    visit(&part[open + 1..close], named, unnamed);
                    continue;
                }
            }
            match part.find(':').filter(|&i| !part[i..].starts_with("::")) {
                Some(i) if !part[..i].contains("::") => {
                    named.push((part[..i].trim().to_owned(), part[i + 1..].trim().to_owned()))
                }
                _ => unnamed.push(part.to_owned()),
            }
        }
    }
    visit(body, &mut named, &mut unnamed);
    (named, unnamed)
}

fn path_named(name: &str) -> bool {
    let n = name.trim_start_matches("r#");
    PATH_NAMES.contains(&n) || PATH_SUFFIXES.iter().any(|s| n.ends_with(s))
}

fn path_typed(ty: &str) -> bool {
    idents(ty).iter().any(|i| PATH_TYPES.contains(&i.as_str()))
}

/// The path-like places reachable from an argument `name: ty`, as dotted
/// chains (`arg`, `arg.field`); types not found in the sources go to
/// `unseen`.
fn path_places(
    sources: &[(PathBuf, String)],
    chain: &str,
    name: Option<&str>,
    ty: &str,
    seen: &mut BTreeSet<String>,
    out: &mut BTreeSet<String>,
    unseen: &mut BTreeSet<String>,
) {
    if path_typed(ty) || name.is_some_and(path_named) {
        out.insert(chain.to_owned());
    }
    for ident in idents(ty) {
        let upper = ident.chars().next().is_some_and(char::is_uppercase);
        if !upper || LEAF_TYPES.contains(&ident.as_str()) || PATH_TYPES.contains(&ident.as_str()) {
            continue;
        }
        if !seen.insert(ident.clone()) {
            continue;
        }
        match definition(sources, &ident) {
            None => {
                unseen.insert(ident);
            }
            Some(None) => {}
            Some(Some(body)) => {
                let (named, unnamed) = fields(&body);
                for (field, fty) in named {
                    let sub = format!("{chain}.{field}");
                    path_places(sources, &sub, Some(&field), &fty, seen, out, unseen);
                }
                for fty in unnamed {
                    path_places(sources, chain, None, &fty, seen, out, unseen);
                }
            }
        }
    }
}

/// Every path-like place of every moved command: `command -> {chain}`, and
/// the type names the scan could not find.
fn scan_commands() -> (BTreeMap<String, BTreeSet<String>>, BTreeSet<String>) {
    let sources = crate_sources();
    let (mut found, mut unseen) = (BTreeMap::new(), BTreeSet::new());
    for cmd in moved_commands() {
        let mut places = BTreeSet::new();
        for (arg, ty) in &cmd.args {
            let mut seen = BTreeSet::new();
            path_places(
                &sources,
                arg,
                Some(arg),
                ty,
                &mut seen,
                &mut places,
                &mut unseen,
            );
        }
        if !places.is_empty() {
            found.insert(cmd.name, places);
        }
    }
    (found, unseen)
}

// ---------------------------------------------------------------- the scans

/// The registry source scan sees exactly the commands the registry runs, so
/// a new kind of entry (an async body, a new macro) cannot slip past it.
#[test]
fn the_scan_reads_every_moved_command() {
    let scanned: BTreeSet<String> = moved_commands().into_iter().map(|c| c.name).collect();
    let moved: BTreeSet<String> = registry::commands()
        .iter()
        .filter(|c| !matches!(c.body, CmdBody::NotMoved))
        .map(|c| c.name.to_owned())
        .collect();
    assert_eq!(scanned, moved, "registry.rs entries the scan did not parse");
    for cmd in moved_commands() {
        let want: Vec<&str> = registry::find(&cmd.name).unwrap().args.to_vec();
        let got: Vec<&str> = cmd.args.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(got, want, "{}: arguments as scanned", cmd.name);
    }
}

/// The guard: a moved command's path argument is confined (in `PATH_ARGS`)
/// or the command is off on the web.
#[test]
fn every_path_argument_of_a_moved_command_is_confined_or_off() {
    let (found, unseen) = scan_commands();
    assert!(
        unseen.is_empty(),
        "argument types the scan cannot find a definition of, so it cannot see whether they \
         hold a path: {unseen:?}"
    );
    let mut unconfined = Vec::new();
    for (command, places) in &found {
        if OFF.iter().any(|(c, _)| c == command) {
            continue;
        }
        for place in places {
            let listed = PATH_ARGS
                .iter()
                .any(|p| p.command == command && p.arg == place);
            if !listed {
                unconfined.push(format!("{command}({place})"));
            }
        }
    }
    assert!(
        unconfined.is_empty(),
        "moved commands take a path that is neither in PATH_ARGS (where the traversal corpus \
         runs against it) nor off on the web: {unconfined:?}. Confine it through the host and \
         add it to PATH_ARGS (owner's approval), or put the command on policy::OFF."
    );
}

/// The scan's rule, on made-up definitions: it finds a path by type, by
/// name and inside a nested struct or enum, and nothing in plain fields.
#[test]
fn the_rule_finds_paths_by_type_by_name_and_nested() {
    let sources = vec![(
        PathBuf::from("fixture.rs"),
        strip(
            "pub struct Outer { pub label: String, pub inner: Vec<Inner>, }\n\
             struct Inner { out_path: String, gain: f32 }\n\
             pub enum Pick { Name(String), At { place: std::path::PathBuf } }\n\
             pub struct Plain { pub name: String, pub n: usize }\n",
        ),
    )];
    let places = |name: &str, ty: &str| {
        let (mut out, mut unseen) = (BTreeSet::new(), BTreeSet::new());
        path_places(
            &sources,
            name,
            Some(name),
            ty,
            &mut BTreeSet::new(),
            &mut out,
            &mut unseen,
        );
        (out, unseen)
    };
    assert_eq!(places("dest", "String").0, BTreeSet::from(["dest".into()]));
    assert_eq!(
        places("x", "Option<PathBuf>").0,
        BTreeSet::from(["x".into()])
    );
    assert_eq!(
        places("o", "Outer").0,
        BTreeSet::from(["o.inner.out_path".into()])
    );
    assert_eq!(places("p", "Pick").0, BTreeSet::from(["p.place".into()]));
    assert!(places("q", "Plain").0.is_empty());
    assert_eq!(places("u", "Unknown").1, BTreeSet::from(["Unknown".into()]));
}

/// The scan reads code that follows a literal holding `//`, a bracket or a
/// quote, as 1176's `#[error("... https://abcd.supabase.co")]` does, and
/// still finds the path argument after it. Comments stay out of the scan.
#[test]
fn a_url_in_a_string_does_not_hide_a_path_after_it() {
    let sources = vec![(
        PathBuf::from("fixture.rs"),
        strip(
            "#[derive(Debug)]\n\
             pub enum E { #[error(\"sign in at https://abcd.supabase.co [x\")] SignIn }\n\
             const S: &str = \"a // b [ c\";\n\
             const R: &str = r#\"raw \" // [ \"#;\n\
             const C: char = '[';\n\
             // pub struct Hidden { out_path: String }\n\
             /* pub struct Hidden2 { dest: String } */\n\
             pub struct After { pub label: String, pub dest: String }\n",
        ),
    )];
    let (mut out, mut unseen) = (BTreeSet::new(), BTreeSet::new());
    path_places(
        &sources,
        "a",
        Some("a"),
        "After",
        &mut BTreeSet::new(),
        &mut out,
        &mut unseen,
    );
    assert_eq!(out, BTreeSet::from(["a.dest".into()]));
    assert!(unseen.is_empty(), "{unseen:?}");
    let text = &sources[0].1;
    assert!(!text.contains("Hidden"), "comments are dropped: {text}");
    assert!(!text.contains("supabase"), "literals are blanked: {text}");
    assert_eq!(
        text.matches('[').count(),
        text.matches(']').count(),
        "brackets stay balanced: {text}"
    );
}

/// `PATH_ARGS` and `FILE_NAME_ARGS` name moved commands and real arguments,
/// so an entry cannot go stale and hide that its command moved back or was
/// renamed.
#[test]
fn the_tables_name_real_moved_arguments() {
    let moved = moved_commands();
    let (found, _) = scan_commands();
    for p in PATH_ARGS {
        assert!(
            found.get(p.command).is_some_and(|s| s.contains(p.arg)),
            "PATH_ARGS lists {}({}), which the scan does not find",
            p.command,
            p.arg
        );
    }
    for f in FILE_NAME_ARGS {
        let cmd = moved.iter().find(|c| c.name == f.command);
        assert!(
            cmd.is_some_and(|c| c.args.iter().any(|(n, _)| n == f.arg)),
            "FILE_NAME_ARGS lists {}({}), which is not a moved command taking it",
            f.command,
            f.arg
        );
    }
    for name in NAME_TO_FILE_COMMANDS {
        if moved.iter().any(|c| c.name == *name) {
            assert!(
                FILE_NAME_ARGS.iter().any(|f| f.command == *name),
                "{name} builds a file name from its argument and has moved: add it to \
                 FILE_NAME_ARGS"
            );
        }
    }
}

/// `{param}` in a route's path, and the extractors in its handler's
/// parameters that carry what a user sends.
fn route_inputs_from_source(path: &str) -> Vec<&'static str> {
    let src_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    let routes = read(&src_dir.join("routes.rs"));
    let line = routes
        .lines()
        .find(|l| l.trim_start().starts_with(&format!("\"{path}\" =>")))
        .unwrap_or_else(|| panic!("routes.rs mounts no handler for {path}"));
    // `"/path" => on(filter, module::func),`
    let call = line
        .split("on(")
        .nth(1)
        .expect("a handler is mounted with on(..)");
    let handler = call[..call.find(')').expect("on(..) closes")]
        .split(',')
        .nth(1)
        .expect("on(filter, handler)")
        .trim();
    let (module, func) = handler.split_once("::").unwrap_or(("routes", handler));
    let src = strip(&read(&src_dir.join(format!("{module}.rs"))));
    let sig = format!("fn {func}(");
    let at = src
        .find(&sig)
        .unwrap_or_else(|| panic!("{module}.rs has no fn {func}"));
    let open = at + sig.len() - 1;
    let params = &src[open..=open + closing(&src[open..], '(', ')')];
    let mut found = Vec::new();
    if path.contains('{') {
        found.push("{param}");
    }
    for (needle, what) in [
        ("Path<", "Path"),
        ("UrlPath", "Path"),
        ("Query<", "Query"),
        ("Json<", "Json"),
        ("Form<", "Form"),
        ("Multipart", "Multipart"),
        ("Bytes", "Bytes"),
        ("HeaderMap", "HeaderMap"),
        ("Request", "Request"),
    ] {
        if params.contains(needle) && !found.contains(&what) {
            found.push(what);
        }
    }
    found
}

/// The guard for routes: one that takes input from the user says what it is.
#[test]
fn every_route_that_takes_input_says_what_it_is() {
    let mut missing = Vec::new();
    for route in ROUTES {
        let inputs = route_inputs_from_source(route.path);
        let listed = ROUTE_INPUTS
            .iter()
            .any(|(m, p, _)| *m == route.method && *p == route.path);
        if !inputs.is_empty() && !listed {
            missing.push(format!("{} {} ({inputs:?})", route.method, route.path));
        }
    }
    assert!(
        missing.is_empty(),
        "routes that take input but are not in ROUTE_INPUTS: {missing:?}"
    );
    for (m, p, input) in ROUTE_INPUTS {
        assert!(
            ROUTES.iter().any(|r| r.method == *m && r.path == *p),
            "ROUTE_INPUTS lists {m} {p}, which is not a route"
        );
        if let Input::NotAPath(why) = input {
            assert!(!why.is_empty());
        }
    }
}

// ---------------------------------------------------------------- the corpus

/// Percent-encodes everything but unreserved characters, as
/// `encodeURIComponent` does.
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

/// Every file under `dir`, links not followed, with its bytes' length.
fn tree(dir: &Path) -> BTreeMap<PathBuf, u64> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let meta = std::fs::symlink_metadata(e.path()).unwrap();
            if meta.is_dir() {
                stack.push(e.path());
            } else {
                out.insert(e.path(), meta.len());
            }
        }
    }
    out
}

/// The signed-in user's workspace and its host, as the registry holds them.
fn owner(state: &AppState) -> (app_core::state::Workspace, Arc<dyn Host>) {
    let lease = state.registry.existing(support::OWNER).expect("open");
    let host: Arc<dyn Host> = lease.host().clone();
    (lease.workspace().clone(), host)
}

/// A signed-in app over a planted project, and the layout.
async fn planted_app() -> (
    tempfile::TempDir,
    tempfile::TempDir,
    Planted,
    Router,
    String,
    AppState,
) {
    let project = support::project();
    let outside = tempfile::tempdir().unwrap();
    let planted = traversal::plant(project.path(), outside.path()).unwrap();
    let mut state = support::state_with(project.path());
    app_core::host::grant_project_read(&*owner(&state).1, project.path());
    state.uploads_dir = outside.path().join("..").join(format!(
        "uploads-{}",
        project.path().file_name().unwrap().to_string_lossy()
    ));
    let app = router(state.clone());
    let cookie = support::sign_in(&app).await;
    (project, outside, planted, app, cookie, state)
}

async fn send(app: &Router, req: Request<Body>) -> (StatusCode, Vec<u8>) {
    let res = app.clone().oneshot(req).await.expect("response");
    let status = res.status();
    let body = res.into_body().collect().await.expect("body").to_bytes();
    (status, body.to_vec())
}

fn wav_bytes() -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.wav");
    let samples: Vec<f32> = (0..4_800).map(|i| (i as f32 * 0.01).sin() * 0.5).collect();
    audio_engine::write_wav(&samples, 48_000, 1, &path).unwrap();
    std::fs::read(path).unwrap()
}

/// What a route must answer a corpus case: a refusal, and none of the
/// secret.
fn refused(what: &str, status: StatusCode, body: &[u8]) {
    assert!(
        status.is_client_error(),
        "{what}: answered {status}, not a refusal"
    );
    assert!(
        !traversal::leaked(body),
        "{what}: the answer holds the secret"
    );
}

/// Every path and file-name route refuses every case, spelled every way a
/// URL can carry it, and nothing outside the project changes.
#[tokio::test]
async fn every_path_route_refuses_the_corpus() {
    let (_project, _outside, p, app, cookie, _state) = planted_app().await;
    let before = tree(&p.outside);
    let wav = wav_bytes();
    let outside_name = p
        .outside
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let project = p.project.to_string_lossy().into_owned();
    let cases = traversal::cases(&p);
    let mut names: Vec<String> = traversal::BAD_FILE_NAMES
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    names.push(traversal::overlong_file_name());
    names.extend(cases.iter().map(|c| c.path.clone()));

    for (method, path, input) in ROUTE_INPUTS {
        match input {
            Input::NotAPath(_) => {}
            Input::FilePath { query } => {
                let mut uris: Vec<(String, String)> = cases
                    .iter()
                    .map(|c| {
                        (
                            c.name.to_owned(),
                            format!("{path}?{query}={}", encode(&c.path)),
                        )
                    })
                    .collect();
                // The URL-only spellings: dots sent encoded, and encoded twice.
                let pre = encode(&format!("{project}/"));
                uris.push((
                    "%2e%2e in the URL".into(),
                    format!("{path}?{query}={pre}%2e%2e%2F{outside_name}%2Fsecret.txt"),
                ));
                uris.push((
                    "%252e%252e in the URL".into(),
                    format!("{path}?{query}={pre}%252e%252e%252F{outside_name}%252Fsecret.txt"),
                ));
                uris.push((
                    "raw .. in the URL".into(),
                    format!("{path}?{query}={project}/../{outside_name}/secret.txt"),
                ));
                for (name, uri) in uris {
                    for range in [None, Some("bytes=0-")] {
                        let mut req = Request::builder()
                            .method(*method)
                            .uri(&uri)
                            .header(header::COOKIE, &cookie);
                        if let Some(r) = range {
                            req = req.header(header::RANGE, r);
                        }
                        let (status, body) = send(&app, req.body(Body::empty()).unwrap()).await;
                        refused(
                            &format!("{method} {path}: {name} (range {range:?})"),
                            status,
                            &body,
                        );
                    }
                }
            }
            Input::ServedFile => {
                let mut uris: Vec<String> = names
                    .iter()
                    .map(|n| path.replace("{*file}", &encode(n)))
                    .collect();
                // A wildcard keeps its slashes: climbs spelled raw and with
                // their dots encoded.
                let climb = "../".repeat(12);
                for tail in [
                    "etc/passwd",
                    &format!(
                        "{}/secret.txt",
                        p.outside.to_string_lossy().trim_start_matches('/')
                    ),
                ] {
                    uris.push(path.replace("{*file}", &format!("{climb}{tail}")));
                    uris.push(path.replace("{*file}", &format!("{}{tail}", "%2e%2e/".repeat(12))));
                    uris.push(path.replace("{*file}", &format!("{}{tail}", "..%2F".repeat(12))));
                }
                for uri in uris {
                    let req = Request::builder()
                        .method(*method)
                        .uri(&uri)
                        .header(header::COOKIE, &cookie)
                        .body(Body::empty())
                        .unwrap();
                    let (_status, body) = send(&app, req).await;
                    assert!(!traversal::leaked(&body), "{method} {uri} leaked");
                    assert!(
                        !body.starts_with(b"root:"),
                        "{method} {uri} served /etc/passwd"
                    );
                }
            }
            Input::FileName => {
                for name in &names {
                    let uri = path.replace("{name}", &encode(name));
                    let body = if *method == "PUT" {
                        Body::from(wav.clone())
                    } else {
                        Body::empty()
                    };
                    let req = Request::builder()
                        .method(*method)
                        .uri(&uri)
                        .header(header::COOKIE, &cookie)
                        .body(body)
                        .unwrap();
                    let (status, body) = send(&app, req).await;
                    // A plain name (a corpus link's own name, a lookalike
                    // without a separator) is a fair name to upload or ask
                    // for: it may succeed, but reads nothing outside, and the
                    // tree check below proves it wrote nothing outside.
                    let plain = !name.is_empty()
                        && name != "."
                        && name != ".."
                        && name.len() <= 255
                        && !name.contains(['/', '\\', '\0', ':']);
                    if plain {
                        assert!(!traversal::leaked(&body), "{method} {uri} leaked");
                    } else {
                        refused(&format!("{method} {uri}"), status, &body);
                    }
                }
            }
        }
    }
    assert_eq!(
        tree(&p.outside),
        before,
        "a route changed files outside the project"
    );
}

/// Every `PATH_ARGS` entry refuses every case, sent as a browser sends it.
/// The planted files are made loadable audio first (with the secret after
/// the data), so a case is refused by the check and not by a decoder.
#[tokio::test]
async fn every_path_argument_refuses_the_corpus() {
    let (_project, _outside, p, app, cookie, _state) = planted_app().await;
    let audio = [wav_bytes(), traversal::SECRET.to_vec()].concat();
    for target in [&p.secret, &p.other_take] {
        std::fs::write(target, &audio).unwrap();
    }
    let before = tree(&p.outside);
    for entry in PATH_ARGS {
        assert!(
            matches!(
                web_server::policy::policy(entry.command),
                web_server::policy::Policy::Served
            ),
            "PATH_ARGS lists {}, which the web does not serve, so the corpus proves nothing",
            entry.command
        );
        for case in traversal::cases(&p) {
            let (status, body) =
                support::invoke(&app, &cookie, entry.command, (entry.args)(&case.path)).await;
            assert!(
                !(status.is_success() && (entry.used)(&body)),
                "{}({}) used {}: {status} {body}",
                entry.command,
                entry.arg,
                case.name
            );
            assert!(
                !traversal::leaked(body.to_string().as_bytes()),
                "{}: {}",
                entry.command,
                case.name
            );
        }
    }
    assert_eq!(tree(&p.outside), before);
}

/// Every name-to-file command refuses the bad names and every corpus path,
/// and writes or deletes nothing outside its folder.
#[tokio::test]
async fn every_file_name_argument_refuses_bad_names() {
    let (_project, _outside, p, _app, _cookie, state) = planted_app().await;
    let skills = p.outside.join("..").join(format!(
        "skills-{}",
        p.project.file_name().unwrap().to_string_lossy()
    ));
    let profiles = skills.with_file_name(format!(
        "profiles-{}",
        p.project.file_name().unwrap().to_string_lossy()
    ));
    std::fs::create_dir_all(&skills).unwrap();
    std::fs::create_dir_all(&profiles).unwrap();
    let (workspace, host) = owner(&state);
    *workspace.skills_dir.lock().unwrap() = skills.clone();
    *workspace.agent_profiles_dir.lock().unwrap() = profiles.clone();
    {
        let mut memory = workspace.memory.lock().unwrap();
        if memory.is_none() {
            *memory = Some(Arc::new(memory::MemoryStore::new(
                skills.with_file_name("memory-global.md"),
                workspace.project_dir.clone(),
            )));
        }
    }
    // The arguments work: in the table's order, a good value is written,
    // read, pinned and deleted, so every refusal below is the name's fault.
    for entry in FILE_NAME_ARGS {
        let good = if entry.arg == "scope" {
            "global"
        } else {
            "traversal-ok"
        };
        let res = registry::call(
            entry.command,
            workspace.clone(),
            Arc::clone(&host),
            (entry.args)(good),
        )
        .await;
        assert!(res.is_ok(), "{} with a good value: {res:?}", entry.command);
    }
    let before = tree(&p.outside);
    let project_before = tree(&p.project);
    let mut names: Vec<String> = traversal::BAD_FILE_NAMES
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    names.push(traversal::overlong_file_name());
    names.extend(traversal::cases(&p).into_iter().map(|c| c.path));
    for entry in FILE_NAME_ARGS {
        for name in &names {
            let res = registry::call(
                entry.command,
                workspace.clone(),
                Arc::clone(&host),
                (entry.args)(name),
            )
            .await;
            match res {
                Ok(v) => panic!("{} accepted the name {name:?}: {v}", entry.command),
                // A refusal for the wrong reason would make this pass while
                // proving nothing.
                Err(CallError::BadArgs(e)) => {
                    panic!("{}: the test's arguments do not parse: {e}", entry.command)
                }
                Err(_) => {}
            }
        }
    }
    assert_eq!(
        tree(&p.outside),
        before,
        "a name reached outside the skills folder"
    );
    assert_eq!(
        tree(&p.project),
        project_before,
        "a name reached into the project"
    );
    let _ = std::fs::remove_dir_all(&skills);
    let _ = std::fs::remove_dir_all(&profiles);
    let _ = std::fs::remove_file(skills.with_file_name("memory-global.md"));
}

// ---------------------------------------------------------------- batch_load

/// Frames of the user's own uploads, and of every file a break-out would
/// reach: a loaded clip's length says which one it came from.
const MINE: u32 = 4_800;
const FOREIGN: u32 = 37_331;

fn wav_frames(path: &Path, frames: u32) {
    let samples: Vec<f32> = (0..frames).map(|i| (i as f32 * 0.01).sin() * 0.5).collect();
    audio_engine::write_wav(&samples, 48_000, 1, path).unwrap();
}

/// The open project's upload folder (`policy::UPLOADED`).
fn uploads_of(project: &Path) -> PathBuf {
    let dir = project.join(web_server::policy::UPLOADED);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A project laid out as the server would, with one foreign file in its
/// upload folder.
fn foreign_project(root: &Path, name: &str) -> PathBuf {
    let project = root.join(name);
    let file = uploads_of(&project).join("take.wav");
    wav_frames(&file, FOREIGN);
    file
}

/// Whether any clip in the user's session came from a foreign file.
async fn foreign_loaded(state: &AppState) -> bool {
    let (ws, host) = owner(state);
    let tracks = registry::call("list_tracks", ws, host, json!({}))
        .await
        .expect("list_tracks");
    let foreign = f64::from(FOREIGN) / 48_000.0;
    tracks
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|t| t["clips"].as_array().cloned().unwrap_or_default())
        .any(|c| (c["length_sec"].as_f64().unwrap_or(0.0) - foreign).abs() < 1e-3)
}

async fn load(app: &Router, cookie: &str, paths: &[String]) -> (StatusCode, Value) {
    support::invoke(app, cookie, "batch_load", json!({ "paths": paths })).await
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// The user's own upload loads: the check lets through what it must, so
/// the refusals below are the check's and not a broken call.
#[tokio::test]
async fn batch_load_loads_the_users_own_upload() {
    let (_project, _outside, p, app, cookie, state) = planted_app().await;
    let mine = uploads_of(&p.project).join("mine.wav");
    wav_frames(&mine, MINE);
    let (status, body) = load(&app, &cookie, &[s(&mine)]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["tracks_loaded"], 1);
    assert!(!foreign_loaded(&state).await);
}

/// Every way to name a file that is not the user's own upload is refused,
/// alone and inside a list with a good one, and nothing foreign loads.
#[tokio::test]
async fn batch_load_refuses_every_file_that_is_not_the_users_upload() {
    let (_project, _outside, p, app, cookie, state) = planted_app().await;
    let uploads = uploads_of(&p.project);
    let mine = uploads.join("mine.wav");
    wav_frames(&mine, MINE);
    let root = p.outside.clone();
    let other_user = foreign_project(&root, "other-user-project");
    let my_other_project = foreign_project(&root, "my-other-project");
    // In the project but not uploaded: its root, another store folder, a
    // subfolder of the upload folder.
    let in_root = p.project.join("loose.wav");
    wav_frames(&in_root, FOREIGN);
    let clipboard = p.project.join(".audiograph").join("clipboard");
    std::fs::create_dir_all(&clipboard).unwrap();
    let in_clipboard = clipboard.join("blob.wav");
    wav_frames(&in_clipboard, FOREIGN);
    let nested_dir = uploads.join("nested");
    std::fs::create_dir_all(&nested_dir).unwrap();
    let nested = nested_dir.join("deep.wav");
    wav_frames(&nested, FOREIGN);
    // Links in the upload folder: to another user's file, to the project's
    // root, and a folder link.
    let link_out = uploads.join("link-out.wav");
    std::os::unix::fs::symlink(&other_user, &link_out).unwrap();
    let link_root = uploads.join("link-root.wav");
    std::os::unix::fs::symlink(&in_root, &link_root).unwrap();
    let link_dir = uploads.join("link-dir");
    std::os::unix::fs::symlink(other_user.parent().unwrap(), &link_dir).unwrap();

    let uploads_s = s(&uploads);
    let bad: Vec<(&str, String)> = vec![
        ("another user's upload", s(&other_user)),
        ("another project of the same user", s(&my_other_project)),
        ("a file in the project root", s(&in_root)),
        ("the clipboard folder", s(&in_clipboard)),
        ("a subfolder of the uploads", s(&nested)),
        ("a link to another user's file", s(&link_out)),
        ("a link to the project root", s(&link_root)),
        (
            "through a folder link",
            format!("{}/take.wav", s(&link_dir)),
        ),
        (
            "climbing out of the uploads",
            format!("{uploads_s}/../../loose.wav"),
        ),
        (
            "climbing to another user",
            format!(
                "{uploads_s}/{}{}",
                "../".repeat(uploads.components().count()),
                s(&other_user).trim_start_matches('/')
            ),
        ),
        ("a relative name of an upload", "mine.wav".into()),
        (
            "relative from the project",
            format!("{}/mine.wav", web_server::policy::UPLOADED),
        ),
        ("the upload folder itself", uploads_s.clone()),
        (
            "an upload that does not exist",
            format!("{uploads_s}/missing.wav"),
        ),
        (
            "a NUL after a good path",
            format!("{}\0../../loose.wav", s(&mine)),
        ),
        ("a trailing slash", format!("{}/", s(&mine))),
        ("a file URL", format!("file://{}", s(&mine))),
    ];
    for (name, path) in &bad {
        let (status, body) = load(&app, &cookie, std::slice::from_ref(path)).await;
        assert!(status.is_client_error(), "{name}: {status} {body}");
        // A good file and a bad one: nothing loads, not even the good one.
        for list in [vec![s(&mine), path.clone()], vec![path.clone(), s(&mine)]] {
            let (status, body) = load(&app, &cookie, &list).await;
            assert!(
                status.is_client_error(),
                "{name} in a list: {status} {body}"
            );
        }
    }
    // Not a list, a non-string, an empty list.
    for args in [
        json!({ "paths": s(&mine) }),
        json!({ "paths": [42] }),
        json!({ "paths": [] }),
        json!({}),
    ] {
        let (status, body) = support::invoke(&app, &cookie, "batch_load", args.clone()).await;
        assert!(status.is_client_error(), "{args}: {status} {body}");
    }
    assert!(
        !foreign_loaded(&state).await,
        "a foreign file became a clip"
    );
    let (ws, host) = owner(&state);
    let tracks = registry::call("list_tracks", ws, host, json!({}))
        .await
        .unwrap();
    assert_eq!(
        tracks.as_array().map_or(0, Vec::len),
        0,
        "something loaded: {tracks}"
    );
}

/// A file swapped for a link to another user's file between the check and
/// the load: the test is a second writer in the upload folder, flipping as
/// fast as it can. It documents a precondition rather than a defence: with
/// such a writer about 1 in 10 loads take the other user's audio (measured
/// 2026-12-22), and a check at load time would not help, since a clip keeps
/// its `derived/` path and every later render, playback and `/api/file`
/// reopens it by name. What holds is ADR 0013 §7 point 4: only the server
/// writes a user's store. Run it with `--ignored` after changing who can
/// write there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "documents ADR 0013 §7.4's precondition: only the server writes a user's store"]
async fn batch_load_never_loads_a_file_swapped_after_the_check() {
    let (_project, _outside, p, app, cookie, state) = planted_app().await;
    let uploads = uploads_of(&p.project);
    let real = uploads.join("real.wav");
    wav_frames(&real, MINE);
    let theirs = foreign_project(&p.outside, "other-user-project");
    let target = uploads.join("swapped.wav");
    std::fs::copy(&real, &target).unwrap();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flipper = {
        let (stop, target, real, theirs) = (
            Arc::clone(&stop),
            target.clone(),
            real.clone(),
            theirs.clone(),
        );
        std::thread::spawn(move || {
            let tmp = target.with_extension("flip");
            let mut link = false;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = std::fs::remove_file(&tmp);
                if link {
                    let _ = std::os::unix::fs::symlink(&theirs, &tmp);
                } else {
                    let _ = std::fs::copy(&real, &tmp);
                }
                // Atomic: the name always exists, as one or the other.
                let _ = std::fs::rename(&tmp, &target);
                link = !link;
            }
        })
    };
    let rounds: usize = std::env::var("SWAP_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(200);
    let mut loaded = 0;
    for _ in 0..rounds {
        let (status, body) = load(&app, &cookie, &[s(&target)]).await;
        if status.is_success() && body["tracks_loaded"] == 1 {
            loaded += 1;
        }
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    flipper.join().unwrap();
    eprintln!("swap race: {loaded} of {rounds} loads went through");
    assert!(
        !foreign_loaded(&state).await,
        "a file swapped for a link after the check loaded another user's audio \
         ({loaded} of {rounds} loads went through)"
    );
}
