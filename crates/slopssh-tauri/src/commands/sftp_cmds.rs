use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use russh_sftp::client::SftpSession;
use tauri::State;
use tokio::sync::Mutex;

use crate::AppState;
use crate::state::{SftpHandle, close_sftp};

fn validate_path(path: &str) -> Result<String, String> {
    slopssh_core::utils::validate_sftp_path(path)
}

async fn get_sftp(
    state: &AppState,
    session_id: &str,
) -> Result<Arc<Mutex<Option<SftpSession>>>, String> {
    let sftp_sessions = state.sftp_sessions.lock().await;
    let entry = sftp_sessions
        .get(session_id)
        .ok_or_else(|| format!("No SFTP session for session '{}'", session_id))?;
    Ok(entry.clone())
}

/// How long an idle SFTP channel may take to answer before it is replaced.
const SFTP_PROBE: Duration = Duration::from_secs(5);

async fn is_usable(sftp: &SftpHandle) -> bool {
    // Busy means an operation is running on it, so it stays.
    let Ok(guard) = sftp.try_lock() else {
        return true;
    };
    match guard.as_ref() {
        Some(sftp) => matches!(
            tokio::time::timeout(SFTP_PROBE, sftp.canonicalize(".")).await,
            Ok(Ok(_))
        ),
        None => false,
    }
}

/// Opens one SFTP channel per connection; later calls reuse it.
#[tauri::command]
pub async fn sftp_connect(state: State<'_, AppState>, session_id: String) -> Result<(), String> {
    tracing::info!(session_id = %session_id, "SFTP connect");
    let transport = state
        .ssh_manager
        .lock()
        .await
        .transport(&session_id)
        .map_err(|_| format!("No SSH connection for session '{}'", session_id))?;
    let existing = state.sftp_sessions.lock().await.get(&session_id).cloned();
    if let Some(existing) = &existing
        && is_usable(existing).await
    {
        return Ok(());
    }

    let channel = transport.open_sftp_channel().await.map_err(|e| {
        tracing::error!(session_id = %session_id, error = %e, "SFTP channel open failed");
        format!("Failed to open SFTP channel: {}", e)
    })?;

    let stream = channel.into_stream();
    let sftp = SftpSession::new(stream).await.map_err(|e| {
        tracing::error!(session_id = %session_id, error = %e, "SFTP session init failed");
        format!("SFTP init failed: {}", e)
    })?;

    let mut sftp_sessions = state.sftp_sessions.lock().await;
    let current = state.ssh_manager.lock().await.transport(&session_id);
    if current.map(|current| current.generation()).ok() != Some(transport.generation()) {
        return Err("The SSH connection changed while opening SFTP".into());
    }
    // A concurrent call may have connected first; dropping ours closes its channel.
    let replaceable = match (sftp_sessions.get(&session_id), &existing) {
        (Some(installed), Some(stale)) => Arc::ptr_eq(installed, stale),
        (installed, _) => installed.is_none(),
    };
    if replaceable {
        sftp_sessions.insert(session_id, Arc::new(Mutex::new(Some(sftp))));
    }
    Ok(())
}

#[tauri::command]
pub async fn sftp_disconnect(state: State<'_, AppState>, session_id: String) -> Result<(), String> {
    tracing::info!(session_id = %session_id, "SFTP disconnect");
    if let Some(sftp) = state.sftp_sessions.lock().await.remove(&session_id) {
        close_sftp(sftp);
    }
    Ok(())
}

#[tauri::command]
pub async fn sftp_list_dir(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
) -> Result<serde_json::Value, String> {
    tracing::debug!(session_id = %session_id, path = %path, "SFTP list_dir");
    let path = validate_path(&path)?;
    let sftp_arc = get_sftp(&state, &session_id).await?;
    let guard = sftp_arc.lock().await;
    let sftp = guard
        .as_ref()
        .ok_or_else(|| format!("SFTP session closed for session '{}'", session_id))?;

    let read_dir = sftp.read_dir(&path).await.map_err(|e| e.to_string())?;

    let mut entries = Vec::new();
    let mut links = 0;
    for entry in read_dir {
        let name = entry.file_name();
        let meta = entry.metadata();
        let file_type = meta.file_type();

        let entry_path = if path == "/" {
            format!("/{}", name)
        } else {
            format!("{}/{}", path, name)
        };

        let modified = meta.modified().ok().and_then(|t| {
            t.duration_since(UNIX_EPOCH)
                .ok()
                .map(|d| d.as_millis() as u64)
        });

        // Show where links lead, for a bounded number per directory.
        let (mut link_target, mut link_is_dir) = (None, false);
        if file_type.is_symlink() && links < 100 {
            links += 1;
            link_target = sftp.read_link(entry_path.as_str()).await.ok();
            link_is_dir = sftp
                .metadata(entry_path.as_str())
                .await
                .is_ok_and(|target| target.is_dir());
        }

        entries.push(serde_json::json!({
            "permissions": meta.permissions.map(|bits| bits & 0o7777),
            "linkTarget": link_target,
            "linkIsDir": link_is_dir,
            "name": name,
            "path": entry_path,
            "isDir": file_type.is_dir(),
            "isFile": file_type.is_file(),
            "isSymlink": file_type.is_symlink(),
            "size": meta.len(),
            "modified": modified,
        }));
    }

    Ok(serde_json::Value::Array(entries))
}

