use base64::Engine;
use slopssh_core::session::AuthType;
use slopssh_core::ssh::auth::AuthMethod;
use slopssh_core::ssh::connection::{ConnectionPhase, ConnectionProgress, SshError};
use slopssh_core::ssh::session_manager::EstablishedSession;
use slopssh_core::terminal::TerminalExit;
use tauri::{Emitter, Manager, State};

use crate::AppState;
use crate::host_key_prompts::{AuthAnswer, ConnectionAttempt};
use crate::state::close_sftp;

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
        let phase = if matches!(
            error,
            SshError::HostKeyRejected(_) | SshError::AuthCancelled(_)
        ) {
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
    let app = window.app_handle().clone();

    let (mut attempt, prompt, auth_prompt) =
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
    let saves_password = session_info.auth_type == AuthType::Password;

    // Whatever is not saved is asked for while connecting.
    let auth = match session_info.auth_type {
        AuthType::Password => {
            let saved = match password.clone() {
                Some(password) => Some(password),
                None => state
                    .credential_store
                    .lock()
                    .await
                    .get_credential(&session_id, "password")
                    .map_err(|e| e.to_string())?,
            };
            match saved {
                Some(password) => AuthMethod::Password { password },
                None => AuthMethod::AskPassword,
            }
        }
        AuthType::PublicKey => {
            let key_path = session_info.private_key_path.clone().ok_or_else(|| {
                format!(
                    "No private key path configured for session '{}'",
                    session_id
                )
            })?;
            let key = session_info
                .passphrase_key
                .as_deref()
                .unwrap_or(&session_id);
            let passphrase = state
                .credential_store
                .lock()
                .await
                .get_credential(key, "passphrase")
                .map_err(|e| e.to_string())?;
            AuthMethod::PublicKey {
                key_path,
                passphrase,
            }
        }
        AuthType::KeyboardInteractive => AuthMethod::KeyboardInteractive,
        AuthType::None => AuthMethod::None,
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
            auth_prompt: Some(auth_prompt),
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
    install_session(&app, state, &session_id, &attempt, session).await?;

    let supplied = password.filter(|_| save_password.unwrap_or(false));
    if saves_password && let Some(password) = attempt.password_to_save(supplied) {
        let store = state.credential_store.lock().await;
        if store
            .save_credential(&session_id, "password", &password)
            .is_err()
        {
            tracing::warn!(session_id = %session_id, "Failed to save password to credential store");
        }
    }

    serde_json::to_value(&result).map_err(|error| error.to_string().into())
}

#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum SessionState {
    Connected,
    Lost,
    Closed,
}

fn emit_session_state(
    app: &tauri::AppHandle,
    session_id: &str,
    state: SessionState,
    generation: u64,
) {
    let payload = serde_json::json!({ "state": state, "generation": generation });
    if let Err(error) = app.emit(&format!("session-state-{session_id}"), payload) {
        tracing::warn!(%session_id, %error, "Failed to emit session state");
    }
}

/// Makes a new connection live, cleans up the previous one and watches for loss.
async fn install_session(
    app: &tauri::AppHandle,
    state: &AppState,
    session_id: &str,
    attempt: &ConnectionAttempt,
    session: EstablishedSession,
) -> Result<(), AttemptError> {
    let (generation, closed, previous, sftp) = {
        let mut sftp_sessions = state.sftp_sessions.lock().await;
        let mut manager = state.ssh_manager.lock().await;
        if attempt.is_cancelled() {
            return Err(AttemptError::cancelled());
        }
        let (generation, previous) = manager.install(session_id.to_owned(), session);
        let closed = manager
            .transport(session_id)
            .map_err(AttemptError::from)?
            .closed();
        (
            generation,
            closed,
            previous,
            sftp_sessions.remove(session_id),
        )
    };
    if let Some(previous) = previous {
        state.retire(session_id, previous, sftp).await;
    } else if let Some(sftp) = sftp {
        close_sftp(sftp);
    }
    emit_session_state(app, session_id, SessionState::Connected, generation);
    #[cfg(feature = "plugins")]
    super::plugin_cmds::announce_connection(
        state,
        session_id,
        slopssh_core::plugin::ConnectionState::Connected,
    )
    .await;

    let app = app.clone();
    let session_id = session_id.to_owned();
    tauri::async_runtime::spawn(async move {
        closed.await;
        let state = app.state::<AppState>();
        let (lost, sftp) = {
            let mut sftp_sessions = state.sftp_sessions.lock().await;
            let mut manager = state.ssh_manager.lock().await;
            // Nothing to do when this generation was disconnected or replaced.
            let Some(lost) = manager.remove_lost(&session_id, generation) else {
                return;
            };
            (lost, sftp_sessions.remove(&session_id))
        };
        tracing::warn!(session_id = %session_id, generation, "SSH connection lost");
        state.retire(&session_id, lost, sftp).await;
        emit_session_state(&app, &session_id, SessionState::Lost, generation);
        #[cfg(feature = "plugins")]
        super::plugin_cmds::announce_connection(
            &state,
            &session_id,
            slopssh_core::plugin::ConnectionState::Disconnected,
        )
        .await;
    });
    Ok(())
}

