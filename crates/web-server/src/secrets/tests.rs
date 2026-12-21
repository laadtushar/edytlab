use super::key_file::tests::{key_line, write_key_file};
use super::*;

const KEY: &str = "edytlab-test-provider-key-0123456789";
const OTHER_KEY: &str = "edytlab-other-test-key-abcdef";

fn keys(text: &str) -> MasterKeys {
    MasterKeys::parse(Path::new("keys"), text).unwrap()
}

fn sealed(text: &str) -> Arc<Secrets> {
    Arc::new(Secrets::new(SecretsBackend::Sealed(keys(text))))
}

fn file_bytes(cfg: &Path) -> String {
    std::fs::read_to_string(cfg.join(SECRETS_FILE)).unwrap()
}

#[test]
fn every_slot_round_trips_and_is_durable() {
    let dir = tempfile::tempdir().unwrap();
    let store = sealed(&key_line("k1", 1)).for_user("alice", dir.path().join("cfg"));
    assert_eq!(store.try_load_api_key("anthropic"), Ok(None));
    assert_eq!(store.try_load_active_provider(), Ok(None));

    assert_eq!(
        store.save_api_key("anthropic", KEY),
        Ok(Persistence::Durable)
    );
    assert_eq!(
        store.save_api_key("openai", OTHER_KEY),
        Ok(Persistence::Durable)
    );
    assert_eq!(
        store.save_active_provider("openai"),
        Ok(Persistence::Durable)
    );
    assert_eq!(
        store.save_model("openai", "gpt-x"),
        Ok(Persistence::Durable)
    );
    assert_eq!(
        store.save_effort("anthropic", ai::Effort::High),
        Ok(Persistence::Durable)
    );
    assert_eq!(store.persistence(), Persistence::Durable);

    // A new store over the same folder (a workspace made again after
    // eviction) reads it all back.
    let again = sealed(&key_line("k1", 1)).for_user("alice", dir.path().join("cfg"));
    assert_eq!(
        again.try_load_api_key("anthropic"),
        Ok(Some(KEY.to_owned()))
    );
    assert_eq!(again.load_api_key("openai"), Some(OTHER_KEY.to_owned()));
    assert_eq!(
        again.try_load_active_provider(),
        Ok(Some("openai".to_owned()))
    );
    assert_eq!(again.try_load_model("openai"), Ok(Some("gpt-x".to_owned())));
    assert_eq!(
        again.try_load_effort("anthropic"),
        Ok(Some(ai::Effort::High))
    );
    assert_eq!(again.load_effort("anthropic"), Some(ai::Effort::High));

    again.delete_api_key("anthropic").unwrap();
    again.delete_effort("anthropic").unwrap();
    assert_eq!(store.try_load_api_key("anthropic"), Ok(None));
    assert_eq!(store.try_load_effort("anthropic"), Ok(None));
    assert_eq!(
        store.try_load_api_key("openai"),
        Ok(Some(OTHER_KEY.to_owned()))
    );
    // Deleting what is not there is the state asked for.
    store.delete_api_key("groq").unwrap();
}

/// The file shows the format and the master key's id, and nothing a user
/// saved: no key, no provider, no model, no slot name.
#[test]
fn the_file_holds_nothing_in_clear() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    let store = sealed(&key_line("k1", 1)).for_user("alice", cfg.clone());
    store.save_api_key("anthropic", KEY).unwrap();
    store.save_active_provider("anthropic").unwrap();
    store.save_model("anthropic", "claude-model-name").unwrap();
    let bytes = file_bytes(&cfg);
    for clear in [
        KEY,
        "edytlab-test-provider",
        "anthropic",
        "claude-model-name",
        "api_key",
        "active_provider",
        "alice",
    ] {
        assert!(!bytes.contains(clear), "{clear} is in the file:\n{bytes}");
    }
    assert!(bytes.contains("\"key_id\": \"k1\""), "{bytes}");
    assert!(bytes.contains(FORMAT), "{bytes}");
}

/// Every save seals with a fresh nonce: two saves of the same map differ.
#[test]
fn no_two_saves_share_a_nonce() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    let store = sealed(&key_line("k1", 1)).for_user("alice", cfg.clone());
    let mut seen = std::collections::HashSet::new();
    for _ in 0..20 {
        store.save_api_key("anthropic", KEY).unwrap();
        let file: SealedFile = serde_json::from_str(&file_bytes(&cfg)).unwrap();
        assert!(seen.insert(file.slots.nonce), "a slots nonce repeated");
        assert!(
            seen.insert(file.data_key.nonce),
            "a data-key nonce repeated"
        );
    }
}