#[tauri::command]
pub async fn sftp_mkdir(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
) -> Result<(), String> {
    tracing::debug!(session_id = %session_id, path = %path, "SFTP mkdir");
    let path = validate_path(&path)?;
    let sftp_arc = get_sftp(&state, &session_id).await?;
    let guard = sftp_arc.lock().await;
    let sftp = guard
        .as_ref()
        .ok_or_else(|| format!("SFTP session closed for session '{}'", session_id))?;
    sftp.create_dir(&path).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn sftp_remove(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
) -> Result<(), String> {
    tracing::debug!(session_id = %session_id, path = %path, "SFTP remove");
    let path = validate_path(&path)?;
    let sftp_arc = get_sftp(&state, &session_id).await?;
    let guard = sftp_arc.lock().await;
    let sftp = guard
        .as_ref()
        .ok_or_else(|| format!("SFTP session closed for session '{}'", session_id))?;

    // Of the entry itself: deleting a link must not touch what it points to.
    let meta = sftp
        .symlink_metadata(&path)
        .await
        .map_err(|e| e.to_string())?;
    if meta.is_dir() {
        sftp.remove_dir(&path).await.map_err(|e| e.to_string())
    } else {
        sftp.remove_file(&path).await.map_err(|e| e.to_string())
    }
}

#[tauri::command]
pub async fn sftp_rename(
    state: State<'_, AppState>,
    session_id: String,
    from: String,
    to: String,
) -> Result<(), String> {
    tracing::debug!(session_id = %session_id, from = %from, to = %to, "SFTP rename");
    let from = validate_path(&from)?;
    let to = validate_path(&to)?;
    let sftp_arc = get_sftp(&state, &session_id).await?;
    let guard = sftp_arc.lock().await;
    let sftp = guard
        .as_ref()
        .ok_or_else(|| format!("SFTP session closed for session '{}'", session_id))?;
    if sftp.symlink_metadata(&to).await.is_ok() {
        return Err(format!("{to} already exists"));
    }
    // SFTP rename itself also refuses to replace an existing file.
    sftp.rename(&from, &to).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn sftp_stat(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
) -> Result<serde_json::Value, String> {
    tracing::debug!(session_id = %session_id, path = %path, "SFTP stat");
    let path = validate_path(&path)?;
    let sftp_arc = get_sftp(&state, &session_id).await?;
    let guard = sftp_arc.lock().await;
    let sftp = guard
        .as_ref()
        .ok_or_else(|| format!("SFTP session closed for session '{}'", session_id))?;

    let meta = sftp.metadata(&path).await.map_err(|e| e.to_string())?;
    let modified = meta.modified().ok().and_then(|t| {
        t.duration_since(UNIX_EPOCH)
            .ok()
            .map(|d| d.as_millis() as u64)
    });

    Ok(serde_json::json!({
        "isDir": meta.is_dir(),
        "isFile": meta.is_regular(),
        "isSymlink": meta.is_symlink(),
        "size": meta.len(),
        "modified": modified,
    }))
}

#[tauri::command]
pub async fn sftp_home(state: State<'_, AppState>, session_id: String) -> Result<String, String> {
    tracing::debug!(session_id = %session_id, "SFTP home");
    let sftp_arc = get_sftp(&state, &session_id).await?;
    let guard = sftp_arc.lock().await;
    let sftp = guard
        .as_ref()
        .ok_or_else(|| format!("SFTP session closed for session '{}'", session_id))?;
    sftp.canonicalize(".").await.map_err(|e| e.to_string())
}

/// Changes permission bits. A link changes its target.
#[tauri::command]
pub async fn sftp_chmod(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
    mode: u32,
) -> Result<(), String> {
    tracing::debug!(session_id = %session_id, path = %path, "SFTP chmod");
    let path = validate_path(&path)?;
    if mode > 0o7777 {
        return Err("Invalid permissions".to_string());
    }
    let sftp_arc = get_sftp(&state, &session_id).await?;
    let guard = sftp_arc.lock().await;
    let sftp = guard
        .as_ref()
        .ok_or_else(|| format!("SFTP session closed for session '{}'", session_id))?;
    let mut attrs = russh_sftp::protocol::FileAttributes::empty();
    attrs.permissions = Some(mode);
    sftp.set_metadata(&path, attrs)
        .await
        .map_err(|e| e.to_string())
}
