//! `edytlab-server` links no OS keychain, no Tauri and no rmcp (ADR 0013,
//! "How we will know").
//!
//! `keyring` is kept out by `ai`'s `os-keychain` feature, which `app-core`
//! leaves off (`crates/ai/Cargo.toml`): a dependency that takes `ai` with its
//! defaults turns it back on and fails this test. Cargo resolves features for
//! the packages it builds, so the tree is read for this package alone, which
//! is how the server is built for deployment (`cargo build -p web-server`); a
//! `--workspace` build unifies features with the desktop app and links the
//! keychain anyway.

use std::process::Command;

fn tree(args: &[&str]) -> String {
    // Cargo sets `CARGO` while compiling a test, so it is read at compile time.
    let out = Command::new(env!("CARGO"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["tree", "-p", "web-server", "--offline", "--prefix", "none"])
        .args(args)
        .output()
        .expect("run cargo tree");
    assert!(
        out.status.success(),
        "cargo tree failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn crates(listing: &str) -> Vec<String> {
    listing
        .lines()
        .filter_map(|l| l.split_whitespace().next().map(str::to_string))
        .collect()
}

#[test]
fn no_keychain_no_tauri_no_rmcp() {
    // Every target, so a macOS- or Windows-only path in counts too.
    let all = crates(&tree(&["-e", "normal", "--target", "all"]));
    for banned in ["keyring", "tauri", "rmcp"] {
        assert!(!all.iter().any(|c| c == banned), "{banned} is in the tree");
    }
}
