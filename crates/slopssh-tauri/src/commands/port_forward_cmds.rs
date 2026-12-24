use slopssh_core::ssh::port_forward::{ForwardDirection, ForwardEntry, PortForwardRule};
use tauri::State;

use crate::AppState;

#[tauri::command]
pub async fn port_forward_start(
    state: State<'_, AppState>,
    session_id: String,
    bind_host: String,
    bind_port: u16,
    target_host: String,
    target_port: u16,
    direction: String,
) -> Result<String, String> {
    tracing::info!(
        session_id = %session_id,
        bind_host = %bind_host,
        bind_port,
        target_host = %target_host,
        target_port,
        direction = %direction,
        "port_forward_start"
    );

    let rule = match direction.as_str() {
        "local" => PortForwardRule::new_local(&bind_host, bind_port, &target_host, target_port),
        "remote" => PortForwardRule::new_remote(&bind_host, bind_port, &target_host, target_port),
        _ => return Err("Invalid direction: must be 'local' or 'remote'".to_string()),
    };

    let forward_id = rule.id.clone();

    let transport = state
        .ssh_manager
        .lock()
        .await
        .transport(&session_id)
        .map_err(|_| format!("No SSH connection for session '{}'", session_id))?;

    let entry = match rule.direction {
        ForwardDirection::Local => ForwardEntry::local(transport.handle().clone(), &rule).await,
        ForwardDirection::Remote => {
            ForwardEntry::remote(
                transport.handle().clone(),
                &rule,
                transport.remote_forwards().clone(),
            )
            .await
        }
    }
    .map_err(|e| e.to_string())?;

    let mut pf = state.port_forward_manager.lock().await;
    let current = state.ssh_manager.lock().await.transport(&session_id);
    if current.map(|current| current.generation()).ok() != Some(transport.generation()) {
        // Dropping the entry stops the listener.
        return Err("The SSH connection changed while starting the forward".into());
    }
    pf.insert(
        forward_id.clone(),
        session_id,
        transport.generation(),
        entry,
    );

    Ok(forward_id)
}

#[tauri::command]
pub async fn port_forward_stop(
    state: State<'_, AppState>,
    forward_id: String,
) -> Result<(), String> {
    tracing::info!(forward_id = %forward_id, "port_forward_stop");
    let entry = state
        .port_forward_manager
        .lock()
        .await
        .take(&forward_id)
        .map_err(|e| e.to_string())?;
    entry.cancel().await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn port_forward_list(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    tracing::debug!("port_forward_list");
    let pf = state.port_forward_manager.lock().await;
    Ok(pf
        .list_active()
        .into_iter()
        .map(|s| s.to_string())
        .collect())
}