#[cfg(unix)]
#[test]
fn the_file_and_its_folder_are_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("u").join("alice").join("cfg");
    let store = sealed(&key_line("k1", 1)).for_user("alice", cfg.clone());
    store.save_api_key("anthropic", KEY).unwrap();
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&cfg.join(SECRETS_FILE)), 0o600);
    assert_eq!(mode(&cfg), 0o700);
    // No temporary file is left behind.
    let names: Vec<_> = std::fs::read_dir(&cfg)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, [SECRETS_FILE]);
}

/// A server started with another key file opens nothing, says so, and
/// writes nothing over the file it cannot read.
#[test]
fn a_wrong_master_key_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    sealed(&key_line("k1", 1))
        .for_user("alice", cfg.clone())
        .save_api_key("anthropic", KEY)
        .unwrap();
    let before = file_bytes(&cfg);

    // Same id, other bytes: the seal does not open.
    let wrong = sealed(&key_line("k1", 2)).for_user("alice", cfg.clone());
    let read = wrong.try_load_api_key("anthropic").unwrap_err();
    assert_eq!(read.reason(), UNREADABLE);
    assert_eq!(wrong.load_api_key("anthropic"), None);
    assert!(wrong.try_load_active_provider().is_err());
    assert!(wrong.try_load_model("anthropic").is_err());
    assert!(wrong.try_load_effort("anthropic").is_err());
    let write = wrong.save_api_key("anthropic", OTHER_KEY).unwrap_err();
    assert_eq!(write, SecretError::Failed(UNREADABLE.to_owned()));
    assert!(wrong.delete_api_key("anthropic").is_err());
    assert!(wrong.save_active_provider("openai").is_err());
    assert_eq!(file_bytes(&cfg), before, "a refused write changed the file");

    // A key file that no longer holds the id.
    let retired = sealed(&key_line("k2", 1)).for_user("alice", cfg.clone());
    assert_eq!(
        retired.try_load_api_key("anthropic").unwrap_err().reason(),
        UNREADABLE
    );
    assert!(retired.save_api_key("anthropic", OTHER_KEY).is_err());
    assert_eq!(file_bytes(&cfg), before);
}

/// Bob's folder holding Alice's file (a restore into the wrong place, or a
/// path bug) does not open as Bob's, so nobody is handed another's keys.
#[test]
fn a_file_moved_to_another_user_does_not_open() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = sealed(&key_line("k1", 1));
    let alice = dir.path().join("alice");
    let bob = dir.path().join("bob");
    secrets
        .for_user("alice", alice.clone())
        .save_api_key("anthropic", KEY)
        .unwrap();
    std::fs::create_dir_all(&bob).unwrap();
    std::fs::copy(alice.join(SECRETS_FILE), bob.join(SECRETS_FILE)).unwrap();
    let as_bob = secrets.for_user("bob", bob.clone());
    assert!(as_bob.try_load_api_key("anthropic").is_err());
    assert!(as_bob.save_api_key("openai", OTHER_KEY).is_err());

    // Nor does Alice's data key spliced into Bob's own file.
    std::fs::remove_file(bob.join(SECRETS_FILE)).unwrap();
    as_bob.save_api_key("openai", OTHER_KEY).unwrap();
    let a: SealedFile = serde_json::from_str(&file_bytes(&alice)).unwrap();
    let mut b: SealedFile = serde_json::from_str(&file_bytes(&bob)).unwrap();
    b.data_key = a.data_key;
    std::fs::write(bob.join(SECRETS_FILE), serde_json::to_vec(&b).unwrap()).unwrap();
    assert!(as_bob.try_load_api_key("openai").is_err());
}

