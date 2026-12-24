//! Archive creation and extraction on the server.

use tauri::State;

use slopssh_core::filesystem::archive;
use slopssh_core::ssh::session_manager::Transport;

use super::transfer_cmds::{open_remote, owner, remote_path, transport};
use crate::AppState;

async fn session(app: &tauri::AppHandle, session_id: &str) -> Result<Transport, String> {
    transport(app, session_id)
        .await
        .ok_or_else(|| "Not connected".to_string())
}

/// Returns the path of the archive, numbered if the requested name was taken.
#[tauri::command]
pub async fn archive_create(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    session_id: String,
    archive_path: String,
    sources: Vec<String>,
) -> Result<String, String> {
    tracing::debug!(session_id = %session_id, "archive_create");
    let archive_path = remote_path(&archive_path)?;
    let transport = session(&app, &session_id).await?;
    let remote = open_remote(&app, &state, &session_id).await?;
    archive::create(
        transport.handle(),
        &remote,
        &state.transfer_engine.journal(),
        &owner(&state, &session_id).await,
        &sources,
        &archive_path,
    )
    .await
    .map_err(|error| error.message)
}

/// Returns the new folder the archive was unpacked into.
#[tauri::command]
pub async fn archive_extract(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    session_id: String,
    archive_path: String,
) -> Result<String, String> {
    tracing::debug!(session_id = %session_id, "archive_extract");
    let archive_path = remote_path(&archive_path)?;
    let transport = session(&app, &session_id).await?;
    let remote = open_remote(&app, &state, &session_id).await?;
    archive::extract(transport.handle(), &remote, &archive_path)
        .await
        .map_err(|error| error.message)
}
