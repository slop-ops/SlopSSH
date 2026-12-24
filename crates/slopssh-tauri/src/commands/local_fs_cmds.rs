use slopssh_core::filesystem::local::LocalFileSystem;
use slopssh_core::filesystem::types::{FileSystem, FileType};

#[tauri::command]
pub async fn local_get_home() -> Result<String, String> {
    Ok(LocalFileSystem::get_home_dir())
}

#[tauri::command]
pub async fn local_get_drives() -> Result<Vec<String>, String> {
    Ok(LocalFileSystem::get_root_drives())
}

#[tauri::command]
pub async fn local_list_dir(path: Option<String>) -> Result<serde_json::Value, String> {
    let target_path = path.unwrap_or_else(LocalFileSystem::get_home_dir);
    let fs = LocalFileSystem::new();
    let entries = fs
        .list_dir(&target_path)
        .await
        .map_err(|e| format!("Failed to list directory '{}': {}", target_path, e))?;

    let json_entries: Vec<serde_json::Value> = entries
        .into_iter()
        .map(|entry| {
            let target = std::fs::read_link(&entry.path).ok();
            serde_json::json!({
                "name": entry.name,
                "path": entry.path,
                "isDir": entry.attributes.file_type == FileType::Directory,
                "isFile": entry.attributes.file_type == FileType::File,
                "isSymlink": entry.attributes.file_type == FileType::Symlink,
                "size": entry.attributes.size,
                "modified": entry.attributes.modified.map(|s| s * 1000),
                "permissions": entry.attributes.permissions,
                "linkTarget": target.as_ref().map(|t| t.to_string_lossy()),
                "linkIsDir": target.is_some() && std::path::Path::new(&entry.path).is_dir(),
            })
        })
        .collect();

    Ok(serde_json::Value::Array(json_entries))
}

#[tauri::command]
pub async fn local_mkdir(path: String) -> Result<(), String> {
    let fs = LocalFileSystem::new();
    fs.mkdir(&path)
        .await
        .map_err(|e| format!("Failed to create directory '{}': {}", path, e))
}

#[tauri::command]
pub async fn local_remove(path: String) -> Result<(), String> {
    let fs = LocalFileSystem::new();
    fs.remove(&path)
        .await
        .map_err(|e| format!("Failed to remove '{}': {}", path, e))
}

/// Renames without ever replacing an existing file.
#[tauri::command]
pub async fn local_rename(from: String, to: String) -> Result<(), String> {
    let fs = LocalFileSystem::new();
    fs.rename(&from, &to)
        .await
        .map_err(|e| format!("Failed to rename '{}' to '{}': {}", from, to, e))
}

/// Changes permission bits. A link changes its target.
#[tauri::command]
pub async fn local_chmod(path: String, mode: u32) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if mode > 0o7777 {
            return Err("Invalid permissions".to_string());
        }
        tokio::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode))
            .await
            .map_err(|e| format!("Failed to change permissions of '{}': {}", path, e))
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
        Err("Permissions cannot be changed on this system".to_string())
    }
}
