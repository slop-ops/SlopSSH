use slopssh_core::ssh::port_forward::{
    ForwardDirection, ForwardEntry, ForwardInfo, PortForwardRule,
};
use tauri::State;

use crate::AppState;

// The parameters are the fields of the webview request.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn port_forward_start(
    state: State<'_, AppState>,
    session_id: String,
    bind_host: String,
    bind_port: u16,
    target_host: String,
    target_port: u16,
    direction: String,
    allow_remote_access: bool,
) -> Result<ForwardInfo, String> {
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

    rule.validate()?;
    if !rule.binds_loopback_only() && !allow_remote_access {
        return Err(format!(
            "Listening on {} lets other machines connect. Confirm this to continue",
            rule.bind_host
        ));
    }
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
        session_id.clone(),
        transport.generation(),
        entry,
    );

    pf.list(&session_id)
        .into_iter()
        .find(|info| info.id == forward_id)
        .ok_or_else(|| "The forward ended while starting".into())
}

/// Stops a running forward or dismisses one that already ended.
#[tauri::command]
pub async fn port_forward_stop(
    state: State<'_, AppState>,
    forward_id: String,
) -> Result<(), String> {
    tracing::info!(forward_id = %forward_id, "port_forward_stop");
    let mut tracked = {
        let mut pf = state.port_forward_manager.lock().await;
        if pf.dismiss(&forward_id) {
            return Ok(());
        }
        pf.take_tracked(&forward_id).map_err(|e| e.to_string())?
    };
    // The server's confirmation is awaited without holding the lock.
    if let Err(error) = tracked.entry.stop().await {
        let message = error.to_string();
        state
            .port_forward_manager
            .lock()
            .await
            .stop_failed(tracked, message.clone());
        return Err(message);
    }
    Ok(())
}

#[tauri::command]
pub async fn port_forward_list(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<Vec<ForwardInfo>, String> {
    tracing::debug!(session_id = %session_id, "port_forward_list");
    Ok(state.port_forward_manager.lock().await.list(&session_id))
}
