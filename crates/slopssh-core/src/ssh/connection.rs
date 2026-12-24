//! SSH connection establishment and lifecycle management.
//!
//! Direct, proxied and jump-host routes all go through [`SshConnection::connect_route`].
//! Every network step has its own timeout, time the user spends on a question
//! is not counted against it, and dropping the returned future closes every
//! socket and ends every task it started.

use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use russh::keys::ssh_key;
use russh::*;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::watch;

use super::auth::{AuthMethod, AuthPrompt, Authenticator};
use super::host_keys::{HostKeyStatus, compute_fingerprint, key_type_name};
use super::jump_host::{JumpHost, JumpHostTunnel};
use super::port_forward::RemoteTarget;
use crate::session::info::SessionInfo;

/// Shared map of remote forwarding address bindings, keyed by (bind_host, bind_port).
pub type RemoteForwardMap = Arc<tokio::sync::Mutex<HashMap<(String, u32), RemoteTarget>>>;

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
    /// Waiting for a password, passphrase or challenge answer.
    AwaitingInput,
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
    /// One step of a connection took too long.
    #[error("Timed out {0}")]
    TimedOut(String),
    #[error("Authentication was cancelled for {0}")]
    AuthCancelled(String),
    /// The private key could not be decrypted; nothing was sent to the server.
    #[error("Wrong or missing passphrase for the key {0}")]
    WrongPassphrase(String),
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
    /// Asks the user for passwords, passphrases and challenge answers.
    pub auth_prompt: Option<AuthPrompt>,
    /// Replaces the system resolver for direct connections.
    pub resolver: Option<HostResolver>,
}

pub type Resolution = Pin<Box<dyn Future<Output = io::Result<Vec<SocketAddr>>> + Send>>;

/// Looks up the addresses of a host and port.
#[derive(Clone)]
pub struct HostResolver(pub Arc<dyn Fn(String, u16) -> Resolution + Send + Sync>);

impl std::fmt::Debug for HostResolver {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("HostResolver")
    }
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
            auth_prompt: None,
            resolver: None,
        }
    }
}

/// How long the user has to answer a password, passphrase or challenge.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(120);

/// Resolves when a connection attempt is dropped before it was established, and
/// never once it was.
pub(crate) async fn abandoned(mut established: watch::Receiver<bool>) {
    let kept = established.wait_for(|kept| *kept).await.is_ok();
    if kept {
        std::future::pending::<()>().await;
    }
}

/// A stream that fails once its connection attempt is abandoned. russh runs each
/// session in a detached task, which would otherwise wait on a silent peer.
struct Abortable<S> {
    inner: S,
    abort: Pin<Box<dyn Future<Output = ()> + Send>>,
    aborted: bool,
}

impl<S> Abortable<S> {
    fn new(inner: S, established: watch::Receiver<bool>) -> Self {
        Self {
            inner,
            abort: Box::pin(abandoned(established)),
            aborted: false,
        }
    }

