//! Provider settings, API keys, and the provider and model the agent runs on (ADR 0005).
//!
//! Each command is a shim over its body in [`app_core::commands::settings`],
//! where its documentation is.

use tauri::{AppHandle, Runtime, State};

use app_core::commands::settings;

use crate::host::TauriHost;
use crate::state::Workspace;

use super::*;

pub use crate::agent_settings::KeychainPersistenceDto;
pub use app_core::commands::settings::{ModelCatalogueDto, ModelInfoDto, ProbeReportDto};

/// Save settings for one provider, make it active and rebuild the agent once. See [`settings::save_provider_settings`].
#[tauri::command]
pub async fn save_provider_settings<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    provider: String,
    key: Option<String>,
    model: Option<String>,
    base_url: Option<String>,
    effort: Option<String>,
) -> CmdResult<KeychainPersistenceDto> {
    let host = TauriHost::new(app);
    let state = state.inner();
    Ok(settings::save_provider_settings(
        state,
        &host,
        provider,
        key,
        model,
        base_url,
        effort,
    )
    .await?)
}

/// Read a provider's base-URL override. See [`settings::get_base_url_for`].
#[tauri::command]
pub async fn get_base_url_for<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    provider: String,
) -> CmdResult<Option<String>> {
    let host = TauriHost::new(app);
    let state = state.inner();
    Ok(settings::get_base_url_for(state, &host, provider).await?)
}

/// The URL a provider ships with. See [`settings::default_base_url_for`].
#[tauri::command]
pub async fn default_base_url_for<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    provider: String,
) -> CmdResult<String> {
    let host = TauriHost::new(app);
    let state = state.inner();
    Ok(settings::default_base_url_for(state, &host, provider).await?)
}

/// Read a provider's reasoning effort. See [`settings::get_effort_for`].
#[tauri::command]
pub async fn get_effort_for<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    provider: String,
) -> CmdResult<Option<String>> {
    let host = TauriHost::new(app);
    let state = state.inner();
    Ok(settings::get_effort_for(state, &host, provider).await?)
}

/// Whether the active provider has what it needs. See [`settings::has_api_key`].
#[tauri::command]
pub async fn has_api_key<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
) -> CmdResult<bool> {
    let host = TauriHost::new(app);
    let state = state.inner();
    Ok(settings::has_api_key(state, &host).await?)
}

/// Whether a key is stored for `provider`. See [`settings::has_api_key_for`].
#[tauri::command]
pub async fn has_api_key_for<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    provider: String,
) -> CmdResult<bool> {
    let host = TauriHost::new(app);
    let state = state.inner();
    Ok(settings::has_api_key_for(state, &host, provider).await?)
}

/// Whether settings and keys saved now survive a reboot. See [`settings::get_keychain_persistence`].
#[tauri::command]
pub async fn get_keychain_persistence<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
) -> CmdResult<KeychainPersistenceDto> {
    let host = TauriHost::new(app);
    let state = state.inner();
    Ok(settings::get_keychain_persistence(state, &host).await?)
}

/// Remove the stored API key for `provider`. See [`settings::clear_api_key_for`].
#[tauri::command]
pub async fn clear_api_key_for<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    provider: String,
) -> CmdResult<()> {
    let host = TauriHost::new(app);
    let state = state.inner();
    Ok(settings::clear_api_key_for(state, &host, provider).await?)
}

/// Probe an API key against the active provider's endpoint. See [`settings::test_api_key`].
#[tauri::command]
pub async fn test_api_key<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    key: String,
) -> CmdResult<()> {
    let host = TauriHost::new(app);
    let state = state.inner();
    Ok(settings::test_api_key(state, &host, key).await?)
}

/// Probe an API key against `provider`'s endpoint. See [`settings::test_api_key_for`].
#[tauri::command]
pub async fn test_api_key_for<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    provider: String,
    key: String,
    base_url: Option<String>,
    model: Option<String>,
) -> CmdResult<ProbeReportDto> {
    let host = TauriHost::new(app);
    let state = state.inner();
    Ok(settings::test_api_key_for(state, &host, provider, key, base_url, model).await?)
}

/// The provider ids the app supports. See [`settings::list_providers`].
#[tauri::command]
pub async fn list_providers<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
) -> CmdResult<Vec<String>> {
    let host = TauriHost::new(app);
    let state = state.inner();
    Ok(settings::list_providers(state, &host).await?)
}

/// The active provider id. See [`settings::get_active_provider`].
#[tauri::command]
pub async fn get_active_provider<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
) -> CmdResult<String> {
    let host = TauriHost::new(app);
    let state = state.inner();
    Ok(settings::get_active_provider(state, &host).await?)
}

/// List the model catalogue for `provider`, and say which list it is. See [`settings::list_models_for`].
#[tauri::command]
pub async fn list_models_for<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    provider: String,
    api_key: Option<String>,
) -> CmdResult<ModelCatalogueDto> {
    let host = TauriHost::new(app);
    let state = state.inner();
    Ok(settings::list_models_for(state, &host, provider, api_key).await?)
}

/// Read the model id currently selected for `provider`. See [`settings::get_active_model`].
#[tauri::command]
pub async fn get_active_model<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    provider: String,
) -> CmdResult<String> {
    let host = TauriHost::new(app);
    let state = state.inner();
    Ok(settings::get_active_model(state, &host, provider).await?)
}
