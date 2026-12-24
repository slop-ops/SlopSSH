use std::collections::HashMap;
use std::sync::Arc;

use russh_sftp::client::SftpSession;
use tokio::sync::Mutex;

use slopssh_core::config::settings::Settings;
use slopssh_core::credentials::CredentialCache;
use slopssh_core::credentials::store::CredentialStore;
use slopssh_core::file_transfer::engine::TransferEngine;
use slopssh_core::local_terminal::LocalTerminalManager;
use slopssh_core::session::folder::SessionFolder;
use slopssh_core::session::store::SessionStore;
use slopssh_core::ssh::port_forward::PortForwardManager;
use slopssh_core::ssh::session_manager::{RetiredSession, SessionManager, ShellRegistry};

pub type SftpHandle = Arc<Mutex<Option<SftpSession>>>;

/// Closes an SFTP channel in the background, after any operation that is using it.
pub fn close_sftp(sftp: SftpHandle) {
    tauri::async_runtime::spawn(async move {
        if let Some(sftp) = sftp.lock().await.take()
            && let Err(error) = sftp.close().await
        {
            tracing::debug!(%error, "SFTP close error");
        }
    });
}

pub struct AppState {
    pub settings: Mutex<Settings>,
    pub session_store: Mutex<SessionStore>,
    pub host_key_prompts: Arc<crate::host_key_prompts::HostKeyPrompts>,
    pub ssh_manager: Mutex<SessionManager>,
    /// Shell input, resize and close go here so they never wait for `ssh_manager`.
    pub shells: ShellRegistry,
    /// Lock order: `sftp_sessions` before `ssh_manager`.
    pub sftp_sessions: Mutex<HashMap<String, SftpHandle>>,
    pub transfer_engine: Arc<TransferEngine>,
    pub port_forward_manager: Mutex<PortForwardManager>,
    pub local_terminal: Arc<std::sync::Mutex<LocalTerminalManager>>,
    /// Set during app setup.
    #[cfg(feature = "plugins")]
    pub plugins: std::sync::OnceLock<slopssh_core::plugin::PluginService>,
    pub credential_store: Mutex<CredentialStore>,
    #[allow(dead_code)]
    pub credential_cache: CredentialCache,
}

impl AppState {
    pub fn new(settings: Settings, session_store: SessionStore) -> Self {
        let ssh_manager = SessionManager::new();
        let transfer_engine = TransferEngine::new();
        transfer_engine.set_per_host(settings.transfer_parallel_count as usize);
        Self {
            settings: Mutex::new(settings),
            session_store: Mutex::new(session_store),
            credential_cache: CredentialCache::new(),
            credential_store: Mutex::new(CredentialStore::new_keyring_with_fallback()),
            host_key_prompts: Arc::default(),
            shells: ssh_manager.shells(),
            ssh_manager: Mutex::new(ssh_manager),
            sftp_sessions: Mutex::new(HashMap::new()),
            transfer_engine: Arc::new(transfer_engine),
            port_forward_manager: Mutex::new(PortForwardManager::new()),
            local_terminal: Arc::default(),
            #[cfg(feature = "plugins")]
            plugins: Default::default(),
        }
    }

    /// Releases what belonged to a connection that left the registry, and
    /// disconnects it in the background.
    pub async fn retire(
        &self,
        session_id: &str,
        session: RetiredSession,
        sftp: Option<SftpHandle>,
    ) {
        self.port_forward_manager
            .lock()
            .await
            .lose_session(session_id, session.generation());
        if let Some(sftp) = sftp {
            close_sftp(sftp);
        }
        tauri::async_runtime::spawn(async move {
            if let Err(error) = session.shutdown().await {
                tracing::debug!(%error, "SSH disconnect failed");
            }
        });
    }

    pub async fn shutdown(&self) {
        tracing::info!("App shutdown: cleaning up resources");
        self.host_key_prompts.reject_pending();

        self.port_forward_manager.lock().await.stop_all();
        tracing::info!("Port forwards stopped");

        {
            let mut sftp = self.sftp_sessions.lock().await;
            sftp.clear();
        }
        tracing::info!("SFTP sessions dropped");

        let sessions: Vec<_> = {
            let mut manager = self.ssh_manager.lock().await;
            let ids = manager.session_ids();
            ids.iter().filter_map(|id| manager.remove(id)).collect()
        };
        for session in sessions {
            // Each call gives up after a few seconds.
            let _ = session.shutdown().await;
        }

        let terminals = self
            .local_terminal
            .lock()
            .ok()
            .map(|mut manager| manager.take_all());
        if let Some(terminals) = terminals {
            let _ = tokio::task::spawn_blocking(move || drop(terminals)).await;
            tracing::info!("Local terminals closed");
        }

        self.transfer_engine.clear_completed().await;

        tracing::info!("App shutdown complete");
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new(
            Settings::default(),
            SessionStore::from(SessionFolder::new("Root")),
        )
    }
}
