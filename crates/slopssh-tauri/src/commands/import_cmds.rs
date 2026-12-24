use tauri::State;

use crate::AppState;

#[tauri::command]
pub async fn import_ssh_config(path: Option<String>) -> Result<serde_json::Value, String> {
    tracing::debug!(path = ?path, "import_ssh_config");
    let hosts = if let Some(ref p) = path {
        slopssh_core::session::import::SshConfigImporter::parse_file(std::path::Path::new(p))
            .map_err(|e| e.to_string())?
    } else {
        slopssh_core::session::import::SshConfigImporter::parse_default()
            .map_err(|e| e.to_string())?
    };

    let sessions: Vec<serde_json::Value> = hosts
        .iter()
        .filter_map(|h| {
            slopssh_core::session::import::SshConfigImporter::to_session_info(h)
                .and_then(|info| serde_json::to_value(&info).ok())
        })
        .collect();

    Ok(serde_json::Value::Array(sessions))
}

#[tauri::command]
pub async fn import_ssh_config_to_folder(
    state: State<'_, AppState>,
    path: Option<String>,
) -> Result<String, String> {
    tracing::debug!(path = ?path, "import_ssh_config_to_folder");
    let hosts = if let Some(ref p) = path {
        slopssh_core::session::import::SshConfigImporter::parse_file(std::path::Path::new(p))
            .map_err(|e| e.to_string())?
    } else {
        slopssh_core::session::import::SshConfigImporter::parse_default()
            .map_err(|e| e.to_string())?
    };

    let folder = slopssh_core::session::import::SshConfigImporter::import_to_folder(&hosts);
    let folder_id = folder.id.clone();

    let mut session_store = state.session_store.lock().await;
    session_store.add_folder(None, folder);
    session_store.save().map_err(|e| e.to_string())?;

    Ok(folder_id)
}

#[tauri::command]
pub async fn credential_save(
    state: State<'_, AppState>,
    session_id: String,
    field: String,
    value: String,
) -> Result<(), String> {
    tracing::debug!(session_id = %session_id, field = %field, "credential_save");
    let credential_store = state.credential_store.lock().await;
    credential_store
        .save_credential(&session_id, &field, &value)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn credential_status(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let store = state.credential_store.lock().await;
    Ok(serde_json::json!({
        "mode": store.storage_mode(),
        "legacy_file": store.has_legacy_file().map_err(|e| e.to_string())?,
    }))
}

#[tauri::command]
pub async fn credential_migrate_legacy(
    state: State<'_, AppState>,
    remove_source: bool,
) -> Result<usize, String> {
    state
        .credential_store
        .lock()
        .await
        .migrate_legacy(remove_source)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn credential_delete(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<(), String> {
    state
        .credential_store
        .lock()
        .await
        .delete_all_for_session(&session_id)
        .map_err(|error| error.to_string())
}
