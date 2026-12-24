//! SSH connection establishment and lifecycle management.
//!
//! Direct, proxied and jump-host routes all go through [`SshConnection::connect_route`].
//! Every network step has its own timeout, time the user spends on a question
//! is not counted against it, and dropping the returned future closes every
//! socket and ends every task it started.

use std::borrow::Cow;
use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use russh::keys::{PublicKeyOrCertificate, ssh_key};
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

    /// Runs for the first key exchange only. On later rekeys russh's default
    /// accepts the same key and closes the connection on any other.
    async fn check_server_key(
        &mut self,
        server_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // No certificate algorithm is offered and there is no CA to check one against.
        let PublicKeyOrCertificate::PublicKey {
            key: server_public_key,
            ..
        } = server_key
        else {
            return Ok(false);
        };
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
        let status_label = format!("{status:?}");
        self.host_key_status = status;
        *self.host_key_check.lock().await = HostKeyCheckResult {
            status: status_label,
            fingerprint: Some(fingerprint),
            error,
        };
        Ok(approved)
    }

    async fn disconnected(
        &mut self,
        reason: client::DisconnectReason<Self::Error>,
    ) -> Result<(), Self::Error> {
        match reason {
            client::DisconnectReason::ReceivedDisconnect(info) => {
                tracing::info!(host = %self.host, reason = ?info.reason_code, "Server disconnected");
                Ok(())
            }
            client::DisconnectReason::Error(error) => {
                tracing::warn!(host = %self.host, %error, "SSH connection ended");
                Err(error)
            }
        }
    }

    // Every other kind of server-opened channel is refused by russh's defaults.
    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<client::Msg>,
        connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let key = (connected_address.to_string(), connected_port);
        let target = self.remote_forwards.lock().await.get(&key).cloned();
        match target {
            Some(target) => {
                reply.accept().await;
                tokio::spawn(target.serve(channel, self.closed_signal()));
            }
            // Never requested, or stopped a moment ago.
            None => {
                reply
                    .reject(ChannelOpenFailure::AdministrativelyProhibited)
                    .await;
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
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        match &self.x11_display {
            Some(display) if display.is_requested() => {
                reply.accept().await;
                super::x11::X11Forwarder::spawn_forward(
                    channel,
                    display.clone(),
                    self.closed_signal(),
                );
            }
            // No shell of this connection asked for X11.
            _ => {
                reply
                    .reject(ChannelOpenFailure::AdministrativelyProhibited)
                    .await;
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

/// The key exchanges offered, most preferred first. Spelled out so that a russh
/// upgrade cannot change them unnoticed.
const KEX_ORDER: &[kex::Name] = &[
    kex::MLKEM768X25519_SHA256,
    kex::CURVE25519,
    kex::CURVE25519_PRE_RFC_8731,
    kex::DH_GEX_SHA256,
    kex::DH_G18_SHA512,
    kex::DH_G17_SHA512,
    kex::DH_G16_SHA512,
    kex::DH_G15_SHA512,
    kex::DH_G14_SHA256,
    kex::EXTENSION_SUPPORT_AS_CLIENT,
    kex::EXTENSION_SUPPORT_AS_SERVER,
    kex::EXTENSION_OPENSSH_STRICT_KEX_AS_CLIENT,
    kex::EXTENSION_OPENSSH_STRICT_KEX_AS_SERVER,
];

/// The host key types accepted, most preferred first: those that
/// `known_hosts` entries can be written for.
const HOST_KEY_ORDER: &[ssh_key::Algorithm] = &[
    ssh_key::Algorithm::Ed25519,
    ssh_key::Algorithm::Ecdsa {
        curve: ssh_key::EcdsaCurve::NistP256,
    },
    ssh_key::Algorithm::Ecdsa {
        curve: ssh_key::EcdsaCurve::NistP384,
    },
    ssh_key::Algorithm::Ecdsa {
        curve: ssh_key::EcdsaCurve::NistP521,
    },
    ssh_key::Algorithm::Rsa {
        hash: Some(ssh_key::HashAlg::Sha512),
    },
    ssh_key::Algorithm::Rsa {
        hash: Some(ssh_key::HashAlg::Sha256),
    },
    ssh_key::Algorithm::Rsa { hash: None },
];

/// The ciphers offered, most preferred first. AES-GCM moves files about twice as
/// fast as ChaCha20 where the processor does AES itself, and slower elsewhere.
fn cipher_order(hardware_aes: bool) -> &'static [cipher::Name] {
    const AES_FIRST: &[cipher::Name] = &[
        cipher::AES_256_GCM,
        cipher::CHACHA20_POLY1305,
        cipher::AES_256_CTR,
        cipher::AES_192_CTR,
        cipher::AES_128_CTR,
    ];
    const CHACHA_FIRST: &[cipher::Name] = &[
        cipher::CHACHA20_POLY1305,
        cipher::AES_256_GCM,
        cipher::AES_256_CTR,
        cipher::AES_192_CTR,
        cipher::AES_128_CTR,
    ];
    if hardware_aes {
        AES_FIRST
    } else {
        CHACHA_FIRST
    }
}

fn hardware_aes() -> bool {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    return std::arch::is_x86_feature_detected!("aes")
        && std::arch::is_x86_feature_detected!("pclmulqdq");
    #[cfg(target_arch = "aarch64")]
    return std::arch::is_aarch64_feature_detected!("aes");
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64")))]
    false
}

fn client_config(options: &ConnectionOptions) -> client::Config {
    let mut config = client::Config::default();
    config.preferred.kex = Cow::Borrowed(KEX_ORDER);
    config.preferred.key = Cow::Borrowed(HOST_KEY_ORDER);
    config.preferred.cipher = Cow::Borrowed(cipher_order(hardware_aes()));
    if options.enable_compression {
        config.preferred.compression = Cow::Borrowed(&[
            russh::compression::ZLIB,
            russh::compression::ZLIB_LEGACY,
            russh::compression::NONE,
        ]);
    }
    // Keep-alives let an idle connection notice that its peer is gone.
    config.keepalive_interval = options
        .keep_alive_interval_secs
        .filter(|seconds| *seconds > 0)
        .map(Duration::from_secs);
    config.keepalive_max = options.keep_alive_max_count as usize;
    config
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
            let mut config = server::Config::default();
            config.keys = vec![
                PrivateKey::new(
                    KeypairData::Ed25519(Ed25519Keypair::from(Ed25519PrivateKey::from_bytes(
                        &[42; 32],
                    ))),
                    "test fixture",
                )
                .unwrap(),
            ];
            let config = Arc::new(config);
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

    fn server_key() -> PrivateKey {
        use russh::keys::ssh_key::private::{Ed25519Keypair, Ed25519PrivateKey, KeypairData};
        PrivateKey::new(
            KeypairData::Ed25519(Ed25519Keypair::from(Ed25519PrivateKey::from_bytes(
                &[42; 32],
            ))),
            "test fixture",
        )
        .unwrap()
    }

    struct PasswordServer;

    impl russh::server::Handler for PasswordServer {
        type Error = russh::Error;

        async fn auth_password(
            &mut self,
            _: &str,
            _: &str,
        ) -> Result<russh::server::Auth, Self::Error> {
            Ok(russh::server::Auth::Accept)
        }
    }

    /// Connects `handler` to an in-process server, trusting its key once, and
    /// counts what the server sends.
    async fn logged_in(
        mut handler: ClientHandler,
    ) -> (
        client::Handle<ClientHandler>,
        russh::server::Handle,
        Arc<std::sync::atomic::AtomicUsize>,
        Arc<std::sync::atomic::AtomicUsize>,
    ) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let (prompts, received) = <(Arc<AtomicUsize>, Arc<AtomicUsize>)>::default();
        let asked = prompts.clone();
        handler.known_hosts =
            Some(std::env::temp_dir().join(format!("slopssh-test-{}", uuid::Uuid::new_v4())));
        handler.host_key_prompt = Some(HostKeyPrompt(Arc::new(move |_| {
            asked.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { HostKeyDecision::TrustOnce })
        })));
        let (client_io, near) = tokio::io::duplex(65_536);
        let (server_io, far) = tokio::io::duplex(65_536);
        let ((mut near_read, mut near_write), (mut far_read, mut far_write)) =
            (tokio::io::split(near), tokio::io::split(far));
        tokio::spawn(async move { tokio::io::copy(&mut near_read, &mut far_write).await });
        let counted = received.clone();
        tokio::spawn(async move {
            let mut buffer = [0; 4096];
            while let Ok(read @ 1..) = far_read.read(&mut buffer).await {
                counted.fetch_add(read, Ordering::SeqCst);
                if near_write.write_all(&buffer[..read]).await.is_err() {
                    break;
                }
            }
        });
        let mut config = russh::server::Config::default();
        config.keys = vec![server_key()];
        let (accepted, server) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let running = russh::server::run_stream(Arc::new(config), server_io, PasswordServer)
                .await
                .unwrap();
            let _ = accepted.send(running.handle());
            let _ = running.await;
        });
        let config = Arc::new(client_config(&ConnectionOptions::default()));
        let mut handle = client::connect_stream(config, client_io, handler)
            .await
            .unwrap();
        assert!(
            handle
                .authenticate_password("fixture", "fixture")
                .await
                .unwrap()
                .success()
        );
        (handle, server.await.unwrap(), prompts, received)
    }

    #[tokio::test]
    async fn only_channels_this_client_asked_for_are_accepted() {
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut handler = ClientHandler::new("channels.invalid".into(), 22);
        // A display is known, but no shell has asked for X11 yet.
        #[cfg(unix)]
        let display = super::super::x11::X11Display::parse(":4093").map(Arc::new);
        #[cfg(unix)]
        {
            handler.x11_display = display.clone();
        }
        let (handle, server, _, _) = logged_in(handler).await;

        let refused = |result: Result<Channel<russh::server::Msg>, russh::Error>| {
            assert!(
                matches!(result, Err(russh::Error::ChannelOpenFailure(_))),
                "{:?}",
                result.map(|channel| channel.id())
            );
        };
        let x11 = || server.channel_open_x11("127.0.0.1", 1);
        refused(x11().await);
        refused(
            server
                .channel_open_forwarded_tcpip("localhost", 8080, "127.0.0.1", 1)
                .await,
        );
        refused(server.channel_open_session().await);
        refused(
            server
                .channel_open_direct_tcpip("localhost", 22, "127.0.0.1", 1)
                .await,
        );
        refused(server.channel_open_forwarded_streamlocal("/socket").await);
        refused(server.channel_open_agent().await);

        #[cfg(unix)]
        {
            display.unwrap().mark_requested();
            x11().await.unwrap();
        }
        assert!(!handle.is_closed());
    }

    #[tokio::test]
    async fn a_rekey_with_the_same_host_key_does_not_ask_again() {
        use std::sync::atomic::Ordering;

        let handler = ClientHandler::new("rekey.invalid".into(), 22);
        let (handle, _server, prompts, received) = logged_in(handler).await;
        handle.send_ping().await.unwrap();

        let before = received.load(Ordering::SeqCst);
        handle.rekey_soon().await.unwrap();
        // Only a new key exchange sends this much for an idle connection.
        tokio::time::timeout(Duration::from_secs(5), async {
            while received.load(Ordering::SeqCst) < before + 1024 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        handle.send_ping().await.unwrap();
        assert_eq!(prompts.load(Ordering::SeqCst), 1);
    }

    /// What is offered in the handshake. A russh upgrade that changes any of it
    /// must fail here and be decided on.
    #[test]
    fn offered_algorithms_are_pinned() {
        let preferred = client_config(&ConnectionOptions::default()).preferred;
        let names = |names: Vec<&str>| names.join(",");
        assert_eq!(
            names(preferred.kex.iter().map(AsRef::as_ref).collect()),
            "mlkem768x25519-sha256,curve25519-sha256,curve25519-sha256@libssh.org,\
             diffie-hellman-group-exchange-sha256,diffie-hellman-group18-sha512,\
             diffie-hellman-group17-sha512,diffie-hellman-group16-sha512,\
             diffie-hellman-group15-sha512,diffie-hellman-group14-sha256,\
             ext-info-c,ext-info-s,kex-strict-c-v00@openssh.com,kex-strict-s-v00@openssh.com"
        );
        for (hardware_aes, expected) in [
            (
                true,
                "aes256-gcm@openssh.com,chacha20-poly1305@openssh.com,aes256-ctr,aes192-ctr,\
                 aes128-ctr",
            ),
            (
                false,
                "chacha20-poly1305@openssh.com,aes256-gcm@openssh.com,aes256-ctr,aes192-ctr,\
                 aes128-ctr",
            ),
        ] {
            let order = cipher_order(hardware_aes);
            assert_eq!(names(order.iter().map(AsRef::as_ref).collect()), expected);
        }
        assert_eq!(&*preferred.cipher, cipher_order(hardware_aes()));
        assert_eq!(
            names(preferred.mac.iter().map(AsRef::as_ref).collect()),
            "hmac-sha2-512-etm@openssh.com,hmac-sha2-256-etm@openssh.com,\
             hmac-sha2-512,hmac-sha2-256"
        );
        assert_eq!(
            preferred
                .key
                .iter()
                .map(ssh_key::Algorithm::to_string)
                .collect::<Vec<_>>()
                .join(","),
            "ssh-ed25519,ecdsa-sha2-nistp256,ecdsa-sha2-nistp384,ecdsa-sha2-nistp521,\
             rsa-sha2-512,rsa-sha2-256,ssh-rsa"
        );
        assert!(preferred.host_key_certificates.is_empty());
        assert_eq!(
            names(preferred.compression.iter().map(AsRef::as_ref).collect()),
            "none,zlib,zlib@openssh.com"
        );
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
