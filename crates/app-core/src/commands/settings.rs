//! Provider settings, API keys, and the provider and model the agent runs on
//! (ADR 0005): the bodies of the desktop's settings commands.
//!
//! Every body here awaits (the keychain reads startup began, a provider's
//! endpoint), so each is listed with `async_body!`. None takes a lock a
//! running tool holds: what they read is [`crate::agent_settings`]'s own state.

use serde::Serialize;

use crate::agent_settings::{self, KeychainPersistenceDto, SettingsChange};
use crate::error::CommandError;
use crate::host::Host;
use crate::state::Workspace;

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
/// See [`agent_settings::save`].
///
/// On the server only a provider at its own address is offered
/// ([`agent_settings::AgentSettings::offer_fixed_hosts_only`]), and no
/// refusal repeats the key.
pub async fn save_provider_settings(
    ws: &Workspace,
    _host: &dyn Host,
    provider: String,
    key: Option<String>,
    model: Option<String>,
    base_url: Option<String>,
    effort: Option<String>,
) -> Result<KeychainPersistenceDto, CommandError> {
    let typed = key.clone().unwrap_or_default();
    agent_settings::save(
        ws,
        SettingsChange {
            provider,
            key,
            model,
            base_url,
            effort,
        },
    )
    .await
    .map_err(|e| CommandError::Settings(agent_settings::without_key(e, &typed)))
}

// ---------------------------------------------------------------------------
// Base URL override
// ---------------------------------------------------------------------------

/// Read a provider's base-URL override, or `None` when it uses the
/// built-in one. Rejects when the keychain could not be read, and without
/// reading after a startup it refused: see [`agent_settings::base_url`].
pub async fn get_base_url_for(
    ws: &Workspace,
    _host: &dyn Host,
    provider: String,
) -> Result<Option<String>, CommandError> {
    agent_settings::base_url(ws, &provider)
        .await
        .map_err(CommandError::Settings)
}

