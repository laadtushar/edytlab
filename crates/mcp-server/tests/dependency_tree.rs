//! The server links no agent, no keychain and no HTTP stack at all
//! (ADR 0010, "Where it lives").

use std::process::Command;

fn tree(args: &[&str]) -> String {
    // Cargo sets `CARGO` while compiling a test, so it is read at compile time.
    let out = Command::new(env!("CARGO"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["tree", "-p", "mcp-server", "--offline", "--prefix", "none"])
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
fn no_agent_no_client_no_keychain_no_tls_stack() {
    let all = crates(&tree(&["-e", "normal"]));
    // `ai` (providers, keychain, HTTP) and `mcp` (the client half) are not
    // dependencies; nor is a keychain, a websocket or a TLS stack of its own.
    for banned in [
        "ai",
        "mcp",
        "keyring",
        "tungstenite",
        "ureq",
        "native-tls",
        "openssl",
    ] {
        assert!(!all.iter().any(|c| c == banned), "{banned} is in the tree");
    }
}

/// No HTTP client at all. `tools` links `ml-pipeline` for the model catalog
/// and `models::cached`, but its model downloader (and so `reqwest`) is behind
/// `ml-pipeline`'s `download` feature, which only the desktop app turns on. No
/// tool downloads (`local_model.rs`: "Nothing here downloads anything"). rmcp's
/// own HTTP client (`reqwest` 0.13) is not enabled either.
#[test]
fn no_http_client_is_linked() {
    let all = crates(&tree(&["-e", "normal"]));
    for banned in ["reqwest", "hyper", "hyper-util", "rustls", "tokio-rustls"] {
        assert!(!all.iter().any(|c| c == banned), "{banned} is in the tree");
    }
}
