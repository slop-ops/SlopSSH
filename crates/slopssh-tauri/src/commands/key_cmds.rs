use slopssh_core::ssh::key_manager::{KeyManager, SshKeyInfo};
use tauri::State;

use crate::AppState;

// `SshKeyInfo` is returned as is: its field names are what the webview reads.
#[tauri::command]
pub async fn list_local_keys() -> Result<Vec<SshKeyInfo>, String> {
    tracing::debug!("list_local_keys");
    KeyManager::list_local_keys().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_remote_keys(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<Vec<SshKeyInfo>, String> {
    tracing::debug!(session_id = %session_id, "list_remote_keys");
    let handle = state
        .ssh_manager
        .lock()
        .await
        .get_handle(&session_id)
        .ok_or_else(|| format!("No SSH connection for session '{}'", session_id))?;

    KeyManager::list_remote_keys(&handle)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn generate_key_pair(
    algorithm: String,
    path: String,
    passphrase: Option<String>,
) -> Result<SshKeyInfo, String> {
    tracing::debug!(algorithm = %algorithm, "generate_key_pair");
    KeyManager::generate_key_pair(&algorithm, &path, passphrase.as_deref())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn deploy_public_key(
    state: State<'_, AppState>,
    session_id: String,
    public_key: String,
) -> Result<(), String> {
    tracing::info!(session_id = %session_id, "deploy_public_key");
    let handle = state
        .ssh_manager
        .lock()
        .await
        .get_handle(&session_id)
        .ok_or_else(|| format!("No SSH connection for session '{}'", session_id))?;

    KeyManager::deploy_public_key(&handle, &public_key)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn read_public_key(path: String) -> Result<String, String> {
    tracing::debug!(path = %path, "read_public_key");
    KeyManager::read_public_key(&path).map_err(|e| e.to_string())
}
