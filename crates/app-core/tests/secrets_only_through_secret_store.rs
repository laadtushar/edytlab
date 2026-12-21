//! `app-core` reaches secrets only through `SecretStore` (ADR 0013).
//!
//! The functions of `ai::keychain` (`load_api_key`, `save_model`,
//! `try_load_chatgpt_refresh_token`, ...) read and write the OS keychain and a
//! settings folder that are process-wide. The core must not call them: it
//! holds an `Arc<dyn SecretStore>` (`crates/app-core/src/secrets.rs`), the
//! desktop crate hands it the OS keychain (`OsKeychain`, in
//! `apps/desktop/src-tauri/src/keychain.rs`), a test hands it an in-memory
//! store, and a hosted server one store per user. One direct call would
//! bypass the store the state was built with.
//!
//! This test reads every `.rs` file under `crates/app-core/src` and fails on
//! any use, in code, of a function of `ai::keychain` or of the module itself:
//! - a path `keychain::name` where `name` starts with a lower case letter (a
//!   function, or a submodule), or `keychain::*`;
//! - an import group `keychain::{..}` that names a lower case item or `self`;
//! - a `use` from `ai` that brings in the module (`use ai::keychain;`,
//!   `use ai::keychain as kc;`, `use ai::{keychain, ..};`), which would let a
//!   later `keychain::name(..)` hide behind a shorter path.
//!
//! Its types and constants (`Persistence`, `KeychainError`, `SETTINGS_FILE`)
//! start with a capital and stay allowed: they are the vocabulary the
//! `SecretStore` trait itself speaks.

use std::path::{Path, PathBuf};

/// `src` with comments, string and char literals blanked out (their length and
/// line breaks kept), so a name in a doc comment or a string is not code.
fn code_only(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    let blank = |out: &mut String, c: u8| out.push(if c == b'\n' { '\n' } else { ' ' });
    while i < b.len() {
        let c = b[i];
        // Line comment.
        if c == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                out.push(' ');
                i += 1;
            }
            continue;
        }
        // Block comment (nested).
        if c == b'/' && b.get(i + 1) == Some(&b'*') {
            let mut depth = 0;
            while i < b.len() {
                if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                    depth += 1;
                    out.push_str("  ");
                    i += 2;
                } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                    depth -= 1;
                    out.push_str("  ");
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    blank(&mut out, b[i]);
                    i += 1;
                }
            }
            continue;
        }
        // Raw string: r"..", r#".."#, also br and cr. Only at the start of a
        // token, so an identifier ending in `r` before a string is not one.
        let at_token_start = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_');
        let raw_start = if at_token_start {
            let mut j = i;
            if matches!(b[j], b'b' | b'c') {
                j += 1;
            }
            if b.get(j) == Some(&b'r') {
                let mut k = j + 1;
                while b.get(k) == Some(&b'#') {
                    k += 1;
                }
                (b.get(k) == Some(&b'"')).then_some((j, k))
            } else {
                None
            }
        } else {
            None
        };
        if let Some((r, quote)) = raw_start {
            let hashes = quote - r - 1;
            let mut end = quote + 1;
            'find: while end < b.len() {
                if b[end] == b'"' && (0..hashes).all(|h| b.get(end + 1 + h) == Some(&b'#')) {
                    end += 1 + hashes;
                    break 'find;
                }
                end += 1;
            }
            for &x in &b[i..end.min(b.len())] {
                blank(&mut out, x);
            }
            i = end.min(b.len());
            continue;
        }
        // Ordinary string (also b"" and c"").
        if c == b'"' || (at_token_start && matches!(c, b'b' | b'c') && b.get(i + 1) == Some(&b'"'))
        {
            if c != b'"' {
                out.push(' ');
                i += 1;
            }
            out.push(' ');
            i += 1;
            while i < b.len() && b[i] != b'"' {
                if b[i] == b'\\' && i + 1 < b.len() {
                    out.push(' ');
                    i += 1;
                }
                blank(&mut out, b[i]);
                i += 1;
            }
            out.push(' ');
            i += 1;
            continue;
        }
        // Char literal such as '"' or '\n' (a lifetime has no closing quote
        // two or three bytes on).
        if c == b'\'' {
            let close = if b.get(i + 1) == Some(&b'\\') {
                i + 3
            } else {
                i + 2
            };
            if b.get(close) == Some(&b'\'') {
                for _ in i..=close {
                    out.push(' ');
                }
                i = close + 1;
                continue;
            }
        }
        out.push(c as char);
        i += 1;
    }
    out
}

/// A token of code: an identifier, `::`, or one other non-space character,
/// with the 1-based line it is on.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Token {
    text: String,
    line: usize,
}

fn tokens(code: &str) -> Vec<Token> {
    let b = code.as_bytes();
    let mut out = Vec::new();
    let mut line = 1;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'\n' {
            line += 1;
            i += 1;
        } else if c.is_ascii_whitespace() {
            i += 1;
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push(Token {
                text: code[start..i].to_string(),
                line,
            });
        } else if c == b':' && b.get(i + 1) == Some(&b':') {
            out.push(Token {
                text: "::".into(),
                line,
            });
            i += 2;
        } else {
            let ch = code[i..].chars().next().expect("char at a char boundary");
            out.push(Token {
                text: ch.to_string(),
                line,
            });
            i += ch.len_utf8();
        }
    }
    out
}

