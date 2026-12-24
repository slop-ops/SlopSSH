//! SSH connection establishment and lifecycle management.

use std::collections::HashMap;
use std::sync::Arc;

use russh::keys::{PrivateKey, PrivateKeyWithHashAlg, load_secret_key, ssh_key};
use russh::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::auth::AuthMethod;
use super::host_keys::{HostKeyStatus, compute_fingerprint, key_type_name};
use crate::session::info::SessionInfo;

/// Shared map of remote forwarding address bindings, keyed by (bind_host, bind_port).
pub type RemoteForwardMap = Arc<tokio::sync::Mutex<HashMap<(String, u32), (String, u16)>>>;

/// Details shown before an unknown SSH host is allowed to authenticate.
#[derive(Debug, Clone, serde::Serialize)]
pub struct HostKeyQuestion {
    pub host: String,
    pub port: u16,
    pub hop: Option<usize>,
    pub fingerprint: String,
    pub algorithm: String,
}

#[derive(Debug, Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostKeyDecision {
    Reject,
    TrustOnce,
    Remember,
}

#[derive(Clone)]
pub struct HostKeyPrompt(pub Arc<dyn Fn(HostKeyQuestion) -> HostKeyResponse + Send + Sync>);

pub type HostKeyResponse =
    std::pin::Pin<Box<dyn std::future::Future<Output = HostKeyDecision> + Send>>;

impl std::fmt::Debug for HostKeyPrompt {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("HostKeyPrompt")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionPhase {
    Resolving,
    Verifying,
    AwaitingDecision,
    Authenticating,
    Connected,
    Cancelled,
    Failed,
}

#[derive(Clone)]
pub struct ConnectionProgress(pub Arc<dyn Fn(ConnectionPhase) + Send + Sync>);

impl std::fmt::Debug for ConnectionProgress {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ConnectionProgress")
    }
}

pub(crate) fn report(progress: Option<&ConnectionProgress>, phase: ConnectionPhase) {
    if let Some(progress) = progress {
        (progress.0)(phase);
    }
}

#[derive(Debug, Clone)]
pub(crate) enum HostKeyFailure {
    Verification(String),
    Rejected(String),
    TimedOut(String),
}

#[derive(Debug, Clone, Default)]
pub(crate) struct HostKeyCheckResult {
    pub(crate) status: String,
    pub(crate) fingerprint: Option<String>,
    pub(crate) error: Option<HostKeyFailure>,
}

pub(crate) async fn checked_handshake(
    check: &tokio::sync::Mutex<HostKeyCheckResult>,
    handshake: impl std::future::Future<Output = Result<client::Handle<ClientHandler>, russh::Error>>,
) -> Result<client::Handle<ClientHandler>, SshError> {
    match handshake.await {
        Ok(handle) => Ok(handle),
        Err(error) => match check.lock().await.error.clone() {
            Some(HostKeyFailure::Verification(error)) => Err(SshError::HostKeyError(error)),
            Some(HostKeyFailure::Rejected(host)) => Err(SshError::HostKeyRejected(host)),
            Some(HostKeyFailure::TimedOut(host)) => Err(SshError::HostKeyDecisionTimeout(host)),
            None => Err(SshError::ConnectionFailed(error.to_string())),
        },
    }
}

/// Errors that can occur during SSH operations.
#[derive(Debug, thiserror::Error)]
pub enum SshError {
    /// TCP or SSH handshake failure.
    #[error("Connection failed: {0}")]
    ConnectionFailed(String),
    /// Authentication was rejected or failed.
    #[error("Authentication failed: {0}")]
    AuthFailed(String),
    /// Channel open or operation failure.
    #[error("Channel error: {0}")]
    ChannelError(String),
    /// Host key verification failure.
    #[error("Host key verification failed: {0}")]
    HostKeyError(String),
    #[error("SSH key approval was cancelled for {0}")]
    HostKeyRejected(String),
    #[error("SSH key approval timed out for {0}")]
    HostKeyDecisionTimeout(String),
    /// Proxy connection failure.
    #[error("Proxy error: {0}")]
    ProxyError(String),
    /// Operation timed out.
    #[error("Timeout")]
    Timeout,
    /// The server refused another channel on the shared connection.
    #[error(
        "The server refused to open another channel. Its MaxSessions limit may be reached: close a terminal or file view for this host and try again"
    )]
    ChannelLimit,
    /// Session is not connected.
    #[error("Not connected")]
    NotConnected,
    /// Catch-all error variant.
    #[error("{0}")]
    Other(String),
}

