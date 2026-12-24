use base64::Engine;
use tauri::State;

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

    let (on_data, on_exit) = super::ssh_cmds::terminal_events(app, &channel_id);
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
            &profile,
            cols,
            rows,
            worker_launch.control(),
            on_data,
            on_exit,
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

// Synchronous for the same reason as the SSH shell commands: order and no waiting.

#[tauri::command]
pub fn local_terminal_write(
    state: State<'_, AppState>,
    channel_id: String,
    data: String,
) -> Result<(), String> {
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&data)
        .map_err(|e| e.to_string())?;
    let local = state.local_terminal.lock().map_err(|e| e.to_string())?;
    local
        .write(&channel_id, &decoded)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn local_terminal_resize(
    state: State<'_, AppState>,
    channel_id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    let mut local = state.local_terminal.lock().map_err(|e| e.to_string())?;
    local
        .resize(&channel_id, cols, rows)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn local_terminal_close(state: State<'_, AppState>, channel_id: String) -> Result<(), String> {
    tracing::debug!(channel_id = %channel_id, "local_terminal_close");
    let session = state
        .local_terminal
        .lock()
        .map_err(|e| e.to_string())?
        .remove(&channel_id);
    // Closing a PTY can block on Windows.
    tauri::async_runtime::spawn_blocking(move || drop(session));
    Ok(())
}

#[tauri::command]
pub fn local_shell_choices() -> Vec<slopssh_core::local_terminal::profile::ShellChoice> {
    slopssh_core::local_terminal::profile::ShellProfile::available()
}
