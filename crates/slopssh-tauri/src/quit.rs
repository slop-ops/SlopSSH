//! Quitting asks the window first: only it knows about unsaved editor buffers.
//! A window that does not reply cannot keep the application open.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager, State};

use crate::state::AppState;

const REPLY_TIMEOUT: Duration = Duration::from_secs(5);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

/// Counts quit requests and which of them the window has replied to.
#[derive(Default)]
pub struct QuitGate {
    asked: AtomicU64,
    answered: AtomicU64,
}

impl QuitGate {
    fn ask(&self) -> u64 {
        self.asked.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn answer(&self) {
        self.answered
            .store(self.asked.load(Ordering::SeqCst), Ordering::SeqCst);
    }

    fn is_unanswered(&self, request: u64) -> bool {
        self.answered.load(Ordering::SeqCst) < request
    }
}

/// Asks the window whether to quit, and quits anyway if it stays silent.
pub fn request(app: &AppHandle) {
    let request = app.state::<QuitGate>().ask();
    if let Err(error) = app.emit("quit-requested", ()) {
        tracing::warn!(%error, "Could not ask the window before quitting");
    }
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(REPLY_TIMEOUT);
        if app.state::<QuitGate>().is_unanswered(request) {
            tracing::warn!("The window did not answer the quit request");
            app.exit(0);
        }
    });
}

/// The window's reply. It is brought forward when it has a question to show.
#[tauri::command]
pub fn quit_answer(app: AppHandle, gate: State<'_, QuitGate>, prompting: bool) {
    gate.answer();
    if prompting && let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Closes connections for a bounded time, then exits.
#[tauri::command]
pub async fn quit_confirm(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("main") {
        crate::save_window_bounds_on_close(&window);
    }
    if tokio::time::timeout(SHUTDOWN_TIMEOUT, state.shutdown())
        .await
        .is_err()
    {
        tracing::warn!("Shutdown timed out");
    }
    app.exit(0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_request_needs_its_own_answer() {
        let gate = QuitGate::default();
        let first = gate.ask();
        assert!(gate.is_unanswered(first));
        gate.answer();
        assert!(!gate.is_unanswered(first));
        // A window that stops replying later must not block the next request.
        let second = gate.ask();
        assert!(gate.is_unanswered(second));
        assert!(!gate.is_unanswered(first));
    }
}
