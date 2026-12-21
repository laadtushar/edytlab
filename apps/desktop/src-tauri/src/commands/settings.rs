//! Provider settings, API keys, and the provider and model the agent runs on (ADR 0005).

use serde::Serialize;
use tauri::State;

use crate::state::Workspace;

use super::*;

pub use crate::agent_settings::KeychainPersistenceDto;

// ---------------------------------------------------------------------------
// Provider settings: one save (ADR 0005)
// ---------------------------------------------------------------------------

/// Save settings for one provider, make it the active provider and rebuild the
/// agent once. Every field but `provider` is optional: an absent one is left as
/// it is, and an empty `base_url` or `effort` clears the setting (the
/// provider's own address, the model's own level), which is what the window
/// sends for an emptied field.
///
/// Answers once with where the saves landed (see [`KeychainPersistenceDto`]):
/// `persistent: false` if any fell back to the kernel keyring because no Secret
/// Service could be reached, so it will not survive a reboot. The values are
/// saved either way. Nothing is written if any field is refused, and the
/// ChatGPT plan is refused unless it is signed in, or with a key or an address.
/// See [`crate::agent_settings::save`].
#[tauri::command]
pub async fn save_provider_settings(
    state: State<'_, Workspace>,
    provider: String,
    key: Option<String>,
    model: Option<String>,
    base_url: Option<String>,
    effort: Option<String>,
) -> CmdResult<KeychainPersistenceDto> {
    crate::agent_settings::save(
        &state,
        crate::agent_settings::SettingsChange {
            provider,
            key,
            model,
            base_url,
            effort,
        },
    )
    .await
}

// ---------------------------------------------------------------------------
// Base URL override
// ---------------------------------------------------------------------------

/// Read a provider's base-URL override, or `None` when it uses the
/// built-in one. Rejects when the keychain could not be read, and without
/// reading after a startup it refused: see [`crate::agent_settings::base_url`].
#[tauri::command]
pub async fn get_base_url_for(
    state: State<'_, Workspace>,
    provider: String,
) -> CmdResult<Option<String>> {
    crate::agent_settings::base_url(&state, &provider).await
}

/// The URL a provider ships with, so the UI can show it as a placeholder
/// rather than hardcoding six strings that would drift.
#[tauri::command]
pub async fn default_base_url_for(provider: String) -> CmdResult<String> {
    Ok(ai::validate::provider_for(&provider).base_url().to_string())
}

// ---------------------------------------------------------------------------
// Reasoning effort
// ---------------------------------------------------------------------------

/// Read a provider's reasoning effort as its wire string (`"low"`,
/// `"medium"`, `"high"`, `"xhigh"` or `"max"`), or `None` for the
/// model's own default.
///
/// Rejects when the keychain could not be read, for the reason
/// [`get_base_url_for`] gives (#497), and without reading it after a
/// startup the keychain refused, for the reason it gives.
#[tauri::command]
pub async fn get_effort_for(
    state: State<'_, Workspace>,
    provider: String,
) -> CmdResult<Option<String>> {
    crate::agent_settings::effort(&state, &provider).await
}

// ---------------------------------------------------------------------------
// has_api_key / clear_api_key / test_api_key
// ---------------------------------------------------------------------------

/// Whether the active provider has what it needs (a stored key, or none
/// required): see [`crate::agent_settings::has_api_key`].
///
/// Used by the frontend on mount to decide whether to render the M13
/// blocking-modal first-launch flow. Rejects when the keychain could not be
/// read (locked, access denied, no service). That is not the same as `false`:
/// `false` sends the user to enter a key, which on a locked keyring they
/// already have (#394).
#[tauri::command]
pub async fn has_api_key(state: State<'_, Workspace>) -> CmdResult<bool> {
    crate::agent_settings::has_api_key(&state).await
}

/// Whether a key is stored for `provider`. The Settings UI uses this
/// when the user toggles the provider picker, so we can show "configured"
/// vs "needs a key" without forcing a save.
///
/// Rejects when the keychain could not be read, which is not the same as
/// `false`; Settings shows the reason where it shows other save errors.
#[tauri::command]
pub async fn has_api_key_for(state: State<'_, Workspace>, provider: String) -> CmdResult<bool> {
    crate::agent_settings::has_api_key_for(&state, &provider).await
}

/// Whether settings and keys saved now survive a reboot.
///
/// Always persistent on macOS and Windows. On Linux it is not while no
/// Secret Service (GNOME Keyring, KWallet, KeePassXC) answers, and the
/// frontend says so once instead of letting the Welcome screen be the
/// first the user hears of it (#394).
///
/// Asks the state's secret store (ADR 0013, §3), the OS keychain here.
#[tauri::command]
pub async fn get_keychain_persistence(
    state: State<'_, Workspace>,
) -> CmdResult<KeychainPersistenceDto> {
    Ok(state.agent_settings.keychain().persistence().into())
}