/// The URL a provider ships with, so the UI can show it as a placeholder
/// rather than hardcoding six strings that would drift.
pub async fn default_base_url_for(
    _ws: &Workspace,
    _host: &dyn Host,
    provider: String,
) -> Result<String, CommandError> {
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
pub async fn get_effort_for(
    ws: &Workspace,
    _host: &dyn Host,
    provider: String,
) -> Result<Option<String>, CommandError> {
    agent_settings::effort(ws, &provider)
        .await
        .map_err(CommandError::Settings)
}

// ---------------------------------------------------------------------------
// has_api_key / clear_api_key / test_api_key
// ---------------------------------------------------------------------------

/// Whether the active provider has what it needs (a stored key, or none
/// required): see [`agent_settings::has_api_key`].
///
/// Used by the frontend on mount to decide whether to render the M13
/// blocking-modal first-launch flow. Rejects when the keychain could not be
/// read (locked, access denied, no service). That is not the same as `false`:
/// `false` sends the user to enter a key, which on a locked keyring they
/// already have (#394).
pub async fn has_api_key(ws: &Workspace, _host: &dyn Host) -> Result<bool, CommandError> {
    agent_settings::has_api_key(ws)
        .await
        .map_err(CommandError::Settings)
}

/// Whether a key is stored for `provider`. The Settings UI uses this
/// when the user toggles the provider picker, so we can show "configured"
/// vs "needs a key" without forcing a save.
///
/// Rejects when the keychain could not be read, which is not the same as
/// `false`; Settings shows the reason where it shows other save errors.
pub async fn has_api_key_for(
    ws: &Workspace,
    _host: &dyn Host,
    provider: String,
) -> Result<bool, CommandError> {
    agent_settings::has_api_key_for(ws, &provider)
        .await
        .map_err(CommandError::Settings)
}

/// Whether settings and keys saved now survive a reboot.
///
/// Always persistent on macOS and Windows. On Linux it is not while no
/// Secret Service (GNOME Keyring, KWallet, KeePassXC) answers, and the
/// frontend says so once instead of letting the Welcome screen be the
/// first the user hears of it (#394).
///
/// Asks the workspace's secret store (ADR 0013, §3): the OS keychain on the
/// desktop.
pub async fn get_keychain_persistence(
    ws: &Workspace,
    _host: &dyn Host,
) -> Result<KeychainPersistenceDto, CommandError> {
    Ok(ws.agent_settings.keychain().persistence().into())
}

/// Remove the stored API key for `provider` and, when it is the active
/// provider, tear down the agent: after this call the app behaves as if it had
/// just launched with no key configured for it (M13 acceptance criterion #3),
/// with no restart.
pub async fn clear_api_key_for(
    ws: &Workspace,
    _host: &dyn Host,
    provider: String,
) -> Result<(), CommandError> {
    agent_settings::clear_key(ws, &provider)
        .await
        .map_err(CommandError::Settings)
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
pub async fn test_api_key(
    ws: &Workspace,
    _host: &dyn Host,
    key: String,
) -> Result<(), CommandError> {
    let provider_id = ws.agent_settings.active_provider_id();
    ai::validate::test_api_key_for(&provider_id, &key)
        .await
        .map_err(|e| CommandError::Settings(agent_settings::without_key(e, &key)))
}

/// Mirror of [`ai::validate::ProbeReport`] for the IPC boundary. Kept
/// as its own struct so the TS bindings stay self-contained, in the
/// same way [`ModelInfoDto`] does.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(rename = "ProbeReport"))]
#[serde(rename_all = "camelCase")]
pub struct ProbeReportDto {
    /// The model the probe asked.
    pub model: String,
    /// Whether that model answered a tool call.
    pub tools_ok: bool,
    /// What went wrong when `tools_ok` is false, in the provider's words.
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
///
/// On the server only a provider at its own address is probed, never one at
/// an address the request names
/// ([`agent_settings::AgentSettings::check_offered`]), and neither the answer
/// nor a refusal repeats the key: a provider's error text can quote it.
pub async fn test_api_key_for(
    ws: &Workspace,
    _host: &dyn Host,
    provider: String,
    key: String,
    base_url: Option<String>,
    model: Option<String>,
) -> Result<ProbeReportDto, CommandError> {
    ws.agent_settings
        .check_offered(&provider, base_url.as_deref())
        .map_err(CommandError::Settings)?;
    // The ChatGPT plan is tested with its session, not a key or an address
    // (`key` and `base_url` are ignored), and on a provider of its own, so
    // the ladder it may step down and the levels it reads cannot change a
    // turn that is running.
    if agent_settings::is_session_provider(&provider) {
        ws.agent_settings.startup_reads_settled().await;
        return ws
            .chatgpt
            .probe(model, crate::chatgpt::run_probe)
            .await
            .map(ProbeReportDto::from)
            .map_err(CommandError::Settings);
    }
    ai::validate::probe_provider_for(&provider, &key, base_url.as_deref(), model.as_deref())
        .await
        .map(|report| ProbeReportDto {
            detail: report
                .detail
                .clone()
                .map(|d| agent_settings::without_key(d, &key)),
            ..ProbeReportDto::from(report)
        })
        .map_err(|e| CommandError::Settings(agent_settings::without_key(e, &key)))
}

// ---------------------------------------------------------------------------
// Provider selection
// ---------------------------------------------------------------------------

/// Stable list of provider ids the app supports. Surfaces directly to
/// the frontend; mirror this in the Settings picker. On the server, only the
/// ones it offers ([`agent_settings::AgentSettings::check_offered`]), so the
/// picker shows no provider a save would refuse.
pub async fn list_providers(ws: &Workspace, _host: &dyn Host) -> Result<Vec<String>, CommandError> {
    Ok(ai::SUPPORTED_PROVIDER_IDS
        .iter()
        .filter(|id| ws.agent_settings.check_offered(id, None).is_ok())
        .map(|s| (*s).to_string())
        .collect())
}

/// The active provider id. Defaults to `"anthropic"` for back-compat when no
/// preference has been recorded yet. Rejects while startup's keychain read is
/// still unaccounted for: see [`agent_settings::active_provider`].
pub async fn get_active_provider(ws: &Workspace, _host: &dyn Host) -> Result<String, CommandError> {
    agent_settings::active_provider(ws)
        .await
        .map_err(CommandError::Settings)
}

// ---------------------------------------------------------------------------
// Model catalogue
// ---------------------------------------------------------------------------

/// Mirror of [`ai::ModelInfo`] — repeated here as a Serde-serializable
/// struct rather than re-exported so the IPC schema stays
/// self-contained for the front-end TS bindings.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(rename = "ModelInfo"))]
pub struct ModelInfoDto {
    /// The model id the provider takes.
    pub id: String,
    /// The name Settings shows.
    pub display_name: String,
    /// The context window in tokens, when the provider says.
    pub context_length: Option<u32>,
    /// The upstream provider, for a router such as OpenRouter.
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
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(rename = "ModelCatalogue"))]
pub struct ModelCatalogueDto {
    /// The models, in the provider's order.
    pub models: Vec<ModelInfoDto>,
    /// `"live"`, fetched from the provider, or `"fallback"`, edytlab's
    /// built-in list because the live one was unavailable.
    #[cfg_attr(feature = "ts", ts(type = "\"live\" | \"fallback\""))]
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
/// The `ai` crate caches live results for 10 minutes, per provider,
/// endpoint and key; repeated calls within that window return cached
/// entries without hitting the network.
///
/// Rejects, without reading the keychain, after a startup the keychain
/// refused (see [`agent_settings::catalogue_inputs`]).
pub async fn list_models_for(
    ws: &Workspace,
    _host: &dyn Host,
    provider: String,
    api_key: Option<String>,
) -> Result<ModelCatalogueDto, CommandError> {
    ws.agent_settings.startup_reads_settled().await;
    // The ChatGPT plan's catalogue is the signed-in account's, read with its
    // session on a provider of its own (never the agent's, which a turn may
    // be using), from the one host its bearer goes to. No key, no address.
    if agent_settings::is_session_provider(&provider) {
        let catalogue = ws
            .chatgpt
            .list_models(crate::chatgpt::read_models)
            .await
            .map_err(CommandError::Settings)?;
        return Ok(ModelCatalogueDto::from(catalogue));
    }
    // Follow the same endpoint the agent will use. Listing one server's
    // catalogue while chat talks to another is worse than not listing.
    let (key, base) =
        agent_settings::catalogue_inputs(ws, &provider, api_key).map_err(CommandError::Settings)?;
    let catalogue = ai::list_models_for_at(&provider, key.as_deref(), base.as_deref())
        .await
        .map_err(|e| CommandError::Settings(e.to_string()))?;
    Ok(ModelCatalogueDto::from(catalogue))
}

// ---------------------------------------------------------------------------
// Model selection
// ---------------------------------------------------------------------------

/// Read the model id currently selected for `provider`. Empty string
/// when nothing has been chosen yet.
///
/// Rejects when startup could not read the keychain and nothing is known
/// for `provider` (see [`agent_settings::chosen_model`]): "nothing chosen" is
/// then what the map lacks, not what the keychain says, and Settings would
/// save what its field shows over the stored model (#497).
pub async fn get_active_model(
    ws: &Workspace,
    _host: &dyn Host,
    provider: String,
) -> Result<String, CommandError> {
    agent_settings::chosen_model(ws, &provider)
        .await
        .map_err(CommandError::Settings)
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

    // -----------------------------------------------------------------
    // Through the registry
    // -----------------------------------------------------------------

    #[tokio::test]
    async fn the_registry_serves_every_settings_command() {
        use std::sync::Arc;

        use serde_json::json;

        use crate::host::test_support::CollectingHost;
        use crate::host::Host;
        use crate::registry::{call, CallError};
        use crate::state::Workspace;

        let host: Arc<dyn Host> = Arc::new(CollectingHost::default());
        let ws = Workspace::new();
        let providers = call("list_providers", ws.clone(), Arc::clone(&host), json!({}))
            .await
            .expect("list_providers");
        assert_eq!(providers, json!(ai::SUPPORTED_PROVIDER_IDS));
        let base = call(
            "default_base_url_for",
            ws.clone(),
            Arc::clone(&host),
            json!({"provider": "anthropic"}),
        )
        .await
        .expect("default_base_url_for");
        assert_eq!(
            base,
            json!(ai::validate::provider_for("anthropic").base_url())
        );
        // The two that take an address are served too: where an address is
        // refused is the workspace's to say (`offer_fixed_hosts_only`).
        for name in ["save_provider_settings", "test_api_key_for"] {
            let err = call(name, ws.clone(), Arc::clone(&host), json!({}))
                .await
                .unwrap_err();
            assert!(
                !matches!(err, CallError::NotServed(_)),
                "{name} is not served"
            );
        }
    }
}
