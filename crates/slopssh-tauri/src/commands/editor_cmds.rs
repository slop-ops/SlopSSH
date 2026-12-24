//! Remote file editor commands. Each uses its own SFTP channel so that loading
//! a large file does not block browsing.

use tauri::State;

use slopssh_core::file_transfer::editor::{
    self, Document, SaveMode, SaveOutcome, SaveRequest, Version,
};
use slopssh_core::file_transfer::text::Format;

use super::transfer_cmds::{open_remote, owner, remote_path};
use crate::AppState;

#[tauri::command]
pub async fn editor_open(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    session_id: String,
    path: String,
) -> Result<Document, String> {
    tracing::debug!(session_id = %session_id, "editor_open");
    let path = remote_path(&path)?;
    let remote = open_remote(&app, &state, &session_id).await?;
    editor::open(&remote, &path)
        .await
        .map_err(|error| error.message)
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn editor_save(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    session_id: String,
    path: String,
    text: String,
    format: Format,
    baseline: Version,
    mode: SaveMode,
) -> Result<SaveOutcome, String> {
    tracing::debug!(session_id = %session_id, "editor_save");
    let path = remote_path(&path)?;
    let remote = open_remote(&app, &state, &session_id).await?;
    editor::save(
        &remote,
        &state.transfer_engine.journal(),
        &owner(&state, &session_id).await,
        SaveRequest {
            path: &path,
            text: &text,
            format,
            baseline: &baseline,
            mode,
        },
    )
    .await
    .map_err(|error| error.message)
}
