#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use slopssh_core::config::settings::SettingsManager;
use slopssh_core::session::store::SessionStore;
use tauri::{Emitter, Manager};

mod commands;
mod host_key_prompts;
#[cfg(feature = "ipc-bench")]
mod ipc_bench;
mod menu;
mod quit;
mod state;
mod tray_host;

use commands::{
    analyze_remote_directory, answer_auth_challenge, app_capabilities, archive_create,
    archive_extract, check_for_updates, create_folder, create_session, create_snippet,
    credential_delete, credential_exists, credential_migrate_legacy, credential_save,
    credential_status, decide_host_key, delete_session, delete_snippet, deploy_public_key,
    editor_open, editor_save, export_sessions, generate_key_pair, get_app_version, get_settings,
    get_version, import_apply, import_preview, list_local_keys, list_remote_keys, list_sessions,
    list_snippets, list_system_fonts, local_chmod, local_get_drives, local_get_home,
    local_list_dir, local_mkdir, local_remove, local_rename, local_shell_choices,
    local_terminal_close, local_terminal_open, local_terminal_resize, local_terminal_write,
    move_session, port_forward_list, port_forward_start, port_forward_stop, read_public_key,
    save_settings, search_remote_files, sftp_chmod, sftp_connect, sftp_disconnect, sftp_home,
    sftp_list_dir, sftp_mkdir, sftp_remove, sftp_rename, sftp_stat, signal_remote_process,
    ssh_cancel_connect, ssh_close_shell, ssh_connect, ssh_disconnect, ssh_is_connected,
    ssh_open_shell, ssh_resize_shell, ssh_write_shell, storage_notices, terminal_ack, tool_cancel,
    tool_capabilities, tool_log_page, tool_log_search, tool_snapshot, transfer_cancel,
    transfer_clear_completed, transfer_enqueue, transfer_inspect, transfer_list,
    transfer_partial_delete, transfer_partial_forget, transfer_partials, transfer_retry,
    transfer_retry_snapshot, transfer_upload_dropped, update_session, update_snippet,
    update_tray_tooltip, workspace_load, workspace_save, x11_available,
};
#[cfg(feature = "plugins")]
use commands::{
    plugin_commands, plugin_grant, plugin_list, plugin_remove, plugin_revoke, plugin_run_command,
    plugin_set_enabled,
};
use state::AppState;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Default)]
struct WindowBounds {
    x: Option<i32>,
    y: Option<i32>,
    width: f64,
    height: f64,
}

fn bounds_file_path() -> Option<std::path::PathBuf> {
    slopssh_core::config::paths::config_dir()
        .ok()
        .map(|dir| dir.join("window_bounds.json"))
}

fn load_window_bounds() -> Option<WindowBounds> {
    let path = bounds_file_path()?;
    if !path.exists() {
        return None;
    }
    let content = std::fs::read_to_string(&path).ok()?;
    serde_json::from_str(&content).ok()
}

fn save_window_bounds_on_close(window: &tauri::WebviewWindow) {
    let path = match bounds_file_path() {
        Some(p) => p,
        None => return,
    };

    let size = window.inner_size().ok();
    let pos = window.outer_position().ok();

    let bounds = WindowBounds {
        x: pos.map(|p| p.x),
        y: pos.map(|p| p.y),
        width: size.map(|s| s.width as f64).unwrap_or(1280.0),
        height: size.map(|s| s.height as f64).unwrap_or(800.0),
    };

    if let Ok(content) = serde_json::to_string_pretty(&bounds)
        && let Err(error) = slopssh_core::storage::write_atomic(&path, content.as_bytes())
    {
        tracing::warn!(%error, "Could not save the window bounds");
    }
}

