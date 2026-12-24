use std::sync::Arc;

use tauri::State;

use slopssh_core::tools::capabilities::{self, Capabilities};
use slopssh_core::tools::files::{self, DirectoryScan, SearchResults};
use slopssh_core::tools::logs::{self, LogMatches, LogPage, PageMode};
use slopssh_core::tools::requests::ToolRequests;
use slopssh_core::tools::snapshot::{self, Snapshot, SnapshotKind};
use slopssh_core::tools::{ToolError, ToolHandle};

use crate::AppState;

type Handle = Arc<ToolHandle>;

/// Error returned to tool panels.
#[derive(serde::Serialize)]
pub struct ToolFailure {
    code: &'static str,
    message: String,
}

impl From<ToolError> for ToolFailure {
    fn from(error: ToolError) -> Self {
        Self {
            code: error.code(),
            message: error.to_string(),
        }
    }
}

/// Clones the handle so no registry lock is held during network I/O.
async fn handle(state: &AppState, session_id: &str) -> Result<Handle, ToolFailure> {
    state
        .ssh_manager
        .lock()
        .await
        .get_handle(session_id)
        .ok_or_else(|| ToolFailure {
            code: "disconnected",
            message: "Not connected".into(),
        })
}

#[tauri::command]
pub async fn tool_cancel(
    requests: State<'_, ToolRequests>,
    request_id: String,
) -> Result<(), String> {
    requests.cancel(&request_id);
    Ok(())
}

#[tauri::command]
pub async fn tool_capabilities(
    state: State<'_, AppState>,
    requests: State<'_, ToolRequests>,
    session_id: String,
    request_id: String,
) -> Result<Capabilities, ToolFailure> {
    let mut request = requests.begin(&request_id);
    let handle = handle(&state, &session_id).await?;
    Ok(capabilities::detect(&handle, request.cancelled()).await?)
}

#[tauri::command]
pub async fn tool_snapshot(
    state: State<'_, AppState>,
    requests: State<'_, ToolRequests>,
    session_id: String,
    request_id: String,
    kind: SnapshotKind,
) -> Result<Snapshot, ToolFailure> {
    let mut request = requests.begin(&request_id);
    let handle = handle(&state, &session_id).await?;
    Ok(snapshot::take(&handle, kind, request.cancelled()).await?)
}

#[tauri::command]
pub async fn tool_log_page(
    state: State<'_, AppState>,
    requests: State<'_, ToolRequests>,
    session_id: String,
    request_id: String,
    path: String,
    mode: PageMode,
    offset: u64,
) -> Result<LogPage, ToolFailure> {
    let mut request = requests.begin(&request_id);
    let handle = handle(&state, &session_id).await?;
    Ok(logs::read_page(&handle, &path, mode, offset, request.cancelled()).await?)
}

#[tauri::command]
pub async fn tool_log_search(
    state: State<'_, AppState>,
    requests: State<'_, ToolRequests>,
    session_id: String,
    request_id: String,
    path: String,
    query: String,
    from: u64,
) -> Result<LogMatches, ToolFailure> {
    let mut request = requests.begin(&request_id);
    let handle = handle(&state, &session_id).await?;
    Ok(logs::search(&handle, &path, &query, from, request.cancelled()).await?)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn search_remote_files(
    state: State<'_, AppState>,
    requests: State<'_, ToolRequests>,
    session_id: String,
    request_id: String,
    directory: String,
    pattern: String,
    content: String,
    limit: u32,
) -> Result<SearchResults, ToolFailure> {
    let mut request = requests.begin(&request_id);
    let handle = handle(&state, &session_id).await?;
    Ok(files::search_files(
        &handle,
        &directory,
        &pattern,
        &content,
        limit,
        request.cancelled(),
    )
    .await?)
}

#[tauri::command]
pub async fn analyze_remote_directory(
    state: State<'_, AppState>,
    requests: State<'_, ToolRequests>,
    session_id: String,
    request_id: String,
    path: String,
) -> Result<DirectoryScan, ToolFailure> {
    let mut request = requests.begin(&request_id);
    let handle = handle(&state, &session_id).await?;
    Ok(files::scan_directory(&handle, &path, request.cancelled()).await?)
}

#[tauri::command]
pub async fn signal_remote_process(
    state: State<'_, AppState>,
    session_id: String,
    pid: u32,
    signal: u8,
    start_time: Option<String>,
) -> Result<(), ToolFailure> {
    let handle = handle(&state, &session_id).await?;
    Ok(snapshot::signal_process(&handle, pid, signal, start_time.as_deref()).await?)
}