    fn check(&mut self, cx: &mut Context<'_>) -> io::Result<()> {
        if !self.aborted && self.abort.as_mut().poll(cx).is_ready() {
            self.aborted = true;
        }
        if self.aborted {
            Err(io::ErrorKind::ConnectionAborted.into())
        } else {
            Ok(())
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Abortable<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.check(cx)?;
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Abortable<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.check(cx)?;
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.check(cx)?;
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Runs a network step, not counting time spent waiting for the user.
/// Returns `None` when the step used up its time.
async fn within_unpaused<T>(
    limit: Duration,
    mut waiting_for_user: watch::Receiver<bool>,
    step: impl Future<Output = T>,
) -> Option<T> {
    tokio::pin!(step);
    let mut left = limit;
    loop {
        let paused = *waiting_for_user.borrow_and_update();
        let started = tokio::time::Instant::now();
        tokio::select! {
            output = &mut step => return Some(output),
            Ok(()) = waiting_for_user.changed() => {}
            () = tokio::time::sleep(left), if !paused => return None,
        }
        if !paused {
            left = left.saturating_sub(started.elapsed());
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
    /// True while a host key question is open.
    waiting_for_user: watch::Sender<bool>,
    established: watch::Receiver<bool>,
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
        Self::with_remote_forwards(host, port, RemoteForwardMap::default())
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
            waiting_for_user: watch::Sender::new(false),
            established: watch::channel(true).1,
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
    pub(crate) fn closed_signal(&self) -> watch::Receiver<()> {
        self.alive.subscribe()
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
                let decision = if let Some(prompt) = &self.host_key_prompt {
                    report(progress.as_ref(), ConnectionPhase::AwaitingDecision);
                    self.waiting_for_user.send_replace(true);
                    let answer = tokio::select! {
                        answer = tokio::time::timeout(self.host_key_timeout, (prompt.0)(question)) => {
                            answer.map_err(|_| HostKeyFailure::TimedOut(location.clone()))
                        }
                        () = abandoned(self.established.clone()) => {
                            Err(HostKeyFailure::Rejected(location.clone()))
                        }
                    };
                    self.waiting_for_user.send_replace(false);
                    answer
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
        let target = self.remote_forwards.lock().await.get(&key).cloned();
        match target {
            Some(target) => {
                tokio::spawn(target.serve(channel, self.closed_signal()));
            }
            // Not ours, or stopped a moment ago.
            None => {
                tokio::spawn(async move {
                    let _ = channel.close().await;
                });
            }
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
        match &self.x11_display {
            Some(display) => super::x11::X11Forwarder::spawn_forward(
                channel,
                display.clone(),
                self.closed_signal(),
            ),
            // The server opened a channel nobody asked for.
            None => {
                tokio::spawn(async move {
                    let _ = channel.close().await;
                });
            }
        }
        Ok(())
    }
}

/// An established SSH connection with associated session metadata.
pub struct SshConnection {
    pub(crate) handle: Option<Arc<client::Handle<ClientHandler>>>,
    pub(crate) jump_handles: Vec<client::Handle<ClientHandler>>,
    pub(crate) session_info: SessionInfo,
    pub(crate) connected: bool,
    pub(crate) closed: watch::Receiver<()>,
    pub(crate) remote_forwards: RemoteForwardMap,
    #[cfg(unix)]
    pub(crate) x11_display: Option<Arc<super::x11::X11Display>>,
    pub(crate) host_key_check: Arc<tokio::sync::Mutex<HostKeyCheckResult>>,
}

/// One server on a route.
struct Endpoint<'a> {
    host: &'a str,
    port: u16,
    username: &'a str,
    /// Position in the jump chain, or `None` for the target.
    hop: Option<usize>,
    auth: AuthMethod,
}

/// What all hops of one connection attempt share.
struct Route<'a> {
    options: &'a ConnectionOptions,
    config: Arc<client::Config>,
    established: watch::Receiver<bool>,
}

impl Route<'_> {
    fn limit(&self) -> Duration {
        Duration::from_secs(self.options.connection_timeout_secs)
    }

    fn handler(&self, endpoint: &Endpoint<'_>, forwards: RemoteForwardMap) -> ClientHandler {
        let mut handler =
            ClientHandler::with_remote_forwards(endpoint.host.to_owned(), endpoint.port, forwards);
        handler.hop = endpoint.hop;
        handler.host_key_prompt = self.options.host_key_prompt.clone();
        handler.progress = self.options.progress.clone();
        handler.known_hosts = self.options.known_hosts.clone();
        handler.established = self.established.clone();
        handler
    }

    /// Reaches the endpoint through the previous hop, or over the network.
    async fn open(
        &self,
        previous: Option<&client::Handle<ClientHandler>>,
        endpoint: &Endpoint<'_>,
        handler: ClientHandler,
    ) -> Result<client::Handle<ClientHandler>, SshError> {
        let Some(previous) = previous else {
            let socket = self.open_socket(endpoint.host, endpoint.port).await?;
            return self.establish(socket, endpoint, handler).await;
        };
        let (host, port) = (endpoint.host, endpoint.port);
        let channel = tokio::time::timeout(
            self.limit(),
            previous.channel_open_direct_tcpip(host, port.into(), "127.0.0.1", 0),
        )
        .await
        .map_err(|_| SshError::TimedOut(format!("reaching {host}:{port} through a jump host")))?
        .map_err(|error| {
            SshError::ConnectionFailed(format!(
                "The jump host could not open a channel to {host}:{port}: {error}"
            ))
        })?;
        self.establish(channel.into_stream(), endpoint, handler)
            .await
    }

    /// Opens a TCP connection, directly or through the configured proxy.
    async fn open_socket(&self, host: &str, port: u16) -> Result<TcpStream, SshError> {
        let limit = self.limit();
        let timed_out = |step: &str| SshError::TimedOut(format!("{step} {host}:{port}"));
        let socket = if let Some(proxy) = &self.options.proxy {
            tokio::time::timeout(limit, super::proxy::connect_via_proxy(host, port, proxy))
                .await
                .map_err(|_| timed_out("connecting through the proxy to"))?
                .map_err(|error| SshError::ProxyError(error.to_string()))?
        } else {
            let resolution = async {
                match &self.options.resolver {
                    Some(resolver) => (resolver.0)(host.to_owned(), port).await,
                    None => Ok(tokio::net::lookup_host((host, port)).await?.collect()),
                }
            };
            let addresses = tokio::time::timeout(limit, resolution)
                .await
                .map_err(|_| timed_out("resolving"))?
                .map_err(|error| {
                    SshError::ConnectionFailed(format!("Cannot resolve {host}: {error}"))
                })?;
            tokio::time::timeout(limit, TcpStream::connect(&addresses[..]))
                .await
                .map_err(|_| timed_out("connecting to"))?
                .map_err(|error| {
                    SshError::ConnectionFailed(format!("Cannot connect to {host}:{port}: {error}"))
                })?
        };
        // Keystrokes are small packets; Nagle's algorithm would delay them.
        if let Err(error) = socket.set_nodelay(true) {
            tracing::debug!(%error, "Could not disable Nagle's algorithm");
        }
        Ok(socket)
    }

    /// Verifies the server's key and authenticates over an open stream.
    async fn establish(
        &self,
        stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
        endpoint: &Endpoint<'_>,
        handler: ClientHandler,
    ) -> Result<client::Handle<ClientHandler>, SshError> {
        let (host, port) = (endpoint.host, endpoint.port);
        let check = handler.host_key_check.clone();
        let waiting = handler.waiting_for_user.subscribe();
        let stream = Abortable::new(stream, self.established.clone());
        let handshake = checked_handshake(
            &check,
            client::connect_stream(self.config.clone(), stream, handler),
        );
        let mut session = within_unpaused(self.limit(), waiting, handshake)
            .await
            .ok_or_else(|| {
                SshError::TimedOut(format!("during the SSH handshake with {host}:{port}"))
            })??;

        Authenticator {
            host,
            port,
            hop: endpoint.hop,
            username: endpoint.username,
            prompt: self.options.auth_prompt.as_ref(),
            progress: self.options.progress.as_ref(),
            reply_timeout: self.limit(),
            answer_timeout: ANSWER_TIMEOUT,
            abandoned: self.established.clone(),
        }
        .run(&mut session, &endpoint.auth)
        .await?;
        Ok(session)
    }
}

fn client_config(options: &ConnectionOptions) -> client::Config {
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
    client::Config {
        // Keep-alives let an idle connection notice that its peer is gone.
        keepalive_interval: options
            .keep_alive_interval_secs
            .filter(|seconds| *seconds > 0)
            .map(Duration::from_secs),
        keepalive_max: options.keep_alive_max_count as usize,
        preferred,
        ..Default::default()
    }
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
            RemoteForwardMap::default(),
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
        Self::connect_route(
            session_info,
            auth_method,
            options,
            &HashMap::new(),
            remote_forwards,
        )
        .await
    }

    /// The one path for direct, proxied and jump-host connections.
    pub(crate) async fn connect_route(
        session_info: SessionInfo,
        auth_method: AuthMethod,
        options: ConnectionOptions,
        jump_credentials: &HashMap<String, String>,
        remote_forwards: RemoteForwardMap,
    ) -> Result<Self, SshError> {
        let jumps: Vec<JumpHost> = JumpHostTunnel::route(&session_info)?;
        if options.proxy.is_some() && !jumps.is_empty() {
            return Err(SshError::ProxyError(
                "Combining a proxy and jump hosts is not supported".into(),
            ));
        }
        if options.proxy.is_none() && session_info.proxy_type != crate::session::ProxyType::None {
            return Err(SshError::ProxyError(
                "The configured proxy was not resolved".into(),
            ));
        }

        #[cfg(unix)]
        let x11_display = if session_info.x11_forwarding {
            super::x11::X11Display::for_forwarding().map(Arc::new)
        } else {
            None
        };

        // Returning early or being dropped leaves this false, which tears down
        // every socket and session task of the attempt.
        let (established, watching) = watch::channel(false);
        let route = Route {
            options: &options,
            config: Arc::new(client_config(&options)),
            established: watching,
        };

        let mut hops: Vec<client::Handle<ClientHandler>> = Vec::with_capacity(jumps.len());
        for (index, jump) in jumps.iter().enumerate() {
            let endpoint = Endpoint {
                host: &jump.host,
                port: jump.port,
                username: &jump.username,
                hop: Some(index + 1),
                auth: JumpHostTunnel::auth_method(jump, jump_credentials)?,
            };
            let handler = route.handler(&endpoint, RemoteForwardMap::default());
            let session = route.open(hops.last(), &endpoint, handler).await?;
            hops.push(session);
        }

        let target = Endpoint {
            host: &session_info.host,
            port: session_info.port,
            username: &session_info.username,
            hop: None,
            auth: auth_method,
        };
        // Server-initiated channels (-R and X11) arrive on the target's handler.
        let handler = route.handler(&target, remote_forwards.clone());
        #[cfg(unix)]
        let handler = {
            let mut handler = handler;
            handler.x11_display = x11_display.clone();
            handler
        };
        let host_key_check = handler.host_key_check.clone();
        let closed = handler.closed_signal();
        let session = route.open(hops.last(), &target, handler).await?;
        established.send_replace(true);

        tracing::info!(
            host = %session_info.host,
            port = session_info.port,
            username = %session_info.username,
            hops = hops.len(),
            "SSH connection established"
        );

        Ok(Self {
            handle: Some(Arc::new(session)),
            jump_handles: hops,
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

#[cfg(test)]
mod tests {
    use super::*;
    use russh::keys::PrivateKey;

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
            auth_prompt: None,
            resolver: None,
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
        let map = RemoteForwardMap::default();
        let handler = ClientHandler::with_remote_forwards("example.com".to_string(), 22, map);
        assert_eq!(handler.host, "example.com");
        assert_eq!(handler.port, 22);
    }
}