/// Tunable parameters for an SSH connection.
#[derive(Debug, Clone)]
pub struct ConnectionOptions {
    /// Interval in seconds between keep-alive messages. `None` disables keep-alive.
    pub keep_alive_interval_secs: Option<u64>,
    /// Number of unanswered keep-alives before the connection is considered dead.
    pub keep_alive_max_count: u32,
    /// Whether to request compression.
    pub enable_compression: bool,
    /// Timeout in seconds for the initial TCP connection.
    pub connection_timeout_secs: u64,
    pub host_key_prompt: Option<HostKeyPrompt>,
    pub progress: Option<ConnectionProgress>,
    pub known_hosts: Option<std::path::PathBuf>,
    pub proxy: Option<super::proxy::ProxyConfig>,
}

impl Default for ConnectionOptions {
    fn default() -> Self {
        Self {
            keep_alive_interval_secs: Some(60),
            keep_alive_max_count: 3,
            enable_compression: false,
            connection_timeout_secs: 30,
            host_key_prompt: None,
            progress: None,
            known_hosts: None,
            proxy: None,
        }
    }
}

/// russh client handler that processes server callbacks (host key checks, forwarded channels, X11).
#[derive(Debug, Clone)]
pub struct ClientHandler {
    /// Remote host being connected to.
    pub host: String,
    /// Remote port.
    pub port: u16,
    /// Result of the host key verification.
    pub host_key_status: HostKeyStatus,
    pub(crate) host_key_prompt: Option<HostKeyPrompt>,
    pub(crate) progress: Option<ConnectionProgress>,
    pub(crate) known_hosts: Option<std::path::PathBuf>,
    host_key_timeout: std::time::Duration,
    pub(crate) hop: Option<usize>,
    accepted_key: Option<ssh_key::PublicKey>,
    /// Dropped with the connection task, which tells watchers the transport ended.
    alive: Arc<tokio::sync::watch::Sender<()>>,
    /// Shared map for remote (-R) port forwarding routes.
    pub remote_forwards: RemoteForwardMap,
    /// X11 display used for X11 forwarding.
    #[cfg(unix)]
    pub x11_display: Option<Arc<super::x11::X11Display>>,
    /// Shared host key check result populated during `check_server_key`.
    pub(crate) host_key_check: Arc<tokio::sync::Mutex<HostKeyCheckResult>>,
}

impl ClientHandler {
    /// Creates a basic handler with no remote forwards or X11 support.
    pub fn new(host: String, port: u16) -> Self {
        Self {
            host,
            port,
            host_key_status: HostKeyStatus::Unknown,
            host_key_prompt: None,
            progress: None,
            known_hosts: None,
            host_key_timeout: std::time::Duration::from_secs(60),
            hop: None,
            accepted_key: None,
            alive: Arc::default(),
            remote_forwards: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
            #[cfg(unix)]
            x11_display: None,
            host_key_check: Arc::new(tokio::sync::Mutex::new(HostKeyCheckResult::default())),
        }
    }

    /// Creates a handler pre-wired with a shared remote forward map.
    pub fn with_remote_forwards(
        host: String,
        port: u16,
        remote_forwards: RemoteForwardMap,
    ) -> Self {
        Self {
            host,
            port,
            host_key_status: HostKeyStatus::Unknown,
            host_key_prompt: None,
            progress: None,
            known_hosts: None,
            host_key_timeout: std::time::Duration::from_secs(60),
            hop: None,
            accepted_key: None,
            alive: Arc::default(),
            remote_forwards,
            #[cfg(unix)]
            x11_display: None,
            host_key_check: Arc::new(tokio::sync::Mutex::new(HostKeyCheckResult::default())),
        }
    }

    /// Resolves to an error once the connection task has dropped this handler.
    pub(crate) fn closed_signal(&self) -> tokio::sync::watch::Receiver<()> {
        self.alive.subscribe()
    }