/// The window is built here rather than from the configuration alone, which has
/// no switch for clipboard access. Without it WebKitGTK refuses to read text
/// that another application copied, so pasting into a terminal fails.
fn create_main_window(app: &tauri::AppHandle) -> tauri::Result<()> {
    for config in app
        .config()
        .app
        .windows
        .iter()
        .filter(|w| w.label == "main")
    {
        tauri::WebviewWindowBuilder::from_config(app, config)?
            .enable_clipboard_access()
            .build()?;
    }
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let settings = SettingsManager::load().unwrap_or_default();
    slopssh_core::logging::init(&settings.log_level);

    let session_store = SessionStore::load().unwrap_or_else(|_| {
        let root = slopssh_core::session::folder::SessionFolder::new("Root");
        SessionStore::from(root)
    });

    // Loaded now so that a damaged file is reported when the window first asks.
    let _ = slopssh_core::snippets::SnippetManager::load();

    let saved_bounds = load_window_bounds();

    tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .manage(AppState::new(settings, session_store))
        .manage(slopssh_core::tools::requests::ToolRequests::default())
        .manage(quit::QuitGate::default())
        .invoke_handler(tauri::generate_handler![
            #[cfg(feature = "ipc-bench")]
            ipc_bench::ipc_bench,
            get_settings,
            save_settings,
            list_sessions,
            create_session,
            update_session,
            delete_session,
            create_folder,
            move_session,
            get_app_version,
            storage_notices,
            ssh_connect,
            ssh_disconnect,
            ssh_is_connected,
            ssh_open_shell,
            ssh_write_shell,
            ssh_resize_shell,
            ssh_close_shell,
            terminal_ack,
            decide_host_key,
            sftp_connect,
            sftp_disconnect,
            sftp_list_dir,
            sftp_mkdir,
            sftp_remove,
            sftp_rename,
            sftp_stat,
            sftp_home,
            local_get_home,
            local_get_drives,
            local_list_dir,
            local_mkdir,
            local_remove,
            local_rename,
            list_snippets,
            create_snippet,
            update_snippet,
            delete_snippet,
            tool_cancel,
            tool_capabilities,
            tool_snapshot,
            tool_log_page,
            tool_log_search,
            analyze_remote_directory,
            search_remote_files,
            signal_remote_process,
            list_local_keys,
            list_remote_keys,
            generate_key_pair,
            deploy_public_key,
            read_public_key,
            port_forward_start,
            port_forward_stop,
            port_forward_list,
            answer_auth_challenge,
            ssh_cancel_connect,
            x11_available,
            import_preview,
            import_apply,
            export_sessions,
            credential_save,
            credential_status,
            credential_migrate_legacy,
            credential_delete,
            credential_exists,
            local_shell_choices,
            local_terminal_open,
            local_terminal_write,
            local_terminal_resize,
            local_terminal_close,
            get_version,
            list_system_fonts,
            check_for_updates,
            update_tray_tooltip,
            app_capabilities,
            #[cfg(feature = "plugins")]
            plugin_list,
            #[cfg(feature = "plugins")]
            plugin_grant,
            #[cfg(feature = "plugins")]
            plugin_set_enabled,
            #[cfg(feature = "plugins")]
            plugin_revoke,
            #[cfg(feature = "plugins")]
            plugin_remove,
            #[cfg(feature = "plugins")]
            plugin_commands,
            #[cfg(feature = "plugins")]
            plugin_run_command,
            // Files
            transfer_enqueue,
            transfer_upload_dropped,
            transfer_inspect,
            transfer_cancel,
            transfer_retry,
            transfer_retry_snapshot,
            transfer_list,
            transfer_clear_completed,
            transfer_partials,
            transfer_partial_delete,
            transfer_partial_forget,
            editor_open,
            editor_save,
            archive_create,
            archive_extract,
            sftp_chmod,
            local_chmod,
            workspace_load,
            workspace_save,
            quit::quit_answer,
            quit::quit_confirm,
        ])
        .setup(move |app| {
            #[cfg(feature = "plugins")]
            commands::start_plugins(app.handle());
            create_main_window(app.handle())?;

            let app_menu = menu::create_menu(app.handle())?;
            app.set_menu(app_menu)?;

            let tray_available = match menu::create_tray(app.handle()) {
                Ok(()) => true,
                Err(error) => {
                    tracing::warn!(%error, "System tray unavailable");
                    false
                }
            };

            if let Some(saved) = saved_bounds
                && let Some(window) = app.get_webview_window("main")
            {
                let _ = window.set_size(tauri::LogicalSize::new(saved.width, saved.height));
                if let (Some(x), Some(y)) = (saved.x, saved.y) {
                    let _ = window.set_position(tauri::LogicalPosition::new(x, y));
                }
            }

            if let Some(window) = app.get_webview_window("main") {
                let window_clone = window.clone();
                window.on_window_event(move |event| {
                    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        save_window_bounds_on_close(&window_clone);
                        if tray_available && tray_host::present() {
                            // Hidden, not closed: connections and unsaved work stay.
                            if let Some(state) = window_clone.try_state::<AppState>() {
                                state.host_key_prompts.reject_pending();
                            }
                            let _ = window_clone.emit("flush-requested", ());
                            let _ = window_clone.hide();
                        } else {
                            quit::request(window_clone.app_handle());
                        }
                    }
                });
            }

            Ok(())
        })
        .on_menu_event(|app, event| {
            let event_id = event.id.as_ref().to_string();
            if event_id == "quit" {
                quit::request(app);
            } else {
                let _ = app.emit("menu-event", &event_id);
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running SlopSSH");
}

fn main() {
    std::panic::set_hook(Box::new(|panic_info| {
        let message = panic_info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| panic_info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unknown panic".to_string());

        let location = panic_info
            .location()
            .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
            .unwrap_or_else(|| "unknown location".to_string());

        tracing::error!(
            panic_message = %message,
            panic_location = %location,
            "Application panic occurred"
        );

        eprintln!("FATAL: {} at {}", message, location);
    }));

    run();
}
