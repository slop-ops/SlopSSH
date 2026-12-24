//! The only part of the benchmarks that uses the core SSH and SFTP API. Update
//! this file when that API changes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use russh_sftp::client::SftpSession;
use slopssh_core::file_transfer::engine::TransferEngine;
use slopssh_core::file_transfer::progress::{
    ConflictResolution, TransferDirection, TransferRequest, TransferStatus,
};
use slopssh_core::session::{AuthType, info::SessionInfo};
use slopssh_core::ssh::auth::AuthMethod;
use slopssh_core::ssh::channel::ShellChannel;
use slopssh_core::ssh::connection::{ConnectionOptions, HostKeyDecision, HostKeyPrompt};
use slopssh_core::ssh::session_manager::SessionManager;
use tokio::sync::{Mutex, mpsc};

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
}

pub struct Terminal {
    channel: ShellChannel,
    pub output: mpsc::UnboundedReceiver<Vec<u8>>,
    reader: tokio::task::JoinHandle<()>,
}

pub struct Files {
    engine: TransferEngine,
    sftp: Arc<Mutex<Option<SftpSession>>>,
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
        })
    }

    pub async fn terminal(&self) -> Result<Terminal> {
        let (handle, _) = self.manager.get_shell_params(&self.id)?;
        let channel = ShellChannel::open(&handle, 80, 24).await?;
        let (sender, output) = mpsc::unbounded_channel();
        let reader = channel.spawn_read_loop(move |data| {
            let _ = sender.send(data);
        });
        Ok(Terminal {
            channel,
            output,
            reader,
        })
    }

    pub async fn files(&self) -> Result<Files> {
        let channel = self.manager.open_sftp_channel(&self.id).await?;
        let sftp = SftpSession::new(channel.into_stream()).await?;
        Ok(Files {
            engine: TransferEngine::new(),
            sftp: Arc::new(Mutex::new(Some(sftp))),
        })
    }
}

impl Terminal {
    pub async fn write(&self, data: &[u8]) -> Result<()> {
        Ok(self.channel.write(data).await?)
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.reader.abort();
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
        // Loopback: a remote source is also a file on this machine.
        let file_size = std::fs::metadata(from)?.len();
        let request = TransferRequest {
            id: id.clone(),
            session_id: "benchmark".into(),
            direction: direction.clone(),
            source_path: from.display().to_string(),
            dest_path: to.display().to_string(),
            file_size,
            conflict_resolution: ConflictResolution::Overwrite,
        };
        match direction {
            TransferDirection::Upload => {
                self.engine
                    .spawn_upload(request, self.sftp.clone(), |_| {})
                    .await
            }
            TransferDirection::Download => {
                self.engine
                    .spawn_download(request, self.sftp.clone(), |_| {})
                    .await
            }
        }
        let wait = async {
            loop {
                if let Some(progress) = self.engine.get_progress(&id).await {
                    match progress.status {
                        TransferStatus::Completed => return Ok(()),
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
