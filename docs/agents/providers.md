# LLM providers and the keychain

Read before touching a provider, the tool list a request carries, the session block in the system prompt, or a keychain or provider-settings slot.

## Providers and the tool set

- Multi-provider LLM support: Anthropic, OpenRouter, OpenAI, Groq, Gemini and Ollama (local, no key), and the ChatGPT plan (`chatgpt`, #474: Sign in with ChatGPT, a preview; `docs/agents/chatgpt.md`).
- The `LlmProvider` trait in `crates/ai/src/provider.rs` is the extension point: request serialization + SSE parsing are per-provider. So is how much of the tool list a request carries (`tool_set()`).
- Every provider except Ollama sends all permitted tools, and Anthropic must, for its prompt cache.
- Ollama sends `ToolSet::Slim` (`crates/ai/src/tool_selection.rs`):
  - a core list plus the tools the message names, the assistant just proposed or the user named earlier, compacted, within a byte budget, picked once per turn;
  - the names of the rest in one line of the system prompt so the model knows they exist, space-separated and a run of five sharing a first word written `prefix_{a,b,…}`;
  - when the session block had to be cut, `list_session` is pinned into the set outside the tool budget, so the model can page through what the block left out (#618).
- `crates/ai/tests/request_size.rs` bounds the slim request and ratchets the full one's system and tool sizes (`cargo test -p ai --test request_size -- --nocapture` prints them).

## The session block

- The session block in the system prompt (`crates/ai/src/session_context.rs`: head, tracks, buses, master chain, selection, markers) is written within a byte budget (`block_budget`, #573):
  - `SESSION_BLOCK_MAX_BYTES` (8,000 B) for a provider sent every tool;
  - `SLIM_SESSION_BLOCK_MAX_BYTES` (2,300 B) for Ollama, whose block also shares the request with the tools (what it takes past `SLIM_SESSION_ALLOWANCE_BYTES` comes off the slim tool budget).
- A session that fits is written in full. One that does not has its track, bus and marker lists cut, and each cut list ends with a line that says how many were left out and names `list_session`.
- `list_session` (`crates/tools/src/tool/list_session.rs`, read-only so Plan first never holds it) pages through the same lines: `tools::session_lines` writes them once for both, so the block and the tool cannot disagree (#618, #634).
- `crates/ai/tests/request_size.rs` runs a thirty-track and a two-hundred-track session and holds every session's first request `SESSION_HEADROOM_BYTES` under the bound, so a change that grows the block, a tool schema or the names line moves those numbers: run it.

## Keychain and provider settings

Provider slots live in two homes (#734, ADR 0009; `crates/ai/src/keychain/os.rs`), behind `ai`'s default `os-keychain` feature: `app-core` takes `ai` without it, so `edytlab-server` links no `keyring` and has only the store-neutral types in `keychain/mod.rs`, while the desktop app and the CLI turn it on through their own `ai` dependency. A new slot goes in `Field` (`is_secret` picks its home), never as an item of its own.

### Secrets: one keychain item

- The secrets are `<provider_id>_api_key` for each hosted provider and `chatgpt_refresh_token` (the sign-in's refresh token, `ai::keychain::try_load_chatgpt_refresh_token` and its `save_` / `delete_`).
- They are the entries of ONE keychain item (service `app.edytlab.desktop`, account `secrets`, a JSON map from slot name to value).
- The reason: macOS asks for the login password once per existing item an app reads when the item's access list does not name that exact build, and the installers are ad-hoc signed (#386), so every update is a new build. One item is at most one prompt per launch (and one Secret Service unlock on Linux, #527).
- The item is read once per process and cached. Every save and delete first reads the item itself again (a second process may have changed it), then updates the item and the cache together under the one lock that also serialises all keychain I/O, so a key save and a token refresh cannot lose each other.
- The item is written as UTF-8 bytes (`set_secret`).
- The reserved entry `__migrated` marks a finished migration (a marked item is never overridden by a leftover per-slot item).
- A kernel-keyring copy is merged into the durable item key by key.
- A failed (`PlatformFailure`) read is remembered for ten seconds (or until a save).
- An MCP `<keychain:slot>` that is not a provider id is read on demand from the user's own `<slot>_api_key` item.
- A secret's `serde_json` parse error is never kept (it quotes the value).
- The ChatGPT refresh token's slot belongs to the sign-in (`chatgpt.rs`'s `KeychainTokenStore`), not to a provider.

### Non-secrets: `provider-settings.json`

- The non-secrets are `active_provider`, `<provider_id>_model`, `<provider_id>_base_url`, `<provider_id>_effort` (the ChatGPT plan has no key or base-URL slot: it has `chatgpt_model` and `chatgpt_effort`).
- They are in `provider-settings.json` (`{ "version": 1, "active_provider", "providers": { "<id>": { "model", "base_url", "effort" } } }`) in the app config dir, written as a temp file renamed over the old one, never holding a secret. A save of one makes no keychain call and answers `Durable`.
- `ai::keychain::set_settings_dir` registers that dir once (absolute path only, first call stands, like `ml_pipeline::runtime::set_bundle_dir`), in `lib.rs` setup before anything reads the keychain. Until it is called every `ai::keychain` function answers with an error (the CLI never reads the keychain; a test registers a temp dir, or builds a `Store` over fake `Slot`s as `keychain/layout_tests.rs` does).

### Migration from per-slot items

The slot names are the per-slot accounts earlier builds used (Anthropic's is `anthropic_api_key`), which is what the migration reads. When `provider-settings.json` is missing, the first call:

1. reads each legacy item;
2. writes the `secrets` item and reads it back;
3. writes the file (last, so its presence means the migration finished) and reads it back;
4. only then deletes the legacy items it found.

Any failure keeps every legacy item and the process runs on them as before (the `Legacy` layout), with the next launch retrying. A migration also waits while the Secret Service cannot be reached or when the new item could only be saved to the kernel keyring, and a refused read is the caller's answer and asked for again.

### Persistence on Linux

- On Linux the store is the Secret Service (GNOME Keyring, KWallet or KeePassXC), with the kernel keyring as the fallback for the current boot only when none is running.
- `get_keychain_persistence` reports which applies and the app shows a banner (#394).

### One module owns the slots' callers (ADR 0005, #716; `crates/app-core/src/agent_settings.rs`)

- `AgentSettings` (held by `Workspace`) is the in-memory copy (the active provider, its key, each provider's chosen model, the failure startup kept and `keychain_refused`) and the startup state the reads wait on.
- The keychain and the settings file sit behind the `SecretStore` trait (`crates/app-core/src/secrets.rs`, ADR 0013 §3): every slot the core touches, the ChatGPT refresh token's included (`chatgpt::StoreTokenSlot` adapts it for the sign-in), and `persistence()`, which `get_keychain_persistence` answers from.
- The core holds no real store and calls no `ai::keychain` function (its settings folder and cache are process-wide, ADR 0013 §1).
  - The desktop's `OsKeychain` (`apps/desktop/src-tauri/src/keychain.rs`) is handed over in `lib.rs::run` with `Workspace::with_secrets`.
  - A bare `Workspace::new()` has `secrets::Unconfigured`, which refuses every write and every strict read (so `has_api_key` rejects and a save fails, never answering as kept).
  - The module's tests use an in-memory adapter, so a test needs no Tauri and no OS keychain.
- **Errors and types.** Writes fail with app-core's own `SecretError` (`TooLong` or the store's text), converted from `keyring::Error` once per write in `OsKeychain`, through `SecretError::from_os` and `ai`'s `SecretStoreError`, so `app-core` does not depend on `keyring`. Strict reads keep `ai::keychain::KeychainError` and saves `ai::keychain::Persistence` (neither holds a `keyring` type). A new store answers in these and never names `keyring`.
- **The one write** is `save_provider_settings({ provider, key?, model?, base_url?, effort? })` (`agent_settings::save`). It:
  1. waits for startup;
  2. checks every field (and the ChatGPT plan's rules: signed in to be saved, never a key or an address) before writing anything;
  3. writes key, address, level, provider, model in that order;
  4. makes the provider the active one;
  5. rebuilds the agent **once**;
  6. answers **once** with `{ persistent, reason }` (session-only if any write fell back, with the first reason; #539), so a service that went away after launch is not silent: Settings shows the banner's text (`lib/keychainNotice.ts`) and holds the dialog open on **Continue**.
- A new field goes in `SettingsChange`, `validate` and `write_all`, not in a command of its own.
- **Reads** (`get_active_provider`, `get_active_model`, `get_base_url_for`, `get_effort_for`, `has_api_key`, `has_api_key_for`, the key and address `list_models_for` reads) go through the module, wait inside it for startup, and say why when the keychain could not be read: `has_api_key` rejects rather than answering `false`, which is not the same (#394).
- **One producer of the agent's configuration.** `rebuild_agent*` are private to the module, and everything else asks through `reapply` / `reapply_soon` / `reapply_if_missing` (a profile, a project, the ChatGPT sign-in), so no command outside the module touches a slot or builds an agent.
- **Refused keychain.** After a startup the keychain refused (`AgentSettings::keychain_refused`), no agent is built and the keychain is not read until a save that goes through lifts the refusal; `send_message` says why.