    #[cfg(unix)]
    pub fn with_x11(
        host: String,
        port: u16,
        remote_forwards: RemoteForwardMap,
        x11_display: Arc<super::x11::X11Display>,
    ) -> Self {
        Self {
            host,
            port,
            host_key_status: HostKeyStatus::Unknown,
            host_key_prompt: None,
            progress: None,
            known_hosts: None,
            host_key_timeout: std::time::Duration::from_secs(60),
            hop: None,
            accepted_key: None,
            alive: Arc::default(),
            remote_forwards,
            x11_display: Some(x11_display),
            host_key_check: Arc::new(tokio::sync::Mutex::new(HostKeyCheckResult::default())),
        }
    }
}

impl client::Handler for ClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &ssh_key::PublicKey,
    ) -> Result<bool, Self::Error> {
        let progress = self.progress.take();
        report(progress.as_ref(), ConnectionPhase::Verifying);
        let Some(fingerprint) = compute_fingerprint(server_public_key) else {
            return Ok(false);
        };
        let location = format!("{}:{}", self.host, self.port);
        let verifier = match &self.known_hosts {
            Some(path) => super::host_keys::HostKeyVerifier::load_from(path.clone()),
            None => super::host_keys::HostKeyVerifier::load(),
        };
        let verification = verifier.and_then(|verifier| {
            verifier.verify_with_hashed_hosts(&self.host, self.port, server_public_key)
        });

        let (status, error) = match verification {
            Err(error) => (
                HostKeyStatus::Unknown,
                Some(HostKeyFailure::Verification(format!(
                    "Cannot read known hosts: {error}"
                ))),
            ),
            Ok(HostKeyStatus::Changed) => (
                HostKeyStatus::Changed,
                Some(HostKeyFailure::Verification(format!(
                    "Key for {location} changed ({fingerprint}). Verify the replacement outside SlopSSH before updating known_hosts."
                ))),
            ),
            Ok(HostKeyStatus::Trusted) => (HostKeyStatus::Trusted, None),
            Ok(HostKeyStatus::Unknown) if self.accepted_key.as_ref() == Some(server_public_key) => {
                (HostKeyStatus::Trusted, None)
            }
            Ok(HostKeyStatus::Unknown) => {
                let question = HostKeyQuestion {
                    host: self.host.clone(),
                    port: self.port,
                    hop: self.hop,
                    fingerprint: fingerprint.clone(),
                    algorithm: key_type_name(server_public_key).to_owned(),
                };
                let decision = self.host_key_prompt.as_ref().map(|prompt| {
                    report(progress.as_ref(), ConnectionPhase::AwaitingDecision);
                    tokio::time::timeout(self.host_key_timeout, (prompt.0)(question))
                });
                let decision = if let Some(decision) = decision {
                    decision
                        .await
                        .map_err(|_| HostKeyFailure::TimedOut(location.clone()))
                } else {
                    Err(HostKeyFailure::Verification(format!(
                        "Approval required for the SSH key of {location} ({fingerprint})."
                    )))
                };
                match decision {
                    Err(error) => (HostKeyStatus::Unknown, Some(error)),
                    Ok(HostKeyDecision::Reject) => (
                        HostKeyStatus::Unknown,
                        Some(HostKeyFailure::Rejected(location.clone())),
                    ),
                    Ok(HostKeyDecision::TrustOnce) => (HostKeyStatus::Trusted, None),
                    Ok(HostKeyDecision::Remember) => match super::host_keys::remember_host_key(
                        self.known_hosts.as_deref(),
                        &self.host,
                        self.port,
                        server_public_key,
                    ) {
                        Ok(()) => (HostKeyStatus::Trusted, None),
                        Err(error) => (
                            HostKeyStatus::Unknown,
                            Some(HostKeyFailure::Verification(format!(
                                "Could not remember key for {location}: {error}"
                            ))),
                        ),
                    },
                }
            }
        };
        let approved = error.is_none();
        if approved {
            self.accepted_key = Some(server_public_key.clone());
            self.host_key_prompt = None;
        }
        let status_label = format!("{status:?}");
        self.host_key_status = status;
        *self.host_key_check.lock().await = HostKeyCheckResult {
            status: status_label,
            fingerprint: Some(fingerprint),
            error,
        };
        Ok(approved)
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<client::Msg>,
        connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let key = (connected_address.to_string(), connected_port);
        let target = {
            let map = self.remote_forwards.lock().await;
            map.get(&key).cloned()
        };

        if let Some((target_host, target_port)) = target {
            tokio::spawn(async move {
                if let Ok(mut tcp_stream) =
                    TcpStream::connect((target_host.as_str(), target_port)).await
                {
                    let _ = forward_channel_tcp(channel, &mut tcp_stream).await;
                }
            });
        }

        Ok(())
    }

    #[cfg(unix)]
    async fn server_channel_open_x11(
        &mut self,
        channel: Channel<client::Msg>,
        _originator_address: &str,
        _originator_port: u32,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        if let Some(display) = &self.x11_display {
            let display = display.clone();
            tokio::spawn(async move {
                super::x11::X11Forwarder::spawn_forward(channel, display);
            });
        }
        Ok(())
    }
}

