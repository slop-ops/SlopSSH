use base64::Engine;
use slopssh_core::ssh::connection::{ConnectionPhase, ConnectionProgress, SshError};
use tauri::{Emitter, State};

use crate::AppState;

#[tauri::command]
pub async fn ssh_connect(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    attempt_id: uuid::Uuid,
    session_id: String,
    password: Option<String>,
    save_password: Option<bool>,
) -> Result<serde_json::Value, String> {
    let progress = {
        let window = window.clone();
        let event = format!("ssh-connection-phase-{attempt_id}");
        ConnectionProgress(std::sync::Arc::new(move |phase| {
            let _ = window.emit_to(window.label(), &event, phase);
        }))
    };
    (progress.0)(ConnectionPhase::Resolving);
    let result = establish_session(
        window,
        &state,
        attempt_id,
        session_id,
        password,
        save_password,
        progress.clone(),
    )
    .await;
    let phase = match &result {
        Ok(_) => ConnectionPhase::Connected,
        Err(error) => error.phase,
    };
    (progress.0)(phase);
    result.map_err(|error| error.message)
}

struct AttemptError {
    phase: ConnectionPhase,
    message: String,
}

impl AttemptError {
    fn cancelled() -> Self {
        Self {
            phase: ConnectionPhase::Cancelled,
            message: "SSH connection cancelled".into(),
        }
    }
}

impl From<String> for AttemptError {
    fn from(message: String) -> Self {
        Self {
            phase: ConnectionPhase::Failed,
            message,
        }
    }
}

impl From<SshError> for AttemptError {
    fn from(error: SshError) -> Self {
        let phase = if matches!(error, SshError::HostKeyRejected(_)) {
            ConnectionPhase::Cancelled
        } else {
            ConnectionPhase::Failed
        };
        Self {
            phase,
            message: error.to_string(),
        }
    }
}

async fn establish_session(
    window: tauri::WebviewWindow,
    state: &AppState,
    attempt_id: uuid::Uuid,
    session_id: String,
    password: Option<String>,
    save_password: Option<bool>,
    progress: ConnectionProgress,
) -> Result<serde_json::Value, AttemptError> {
    tracing::info!(session_id = %session_id, "ssh_connect");

    let (mut attempt, prompt) =
        state
            .host_key_prompts
            .start(window, session_id.clone(), attempt_id)?;

    let session_info = {
        let session_store = state.session_store.lock().await;
        let root = session_store.root();
        find_session(root, &session_id)
            .cloned()
            .ok_or_else(|| format!("Session '{}' not found in session store", session_id))?
    };

    session_info
        .validate()
        .map_err(|e| format!("Invalid session: {}", e))?;

    let auth = match session_info.auth_type {
        slopssh_core::session::AuthType::Password => {
            let p = if let Some(ref pw) = password {
                pw.clone()
            } else {
                let store = state.credential_store.lock().await;
                store
                    .get_credential(&session_id, "password")
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| "password_required".to_string())?
            };
            slopssh_core::ssh::auth::AuthMethod::Password { password: p }
        }
        slopssh_core::session::AuthType::PublicKey => {
            let key_path = session_info.private_key_path.clone().ok_or_else(|| {
                format!(
                    "No private key path configured for session '{}'",
                    session_id
                )
            })?;
            let passphrase = if let Some(ref pk) = session_info.passphrase_key {
                let store = state.credential_store.lock().await;
                store
                    .get_credential(pk, "passphrase")
                    .map_err(|e| e.to_string())?
            } else {
                let store = state.credential_store.lock().await;
                store
                    .get_credential(&session_id, "passphrase")
                    .map_err(|e| e.to_string())?
            };
            slopssh_core::ssh::auth::AuthMethod::PublicKey {
                key_path,
                passphrase,
            }
        }
        slopssh_core::session::AuthType::KeyboardInteractive => {
            let p = if let Some(ref pw) = password {
                pw.clone()
            } else {
                let store = state.credential_store.lock().await;
                store
                    .get_credential(&session_id, "password")
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| "password_required".to_string())?
            };
            slopssh_core::ssh::auth::AuthMethod::KeyboardInteractive { responses: vec![p] }
        }
        slopssh_core::session::AuthType::None => slopssh_core::ssh::auth::AuthMethod::None,
    };

    let proxy = resolve_proxy(state, &session_info).await?;
    let jump_credentials = resolve_jump_credentials(state, &session_info).await;
    let options = {
        let settings = state.settings.lock().await;
        slopssh_core::ssh::connection::ConnectionOptions {
            keep_alive_interval_secs: Some(settings.keep_alive_interval_secs),
            enable_compression: settings.enable_compression,
            connection_timeout_secs: settings.connection_timeout_secs,
            host_key_prompt: Some(prompt),
            progress: Some(progress),
            proxy,
            ..Default::default()
        }
    };
    let establish = slopssh_core::ssh::session_manager::SessionManager::establish(
        session_info,
        auth,
        options,
        &jump_credentials,
    );
    let (result, session) = tokio::select! {
        biased;
        _ = attempt.cancelled() => return Err(AttemptError::cancelled()),
        result = establish => result?,
    };
    let mut manager = state.ssh_manager.lock().await;
    if attempt.is_cancelled() {
        return Err(AttemptError::cancelled());
    }
    manager.install(session_id.clone(), session).await;
    drop(manager);
    #[cfg(feature = "plugins")]
    super::plugin_cmds::announce_connection(
        state,
        &session_id,
        slopssh_core::plugin::ConnectionState::Connected,
    )
    .await;

    if save_password.unwrap_or(false)
        && let Some(ref pw) = password
    {
        let store = state.credential_store.lock().await;
        if store.save_credential(&session_id, "password", pw).is_err() {
            tracing::warn!(session_id = %session_id, "Failed to save password to credential store");
        }
    }

    serde_json::to_value(&result).map_err(|error| error.to_string().into())
}

