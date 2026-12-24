use std::path::{Path, PathBuf};

use slopssh_core::session::folder::SessionFolder;
use slopssh_core::session::import::{ImportChoice, ImportPreview, SshConfigImporter};
use slopssh_core::session::{portable, secrets};
use slopssh_core::snippets::SnippetManager;
use tauri::State;

use crate::AppState;
use crate::commands::ssh_cmds::find_session;

#[derive(Debug, Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportSource {
    SshConfig,
    Export,
}

fn home_path(path: &str) -> PathBuf {
    slopssh_core::ssh::auth::expand_home(Path::new(path))
}

/// Reads the input away from the async threads. Nothing is written.
async fn read_import(
    source: ImportSource,
    path: Option<String>,
    existing: SessionFolder,
) -> Result<ImportPreview, String> {
    let path = path.map(|path| path.trim().to_owned()).unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || match source {
        ImportSource::SshConfig => {
            let path = if path.is_empty() {
                SshConfigImporter::default_path()?
            } else {
                home_path(&path)
            };
            SshConfigImporter::preview(&path, &existing)
        }
        ImportSource::Export => portable::preview(&home_path(&path), &existing),
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn import_preview(
    state: State<'_, AppState>,
    source: ImportSource,
    path: Option<String>,
) -> Result<ImportPreview, String> {
    let existing = state.session_store.lock().await.root().clone();
    read_import(source, path, existing).await
}

/// Saves the chosen entries of a preview. Returns how many sessions were added.
#[tauri::command]
pub async fn import_apply(
    state: State<'_, AppState>,
    source: ImportSource,
    path: Option<String>,
    digest: String,
    choices: Vec<ImportChoice>,
) -> Result<usize, String> {
    let existing = state.session_store.lock().await.root().clone();
    let preview = read_import(source, path, existing).await?;
    if preview.digest != digest {
        return Err("The file changed since the preview. Preview it again".into());
    }
    let added = {
        let mut session_store = state.session_store.lock().await;
        let mut root = session_store.root().clone();
        let added = preview.apply(&mut root, &choices)?;
        let previous = std::mem::replace(session_store.root_mut(), root);
        if let Err(error) = session_store.save() {
            *session_store.root_mut() = previous;
            return Err(error.to_string());
        }
        added
    };
    if !preview.snippets.is_empty() {
        let mut snippets = SnippetManager::load().map_err(|e| e.to_string())?;
        if portable::merge_snippets(&mut snippets, &preview.snippets) > 0 {
            SnippetManager::save(&snippets).map_err(|e| e.to_string())?;
        }
    }
    Ok(added)
}

/// Writes sessions, folders and snippets without any secret to a new file.
/// Returns the number of sessions.
#[tauri::command]
pub async fn export_sessions(state: State<'_, AppState>, path: String) -> Result<usize, String> {
    let root = state.session_store.lock().await.root().clone();
    let path = home_path(path.trim());
    if !path.is_absolute() {
        return Err("Enter a full path, or one starting with ~/".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let snippets = SnippetManager::load().map_err(|e| e.to_string())?;
        portable::export(&path, &root, &snippets)
    })
    .await
    .map_err(|error| error.to_string())?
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
    // A blank value removes the saved one.
    if value.is_empty() {
        credential_store.delete_credential(&session_id, &field)
    } else {
        credential_store.save_credential(&session_id, &field, &value)
    }
    .map_err(|e| e.to_string())
}

/// Whether a secret is saved. The value itself never goes to the webview.
#[tauri::command]
pub async fn credential_exists(
    state: State<'_, AppState>,
    session_id: String,
    field: String,
) -> Result<bool, String> {
    let store = state.credential_store.lock().await;
    store
        .get_credential(&session_id, &field)
        .map(|value| value.is_some())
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
    // Jump host passwords are stored under keys of their own.
    let jumps = {
        let sessions = state.session_store.lock().await;
        find_session(sessions.root(), &session_id)
            .map(secrets::references)
            .unwrap_or_default()
    };
    let store = state.credential_store.lock().await;
    store
        .delete_all_for_session(&session_id)
        .map_err(|error| error.to_string())?;
    for secret in jumps {
        store
            .delete_credential(&secret.id, secret.field)
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}
