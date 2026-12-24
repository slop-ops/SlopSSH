use std::sync::Arc;

use tauri::State;

use slopssh_core::tools::capabilities::{self, Capabilities};
use slopssh_core::tools::files::{self, DirectoryScan, SearchResults};
use slopssh_core::tools::logs::{self, LogMatches, LogPage, PageMode};
use slopssh_core::tools::remote_exec::RemoteExecutor;
use slopssh_core::tools::requests::ToolRequests;
use slopssh_core::tools::snapshot::{self, Snapshot, SnapshotKind};
use slopssh_core::tools::{ToolError, ToolHandle, path_arg, quote};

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

/// Quotes a validated path for use as an archive tool argument.
fn archive_path_arg(path: &str) -> Result<String, String> {
    path_arg(path)
        .map(|path| quote(&path))
        .map_err(|error| error.to_string())
}

async fn run_archive(handle: &Handle, command: &str, action: &str) -> Result<(), String> {
    let result = RemoteExecutor::execute(handle, command, 120)
        .await
        .map_err(|e| e.to_string())?;
    if result.exit_code != 0 {
        return Err(format!(
            "Archive {action} failed (exit {}): {}",
            result.exit_code,
            result.stderr_string()
        ));
    }
    Ok(())
}

#[tauri::command]
pub async fn archive_create(
    state: State<'_, AppState>,
    session_id: String,
    archive_path: String,
    sources: Vec<String>,
    format: String,
) -> Result<(), String> {
    tracing::debug!(session_id = %session_id, format = %format, "archive_create");
    let handle = handle(&state, &session_id)
        .await
        .map_err(|failure| failure.message)?;

    let archive = archive_path_arg(&archive_path)?;
    let sources = sources
        .iter()
        .map(|source| archive_path_arg(source))
        .collect::<Result<Vec<_>, _>>()?
        .join(" ");

    let command = match format.as_str() {
        "tar.gz" => format!("tar -czf {archive} {sources}"),
        "tar.bz2" => format!("tar -cjf {archive} {sources}"),
        "tar" => format!("tar -cf {archive} {sources}"),
        "zip" => format!("zip -r {archive} {sources}"),
        _ => return Err(format!("Unsupported archive format: {format}")),
    };

    run_archive(&handle, &command, "creation").await
}

#[tauri::command]
pub async fn archive_extract(
    state: State<'_, AppState>,
    session_id: String,
    archive_path: String,
    target_dir: String,
) -> Result<(), String> {
    tracing::debug!(session_id = %session_id, "archive_extract");
    let handle = handle(&state, &session_id)
        .await
        .map_err(|failure| failure.message)?;

    let archive = archive_path_arg(&archive_path)?;
    let target = archive_path_arg(&target_dir)?;
    run_archive(&handle, &format!("mkdir -p -- {target}"), "extraction").await?;

    let command = if archive_path.ends_with(".tar.gz") || archive_path.ends_with(".tgz") {
        format!("tar -xzf {archive} -C {target}")
    } else if archive_path.ends_with(".tar.bz2") {
        format!("tar -xjf {archive} -C {target}")
    } else if archive_path.ends_with(".tar") {
        format!("tar -xf {archive} -C {target}")
    } else if archive_path.ends_with(".zip") {
        format!("unzip -o {archive} -d {target}")
    } else {
        format!("tar -xf {archive} -C {target} 2>/dev/null || unzip -o {archive} -d {target}")
    };

    run_archive(&handle, &command, "extraction").await
}