/// Any change to the file's sealed parts is caught.
#[test]
fn an_edited_file_does_not_open() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    let secrets = sealed(&key_line("k1", 1));
    let store = secrets.for_user("alice", cfg.clone());
    store.save_api_key("anthropic", KEY).unwrap();

    let flip = |s: &str| {
        let mut bytes = b64().decode(s).unwrap();
        bytes[0] ^= 1;
        b64().encode(bytes)
    };
    type Edit = fn(&mut SealedFile, &dyn Fn(&str) -> String);
    let edits: [Edit; 5] = [
        |f, flip| f.slots.ciphertext = flip(&f.slots.ciphertext),
        |f, flip| f.slots.nonce = flip(&f.slots.nonce),
        |f, flip| f.data_key.ciphertext = flip(&f.data_key.ciphertext),
        |f, _| f.version = 2,
        |f, _| f.format = "something-else".into(),
    ];
    for edit in edits {
        let mut file: SealedFile = serde_json::from_str(&file_bytes(&cfg)).unwrap();
        edit(&mut file, &flip);
        std::fs::write(cfg.join(SECRETS_FILE), serde_json::to_vec(&file).unwrap()).unwrap();
        assert!(store.try_load_api_key("anthropic").is_err());
    }
    std::fs::write(cfg.join(SECRETS_FILE), b"not json").unwrap();
    assert!(store.try_load_api_key("anthropic").is_err());
    assert!(store.save_api_key("anthropic", KEY).is_err());
}

/// The rotation the key file's docs describe: a new key first, the old one
/// kept; a save, or `rewrap_all`, moves each user to the new key; then the
/// old one can go.
#[test]
fn a_master_key_rotates_without_losing_keys() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cfg = |user: &str| root.join("u").join(user).join("cfg");
    let old = sealed(&key_line("old", 1));
    for user in ["alice", "bob", "carol"] {
        old.for_user(user, cfg(user))
            .save_api_key("anthropic", KEY)
            .unwrap();
    }
    let both = format!("{}\n{}\n", key_line("new", 2), key_line("old", 1));
    let rotated = sealed(&both);
    // Old wraps still open.
    assert_eq!(
        rotated
            .for_user("alice", cfg("alice"))
            .try_load_api_key("anthropic"),
        Ok(Some(KEY.to_owned()))
    );
    // A save rewraps that user.
    rotated
        .for_user("alice", cfg("alice"))
        .save_model("anthropic", "m")
        .unwrap();
    let alice: SealedFile = serde_json::from_str(&file_bytes(&cfg("alice"))).unwrap();
    assert_eq!(alice.key_id, "new");

    // Carol's file was damaged; the others rewrap.
    std::fs::write(cfg("carol").join(SECRETS_FILE), b"{}").unwrap();
    let bob_slots_before: SealedFile = serde_json::from_str(&file_bytes(&cfg("bob"))).unwrap();
    let report = rewrap_all(&keys(&both), root).unwrap();
    assert_eq!(report.rewrapped, ["bob"]);
    assert_eq!(report.current, 1);
    assert_eq!(report.failed, [("carol".to_owned(), OpenError::Format)]);
    let bob: SealedFile = serde_json::from_str(&file_bytes(&cfg("bob"))).unwrap();
    assert_eq!(bob.key_id, "new");
    // Only the data key was sealed again.
    assert_eq!(bob.slots.ciphertext, bob_slots_before.slots.ciphertext);

    // The old key leaves; everyone still reads.
    let new_only = sealed(&key_line("new", 2));
    for user in ["alice", "bob"] {
        assert_eq!(
            new_only
                .for_user(user, cfg(user))
                .try_load_api_key("anthropic"),
            Ok(Some(KEY.to_owned())),
            "{user}"
        );
    }
    // Running it again changes nothing.
    let again = rewrap_all(&keys(&both), root).unwrap();
    assert!(again.rewrapped.is_empty());
    assert_eq!(again.current, 2);
}

#[test]
fn rewrap_all_names_a_key_the_file_no_longer_holds() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("u").join("alice").join("cfg");
    sealed(&key_line("gone", 1))
        .for_user("alice", cfg)
        .save_api_key("anthropic", KEY)
        .unwrap();
    let report = rewrap_all(&keys(&key_line("new", 2)), dir.path()).unwrap();
    assert_eq!(
        report.failed,
        [("alice".to_owned(), OpenError::UnknownKey("gone".into()))]
    );
    // An empty data root is nothing to do.
    let empty = tempfile::tempdir().unwrap();
    assert_eq!(
        rewrap_all(&keys(&key_line("new", 2)), empty.path()).unwrap(),
        Rewrapped::default()
    );
}

