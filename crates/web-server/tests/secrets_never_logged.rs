//! No user's API key reaches a log line, an error or a `Debug` (#1185).
//!
//! Its own test binary: `tracing` caches whether a call site has a
//! subscriber, and a test on another thread of the same binary can cache
//! "none" before this one installs its capturing subscriber.

use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};

use app_core::secrets::SecretStore;
use base64::Engine;
use web_server::secrets::{rewrap_all, MasterKeys, Secrets, SecretsBackend, SECRETS_FILE};

const KEY: &str = "edytlab-test-provider-key-0123456789";

fn key_line(id: &str, fill: u8) -> String {
    format!(
        "{id} {}",
        base64::engine::general_purpose::STANDARD.encode([fill; 32])
    )
}

fn sealed(text: &str) -> Arc<Secrets> {
    let keys = MasterKeys::parse(Path::new("keys"), text).unwrap();
    Arc::new(Secrets::new(SecretsBackend::Sealed(keys)))
}

/// A writer that keeps every log line.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Captured {
    type Writer = Captured;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// Every log line, at every level, through saves, reads and each failure
/// path, holds no key, no key-file text and no wrapped data key; and no
/// error or `Debug` the store hands out does either.
#[test]
fn no_key_reaches_a_log_line_an_error_or_a_debug() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cfg = root.join("u").join("alice").join("cfg");
    let master_line = key_line("k1", 1);
    let master_b64 = master_line.split_whitespace().nth(1).unwrap().to_owned();
    let logs = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .finish();
    tracing::subscriber::set_global_default(subscriber).unwrap();

    let mut shown = Vec::new();
    let secrets = sealed(&master_line);
    let store = secrets.for_user("alice", cfg.clone());
    store.save_api_key("anthropic", KEY).unwrap();
    // A successful read hands the key to the core by design; it is checked
    // here and left out of `shown`.
    assert_eq!(
        store.try_load_api_key("anthropic"),
        Ok(Some(KEY.to_owned()))
    );
    shown.push(format!("{store:?} {secrets:?}"));
    // Every failure path logs.
    let wrong = sealed(&key_line("k1", 2)).for_user("alice", cfg.clone());
    shown.push(format!("{:?}", wrong.try_load_api_key("anthropic")));
    shown.push(format!("{:?}", wrong.save_api_key("anthropic", KEY)));
    shown.push(format!(
        "{}",
        wrong.save_api_key("anthropic", KEY).unwrap_err()
    ));
    let retired = sealed(&key_line("k9", 3)).for_user("alice", cfg.clone());
    shown.push(format!("{:?}", retired.try_load_api_key("anthropic")));
    let keys = MasterKeys::parse(Path::new("keys"), &key_line("k9", 3)).unwrap();
    shown.push(format!("{:?}", rewrap_all(&keys, root)));

    let file: serde_json::Value =
        serde_json::from_slice(&std::fs::read(cfg.join(SECRETS_FILE)).unwrap()).unwrap();
    let wrapped = file["data_key"]["ciphertext"].as_str().unwrap().to_owned();
    let logs = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(
        logs.contains("could not be opened"),
        "no failure was logged: {logs}"
    );
    assert!(logs.contains("alice"), "{logs}");
    let shown = shown.join("\n");
    for secret in [
        KEY,
        "edytlab-test-provider",
        master_b64.as_str(),
        wrapped.as_str(),
    ] {
        assert!(!logs.contains(secret), "{secret} is in the logs:\n{logs}");
        assert!(
            !shown.contains(secret),
            "{secret} is in an error or Debug:\n{shown}"
        );
    }
}
