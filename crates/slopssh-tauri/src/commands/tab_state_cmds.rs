use slopssh_core::tab_state::workspace;

#[tauri::command]
pub async fn workspace_load() -> Result<workspace::Loaded, String> {
    tauri::async_runtime::spawn_blocking(workspace::load)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn workspace_save(state: workspace::Workspace) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || workspace::save(state))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}