/// Bidirectionally forwards data between an SSH channel and a TCP stream.
async fn forward_channel_tcp(
    mut channel: Channel<client::Msg>,
    tcp_stream: &mut TcpStream,
) -> Result<(), SshError> {
    let (mut tcp_read, mut tcp_write) = tcp_stream.split();
    let mut buf = vec![0u8; 8192];

    loop {
        tokio::select! {
            channel_data = channel.wait() => {
                match channel_data {
                    Some(ChannelMsg::Data { data })
                        if tcp_write.write_all(&data).await.is_err() =>
                    {
                        break;
                    }
                    Some(ChannelMsg::Eof) | None => break,
                    _ => {}
                }
            }
            tcp_result = tcp_read.read(&mut buf) => {
                match tcp_result {
                    Ok(0) => {
                        let _ = channel.eof().await;
                        break;
                    }
                    Ok(n) => {
                        if channel.data(&buf[..n]).await.is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        }
    }

    Ok(())
}

/// An established SSH connection with associated session metadata.
pub struct SshConnection {
    pub(crate) handle: Option<Arc<client::Handle<ClientHandler>>>,
    pub(crate) jump_handles: Vec<client::Handle<ClientHandler>>,
    pub(crate) session_info: SessionInfo,
    pub(crate) connected: bool,
    pub(crate) closed: tokio::sync::watch::Receiver<()>,
    pub(crate) remote_forwards: RemoteForwardMap,
    #[cfg(unix)]
    #[allow(dead_code)]
    pub(crate) x11_display: Option<Arc<super::x11::X11Display>>,
    pub(crate) host_key_check: Arc<tokio::sync::Mutex<HostKeyCheckResult>>,
}

impl SshConnection {
    /// Connects to an SSH server using default connection options.
    pub async fn connect(
        session_info: SessionInfo,
        auth_method: AuthMethod,
    ) -> Result<Self, SshError> {
        Self::connect_with_options(
            session_info,
            auth_method,
            ConnectionOptions::default(),
            Arc::new(tokio::sync::Mutex::new(HashMap::new())),
        )
        .await
    }

    /// Connects to an SSH server with the given options and remote forward map.
    pub async fn connect_with_options(
        session_info: SessionInfo,
        auth_method: AuthMethod,
        options: ConnectionOptions,
        remote_forwards: RemoteForwardMap,
    ) -> Result<Self, SshError> {
        let preferred = if options.enable_compression {
            russh::Preferred {
                compression: std::borrow::Cow::Owned(vec![
                    russh::compression::ZLIB,
                    russh::compression::ZLIB_LEGACY,
                    russh::compression::NONE,
                ]),
                ..Default::default()
            }
        } else {
            russh::Preferred::default()
        };

        let config = client::Config {
            keepalive_interval: options
                .keep_alive_interval_secs
                .map(std::time::Duration::from_secs),
            keepalive_max: options.keep_alive_max_count as usize,
            preferred,
            ..Default::default()
        };

        #[cfg(unix)]
        let x11_display = if session_info.x11_forwarding {
            super::x11::X11Display::from_env().map(Arc::new)
        } else {
            None
        };

        let host_key_check = Arc::new(tokio::sync::Mutex::new(HostKeyCheckResult::default()));

        #[cfg(unix)]
        let handler = if let Some(ref display) = x11_display {
            let mut h = ClientHandler::with_x11(
                session_info.host.clone(),
                session_info.port,
                remote_forwards.clone(),
                display.clone(),
            );
            h.host_key_check = host_key_check.clone();
            h.host_key_prompt = options.host_key_prompt.clone();
            h.progress = options.progress.clone();
            h.known_hosts = options.known_hosts.clone();
            h
        } else {
            let mut h = ClientHandler::with_remote_forwards(
                session_info.host.clone(),
                session_info.port,
                remote_forwards.clone(),
            );
            h.host_key_check = host_key_check.clone();
            h.host_key_prompt = options.host_key_prompt.clone();
            h.progress = options.progress.clone();
            h.known_hosts = options.known_hosts.clone();
            h
        };
        #[cfg(not(unix))]
        let handler = {
            let mut h = ClientHandler::with_remote_forwards(
                session_info.host.clone(),
                session_info.port,
                remote_forwards.clone(),
            );
            h.host_key_check = host_key_check.clone();
            h.host_key_prompt = options.host_key_prompt.clone();
            h.progress = options.progress.clone();
            h.known_hosts = options.known_hosts.clone();
            h
        };

        let host = session_info.host.clone();
        let port = session_info.port;
        let username = session_info.username.clone();

        let socket = tokio::time::timeout(
            std::time::Duration::from_secs(options.connection_timeout_secs),
            TcpStream::connect((&*host, port)),
        )
        .await
        .map_err(|_| SshError::Timeout)?
        .map_err(|error| SshError::ConnectionFailed(error.to_string()))?;
        // Keystrokes are small packets; Nagle's algorithm would delay them.
        if let Err(error) = socket.set_nodelay(true) {
            tracing::debug!(%error, "Could not disable Nagle's algorithm");
        }
        let closed = handler.closed_signal();
        let mut session = checked_handshake(
            &host_key_check,
            client::connect_stream(Arc::new(config), socket, handler),
        )
        .await?;

        tracing::debug!(host = %host, port, "TCP connection established, authenticating");

        report(options.progress.as_ref(), ConnectionPhase::Authenticating);
        let auth_ok = match &auth_method {
            AuthMethod::Password { password } => session
                .authenticate_password(&session_info.username, password)
                .await
                .map_err(|e| SshError::AuthFailed(e.to_string()))?
                .success(),
            AuthMethod::PublicKey {
                key_path,
                passphrase,
            } => {
                let key_pair = if let Some(pp) = passphrase {
                    load_key_pair_with_passphrase(key_path, Some(pp.as_str()))?
                } else {
                    load_key_pair(key_path)?
                };
                let hash_alg = session
                    .best_supported_rsa_hash()
                    .await
                    .map_err(|e| SshError::AuthFailed(e.to_string()))?
                    .flatten();
                session
                    .authenticate_publickey(
                        &session_info.username,
                        PrivateKeyWithHashAlg::new(Arc::new(key_pair), hash_alg),
                    )
                    .await
                    .map_err(|e| SshError::AuthFailed(e.to_string()))?
                    .success()
            }
            AuthMethod::KeyboardInteractive { responses } => {
                let result = session
                    .authenticate_keyboard_interactive_start(&session_info.username, None::<String>)
                    .await
                    .map_err(|e| SshError::AuthFailed(e.to_string()))?;

                match result {
                    client::KeyboardInteractiveAuthResponse::Success => true,
                    client::KeyboardInteractiveAuthResponse::Failure { .. } => false,
                    client::KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                        let answers: Vec<String> = prompts
                            .iter()
                            .enumerate()
                            .map(|(i, _)| responses.get(i).cloned().unwrap_or_default())
                            .collect();
                        let result = session
                            .authenticate_keyboard_interactive_respond(answers)
                            .await
                            .map_err(|e| SshError::AuthFailed(e.to_string()))?;
                        matches!(result, client::KeyboardInteractiveAuthResponse::Success)
                    }
                }
            }
            AuthMethod::None => session
                .authenticate_none(&session_info.username)
                .await
                .map_err(|e| SshError::AuthFailed(e.to_string()))?
                .success(),
        };

        if !auth_ok {
            tracing::warn!(host = %host, port, username = %username, "Authentication rejected");
            return Err(SshError::AuthFailed("Authentication rejected".to_string()));
        }

        tracing::info!(host = %host, port, username = %username, "SSH connection established");

        Ok(Self {
            handle: Some(Arc::new(session)),
            jump_handles: Vec::new(),
            session_info,
            connected: true,
            closed,
            remote_forwards,
            #[cfg(unix)]
            x11_display,
            host_key_check,
        })
    }

    /// Connects to an SSH server through an HTTP or SOCKS5 proxy.
    pub async fn connect_via_proxy(
        session_info: SessionInfo,
        auth_method: AuthMethod,
        proxy: super::proxy::ProxyConfig,
        options: ConnectionOptions,
        remote_forwards: RemoteForwardMap,
    ) -> Result<Self, SshError> {
        let preferred = if options.enable_compression {
            russh::Preferred {
                compression: std::borrow::Cow::Owned(vec![
                    russh::compression::ZLIB,
                    russh::compression::ZLIB_LEGACY,
                    russh::compression::NONE,
                ]),
                ..Default::default()
            }
        } else {
            russh::Preferred::default()
        };

        let config = client::Config {
            keepalive_interval: options
                .keep_alive_interval_secs
                .map(std::time::Duration::from_secs),
            keepalive_max: options.keep_alive_max_count as usize,
            preferred,
            ..Default::default()
        };

        #[cfg(unix)]
        let x11_display = if session_info.x11_forwarding {
            super::x11::X11Display::from_env().map(Arc::new)
        } else {
            None
        };

        let host_key_check = Arc::new(tokio::sync::Mutex::new(HostKeyCheckResult::default()));

        #[cfg(unix)]
        let handler = if let Some(ref display) = x11_display {
            let mut h = ClientHandler::with_x11(
                session_info.host.clone(),
                session_info.port,
                remote_forwards.clone(),
                display.clone(),
            );
            h.host_key_check = host_key_check.clone();
            h.host_key_prompt = options.host_key_prompt.clone();
            h.progress = options.progress.clone();
            h.known_hosts = options.known_hosts.clone();
            h
        } else {
            let mut h = ClientHandler::with_remote_forwards(
                session_info.host.clone(),
                session_info.port,
                remote_forwards.clone(),
            );
            h.host_key_check = host_key_check.clone();
            h.host_key_prompt = options.host_key_prompt.clone();
            h.progress = options.progress.clone();
            h.known_hosts = options.known_hosts.clone();
            h
        };
        #[cfg(not(unix))]
        let handler = {
            let mut h = ClientHandler::with_remote_forwards(
                session_info.host.clone(),
                session_info.port,
                remote_forwards.clone(),
            );
            h.host_key_check = host_key_check.clone();
            h.host_key_prompt = options.host_key_prompt.clone();
            h.progress = options.progress.clone();
            h.known_hosts = options.known_hosts.clone();
            h
        };

        let tcp_stream = tokio::time::timeout(
            std::time::Duration::from_secs(options.connection_timeout_secs),
            super::proxy::connect_via_proxy(&session_info.host, session_info.port, &proxy),
        )
        .await
        .map_err(|_| SshError::Timeout)?
        .map_err(|error| SshError::ProxyError(error.to_string()))?;
        if let Err(error) = tcp_stream.set_nodelay(true) {
            tracing::debug!(%error, "Could not disable Nagle's algorithm");
        }

        let closed = handler.closed_signal();
        let mut session = checked_handshake(
            &host_key_check,
            client::connect_stream(Arc::new(config), tcp_stream, handler),
        )
        .await?;

        report(options.progress.as_ref(), ConnectionPhase::Authenticating);
        let auth_ok = match &auth_method {
            AuthMethod::Password { password } => session
                .authenticate_password(&session_info.username, password)
                .await
                .map_err(|e| SshError::AuthFailed(e.to_string()))?
                .success(),
            AuthMethod::PublicKey {
                key_path,
                passphrase,
            } => {
                let key_pair = if let Some(pp) = passphrase {
                    load_key_pair_with_passphrase(key_path, Some(pp.as_str()))?
                } else {
                    load_key_pair(key_path)?
                };
                let hash_alg = session
                    .best_supported_rsa_hash()
                    .await
                    .map_err(|e| SshError::AuthFailed(e.to_string()))?
                    .flatten();
                session
                    .authenticate_publickey(
                        &session_info.username,
                        PrivateKeyWithHashAlg::new(Arc::new(key_pair), hash_alg),
                    )
                    .await
                    .map_err(|e| SshError::AuthFailed(e.to_string()))?
                    .success()
            }
            AuthMethod::KeyboardInteractive { responses } => {
                let result = session
                    .authenticate_keyboard_interactive_start(&session_info.username, None::<String>)
                    .await
                    .map_err(|e| SshError::AuthFailed(e.to_string()))?;

                match result {
                    client::KeyboardInteractiveAuthResponse::Success => true,
                    client::KeyboardInteractiveAuthResponse::Failure { .. } => false,
                    client::KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                        let answers: Vec<String> = prompts
                            .iter()
                            .enumerate()
                            .map(|(i, _)| responses.get(i).cloned().unwrap_or_default())
                            .collect();
                        let result = session
                            .authenticate_keyboard_interactive_respond(answers)
                            .await
                            .map_err(|e| SshError::AuthFailed(e.to_string()))?;
                        matches!(result, client::KeyboardInteractiveAuthResponse::Success)
                    }
                }
            }
            AuthMethod::None => session
                .authenticate_none(&session_info.username)
                .await
                .map_err(|e| SshError::AuthFailed(e.to_string()))?
                .success(),
        };

        if !auth_ok {
            return Err(SshError::AuthFailed("Authentication rejected".to_string()));
        }

        Ok(Self {
            handle: Some(Arc::new(session)),
            jump_handles: Vec::new(),
            session_info,
            connected: true,
            closed,
            remote_forwards,
            #[cfg(unix)]
            x11_display,
            host_key_check,
        })
    }

    /// Returns `true` if the connection is alive.
    pub fn is_connected(&self) -> bool {
        self.connected && self.handle.is_some()
    }

    /// Returns a reference to the underlying russh session handle, if connected.
    pub fn handle(&self) -> Option<&Arc<client::Handle<ClientHandler>>> {
        self.handle.as_ref()
    }

    /// Gracefully disconnects from the SSH server.
    pub async fn disconnect(&mut self) -> Result<(), SshError> {
        let host = self.session_info.host.clone();
        let port = self.session_info.port;
        let result = if let Some(handle) = self.handle.take() {
            handle
                .disconnect(Disconnect::ByApplication, "", "")
                .await
                .map_err(|error| {
                    tracing::warn!(%host, port, %error, "SSH disconnect failed");
                    SshError::ConnectionFailed(error.to_string())
                })
        } else {
            Ok(())
        };
        for hop in self.jump_handles.drain(..).rev() {
            if let Err(error) = hop.disconnect(Disconnect::ByApplication, "", "").await {
                tracing::debug!(%error, "Jump host disconnect failed");
            }
        }
        self.connected = false;
        result
    }

    /// Returns a reference to the session metadata.
    pub fn session_info(&self) -> &SessionInfo {
        &self.session_info
    }
}

/// Loads an SSH private key from disk without a passphrase.
fn load_key_pair(path: &std::path::Path) -> Result<PrivateKey, SshError> {
    let path_str = path.to_string_lossy().to_string();
    load_secret_key(&path_str, None)
        .map_err(|e| SshError::AuthFailed(format!("Failed to load key '{}': {}", path_str, e)))
}

/// Loads an SSH private key from disk with an optional passphrase.
fn load_key_pair_with_passphrase(
    path: &std::path::Path,
    passphrase: Option<&str>,
) -> Result<PrivateKey, SshError> {
    let path_str = path.to_string_lossy().to_string();
    load_secret_key(&path_str, passphrase)
        .map_err(|e| SshError::AuthFailed(format!("Failed to load key '{}': {}", path_str, e)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn ssh_waits_for_host_key_decision_before_password_authentication() {
        use russh::{
            keys::ssh_key::private::{Ed25519Keypair, Ed25519PrivateKey, KeypairData},
            server,
        };
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::{io::duplex, sync::oneshot, time::timeout};

        struct TestServer(Arc<AtomicUsize>);
        impl server::Handler for TestServer {
            type Error = russh::Error;

            async fn auth_password(
                &mut self,
                _user: &str,
                _password: &str,
            ) -> Result<server::Auth, Self::Error> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(server::Auth::Accept)
            }
        }

        for decision in [
            Some(HostKeyDecision::Reject),
            Some(HostKeyDecision::TrustOnce),
            None,
        ] {
            let calls = Arc::new(AtomicUsize::new(0));
            let (client_io, server_io) = duplex(65_536);
            let config = Arc::new(server::Config {
                keys: vec![
                    PrivateKey::new(
                        KeypairData::Ed25519(Ed25519Keypair::from(Ed25519PrivateKey::from_bytes(
                            &[42; 32],
                        ))),
                        "test fixture",
                    )
                    .unwrap(),
                ],
                ..Default::default()
            });
            let server_calls = calls.clone();
            let server = tokio::spawn(async move {
                server::run_stream(config, server_io, TestServer(server_calls))
                    .await
                    .unwrap()
                    .await
            });

            let (prompted, prompt_rx) = oneshot::channel();
            let (reply, reply_rx) = oneshot::channel();
            let pending = std::sync::Mutex::new(Some((prompted, reply_rx)));
            let mut handler = ClientHandler::new(format!("{}.invalid", uuid::Uuid::new_v4()), 22);
            if decision.is_none() {
                handler.host_key_timeout = std::time::Duration::from_millis(100);
            }
            handler.host_key_prompt = Some(HostKeyPrompt(Arc::new(move |question| {
                let (prompted, reply_rx) = pending.lock().unwrap().take().unwrap();
                let _ = prompted.send(question);
                Box::pin(async move { reply_rx.await.unwrap() })
            })));
            let attempt = tokio::spawn(async move {
                let check = handler.host_key_check.clone();
                let mut handle = checked_handshake(
                    &check,
                    client::connect_stream(Arc::new(client::Config::default()), client_io, handler),
                )
                .await?;
                handle
                    .authenticate_password("fixture", "fixture-password")
                    .await
                    .map(|result| result.success())
                    .map_err(|error| SshError::AuthFailed(error.to_string()))
            });

            let question = timeout(std::time::Duration::from_secs(5), prompt_rx)
                .await
                .unwrap()
                .unwrap();
            assert!(question.fingerprint.starts_with("SHA256:"));
            assert_eq!(calls.load(Ordering::SeqCst), 0);
            if let Some(decision) = decision {
                reply.send(decision).unwrap();
            }
            let outcome = timeout(std::time::Duration::from_secs(5), attempt)
                .await
                .unwrap()
                .unwrap();
            match decision {
                Some(HostKeyDecision::Reject) | None => {
                    assert!(matches!(
                        outcome,
                        Err(SshError::HostKeyRejected(_) | SshError::HostKeyDecisionTimeout(_))
                    ));
                    assert_eq!(calls.load(Ordering::SeqCst), 0);
                }
                Some(HostKeyDecision::TrustOnce) => {
                    assert!(outcome.unwrap());
                    assert_eq!(calls.load(Ordering::SeqCst), 1);
                }
                Some(HostKeyDecision::Remember) => unreachable!(),
            }
            server.abort();
        }
    }

    #[test]
    fn test_connection_options_default() {
        let opts = ConnectionOptions::default();
        assert_eq!(opts.keep_alive_interval_secs, Some(60));
        assert_eq!(opts.keep_alive_max_count, 3);
        assert!(!opts.enable_compression);
        assert_eq!(opts.connection_timeout_secs, 30);
    }

    #[test]
    fn test_connection_options_clone() {
        let opts = ConnectionOptions {
            keep_alive_interval_secs: Some(120),
            keep_alive_max_count: 5,
            enable_compression: true,
            connection_timeout_secs: 60,
            host_key_prompt: None,
            progress: None,
            known_hosts: None,
            proxy: None,
        };
        let cloned = opts.clone();
        assert_eq!(cloned.keep_alive_interval_secs, Some(120));
        assert!(cloned.enable_compression);
    }

    #[test]
    fn test_ssh_error_display() {
        let err = SshError::ConnectionFailed("timeout".to_string());
        assert!(err.to_string().contains("timeout"));

        let err = SshError::AuthFailed("bad password".to_string());
        assert!(err.to_string().contains("bad password"));

        let err = SshError::NotConnected;
        assert!(err.to_string().contains("Not connected"));
    }

    #[test]
    fn test_client_handler_new() {
        let handler = ClientHandler::new("example.com".to_string(), 22);
        assert_eq!(handler.host, "example.com");
        assert_eq!(handler.port, 22);
        assert_eq!(handler.host_key_status, HostKeyStatus::Unknown);
        assert!(handler.host_key_check.try_lock().is_ok());
    }

    #[test]
    fn test_client_handler_with_remote_forwards() {
        let map: RemoteForwardMap = Arc::new(tokio::sync::Mutex::new(HashMap::new()));
        let handler = ClientHandler::with_remote_forwards("example.com".to_string(), 22, map);
        assert_eq!(handler.host, "example.com");
        assert_eq!(handler.port, 22);
    }
}