/// ADR 0013 §5: addresses are fixed, Ollama and the ChatGPT plan are not
/// offered, and what is refused writes nothing.
#[test]
fn the_hosted_version_fixes_addresses_and_providers() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    let store = sealed(&key_line("k1", 1)).for_user("alice", cfg.clone());
    assert_eq!(
        store.save_base_url("anthropic", "http://169.254.169.254/"),
        Err(SecretError::Failed(BASE_URL_FIXED.to_owned()))
    );
    assert_eq!(store.delete_base_url("anthropic"), Ok(()));
    assert_eq!(store.load_base_url("anthropic"), None);
    assert_eq!(store.try_load_base_url("anthropic"), Ok(None));
    assert_eq!(
        store.save_chatgpt_refresh_token("RT"),
        Err(SecretError::Failed(CHATGPT_NOT_OFFERED.to_owned()))
    );
    assert_eq!(store.delete_chatgpt_refresh_token(), Ok(()));
    assert_eq!(store.try_load_chatgpt_refresh_token(), Ok(None));
    for provider in [ai::provider::OLLAMA_ID, ai::provider::CHATGPT_ID, "made-up"] {
        let refused = store.save_active_provider(provider).unwrap_err();
        assert!(refused.to_string().contains("not offered"), "{refused}");
        assert!(store.save_api_key(provider, KEY).is_err());
        assert!(store.save_model(provider, "m").is_err());
        assert!(store.save_effort(provider, ai::Effort::Low).is_err());
        assert_eq!(store.try_load_api_key(provider), Ok(None));
    }
    assert!(!cfg.join(SECRETS_FILE).exists(), "a refusal wrote the file");
    // Every provider the hosted version offers is a shipped one.
    for provider in WEB_PROVIDERS {
        assert!(ai::SUPPORTED_PROVIDER_IDS.contains(provider), "{provider}");
        store.save_api_key(provider, KEY).unwrap();
    }
}

#[test]
fn dev_mode_keeps_the_same_slots_in_clear_in_its_own_file() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    let dev = Arc::new(Secrets::new(SecretsBackend::DevPlain));
    let store = dev.for_user("dev", cfg.clone());
    store.save_api_key("anthropic", KEY).unwrap();
    store.save_active_provider("anthropic").unwrap();
    assert!(store.save_base_url("anthropic", "http://x").is_err());
    assert_eq!(
        dev.for_user("dev", cfg.clone())
            .try_load_api_key("anthropic"),
        Ok(Some(KEY.to_owned()))
    );
    assert!(cfg.join(DEV_SECRETS_FILE).exists());
    assert!(!cfg.join(SECRETS_FILE).exists());
    // A sealed server never reads the dev file as its own.
    let sealed_store = sealed(&key_line("k1", 1)).for_user("dev", cfg);
    assert_eq!(sealed_store.try_load_api_key("anthropic"), Ok(None));
}

#[test]
fn the_server_starts_only_with_a_store_it_can_stand_behind() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("data");
    std::fs::create_dir_all(&root).unwrap();
    let key = write_key_file(dir.path(), "keys", &key_line("k1", 1), 0o600);

    // Real sign-in: a key file is required.
    let err = backend_for(false, None, Some(&root)).unwrap_err();
    assert!(err.contains("--secrets-key-file"), "{err}");
    assert!(backend_for(false, None, None).is_err());
    // A key file needs a data root.
    assert!(backend_for(true, Some(&key), None).is_err());
    assert!(backend_for(false, Some(&key), None).is_err());
    // The key file's own refusals stop the start.
    let missing = backend_for(false, Some(&dir.path().join("absent")), Some(&root)).unwrap_err();
    assert!(missing.contains("could not be read"), "{missing}");
    let inside = write_key_file(&root, "keys", &key_line("k1", 1), 0o600);
    let err = backend_for(false, Some(&inside), Some(&root)).unwrap_err();
    assert!(err.contains("inside the data root"), "{err}");
    #[cfg(unix)]
    {
        let open = write_key_file(dir.path(), "open", &key_line("k1", 1), 0o644);
        let err = backend_for(false, Some(&open), Some(&root)).unwrap_err();
        assert!(err.contains("chmod 600"), "{err}");
    }

    assert!(matches!(
        backend_for(false, Some(&key), Some(&root)),
        Ok(Some(SecretsBackend::Sealed(_)))
    ));
    assert!(matches!(
        backend_for(true, Some(&key), Some(&root)),
        Ok(Some(SecretsBackend::Sealed(_)))
    ));
    assert!(matches!(
        backend_for(true, None, Some(&root)),
        Ok(Some(SecretsBackend::DevPlain))
    ));
    assert!(matches!(backend_for(true, None, None), Ok(None)));
}