#[tauri::command]
pub async fn ssh_is_connected(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<bool, String> {
    let ssh_manager = state.ssh_manager.lock().await;
    Ok(ssh_manager.is_connected(&session_id))
}

#[tauri::command]
pub fn decide_host_key(
    state: State<'_, AppState>,
    id: uuid::Uuid,
    decision: slopssh_core::ssh::connection::HostKeyDecision,
) -> Result<(), String> {
    state.host_key_prompts.decide(id, decision)
}

/// Answers one authentication challenge; no `answers` cancels the login.
#[tauri::command]
pub fn answer_auth_challenge(
    state: State<'_, AppState>,
    id: uuid::Uuid,
    answers: Option<Vec<String>>,
    save: bool,
) -> Result<(), String> {
    state
        .host_key_prompts
        .answer(id, answers.map(|answers| AuthAnswer { answers, save }))
}

/// Cancels a pending connection attempt. A live connection is left alone.
#[tauri::command]
pub fn ssh_cancel_connect(state: State<'_, AppState>, session_id: String) {
    state.host_key_prompts.cancel_session(&session_id);
}

#[tauri::command]
pub async fn ssh_disconnect(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    session_id: String,
) -> Result<(), String> {
    tracing::info!(session_id = %session_id, "ssh_disconnect");
    state.host_key_prompts.cancel_session(&session_id);
    let (session, sftp, generation) = {
        let mut sftp_sessions = state.sftp_sessions.lock().await;
        let mut manager = state.ssh_manager.lock().await;
        let session = manager.remove(&session_id);
        let generation = manager.generation(&session_id);
        (session, sftp_sessions.remove(&session_id), generation)
    };
    if let Some(session) = session {
        state.retire(&session_id, session, sftp).await;
        #[cfg(feature = "plugins")]
        super::plugin_cmds::announce_connection(
            &state,
            &session_id,
            slopssh_core::plugin::ConnectionState::Disconnected,
        )
        .await;
    }
    // The user ended the session, so its forwards are not kept as lost.
    state
        .port_forward_manager
        .lock()
        .await
        .end_session(&session_id, generation);
    if generation > 0 {
        emit_session_state(&app, &session_id, SessionState::Closed, generation);
    }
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
    let shell = state
        .ssh_manager
        .lock()
        .await
        .prepare_shell(&session_id, &channel_id, cols, rows)
        .map_err(|e| e.to_string())?;

    let (on_output, on_exit) = terminal_events(app, &channel_id);
    shell
        .open(on_output, on_exit)
        .await
        .map_err(|e| e.to_string())
}

/// The output and exit events of one terminal channel.
pub(crate) fn terminal_events(
    app: tauri::AppHandle,
    channel_id: &str,
) -> (
    impl FnMut(Vec<u8>) + Send + 'static,
    impl FnOnce(TerminalExit) + Send + 'static,
) {
    let output_app = app.clone();
    let output_event = format!("terminal-output-{channel_id}");
    let exit_event = format!("terminal-exit-{channel_id}");
    let on_output = move |data: Vec<u8>| {
        let encoded = base64::engine::general_purpose::STANDARD.encode(&data);
        if let Err(error) = output_app.emit(&output_event, encoded) {
            tracing::error!(%error, "Failed to emit terminal output event");
        }
    };
    let on_exit = move |exit: TerminalExit| {
        if let Err(error) = app.emit(&exit_event, exit) {
            tracing::error!(%error, "Failed to emit terminal exit event");
        }
    };
    (on_output, on_exit)
}

// Input, resize, close and acknowledgements are synchronous commands: they only
// queue work, and they run in the order the webview sends them.

#[tauri::command]
pub fn ssh_write_shell(
    state: State<'_, AppState>,
    session_id: String,
    channel_id: String,
    data: String,
) -> Result<(), String> {
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&data)
        .map_err(|e| e.to_string())?;
    state
        .shells
        .write(&session_id, &channel_id, decoded)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn ssh_resize_shell(
    state: State<'_, AppState>,
    session_id: String,
    channel_id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    state
        .shells
        .resize(&session_id, &channel_id, cols, rows)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn ssh_close_shell(state: State<'_, AppState>, session_id: String, channel_id: String) {
    tracing::debug!(session_id = %session_id, channel_id = %channel_id, "ssh_close_shell");
    state.shells.close(&session_id, &channel_id);
}

/// The frontend finished rendering `bytes` of a local or SSH terminal's output.
#[tauri::command]
pub fn terminal_ack(state: State<'_, AppState>, channel_id: String, bytes: usize) {
    state.shells.acknowledge(&channel_id, bytes);
    if let Ok(local) = state.local_terminal.lock() {
        local.acknowledge(&channel_id, bytes);
    }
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
