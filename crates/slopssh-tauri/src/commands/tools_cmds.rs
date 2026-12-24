use tauri::State;

use crate::AppState;

#[tauri::command]
pub async fn remote_exec(
    state: State<'_, AppState>,
    session_id: String,
    command: String,
    timeout_secs: Option<u64>,
) -> Result<serde_json::Value, String> {
    tracing::debug!(session_id = %session_id, "remote_exec");
    let handle = {
        let ssh_manager = state.ssh_manager.lock().await;
        ssh_manager
            .get_handle(&session_id)
            .ok_or_else(|| format!("No SSH connection for session '{}'", session_id))?
    };

    let result = slopssh_core::tools::remote_exec::RemoteExecutor::execute(
        &handle,
        &command,
        timeout_secs.unwrap_or(30),
    )
    .await
    .map_err(|e| e.to_string())?;

    Ok(serde_json::json!({
        "stdout": result.stdout_string(),
        "exitCode": result.exit_code,
    }))
}

#[tauri::command]
pub async fn read_log_tail(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
    lines: u32,
) -> Result<serde_json::Value, String> {
    if path.is_empty() || path.contains('\0') || !(1..=10_000).contains(&lines) {
        return Err("Invalid log path or line count".into());
    }
    // Read through stdin so even a path consisting of "-" is a literal filename.
    let path = slopssh_core::utils::shell_escape(&path);
    remote_exec(
        state,
        session_id,
        format!("tail -n {lines} 2>&1 < {path}"),
        Some(10),
    )
    .await
}

#[tauri::command]
pub async fn search_remote_files(
    state: State<'_, AppState>,
    session_id: String,
    directory: String,
    pattern: String,
    content: String,
    limit: u32,
) -> Result<serde_json::Value, String> {
    if directory.is_empty()
        || pattern.is_empty()
        || !(1..=10_000).contains(&limit)
        || [&directory, &pattern, &content]
            .iter()
            .any(|value| value.contains('\0'))
    {
        return Err("Invalid remote search input".into());
    }
    let directory = if directory.starts_with('/') {
        directory
    } else {
        format!("./{directory}")
    };
    let directory = slopssh_core::utils::shell_escape(&directory);
    let pattern = slopssh_core::utils::shell_escape(&pattern);
    let content_filter = if content.trim().is_empty() {
        String::new()
    } else {
        let content = slopssh_core::utils::shell_escape(&content);
        format!(r" -type f -exec grep -l -- {content} {{}} \;")
    };
    remote_exec(
        state,
        session_id,
        format!("find {directory} -name {pattern}{content_filter} 2>/dev/null | head -n {limit}"),
        Some(60),
    )
    .await
}

#[tauri::command]
pub async fn analyze_remote_directory(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
) -> Result<serde_json::Value, String> {
    if path.is_empty() || path.contains('\0') {
        return Err("Invalid remote directory".into());
    }
    let path = slopssh_core::utils::shell_escape(&path);
    remote_exec(
        state,
        session_id,
        format!("du -h --max-depth=1 -- {path} 2>/dev/null | sort -rh | head -n 50"),
        Some(5),
    )
    .await
}

#[tauri::command]
pub async fn signal_remote_process(
    state: State<'_, AppState>,
    session_id: String,
    pid: u32,
    signal: u8,
) -> Result<(), String> {
    if pid == 0 || pid > i32::MAX as u32 || !matches!(signal, 1 | 2 | 9 | 15) {
        return Err("Invalid process ID or signal".into());
    }
    let result = remote_exec(
        state,
        session_id,
        format!("kill -{signal} {pid} 2>&1"),
        Some(5),
    )
    .await?;
    if result["exitCode"].as_i64() != Some(0) {
        return Err("The remote system refused to signal the process".into());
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
    let handle = {
        let ssh_manager = state.ssh_manager.lock().await;
        ssh_manager
            .get_handle(&session_id)
            .ok_or_else(|| "Not connected".to_string())?
    };

    let sources_str = sources
        .iter()
        .map(|s| slopssh_core::utils::shell_escape(s))
        .collect::<Vec<_>>()
        .join(" ");

    let command = match format.as_str() {
        "tar.gz" => format!(
            "tar -czf {} {}",
            slopssh_core::utils::shell_escape(&archive_path),
            sources_str
        ),
        "tar.bz2" => format!(
            "tar -cjf {} {}",
            slopssh_core::utils::shell_escape(&archive_path),
            sources_str
        ),
        "tar" => format!(
            "tar -cf {} {}",
            slopssh_core::utils::shell_escape(&archive_path),
            sources_str
        ),
        "zip" => format!(
            "zip -r {} {}",
            slopssh_core::utils::shell_escape(&archive_path),
            sources_str
        ),
        _ => return Err(format!("Unsupported archive format: {}", format)),
    };

    let result = slopssh_core::tools::remote_exec::RemoteExecutor::execute(&handle, &command, 120)
        .await
        .map_err(|e| e.to_string())?;

    if result.exit_code != 0 {
        return Err(format!(
            "Archive creation failed (exit {}): {}",
            result.exit_code,
            result.stdout_string()
        ));
    }

    Ok(())
}

#[tauri::command]
pub async fn archive_extract(
    state: State<'_, AppState>,
    session_id: String,
    archive_path: String,
    target_dir: String,
) -> Result<(), String> {
    tracing::debug!(session_id = %session_id, "archive_extract");
    let handle = {
        let ssh_manager = state.ssh_manager.lock().await;
        ssh_manager
            .get_handle(&session_id)
            .ok_or_else(|| "Not connected".to_string())?
    };

    let mkdir_cmd = format!(
        "mkdir -p {}",
        slopssh_core::utils::shell_escape(&target_dir)
    );
    let _ = slopssh_core::tools::remote_exec::RemoteExecutor::execute(&handle, &mkdir_cmd, 10)
        .await
        .map_err(|e| e.to_string())?;

    let command = if archive_path.ends_with(".tar.gz") || archive_path.ends_with(".tgz") {
        format!(
            "tar -xzf {} -C {}",
            slopssh_core::utils::shell_escape(&archive_path),
            slopssh_core::utils::shell_escape(&target_dir)
        )
    } else if archive_path.ends_with(".tar.bz2") {
        format!(
            "tar -xjf {} -C {}",
            slopssh_core::utils::shell_escape(&archive_path),
            slopssh_core::utils::shell_escape(&target_dir)
        )
    } else if archive_path.ends_with(".tar") {
        format!(
            "tar -xf {} -C {}",
            slopssh_core::utils::shell_escape(&archive_path),
            slopssh_core::utils::shell_escape(&target_dir)
        )
    } else if archive_path.ends_with(".zip") {
        format!(
            "unzip -o {} -d {}",
            slopssh_core::utils::shell_escape(&archive_path),
            slopssh_core::utils::shell_escape(&target_dir)
        )
    } else {
        format!(
            "tar -xf {} -C {} 2>/dev/null || unzip -o {} -d {}",
            slopssh_core::utils::shell_escape(&archive_path),
            slopssh_core::utils::shell_escape(&target_dir),
            slopssh_core::utils::shell_escape(&archive_path),
            slopssh_core::utils::shell_escape(&target_dir)
        )
    };

    let result = slopssh_core::tools::remote_exec::RemoteExecutor::execute(&handle, &command, 120)
        .await
        .map_err(|e| e.to_string())?;

    if result.exit_code != 0 {
        return Err(format!(
            "Archive extraction failed (exit {}): {}",
            result.exit_code,
            result.stdout_string()
        ));
    }

    Ok(())
}
