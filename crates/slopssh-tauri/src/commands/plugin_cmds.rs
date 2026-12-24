//! IPC for the plugin preview. Compiled only with the `plugins` feature.

use std::path::PathBuf;

use slopssh_core::plugin::{
    CommandInfo, ConnectionState, Limits, Listing, PluginService, ServiceConfig,
    safe_mode_requested,
};
use tauri::{Emitter, Manager, State};

use crate::AppState;

/// Starts the plugin thread. A failure leaves plugins unavailable and the rest
/// of the app untouched.
pub fn start_plugins(app: &tauri::AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let config_dir = match slopssh_core::config::paths::config_dir() {
        Ok(dir) => dir,
        Err(error) => {
            tracing::warn!(%error, "Plugins unavailable");
            return;
        }
    };
    let plugins_dir = std::env::var_os("SLOPSSH_PLUGIN_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| config_dir.join("plugins"));
    if let Err(error) = std::fs::create_dir_all(&plugins_dir) {
        tracing::warn!(%error, "Could not create the plugin directory");
    }
    let config = ServiceConfig {
        plugins_dir,
        grants_file: config_dir.join("plugin_grants.json"),
        safe_mode: safe_mode_requested(
            std::env::args_os(),
            std::env::var_os("SLOPSSH_PLUGIN_SAFE_MODE"),
        ),
        limits: Limits::default(),
    };
    let window = app.clone();
    let started = PluginService::start(config, move |notification| {
        if let Err(error) = window.emit("plugin-notification", &notification) {
            tracing::warn!(%error, "Could not show a plugin notification");
        }
    });
    match started {
        Ok(service) => {
            let _ = state.plugins.set(service);
        }
        Err(error) => tracing::warn!(%error, "Plugins unavailable"),
    }
}

/// Tells subscribed plugins that a saved profile connected or disconnected.
/// Core reduces the profile to a label without host or user name.
pub async fn announce_connection(state: &AppState, session_id: &str, change: ConnectionState) {
    let Some(service) = state.plugins.get() else {
        return;
    };
    let store = state.session_store.lock().await;
    if let Some(info) = super::ssh_cmds::find_session(store.root(), session_id) {
        service.connection_changed(change, &info.name, &info.host, &info.username);
    }
}

fn service<'a>(state: &'a State<'_, AppState>) -> Result<&'a PluginService, String> {
    state
        .plugins
        .get()
        .ok_or_else(|| "The plugin runtime is not available".to_string())
}

#[tauri::command]
pub async fn plugin_list(state: State<'_, AppState>) -> Result<Listing, String> {
    service(&state)?.list().await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn plugin_grant(
    state: State<'_, AppState>,
    plugin_id: String,
    content_hash: String,
) -> Result<(), String> {
    tracing::info!(plugin_id = %plugin_id, "plugin_grant");
    service(&state)?
        .grant(plugin_id, content_hash)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn plugin_set_enabled(
    state: State<'_, AppState>,
    plugin_id: String,
    enabled: bool,
) -> Result<(), String> {
    tracing::info!(plugin_id = %plugin_id, enabled, "plugin_set_enabled");
    service(&state)?
        .set_enabled(plugin_id, enabled)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn plugin_revoke(state: State<'_, AppState>, plugin_id: String) -> Result<(), String> {
    tracing::info!(plugin_id = %plugin_id, "plugin_revoke");
    service(&state)?
        .revoke(plugin_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn plugin_remove(state: State<'_, AppState>, plugin_id: String) -> Result<(), String> {
    tracing::info!(plugin_id = %plugin_id, "plugin_remove");
    service(&state)?
        .uninstall(plugin_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn plugin_commands(state: State<'_, AppState>) -> Result<Vec<CommandInfo>, String> {
    service(&state)?.commands().await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn plugin_run_command(
    state: State<'_, AppState>,
    plugin_id: String,
    command_id: String,
) -> Result<(), String> {
    tracing::debug!(plugin_id = %plugin_id, command_id = %command_id, "plugin_run_command");
    service(&state)?
        .run_command(plugin_id, command_id)
        .await
        .map_err(|e| e.to_string())
}
