//! No server code makes a filesystem link (#1218). `batch_load` on the web
//! accepts a file in the open project's store by checking where its path
//! leads, and clips reopen that path by name later, so the check holds
//! only while nothing the server runs can put a link in a store folder
//! (ADR 0013 §7.4, a single writer). This scans the crates the server runs
//! commands and tools from for calls that create one.

use std::path::{Path, PathBuf};

/// The crates whose code runs on a request: commands, tools, the session
/// store, the server itself, the agent, ML jobs and decoders.
const SCAN_ROOTS: &[&str] = &[
    "crates/app-core/src",
    "crates/tools/src",
    "crates/session/src",
    "crates/web-server/src",
    // The agent loop and providers, the ML jobs and the decoders run on a
    // request too.
    "crates/ai/src",
    "crates/ml-pipeline/src",
    "crates/audio-decoder/src",
];

/// Calls that create a symbolic or hard link.
const LINK_CALLS: &[&str] = &["symlink(", "symlink_file(", "symlink_dir(", "hard_link("];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read_dir") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Whether `line` calls `name` itself, not a longer name ending in it
/// (`is_symlink(` is a query, not a link).
fn calls(line: &str, name: &str) -> bool {
    line.match_indices(name).any(|(at, _)| {
        !line[..at]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

/// Whether `file` is an out-of-line unit-test module: its parent module
/// (`mod.rs` beside it, or `<dir>.rs` beside its folder) declares it under
/// `#[cfg(test)]`, so it is compiled only for tests, like a test module at the
/// end of a file.
fn is_test_module(file: &Path) -> bool {
    let Some(stem) = file.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    let Some(dir) = file.parent() else {
        return false;
    };
    let mut parents = vec![dir.join("mod.rs")];
    if let (Some(up), Some(name)) = (dir.parent(), dir.file_name()) {
        parents.push(up.join(name).with_extension("rs"));
    }
    let decl = format!("mod {stem};");
    parents.iter().any(|parent| {
        std::fs::read_to_string(parent).is_ok_and(|text| {
            let lines: Vec<&str> = text.lines().map(str::trim).collect();
            lines
                .windows(2)
                .any(|w| w[0] == "#[cfg(test)]" && w[1] == decl)
        })
    })
}

#[test]
fn no_server_code_makes_a_link() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut found = Vec::new();
    for root in SCAN_ROOTS {
        let mut files = Vec::new();
        rust_files(&repo.join(root), &mut files);
        assert!(!files.is_empty(), "{root} has no Rust files: moved?");
        for file in files {
            if is_test_module(&file) {
                continue;
            }
            let text = std::fs::read_to_string(&file).expect("read");
            // Unit tests sit in a `#[cfg(test)]` module at the end of a file
            // (or in a file of their own, skipped above) and may make links
            // to prove they are refused.
            let code = text.split("#[cfg(test)]").next().unwrap_or("");
            for (n, line) in code.lines().enumerate() {
                let line = line.split("//").next().unwrap_or("");
                if LINK_CALLS.iter().any(|c| calls(line, c)) {
                    found.push(format!("{}:{}", file.display(), n + 1));
                }
            }
        }
    }
    assert!(
        found.is_empty(),
        "these make a link, which could let a store path lead outside the user's files: {found:#?}"
    );
}

#[test]
fn only_a_cfg_test_module_is_skipped() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    assert!(is_test_module(&src.join("secrets").join("tests.rs")));
    assert!(!is_test_module(&src.join("secrets").join("mod.rs")));
    assert!(!is_test_module(&src.join("files.rs")));
}
