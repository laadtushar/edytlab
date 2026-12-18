//! The server links no agent, no keychain and no HTTP stack of its own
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
fn no_agent_no_client_no_keychain_no_http_of_the_servers_own() {
    let all = crates(&tree(&["-e", "normal"]));
    // `ai` (providers, keychain, HTTP) and `mcp` (the client half) are not
    // dependencies; nor is a keychain, a websocket or a TLS stack of its own. (`hyper` is not
    // banned: `reqwest` brings it, and the next test pins how `reqwest` arrives.)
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

/// `tools` links `ml-pipeline`, which carries the model downloader and so
/// `reqwest` 0.12. No tool downloads (`local_model.rs`: "Nothing here
/// downloads anything"), and the server never calls the downloader, but the
/// crate is linked. What the test pins is that nothing else brings an HTTP
/// client: `reqwest` is reached only through `ml-pipeline`, and rmcp's own
/// (0.13) is not enabled.
#[test]
fn reqwest_is_reached_only_through_the_model_downloader() {
    let reverse = tree(&["-e", "normal", "-i", "reqwest", "--depth", "1"]);
    let mut names = crates(&reverse);
    names.sort();
    names.dedup();
    assert_eq!(names, ["ml-pipeline", "reqwest"], "{reverse}");
    assert!(
        !reverse.contains("reqwest v0.13"),
        "rmcp's HTTP client is linked:\n{reverse}"
    );
}
