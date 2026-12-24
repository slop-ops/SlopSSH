//! Transfer queue commands. Destinations are built here from a directory and a
//! single validated name, never from a path assembled in the webview.

use std::path::PathBuf;
use std::sync::Arc;

use base64::Engine;
use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager, State};

use slopssh_core::file_transfer::commit;
use slopssh_core::file_transfer::endpoint::{Endpoint, Kind, Local};
use slopssh_core::file_transfer::engine::{NewTransfer, Observer};
use slopssh_core::file_transfer::journal::{Owner, Partial};
use slopssh_core::file_transfer::paths;
use slopssh_core::file_transfer::progress::{
    ConflictResolution, Stamp, TransferDirection, TransferProgress, TransferRequest,
};
use slopssh_core::file_transfer::sftp::{Remote, SshConnector};
use slopssh_core::session::folder::SessionFolder;
use slopssh_core::ssh::session_manager::Transport;

use crate::AppState;

/// Dropped files cross the webview boundary in memory, so they stay small.
const MAX_DROPPED_BYTES: usize = 100 * 1024 * 1024;

pub(crate) async fn transport(app: &tauri::AppHandle, session_id: &str) -> Option<Transport> {
    let state = app.state::<AppState>();
    let manager = state.ssh_manager.lock().await;
    manager.transport(session_id).ok()
}

pub(crate) fn connector(app: &tauri::AppHandle, session_id: &str) -> SshConnector {
    let (app, session_id) = (app.clone(), session_id.to_string());
    SshConnector::new(move || {
        let (app, session_id) = (app.clone(), session_id.clone());
        async move { transport(&app, &session_id).await }
    })
}

/// Opens a dedicated SFTP channel for one short operation.
pub(crate) async fn open_remote(
    app: &tauri::AppHandle,
    state: &AppState,
    session_id: &str,
) -> Result<Remote, String> {
    Remote::connect(&connector(app, session_id), state.transfer_engine.timeout())
        .await
        .map_err(|error| error.message)
}

fn find_host(folder: &SessionFolder, id: &str) -> Option<String> {
    folder
        .items
        .iter()
        .find(|session| session.id == id)
        .map(|session| format!("{}@{}:{}", session.username, session.host, session.port))
        .or_else(|| folder.folders.iter().find_map(|sub| find_host(sub, id)))
}

/// Identifies a server for the concurrency limit and the partial file journal.
pub(crate) async fn owner(state: &AppState, session_id: &str) -> Owner {
    let host = find_host(state.session_store.lock().await.root(), session_id);
    Owner {
        session_id: session_id.to_string(),
        host: host.unwrap_or_else(|| session_id.to_string()),
    }
}