#[tauri::command]
pub async fn ssh_is_connected(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<bool, String> {
    let ssh_manager = state.ssh_manager.lock().await;
    Ok(ssh_manager.get_handle(&session_id).is_some())
}

#[tauri::command]
pub fn decide_host_key(
    state: State<'_, AppState>,
    id: uuid::Uuid,
    decision: slopssh_core::ssh::connection::HostKeyDecision,
) -> Result<(), String> {
    state.host_key_prompts.decide(id, decision)
}

#[tauri::command]
pub async fn ssh_disconnect(state: State<'_, AppState>, session_id: String) -> Result<(), String> {
    tracing::info!(session_id = %session_id, "ssh_disconnect");
    state.host_key_prompts.cancel_session(&session_id);
    {
        let mut sftp_sessions = state.sftp_sessions.lock().await;
        if let Some(sftp_arc) = sftp_sessions.remove(&session_id) {
            let mut guard = sftp_arc.lock().await;
            if let Some(sftp) = guard.take() {
                let _ = sftp.close().await;
            }
        }
    }
    {
        let mut pool = state.connection_pool.lock().await;
        pool.close_session(&session_id).await;
    }
    let mut ssh_manager = state.ssh_manager.lock().await;
    ssh_manager
        .disconnect(&session_id)
        .await
        .map_err(|e| e.to_string())?;
    drop(ssh_manager);
    #[cfg(feature = "plugins")]
    super::plugin_cmds::announce_connection(
        &state,
        &session_id,
        slopssh_core::plugin::ConnectionState::Disconnected,
    )
    .await;
    Ok(())
}

#[tauri::command]
pub async fn ssh_open_shell(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    session_id: String,
    channel_id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    tracing::debug!(session_id = %session_id, channel_id = %channel_id, cols, rows, "ssh_open_shell");

    #[cfg(unix)]
    let (handle, x11_display) = {
        let ssh_manager = state.ssh_manager.lock().await;
        ssh_manager
            .get_shell_params(&session_id)
            .map_err(|e| e.to_string())?
    };

    #[cfg(not(unix))]
    let handle = {
        let ssh_manager = state.ssh_manager.lock().await;
        ssh_manager
            .get_shell_params(&session_id)
            .map_err(|e| e.to_string())?
    };

    #[cfg(unix)]
    let channel = if let Some(display) = &x11_display {
        slopssh_core::ssh::channel::ShellChannel::open_with_x11(&handle, cols, rows, display).await
    } else {
        slopssh_core::ssh::channel::ShellChannel::open(&handle, cols, rows).await
    }
    .map_err(|e| e.to_string())?;

    #[cfg(not(unix))]
    let channel = slopssh_core::ssh::channel::ShellChannel::open(&handle, cols, rows)
        .await
        .map_err(|e| e.to_string())?;

    let app_clone = app.clone();
    let cid = channel_id.clone();
    let mut ssh_manager = state.ssh_manager.lock().await;
    ssh_manager
        .insert_shell_channel(&session_id, &channel_id, channel)
        .map_err(|e| e.to_string())?;

    ssh_manager
        .spawn_shell_read_loop(&session_id, &channel_id, move |data| {
            let encoded = base64::engine::general_purpose::STANDARD.encode(&data);
            if let Err(e) = app_clone.emit(&format!("terminal-output-{}", cid), encoded) {
                tracing::error!(channel_id = %cid, error = %e, "Failed to emit terminal output event");
            }
        })
        .map_err(|e| e.to_string())?;

    Ok(())
}

#[tauri::command]
pub async fn ssh_write_shell(
    state: State<'_, AppState>,
    session_id: String,
    channel_id: String,
    data: String,
) -> Result<(), String> {
    tracing::debug!(session_id = %session_id, channel_id = %channel_id, "ssh_write_shell");
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&data)
        .map_err(|e| e.to_string())?;
    let mut ssh_manager = state.ssh_manager.lock().await;
    ssh_manager
        .shell_write(&session_id, &channel_id, &decoded)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn ssh_resize_shell(
    state: State<'_, AppState>,
    session_id: String,
    channel_id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    tracing::debug!(session_id = %session_id, channel_id = %channel_id, cols, rows, "ssh_resize_shell");
    let ssh_manager = state.ssh_manager.lock().await;
    ssh_manager
        .shell_resize(&session_id, &channel_id, cols, rows)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn ssh_close_shell(
    state: State<'_, AppState>,
    session_id: String,
    channel_id: String,
) -> Result<(), String> {
    tracing::debug!(session_id = %session_id, channel_id = %channel_id, "ssh_close_shell");
    let mut ssh_manager = state.ssh_manager.lock().await;
    ssh_manager
        .close_shell(&session_id, &channel_id)
        .await
        .map_err(|e| e.to_string())
}

pub(super) fn find_session<'a>(
    folder: &'a slopssh_core::session::folder::SessionFolder,
    id: &str,
) -> Option<&'a slopssh_core::session::info::SessionInfo> {
    for item in &folder.items {
        if item.id == id {
            return Some(item);
        }
    }
    for sub in &folder.folders {
        if let Some(found) = find_session(sub, id) {
            return Some(found);
        }
    }
    None
}

