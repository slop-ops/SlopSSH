//! The only part of the benchmarks that uses the core SSH and SFTP API. Update
//! this file when that API changes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use slopssh_core::file_transfer::engine::{NewTransfer, TransferEngine};
use slopssh_core::file_transfer::progress::{
    ConflictResolution, TransferDirection, TransferRequest, TransferStatus,
};
use slopssh_core::file_transfer::sftp::SshConnector;
use slopssh_core::session::{AuthType, info::SessionInfo};
use slopssh_core::ssh::auth::AuthMethod;
use slopssh_core::ssh::connection::{ConnectionOptions, HostKeyDecision, HostKeyPrompt};
use slopssh_core::ssh::session_manager::{SessionManager, ShellRegistry};
use tokio::sync::mpsc;

/// A disposable loopback server.
pub struct Server {
    pub port: u16,
    pub username: String,
    pub key: PathBuf,
    pub known_hosts: PathBuf,
    pub fingerprint: String,
}

pub struct Connection {
    manager: SessionManager,
    id: String,
    next_shell: std::cell::Cell<u32>,
}

pub struct Terminal {
    shells: ShellRegistry,
    session_id: String,
    channel_id: String,
    pub output: mpsc::UnboundedReceiver<Vec<u8>>,
}

pub struct Files {
    engine: TransferEngine,
    connector: Arc<SshConnector>,
}

impl Connection {
    pub async fn open(server: &Server) -> Result<Self> {
        let expected = server.fingerprint.clone();
        let options = ConnectionOptions {
            known_hosts: Some(server.known_hosts.clone()),
            host_key_prompt: Some(HostKeyPrompt(Arc::new(move |question| {
                let decision = if question.fingerprint == expected {
                    HostKeyDecision::Remember
                } else {
                    HostKeyDecision::Reject
                };
                Box::pin(async move { decision })
            }))),
            ..Default::default()
        };
        let session = SessionInfo {
            id: "benchmark".into(),
            host: "127.0.0.1".into(),
            port: server.port,
            username: server.username.clone(),
            auth_type: AuthType::PublicKey,
            ..Default::default()
        };
        let auth = AuthMethod::PublicKey {
            key_path: server.key.clone(),
            passphrase: None,
        };
        let mut manager = SessionManager::new();
        let result = manager
            .connect_with_options(session, auth, options, &HashMap::new())
            .await?;
        Ok(Self {
            manager,
            id: result.session_id,
            next_shell: Default::default(),
        })
    }

    pub async fn terminal(&self) -> Result<Terminal> {
        let number = self.next_shell.get();
        self.next_shell.set(number + 1);
        let channel_id = format!("bench-{number}");
        let shells = self.manager.shells();
        let (sender, output) = mpsc::unbounded_channel();
        let (acknowledge, acknowledged) = (shells.clone(), channel_id.clone());
        self.manager
            .prepare_shell(&self.id, &channel_id, 80, 24)?
            .open(
                move |data| {
                    let bytes = data.len();
                    let _ = sender.send(data);
                    // Stands in for the frontend, so flow control never pauses.
                    acknowledge.acknowledge(&acknowledged, bytes);
                },
                |_| {},
            )
            .await?;
        Ok(Terminal {
            shells,
            session_id: self.id.clone(),
            channel_id,
            output,
        })
    }

    pub fn files(&self) -> Result<Files> {
        let transport = self.manager.transport(&self.id)?;
        let connector = SshConnector::new(move || {
            let transport = transport.clone();
            async move { Some(transport) }
        });
        Ok(Files {
            engine: TransferEngine::new(),
            connector: Arc::new(connector),
        })
    }
}

impl Terminal {
    /// Queues input, as the app's write command does.
    pub fn write(&self, data: &[u8]) -> Result<()> {
        Ok(self
            .shells
            .write(&self.session_id, &self.channel_id, data.to_vec())?)
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.shells.close(&self.session_id, &self.channel_id);
    }
}

impl Files {
    pub async fn upload(&self, local: &Path, remote: &Path) -> Result<()> {
        self.transfer(TransferDirection::Upload, local, remote)
            .await
    }

    pub async fn download(&self, remote: &Path, local: &Path) -> Result<()> {
        self.transfer(TransferDirection::Download, remote, local)
            .await
    }

    async fn transfer(&self, direction: TransferDirection, from: &Path, to: &Path) -> Result<()> {
        let id = uuid::Uuid::new_v4().to_string();
        // Loopback: both ends are files on this machine. Every run creates the
        // destination, so the overwrite question never arises.
        if to.exists() {
            std::fs::remove_file(to)?;
        }
        let file_size = std::fs::metadata(from)?.len();
        let request = TransferRequest {
            id: id.clone(),
            session_id: "benchmark".into(),
            direction,
            source_path: from.display().to_string(),
            dest_path: to.display().to_string(),
            file_size,
            conflict_resolution: ConflictResolution::Prompt,
            expected: None,
        };
        self.engine
            .enqueue(NewTransfer {
                request,
                host: "loopback".into(),
                connector: self.connector.clone(),
                observer: Arc::new(|_| {}),
                temporary_source: false,
            })
            .await?;
        let wait = async {
            loop {
                if let Some(progress) = self.engine.get_progress(&id).await {
                    match progress.status {
                        TransferStatus::Committed => return Ok(()),
                        TransferStatus::Failed | TransferStatus::Cancelled => {
                            bail!("transfer failed: {:?}", progress.error)
                        }
                        _ => {}
                    }
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(600), wait)
            .await
            .context("transfer timed out")?
    }
}
