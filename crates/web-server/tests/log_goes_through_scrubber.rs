//! #1361: every line the hosted server logs goes through
//! `log_scrub::ScrubbingWriter`, which swaps user ids for per-process tags.
//! A direct write to stdout or stderr would skip it, so none is allowed in
//! `src/` outside `main.rs` (startup lines and the operator's
//! `--rewrap-secrets` output, before any user reaches the server) and
//! `log_scrub.rs` (the writer itself). Owner-approved guard (decision card,
//! 2026-12-23).

use std::path::{Path, PathBuf};

/// Files that may write to the terminal themselves, and why.
const ALLOWED: &[&str] = &[
    // Startup refusals and the operator's offline `--rewrap-secrets` report.
    "main.rs",
    // The scrubbing writer and the scrubbed panic hook.
    "log_scrub.rs",
];

/// Ways to reach the terminal without `tracing`: the print macros, the
/// standard streams however they are named (`stderr`, `Stderr`), and
/// the file descriptors behind them (`from_raw_fd(2)`, `/dev/stderr`).
/// Clippy's `print_stderr`/`print_stdout` lints were weighed and not used:
/// they see only the macros, which this list already holds, and none of
/// the other ways in (#1361 security review).
const DIRECT: &[&str] = &[
    "println!",
    "eprintln!",
    "print!(",
    "eprint!(",
    "dbg!(",
    // Bare words, so a renamed import (`use std::io::stderr as e`) is
    // caught at the `use`.
    "stdout",
    "stderr",
    "Stdout",
    "Stderr",
    "STDOUT_FILENO",
    "STDERR_FILENO",
    "from_raw_fd",
    "borrow_raw",
    "/dev/stdout",
    "/dev/stderr",
    "/dev/tty",
    "/dev/fd",
    "/proc/self/fd",
    "libc::write",
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("src/ is readable") {
        let path = entry.expect("a directory entry").path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The file's text with every `#[cfg(test)]` item (a test module, a test
/// helper) blanked out and `//` comments dropped: a test may print, and a
/// comment may name a macro. Blanked text keeps its newlines, so line
/// numbers still match the file. Code after a test module is scanned.
fn code_of(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut keep = vec![true; bytes.len()];
    let mut from = 0;
    while let Some(at) = text[from..].find("#[cfg(test)]") {
        let start = from + at;
        let end = item_end(bytes, start + "#[cfg(test)]".len());
        keep[start..end].iter_mut().for_each(|k| *k = false);
        from = end;
    }
    let code: String = text
        .char_indices()
        .map(|(i, c)| if keep[i] || c == '\n' { c } else { ' ' })
        .collect();
    code.lines()
        .map(|line| line.split("//").next().unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Where the item that starts at `i` ends: just past its `;`, or past the
/// `}` that closes its first block. Braces inside string and char literals
/// are not counted; a file that does not close the block runs to its end,
/// which can only make the scan find more, never less.
fn item_end(bytes: &[u8], mut i: usize) -> usize {
    let mut depth = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => i = string_end(bytes, i),
            b'\'' if bytes.get(i + 2) == Some(&b'\'') => i += 2,
            b'\'' if bytes.get(i + 1) == Some(&b'\\') => {
                while i + 1 < bytes.len() && bytes[i + 1] != b'\'' {
                    i += 1;
                }
                i += 1;
            }
            b'{' => depth += 1,
            b'}' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            b';' if depth == 0 => return i + 1,
            _ => {}
        }
        i += 1;
    }
    bytes.len()
}

/// The index of the closing `"` of the string literal opening at `i`, raw
/// strings (`r#"…"#`) included.
fn string_end(bytes: &[u8], i: usize) -> usize {
    let mut hashes = 0;
    let mut j = i;
    while j > 0 && bytes[j - 1] == b'#' {
        hashes += 1;
        j -= 1;
    }
    let raw = j > 0 && bytes[j - 1] == b'r';
    let mut k = i + 1;
    while k < bytes.len() {
        if raw {
            if bytes[k] == b'"' && bytes[k + 1..].iter().take(hashes).all(|&b| b == b'#') {
                return k + hashes;
            }
        } else if bytes[k] == b'\\' {
            k += 1;
        } else if bytes[k] == b'"' {
            return k;
        }
        k += 1;
    }
    bytes.len()
}

#[test]
fn no_server_code_writes_to_the_terminal_past_the_scrubber() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    assert!(files.len() > 10, "found only {} files in src/", files.len());
    let mut found = Vec::new();
    for file in &files {
        let rel = file.strip_prefix(&src).expect("under src/");
        if ALLOWED.iter().any(|a| rel == Path::new(a)) {
            continue;
        }
        let code = code_of(&std::fs::read_to_string(file).expect("readable"));
        for (n, line) in code.lines().enumerate() {
            for direct in DIRECT {
                if line.contains(direct) {
                    found.push(format!("{}:{}: {direct}", rel.display(), n + 1));
                }
            }
        }
    }
    assert!(
        found.is_empty(),
        "log through `tracing`, so the line is scrubbed of user ids (#1361):\n{}",
        found.join("\n")
    );
}

#[test]
fn the_server_logs_only_through_the_scrubber() {
    let main = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/main.rs"))
        .expect("main.rs is readable");
    let main = code_of(&main);
    assert!(
        main.contains("log_scrub::init()"),
        "the key is made at startup"
    );
    assert!(
        main.contains("log_scrub::scrub_panics()"),
        "panics are scrubbed"
    );
    assert_eq!(
        main.matches(".with_writer(").count(),
        1,
        "one subscriber writer"
    );
    assert!(
        main.contains(".with_writer(web_server::log_scrub::ScrubbingWriter::stderr())"),
        "the subscriber writes through the scrubber"
    );
}

fn hits(text: &str) -> Vec<String> {
    code_of(text)
        .lines()
        .filter(|l| DIRECT.iter().any(|d| l.contains(d)))
        .map(|l| l.trim().to_owned())
        .collect()
}

#[test]
fn the_scan_sees_a_direct_write() {
    // A planted line is found, a comment is not.
    assert_eq!(
        hits("fn f() {\n    // eprintln!(\"no\")\n    eprintln!(\"{user}\");\n}\n"),
        ["eprintln!(\"{user}\");"]
    );
    // The security review's ways past the first version (#1361).
    for planted in [
        "use std::io::{stderr, Write}; fn f() { let _ = writeln!(stderr(), \"x\"); }",
        "use std::io::stdout as out; fn f() { let _ = std::io::Write::write(&mut out(), b\"x\"); }",
        "fn f() { let mut e = unsafe { std::fs::File::from_raw_fd(2) }; }",
        "fn f() { let e = std::fs::OpenOptions::new().write(true).open(\"/dev/stderr\"); }",
    ] {
        assert!(!hits(planted).is_empty(), "missed: {planted}");
    }
}

#[test]
fn only_the_test_item_is_skipped() {
    let text = "fn a() {}\n#[cfg(test)]\nmod tests {\n    fn t() { println!(\"}\"); }\n}\nfn b() { eprintln!(\"after\"); }\n#[cfg(test)]\nuse std::io::stderr;\nfn c() { dbg!(1); }\n";
    assert_eq!(
        hits(text),
        ["fn b() { eprintln!(\"after\"); }", "fn c() { dbg!(1); }"]
    );
    // Line numbers still match the file.
    assert_eq!(code_of(text).lines().count(), text.lines().count());
}