/// Remove the stored API key for `provider` and, when it is the active
/// provider, tear down the agent: after this call the app behaves as if it had
/// just launched with no key configured for it (M13 acceptance criterion #3),
/// with no restart.
#[tauri::command]
pub async fn clear_api_key_for(state: State<'_, Workspace>, provider: String) -> CmdResult<()> {
    crate::agent_settings::clear_key(&state, &provider).await
}

/// Probe an API key with a 1-token Messages call against the *active*
/// provider's endpoint. Used by the Settings "Test" button. The key is
/// *not* persisted by this command — that's `save_provider_settings`' job.
/// Validation runs in Rust so the proposed key never has to leave the
/// trusted process.
///
/// On 200 returns `Ok(())`; on any other response or transport failure
/// returns `Err("<status> <body>")` (e.g. `"401 invalid x-api-key"`),
/// matching M13 acceptance criterion #2.
#[tauri::command]
pub async fn test_api_key(state: State<'_, Workspace>, key: String) -> CmdResult<()> {
    let provider_id = state.agent_settings.active_provider_id();
    ai::validate::test_api_key_for(&provider_id, &key).await
}

/// Mirror of [`ai::validate::ProbeReport`] for the IPC boundary. Kept
/// as its own struct so the TS bindings stay self-contained, in the
/// same way [`ModelInfoDto`] does.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeReportDto {
    pub model: String,
    pub tools_ok: bool,
    pub detail: Option<String>,
    /// The provider has no such model; `tools_ok` is false then and
    /// `detail` is empty. Serialised as `modelUnavailable`.
    pub model_unavailable: bool,
}

impl From<ai::validate::ProbeReport> for ProbeReportDto {
    fn from(r: ai::validate::ProbeReport) -> Self {
        Self {
            model: r.model,
            tools_ok: r.tools_ok,
            detail: r.detail,
            model_unavailable: r.model_unavailable,
        }
    }
}

/// Probe an API key against `provider`'s endpoint. The Settings UI
/// uses this when the user picks a provider — the test should be run
/// against the chosen provider, not the currently-active one.
///
/// `base_url` and `model` are the values currently on screen. They are
/// passed rather than read from the keychain because TEST exists to
/// check settings *before* they are saved; probing the saved endpoint
/// would report on a server the user is not about to use.
///
/// `Err` still means unreachable or rejected. `Ok` now distinguishes
/// two states via `tools_ok`: a model that calls tools, and one that
/// connects but will fail on the first edit.
#[tauri::command]
pub async fn test_api_key_for(
    state: State<'_, Workspace>,
    provider: String,
    key: String,
    base_url: Option<String>,
    model: Option<String>,
) -> CmdResult<ProbeReportDto> {
    // The ChatGPT plan is tested with its session, not a key or an address
    // (`key` and `base_url` are ignored), and on a provider of its own, so
    // the ladder it may step down and the levels it reads cannot change a
    // turn that is running.
    if crate::agent_settings::is_session_provider(&provider) {
        state.agent_settings.startup_reads_settled().await;
        return state
            .chatgpt
            .probe(model, crate::chatgpt::run_probe)
            .await
            .map(ProbeReportDto::from);
    }
    ai::validate::probe_provider_for(&provider, &key, base_url.as_deref(), model.as_deref())
        .await
        .map(ProbeReportDto::from)
}

// ---------------------------------------------------------------------------
// Provider selection
// ---------------------------------------------------------------------------

/// Stable list of provider ids the app supports. Surfaces directly to
/// the frontend; mirror this in the Settings picker.
#[tauri::command]
pub async fn list_providers() -> CmdResult<Vec<String>> {
    Ok(ai::SUPPORTED_PROVIDER_IDS
        .iter()
        .map(|s| (*s).to_string())
        .collect())
}

/// The active provider id. Defaults to `"anthropic"` for back-compat when no
/// preference has been recorded yet. Rejects while startup's keychain read is
/// still unaccounted for: see [`crate::agent_settings::active_provider`].
#[tauri::command]
pub async fn get_active_provider(state: State<'_, Workspace>) -> CmdResult<String> {
    crate::agent_settings::active_provider(&state).await
}

// ---------------------------------------------------------------------------
// Model catalogue
// ---------------------------------------------------------------------------

/// Mirror of [`ai::ModelInfo`] — repeated here as a Serde-serializable
/// struct rather than re-exported so the Tauri IPC schema stays
/// self-contained for the front-end TS bindings.
#[derive(Debug, Clone, Serialize)]
pub struct ModelInfoDto {
    pub id: String,
    pub display_name: String,
    pub context_length: Option<u32>,
    pub provider_hint: Option<String>,
    /// The reasoning levels the model accepts (`low`, `medium`, `high`, ...),
    /// for the ChatGPT plan, whose catalogue lists them per model (#474).
    /// Empty for every other provider and for a model that lists none, in
    /// which case no effort is sent for it.
    pub reasoning_levels: Vec<String>,
}

impl From<ai::ModelInfo> for ModelInfoDto {
    fn from(m: ai::ModelInfo) -> Self {
        Self {
            id: m.id,
            display_name: m.display_name,
            context_length: m.context_length,
            provider_hint: m.provider_hint,
            reasoning_levels: m.reasoning_levels,
        }
    }
}