fn is_lower_ident(t: &str) -> bool {
    t.chars()
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
}

/// Each use, in `code`, of a function of `ai::keychain` or of the module
/// itself, as (line, what was found).
fn keychain_function_uses(code: &str) -> Vec<(usize, String)> {
    let toks = tokens(code);
    let text = |k: usize| toks.get(k).map(|t| t.text.as_str());
    let mut found = Vec::new();
    // The crate a `use` statement imports from, while inside one.
    let mut use_root: Option<String> = None;
    let mut k = 0;
    while k < toks.len() {
        match toks[k].text.as_str() {
            "use" => {
                let mut r = k + 1;
                if text(r) == Some("::") {
                    r += 1;
                }
                use_root = text(r).map(str::to_string);
            }
            ";" => use_root = None,
            "keychain" if text(k + 1) == Some("::") => match text(k + 2) {
                Some(next) if next == "*" || is_lower_ident(next) => {
                    found.push((toks[k].line, format!("keychain::{next}")));
                }
                Some("{") => {
                    // An import group: an item is the first identifier after
                    // `{` or `,` at depth one.
                    let mut depth = 0;
                    let mut j = k + 2;
                    while j < toks.len() {
                        match toks[j].text.as_str() {
                            "{" => depth += 1,
                            "}" => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            t if depth == 1
                                && matches!(text(j - 1), Some("{" | ","))
                                && (t == "*" || is_lower_ident(t)) =>
                            {
                                found.push((toks[j].line, format!("keychain::{{{t}}}")));
                            }
                            _ => {}
                        }
                        j += 1;
                    }
                }
                _ => {}
            },
            // The module itself brought in by a `use` from `ai`.
            "keychain" if use_root.as_deref() == Some("ai") => {
                found.push((toks[k].line, "use of the module ai::keychain".into()));
            }
            _ => {}
        }
        k += 1;
    }
    found
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .map(|e| e.expect("directory entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|x| x == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn app_core_calls_no_ai_keychain_function() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rust_files(&root.join("src"), &mut files);
    assert!(
        files.iter().any(|f| f.ends_with("secrets.rs")),
        "the scan found no src/secrets.rs; is the scan root right?"
    );
    let mut violations = Vec::new();
    for file in &files {
        let src = std::fs::read_to_string(file).expect("read source");
        for (line, what) in keychain_function_uses(&code_only(&src)) {
            let rel = file
                .strip_prefix(root)
                .unwrap_or(file)
                .display()
                .to_string();
            violations.push(format!("crates/app-core/{rel}:{line}: {what}"));
        }
    }
    assert!(
        violations.is_empty(),
        "app-core reaches the OS keychain directly through ai::keychain:\n  {}\n\
         Go through the `SecretStore` the state holds instead (`AgentSettings::keychain()`, \
         `crates/app-core/src/secrets.rs`); the OS keychain is `OsKeychain` in \
         apps/desktop/src-tauri/src/keychain.rs, handed over with `AppState::with_secrets`. \
         Types and constants of ai::keychain (`Persistence`, `KeychainError`) are fine.",
        violations.join("\n  ")
    );
}

// The scanner is what the guard stands on, so it is checked on small examples.

#[test]
fn the_guard_sees_calls_and_imports_of_keychain_functions() {
    let bad = r#"
        fn f() { let k = ai::keychain::load_api_key("anthropic"); }
        fn g() { ::ai::keychain::save_model("openai", "m").ok(); }
        use ai::keychain::{KeychainError, try_load_base_url};
        use ai::keychain::{
            Persistence,
            delete_effort as gone,
        };
        use ai::keychain;
        use ai::keychain as kc;
        use ai::{chatgpt, keychain};
        use ai::keychain::*;
        use ai::keychain::{self, Persistence};
    "#;
    let found: Vec<_> = keychain_function_uses(&code_only(bad))
        .into_iter()
        .map(|(line, _)| line)
        .collect();
    assert_eq!(found, vec![2, 3, 4, 7, 9, 10, 11, 12, 13]);
}

#[test]
fn the_guard_allows_types_fields_comments_and_strings() {
    let fine = r##"
        //! calls no `ai::keychain::load_api_key` function
        /* ai::keychain::save_model in a /* nested */ block comment */
        use ai::keychain::{KeychainError, Persistence};
        use ai::chatgpt::store::SecretStoreError;
        fn f(p: ai::keychain::Persistence) -> Result<(), ai::keychain::KeychainError> {
            let s = "ai::keychain::load_api_key";
            let r = r#"keychain::save_model"#;
            let file = ai::keychain::SETTINGS_FILE;
            let k = self.keychain().load_api_key("anthropic");
            let me = Self { keychain, other };
            let c = '"';
            Ok(())
        }
    "##;
    assert_eq!(keychain_function_uses(&code_only(fine)), vec![]);
}