async fn resolve_proxy(
    state: &AppState,
    session: &slopssh_core::session::info::SessionInfo,
) -> Result<Option<slopssh_core::ssh::proxy::ProxyConfig>, String> {
    use slopssh_core::{session::ProxyType, ssh::proxy};

    let proxy_type = match session.proxy_type {
        ProxyType::None => return Ok(None),
        ProxyType::Http => proxy::ProxyType::Http,
        ProxyType::Socks5 => proxy::ProxyType::Socks5,
    };
    let password = if session.proxy_user.is_some() {
        let store = state.credential_store.lock().await;
        store
            .get_credential(
                session.proxy_password_key.as_deref().unwrap_or(&session.id),
                "proxy_password",
            )
            .map_err(|_| "Could not read the proxy credential".to_owned())?
    } else {
        None
    };
    if session.proxy_user.is_some() && password.is_none() {
        return Err("The configured proxy requires a saved proxy password".into());
    }
    Ok(Some(proxy::ProxyConfig {
        proxy_type,
        host: session.proxy_host.clone().ok_or("Proxy host is missing")?,
        port: session.proxy_port.ok_or("Proxy port is missing")?,
        username: session.proxy_user.clone(),
        password,
    }))
}

async fn resolve_jump_credentials(
    state: &AppState,
    session_info: &slopssh_core::session::info::SessionInfo,
) -> std::collections::HashMap<String, String> {
    let mut creds = std::collections::HashMap::new();
    let store = state.credential_store.lock().await;

    for jh_str in &session_info.jump_hosts {
        if let Ok(jh) = serde_json::from_str::<slopssh_core::ssh::jump_host::JumpHost>(jh_str)
            && let Some(ref pk) = jh.password_key
            && let Ok(Some(password)) = store.get_credential(pk, "password")
        {
            creds.insert(pk.clone(), password);
        }
    }

    creds
}
