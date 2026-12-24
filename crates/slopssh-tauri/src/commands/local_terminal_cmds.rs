use base64::Engine;
use tauri::{Emitter, State};

use crate::AppState;

#[tauri::command]
pub async fn local_terminal_open(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    channel_id: String,
    cols: u16,
    rows: u16,
    use_system_shell: Option<bool>,
) -> Result<(), String> {
    tracing::debug!(channel_id = %channel_id, cols, rows, "local_terminal_open");
    let launch = state
        .local_terminal
        .lock()
        .map_err(|error| error.to_string())?
        .reserve(channel_id.clone())
        .map_err(|error| error.to_string())?;

    let output_window = app.clone();
    let output_channel = format!("terminal-output-{channel_id}");
    let exit_channel = format!("local-terminal-exit-{channel_id}");
    let output_launch = launch.clone();
    let exit_launch = launch.clone();
    let on_data = move |data: Vec<u8>| {
        if !output_launch.is_cancelled() {
            let encoded = base64::engine::general_purpose::STANDARD.encode(&data);
            let _ = output_window.emit(&output_channel, encoded);
        }
    };
    let on_exit = move |code: Option<u32>| {
        if !exit_launch.is_cancelled() {
            let _ = app.emit(&exit_channel, code);
        }
    };
    let profile = if use_system_shell.unwrap_or(false) {
        Default::default()
    } else {
        state.settings.lock().await.local_shell.clone()
    };
    let registry = state.local_terminal.clone();
    let worker_launch = launch.clone();
    let worker_channel = channel_id.clone();
    let result = tokio::task::spawn_blocking(move || {
        if worker_launch.is_cancelled() {
            return Err("Local terminal launch was cancelled".to_owned());
        }
        let session = slopssh_core::local_terminal::pty::LocalTerminalSession::new(
            &profile, cols, rows, on_data, on_exit,
        )
        .map_err(|error| error.to_string())?;
        let completed = registry
            .lock()
            .map_err(|error| error.to_string())?
            .complete(&worker_channel, &worker_launch, session);
        // Any rejected PTY must be dropped outside the registry lock.
        completed.map_err(|_session| "Local terminal launch was cancelled".to_owned())
    })
    .await
    .map_err(|error| error.to_string())
    .and_then(|result| result);

    if result.is_err() {
        state
            .local_terminal
            .lock()
            .map_err(|error| error.to_string())?
            .abort(&channel_id, &launch);
    }
    result
}

#[tauri::command]
pub async fn local_terminal_write(
    state: State<'_, AppState>,
    channel_id: String,
    data: String,
) -> Result<(), String> {
    tracing::debug!(channel_id = %channel_id, "local_terminal_write");
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&data)
        .map_err(|e| e.to_string())?;
    let mut local = state.local_terminal.lock().map_err(|e| e.to_string())?;
    local
        .write(&channel_id, &decoded)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn local_terminal_resize(
    state: State<'_, AppState>,
    channel_id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    tracing::debug!(channel_id = %channel_id, cols, rows, "local_terminal_resize");
    let local = state.local_terminal.lock().map_err(|e| e.to_string())?;
    local
        .resize(&channel_id, cols, rows)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn local_terminal_close(
    state: State<'_, AppState>,
    channel_id: String,
) -> Result<(), String> {
    tracing::debug!(channel_id = %channel_id, "local_terminal_close");
    let session = state
        .local_terminal
        .lock()
        .map_err(|e| e.to_string())?
        .remove(&channel_id);
    tokio::task::spawn_blocking(move || drop(session))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn local_shell_choices() -> Vec<slopssh_core::local_terminal::profile::ShellChoice> {
    slopssh_core::local_terminal::profile::ShellProfile::available()
}