/// A provider's models and which list they are: the answer of
/// [`list_models_for`]. Mirrors [`ai::Catalogue`] for the IPC boundary, like
/// [`ModelInfoDto`] mirrors [`ai::ModelInfo`].
#[derive(Debug, Clone, Serialize)]
pub struct ModelCatalogueDto {
    pub models: Vec<ModelInfoDto>,
    /// `"live"`, fetched from the provider, or `"fallback"`, edytlab's
    /// built-in list because the live one was unavailable.
    pub source: &'static str,
    /// Why the fallback is shown, in words for Settings; `None` for a live
    /// list.
    pub notice: Option<String>,
}

impl From<ai::Catalogue> for ModelCatalogueDto {
    fn from(c: ai::Catalogue) -> Self {
        let (source, notice) = match c.source {
            ai::CatalogueSource::Live => ("live", None),
            ai::CatalogueSource::Fallback { reason } => ("fallback", Some(reason)),
        };
        Self {
            models: c.models.into_iter().map(ModelInfoDto::from).collect(),
            source,
            notice,
        }
    }
}

/// List the model catalogue for `provider`, and say which list it is.
///
/// `api_key` is the key typed into the form, if any; without one the saved
/// key for `provider` is used. It is required for OpenAI, Groq and Gemini
/// (their catalogue endpoints are auth-gated) and optional for OpenRouter,
/// whose catalogue is public. Anthropic's is fetched live with the key, and
/// without one, or when the fetch fails, the answer is edytlab's built-in
/// list with `source: "fallback"` and the reason as `notice`.
///
/// The Rust layer caches live results for 10 minutes, per provider,
/// endpoint and key; repeated calls within that window return cached
/// entries without hitting the network.
///
/// Rejects, without reading the keychain, after a startup the keychain
/// refused (see [`crate::agent_settings::catalogue_inputs`]).
#[tauri::command]
pub async fn list_models_for(
    state: State<'_, Workspace>,
    provider: String,
    api_key: Option<String>,
) -> CmdResult<ModelCatalogueDto> {
    state.agent_settings.startup_reads_settled().await;
    // The ChatGPT plan's catalogue is the signed-in account's, read with its
    // session on a provider of its own (never the agent's, which a turn may
    // be using), from the one host its bearer goes to. No key, no address.
    if crate::agent_settings::is_session_provider(&provider) {
        let catalogue = state
            .chatgpt
            .list_models(crate::chatgpt::read_models)
            .await?;
        return Ok(ModelCatalogueDto::from(catalogue));
    }
    // Follow the same endpoint the agent will use. Listing one server's
    // catalogue while chat talks to another is worse than not listing.
    let (key, base) = crate::agent_settings::catalogue_inputs(&state, &provider, api_key)?;
    let catalogue = ai::list_models_for_at(&provider, key.as_deref(), base.as_deref())
        .await
        .map_err(|e| e.to_string())?;
    Ok(ModelCatalogueDto::from(catalogue))
}

// ---------------------------------------------------------------------------
// Model selection
// ---------------------------------------------------------------------------

/// Read the model id currently selected for `provider`. Empty string
/// when nothing has been chosen yet.
///
/// Rejects when startup could not read the keychain and nothing is known
/// for `provider` (see [`crate::agent_settings::chosen_model`]): "nothing chosen" is then
/// what the map lacks, not what the keychain says, and Settings would save
/// what its field shows over the stored model (#497).
#[tauri::command]
pub async fn get_active_model(state: State<'_, Workspace>, provider: String) -> CmdResult<String> {
    crate::agent_settings::chosen_model(&state, &provider).await
}

#[cfg(test)]
mod tests {

    // -----------------------------------------------------------------
    // Model catalogue
    // -----------------------------------------------------------------

    #[test]
    fn a_fallback_catalogue_serialises_with_its_notice() {
        let dto = super::ModelCatalogueDto::from(ai::Catalogue {
            models: vec![ai::ModelInfo {
                id: "claude-sonnet-5-5".into(),
                display_name: "Claude Sonnet 5.5 (default)".into(),
                context_length: Some(1_000_000),
                provider_hint: None,
                ..Default::default()
            }],
            source: ai::CatalogueSource::Fallback {
                reason: "no API key saved".into(),
            },
        });
        assert_eq!(
            serde_json::to_value(&dto).unwrap(),
            serde_json::json!({
                "models": [{
                    "id": "claude-sonnet-5-5",
                    "display_name": "Claude Sonnet 5.5 (default)",
                    "context_length": 1_000_000,
                    "provider_hint": null,
                    "reasoning_levels": [],
                }],
                "source": "fallback",
                "notice": "no API key saved",
            })
        );
    }

    #[test]
    fn a_live_catalogue_has_no_notice() {
        let dto = super::ModelCatalogueDto::from(ai::Catalogue {
            models: vec![],
            source: ai::CatalogueSource::Live,
        });
        let json = serde_json::to_value(&dto).unwrap();
        assert_eq!(json["source"], "live");
        assert!(json["notice"].is_null());
    }
}