pub(crate) fn remote_path(path: &str) -> Result<String, String> {
    if path.starts_with('/') && !path.contains('\0') {
        Ok(path.to_string())
    } else {
        Err(format!("{path:?} is not an absolute remote path"))
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Upload,
    Download,
}

fn destination(direction: Direction, dir: &str, name: &str) -> Result<String, String> {
    match direction {
        Direction::Upload => {
            paths::check_name(name, false).map_err(|error| error.message)?;
            Ok(paths::remote_join(&remote_path(dir)?, name))
        }
        Direction::Download => paths::local_join(dir, name).map_err(|error| error.message),
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Policy {
    #[default]
    Ask,
    Overwrite,
    KeepBoth,
}

impl From<Policy> for ConflictResolution {
    fn from(policy: Policy) -> Self {
        match policy {
            Policy::Ask => Self::Prompt,
            Policy::Overwrite => Self::Overwrite,
            Policy::KeepBoth => Self::Rename,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferSpec {
    id: String,
    session_id: String,
    direction: Direction,
    /// Local path for uploads, remote path for downloads.
    source_path: String,
    dest_dir: String,
    name: String,
    #[serde(default)]
    policy: Policy,
    expected: Option<Stamp>,
}

fn observer(app: &tauri::AppHandle) -> Observer {
    let app = app.clone();
    Arc::new(move |progress: &TransferProgress| {
        let _ = app.emit("transfer-update", progress);
    })
}

async fn enqueue(
    app: tauri::AppHandle,
    state: &AppState,
    spec: TransferSpec,
    temporary_source: bool,
) -> Result<(), String> {
    let dest_path = destination(spec.direction, &spec.dest_dir, &spec.name)?;
    let source_path = match spec.direction {
        Direction::Upload => spec.source_path,
        Direction::Download => remote_path(&spec.source_path)?,
    };
    let host = owner(state, &spec.session_id).await.host;
    tracing::debug!(transfer_id = %spec.id, session_id = %spec.session_id, "Transfer queued");
    state
        .transfer_engine
        .enqueue(NewTransfer {
            connector: Arc::new(connector(&app, &spec.session_id)),
            observer: observer(&app),
            host,
            temporary_source,
            request: TransferRequest {
                id: spec.id,
                session_id: spec.session_id,
                direction: match spec.direction {
                    Direction::Upload => TransferDirection::Upload,
                    Direction::Download => TransferDirection::Download,
                },
                source_path,
                dest_path,
                file_size: 0,
                conflict_resolution: spec.policy.into(),
                expected: spec.expected,
            },
        })
        .await
        .map_err(|error| error.message)
}

#[tauri::command]
pub async fn transfer_enqueue(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    spec: TransferSpec,
) -> Result<(), String> {
    enqueue(app, &state, spec, false).await
}

fn staging_dir() -> Result<PathBuf, String> {
    let dir = slopssh_core::config::paths::config_dir()
        .map_err(|error| error.to_string())?
        .join("upload-staging");
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
        .create(&dir)
        .map_err(|error| format!("Cannot create the upload staging folder: {error}"))?;
    Ok(dir)
}

/// Removes copies of dropped files that an earlier run left behind.
fn sweep(dir: &std::path::Path) {
    let day = std::time::Duration::from_secs(24 * 60 * 60);
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let stale = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .is_ok_and(|time| time.elapsed().is_ok_and(|age| age > day));
        if stale && let Err(error) = std::fs::remove_file(entry.path()) {
            tracing::warn!(%error, "Could not remove a stale upload copy");
        }
    }
}

/// Writes a dropped file to a private temporary file with a generated name.
fn stage_dropped(data: String) -> Result<String, String> {
    if data.len() / 4 * 3 > MAX_DROPPED_BYTES + 2 {
        return Err("Dropped files are limited to 100 MB; use the local pane instead".into());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|error| format!("Invalid file data: {error}"))?;
    let dir = staging_dir()?;
    sweep(&dir);
    let path = dir.join(uuid::Uuid::new_v4().to_string());
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options
        .open(&path)
        .and_then(|mut file| std::io::Write::write_all(&mut file, &bytes));
    if let Err(error) = written {
        let _ = std::fs::remove_file(&path);
        return Err(format!("Cannot store the dropped file: {error}"));
    }
    Ok(path.to_string_lossy().into_owned())
}

/// Upload of a file dropped from outside the application, sent as base64.
#[tauri::command]
pub async fn transfer_upload_dropped(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    mut spec: TransferSpec,
    data: String,
) -> Result<(), String> {
    spec.direction = Direction::Upload;
    spec.source_path = tokio::task::spawn_blocking(move || stage_dropped(data))
        .await
        .map_err(|error| error.to_string())??;
    let copy = PathBuf::from(&spec.source_path);
    let result = enqueue(app, &state, spec, true).await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(copy).await;
    }
    result
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Existing {
    /// Of the final target when the destination is a link.
    kind: &'static str,
    size: u64,
    modified_ms: u64,
    link_target: Option<String>,
    /// Whether an overwrite can be done safely.
    can_replace: bool,
}

/// Looks up what each name would collide with, so the user can decide before
/// anything is transferred.
#[tauri::command]
pub async fn transfer_inspect(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    session_id: String,
    direction: Direction,
    dest_dir: String,
    names: Vec<String>,
) -> Result<Vec<Option<Existing>>, String> {
    let remote;
    let endpoint: &dyn Endpoint = match direction {
        Direction::Upload => {
            remote = open_remote(&app, &state, &session_id).await?;
            &remote
        }
        Direction::Download => &Local,
    };
    let mut found = Vec::with_capacity(names.len());
    for name in names {
        let path = destination(direction, &dest_dir, &name)?;
        let target = commit::resolve(endpoint, &path)
            .await
            .map_err(|error| error.message)?;
        if target.meta.is_none() && target.link.is_none() {
            found.push(None);
            continue;
        }
        found.push(Some(Existing {
            kind: match target.meta.map(|meta| meta.kind) {
                Some(Kind::File) => "file",
                Some(Kind::Directory) => "directory",
                None => "brokenLink",
                _ => "other",
            },
            size: target.meta.map_or(0, |meta| meta.size),
            modified_ms: target.meta.map_or(0, |meta| meta.modified_ms),
            link_target: target.link,
            can_replace: endpoint.can_replace(),
        }));
    }
    Ok(found)
}

#[tauri::command]
pub async fn transfer_cancel(
    state: State<'_, AppState>,
    transfer_id: String,
) -> Result<bool, String> {
    tracing::debug!(transfer_id = %transfer_id, "transfer_cancel");
    state
        .transfer_engine
        .cancel(&transfer_id)
        .await
        .then_some(true)
        .ok_or_else(|| "The transfer already finished or is being committed".to_string())
}

#[tauri::command]
pub async fn transfer_retry(
    state: State<'_, AppState>,
    transfer_id: String,
    policy: Option<Policy>,
    expected: Option<Stamp>,
) -> Result<(), String> {
    tracing::debug!(transfer_id = %transfer_id, "transfer_retry");
    state
        .transfer_engine
        .retry(&transfer_id, policy.map(|policy| (policy.into(), expected)))
        .await
        .map_err(|error| error.message)
}

/// Downloads a file that keeps changing, up to the size it has when opened.
#[tauri::command]
pub async fn transfer_retry_snapshot(
    state: State<'_, AppState>,
    transfer_id: String,
) -> Result<(), String> {
    tracing::debug!(transfer_id = %transfer_id, "transfer_retry_snapshot");
    state
        .transfer_engine
        .retry_snapshot(&transfer_id)
        .await
        .map_err(|error| error.message)
}

#[tauri::command]
pub async fn transfer_list(state: State<'_, AppState>) -> Result<Vec<TransferProgress>, String> {
    Ok(state.transfer_engine.list_progress().await)
}

#[tauri::command]
pub async fn transfer_clear_completed(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    tracing::debug!("transfer_clear_completed");
    state.transfer_engine.clear_completed().await;
    let _ = app.emit("transfers-changed", ());
    Ok(())
}

/// Partial files left by earlier transfers or saves.
#[tauri::command]
pub async fn transfer_partials(state: State<'_, AppState>) -> Result<Vec<Partial>, String> {
    state
        .transfer_engine
        .journal()
        .abandoned()
        .await
        .map_err(|error| error.message)
}

/// Deletes one listed partial file. Remote files need their host connected.
#[tauri::command]
pub async fn transfer_partial_delete(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    let journal = state.transfer_engine.journal();
    let entry = journal.get(&id).await.map_err(|error| error.message)?;
    let result = if entry.local {
        journal.delete(&entry, &Local).await
    } else {
        if owner(&state, &entry.session_id).await.host != entry.host {
            return Err(format!(
                "The saved session no longer points to {}; connect to that host to delete the file",
                entry.host
            ));
        }
        let remote = open_remote(&app, &state, &entry.session_id).await?;
        journal.delete(&entry, &remote).await
    };
    result.map_err(|error| error.message)
}

/// Stops listing a partial file without touching it.
#[tauri::command]
pub async fn transfer_partial_forget(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.transfer_engine.journal().forget(&id).await;
    Ok(())
}
