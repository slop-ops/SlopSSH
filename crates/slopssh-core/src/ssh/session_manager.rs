//! High-level SSH session management: connect, shell channels, disconnect.
//!
//! One verified transport serves each live session. Registry methods here never
//! wait on the network: they hand out [`Transport`], [`PendingShell`] and
//! [`RetiredSession`] values that do their I/O after the caller releases its lock.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::watch;

use super::auth::AuthMethod;
use super::channel::{self, ShellHandle, ShellIo, X11};
use super::connection::{
    ClientHandler, ConnectionOptions, RemoteForwardMap, SshConnection, SshError,
};
use crate::session::info::SessionInfo;
use crate::terminal::{InputError, TerminalControl, TerminalExit};

/// Result returned after a successful SSH connection.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ConnectResult {
    /// The session identifier.
    pub session_id: String,
    /// Host key verification status string.
    pub host_key_status: String,
    /// SHA-256 fingerprint of the host key, if available.
    pub host_key_fingerprint: Option<String>,
}

struct ActiveSession {
    connection: SshConnection,
    generation: u64,
}

pub struct EstablishedSession(SshConnection);

/// A connection that left the registry and still has to be disconnected.
pub struct RetiredSession {
    connection: SshConnection,
    generation: u64,
}

impl RetiredSession {
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Disconnects, giving up on a peer that does not take the message.
    pub async fn shutdown(mut self) -> Result<(), SshError> {
        tokio::time::timeout(Duration::from_secs(5), self.connection.disconnect())
            .await
            .map_err(|_| SshError::Timeout)?
    }
}

/// Everything needed to open channels on one generation of a session.
#[derive(Clone)]
pub struct Transport {
    handle: Arc<russh::client::Handle<ClientHandler>>,
    closed: watch::Receiver<()>,
    remote_forwards: RemoteForwardMap,
    x11: X11,
    generation: u64,
}

impl Transport {
    pub fn handle(&self) -> &Arc<russh::client::Handle<ClientHandler>> {
        &self.handle
    }

    pub fn remote_forwards(&self) -> &RemoteForwardMap {
        &self.remote_forwards
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Resolves when the connection ends for any reason, even while idle.
    pub fn closed(&self) -> impl Future<Output = ()> + Send + 'static {
        let mut closed = self.closed.clone();
        // Nothing is ever sent: the sender is dropped with the connection task.
        async move { while closed.changed().await.is_ok() {} }
    }

    /// Opens a raw SSH channel running the SFTP subsystem.
    pub async fn open_sftp_channel(&self) -> Result<russh::Channel<russh::client::Msg>, SshError> {
        let channel = channel::open_session_channel(&self.handle).await?;
        if let Err(error) = channel.request_subsystem(true, "sftp").await {
            let _ = channel.close().await;
            return Err(SshError::ChannelError(format!(
                "Failed to request SFTP subsystem: {error}"
            )));
        }
        Ok(channel)
    }
}

struct ShellEntry {
    session_id: String,
    handle: ShellHandle,
}

/// The live shells of all sessions. Its methods only queue work, so typing into
/// one shell never waits for another connection.
#[derive(Clone, Default)]
pub struct ShellRegistry(Arc<Mutex<HashMap<String, ShellEntry>>>);

impl ShellRegistry {
    fn entries(&self) -> MutexGuard<'_, HashMap<String, ShellEntry>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn with<T>(
        &self,
        session_id: &str,
        channel_id: &str,
        use_handle: impl FnOnce(&ShellHandle) -> T,
    ) -> Result<T, SshError> {
        self.entries()
            .get(channel_id)
            .filter(|entry| entry.session_id == session_id)
            .map(|entry| use_handle(&entry.handle))
            .ok_or_else(|| SshError::ChannelError(InputError::Closed.to_string()))
    }

    /// Queues input in call order. Fails when the shell is gone or the queue is full.
    pub fn write(&self, session_id: &str, channel_id: &str, data: Vec<u8>) -> Result<(), SshError> {
        self.with(session_id, channel_id, |shell| shell.input.push(data))?
            .map_err(|error| SshError::ChannelError(error.to_string()))
    }

    pub fn resize(
        &self,
        session_id: &str,
        channel_id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<(), SshError> {
        self.with(session_id, channel_id, |shell| {
            shell.resize.send_replace((cols, rows));
        })
    }

    /// Closes a shell for the user: no further events are delivered for it.
    pub fn close(&self, session_id: &str, channel_id: &str) {
        let entry = {
            let mut entries = self.entries();
            match entries.get(channel_id) {
                Some(entry) if entry.session_id == session_id => entries.remove(channel_id),
                _ => None,
            }
        };
        if let Some(entry) = entry {
            entry.handle.control.silence();
            entry.handle.end.send_replace(true);
        }
    }

    pub fn acknowledge(&self, channel_id: &str, bytes: usize) {
        if let Some(entry) = self.entries().get(channel_id) {
            entry.handle.control.acknowledge(bytes);
        }
    }

    /// Registers a shell before it opens, replacing any earlier one with this ID.
    fn reserve(&self, session_id: &str, channel_id: &str, cols: u16, rows: u16) -> ShellIo {
        let (handle, io) = channel::shell_queue(cols, rows);
        let previous = self.entries().insert(
            channel_id.to_owned(),
            ShellEntry {
                session_id: session_id.to_owned(),
                handle,
            },
        );
        if let Some(previous) = previous {
            previous.handle.control.silence();
            previous.handle.end.send_replace(true);
        }
        io
    }

    /// Ends a session's shells. They report `closed` unless already finished.
    fn end_session(&self, session_id: &str) {
        for entry in self.entries().values() {
            if entry.session_id == session_id {
                entry.handle.end.send_replace(true);
            }
        }
    }

    fn finish(&self, channel_id: &str, control: &Arc<TerminalControl>) {
        let mut entries = self.entries();
        if entries
            .get(channel_id)
            .is_some_and(|entry| Arc::ptr_eq(&entry.handle.control, control))
        {
            entries.remove(channel_id);
        }
    }
}

/// A registered shell whose channel is not open yet.
pub struct PendingShell {
    transport: Transport,
    io: ShellIo,
    shells: ShellRegistry,
    channel_id: String,
}

impl PendingShell {
    /// Opens the channel and starts forwarding. `on_exit` runs at most once, after
    /// all output, and not at all after [`ShellRegistry::close`].
    pub async fn open(
        self,
        on_output: impl FnMut(Vec<u8>) + Send + 'static,
        on_exit: impl FnOnce(TerminalExit) + Send + 'static,
    ) -> Result<(), SshError> {
        let Self {
            transport,
            mut io,
            shells,
            channel_id,
        } = self;
        let control = io.control.clone();
        match channel::open_channel(&transport.handle, &transport.x11, &mut io).await {
            Ok(channel) => {
                tokio::spawn(async move {
                    channel::run_shell(transport.handle, channel, io, on_output, on_exit).await;
                    shells.finish(&channel_id, &control);
                });
                Ok(())
            }
            Err(error) => {
                shells.finish(&channel_id, &control);
                Err(error)
            }
        }
    }
}

/// Manages multiple concurrent SSH sessions, their shell channels, and lifecycle.
pub struct SessionManager {
    sessions: HashMap<String, ActiveSession>,
    /// Outlives sessions so that generations never repeat.
    generations: HashMap<String, u64>,
    shells: ShellRegistry,
}

impl SessionManager {
    /// Creates a new session manager with no active sessions.
    pub fn new() -> Self {
        Self {
            sessions: HashMap::new(),
            generations: HashMap::new(),
            shells: ShellRegistry::default(),
        }
    }

    /// The shell registry, usable without borrowing the manager.
    pub fn shells(&self) -> ShellRegistry {
        self.shells.clone()
    }

    /// Connects to an SSH server using sensible defaults for keep-alive and timeout.
    pub async fn connect(
        &mut self,
        session_info: SessionInfo,
        auth_method: AuthMethod,
        enable_compression: bool,
        jump_credentials: &HashMap<String, String>,
    ) -> Result<ConnectResult, SshError> {
        let options = ConnectionOptions {
            keep_alive_interval_secs: Some(60),
            keep_alive_max_count: 3,
            enable_compression,
            ..Default::default()
        };
        self.connect_with_options(session_info, auth_method, options, jump_credentials)
            .await
    }

    /// Connects to an SSH server with full control over connection options.
    pub async fn connect_with_options(
        &mut self,
        session_info: SessionInfo,
        auth_method: AuthMethod,
        options: ConnectionOptions,
        jump_credentials: &HashMap<String, String>,
    ) -> Result<ConnectResult, SshError> {
        let (result, session) =
            Self::establish(session_info, auth_method, options, jump_credentials).await?;
        if let (_, Some(previous)) = self.install(result.session_id.clone(), session) {
            let _ = previous.shutdown().await;
        }
        Ok(result)
    }

    /// Establishes a connection without borrowing the live session registry.
    pub async fn establish(
        session_info: SessionInfo,
        auth_method: AuthMethod,
        options: ConnectionOptions,
        jump_credentials: &HashMap<String, String>,
    ) -> Result<(ConnectResult, EstablishedSession), SshError> {
        let id = session_info.id.clone();
        let remote_forwards: RemoteForwardMap = Arc::new(tokio::sync::Mutex::new(HashMap::new()));

        #[cfg(unix)]
        let x11_display = if session_info.x11_forwarding {
            super::x11::X11Display::from_env().map(Arc::new)
        } else {
            None
        };

        if options.proxy.is_some() && !session_info.jump_hosts.is_empty() {
            return Err(SshError::ProxyError(
                "Combining a proxy and jump hosts is not supported".into(),
            ));
        }
        if options.proxy.is_none() && session_info.proxy_type != crate::session::ProxyType::None {
            return Err(SshError::ProxyError(
                "The configured proxy was not resolved".into(),
            ));
        }

        let connection = if !session_info.jump_hosts.is_empty() {
            let jump_hosts: Vec<super::jump_host::JumpHost> = session_info
                .jump_hosts
                .iter()
                .map(|jump| {
                    serde_json::from_str(jump).map_err(|error| {
                        SshError::Other(format!("Invalid jump host configuration: {error}"))
                    })
                })
                .collect::<Result<_, _>>()?;

            let tunnel = super::jump_host::JumpHostTunnel::connect_via_jumps(
                &session_info,
                &auth_method,
                &jump_hosts,
                jump_credentials,
                &options,
            )
            .await?;

            SshConnection {
                handle: Some(Arc::new(tunnel.target)),
                jump_handles: tunnel.hops,
                session_info,
                connected: true,
                closed: tunnel.closed,
                remote_forwards: remote_forwards.clone(),
                #[cfg(unix)]
                x11_display: x11_display.clone(),
                host_key_check: tunnel.key_check,
            }
        } else if let Some(proxy) = options.proxy.clone() {
            SshConnection::connect_via_proxy(
                session_info,
                auth_method,
                proxy,
                options,
                remote_forwards.clone(),
            )
            .await?
        } else {
            SshConnection::connect_with_options(
                session_info,
                auth_method,
                options,
                remote_forwards.clone(),
            )
            .await?
        };

        let check_result = {
            let guard = connection.host_key_check.lock().await;
            guard.clone()
        };

        let result = ConnectResult {
            session_id: id.clone(),
            host_key_status: check_result.status.clone(),
            host_key_fingerprint: check_result.fingerprint.clone(),
        };

        tracing::info!(
            session_id = %id,
            host = %connection.session_info.host,
            host_key_status = %check_result.status,
            "SSH session connected"
        );

        Ok((result, EstablishedSession(connection)))
    }

    /// Makes a connection live and returns its generation. A previous generation
    /// is returned for the caller to shut down.
    pub fn install(
        &mut self,
        id: String,
        session: EstablishedSession,
    ) -> (u64, Option<RetiredSession>) {
        let previous = self.remove(&id);
        let generation = self.generations.entry(id.clone()).or_default();
        *generation += 1;
        let generation = *generation;
        self.sessions.insert(
            id,
            ActiveSession {
                connection: session.0,
                generation,
            },
        );
        (generation, previous)
    }

    /// Takes a session out of use and ends its shells.
    pub fn remove(&mut self, session_id: &str) -> Option<RetiredSession> {
        let session = self.sessions.remove(session_id)?;
        self.shells.end_session(session_id);
        Some(session.retire())
    }

    /// Removes a session whose transport died, unless a newer generation replaced
    /// it. Its shells report the loss themselves.
    pub fn remove_lost(&mut self, session_id: &str, generation: u64) -> Option<RetiredSession> {
        if self.sessions.get(session_id)?.generation != generation {
            return None;
        }
        self.sessions.remove(session_id).map(ActiveSession::retire)
    }

    /// The last generation installed for a session, or zero.
    pub fn generation(&self, session_id: &str) -> u64 {
        self.generations.get(session_id).copied().unwrap_or(0)
    }

    pub fn transport(&self, session_id: &str) -> Result<Transport, SshError> {
        self.sessions
            .get(session_id)
            .and_then(ActiveSession::transport)
            .ok_or(SshError::NotConnected)
    }

    /// Removes and disconnects a session. For owners of the manager: a shared
    /// manager should use [`Self::remove`] and shut down outside its lock.
    pub async fn disconnect(&mut self, session_id: &str) -> Result<(), SshError> {
        if let Some(session) = self.remove(session_id) {
            session.shutdown().await?;
        }
        tracing::info!(session_id = %session_id, "SSH session disconnected");
        Ok(())
    }

    /// Registers a shell so that it can be closed, resized and typed into while
    /// [`PendingShell::open`] runs.
    pub fn prepare_shell(
        &self,
        session_id: &str,
        channel_id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<PendingShell, SshError> {
        let transport = self.transport(session_id)?;
        let io = self.shells.reserve(session_id, channel_id, cols, rows);
        Ok(PendingShell {
            transport,
            io,
            shells: self.shells.clone(),
            channel_id: channel_id.to_owned(),
        })
    }

    /// Queues raw bytes for a shell channel.
    pub fn shell_write(
        &self,
        session_id: &str,
        channel_id: &str,
        data: &[u8],
    ) -> Result<(), SshError> {
        self.transport(session_id)?;
        self.shells.write(session_id, channel_id, data.to_vec())
    }

    /// Resizes the PTY of a shell channel.
    pub fn shell_resize(
        &self,
        session_id: &str,
        channel_id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<(), SshError> {
        self.transport(session_id)?;
        self.shells.resize(session_id, channel_id, cols, rows)
    }

    /// Closes a specific shell channel.
    pub fn close_shell(&self, session_id: &str, channel_id: &str) {
        self.shells.close(session_id, channel_id);
    }

    /// Opens a raw SSH channel suitable for SFTP subsystem use.
    pub async fn open_sftp_channel(
        &self,
        session_id: &str,
    ) -> Result<russh::Channel<russh::client::Msg>, SshError> {
        self.transport(session_id)?.open_sftp_channel().await
    }

    /// Returns `true` if the session exists and its connection is alive.
    pub fn is_connected(&self, session_id: &str) -> bool {
        self.sessions
            .get(session_id)
            .is_some_and(ActiveSession::is_connected)
    }

    /// Returns a cloned handle to the underlying russh session, if the session exists.
    pub fn get_handle(
        &self,
        session_id: &str,
    ) -> Option<Arc<russh::client::Handle<ClientHandler>>> {
        self.sessions.get(session_id)?.connection.handle().cloned()
    }

    /// Returns the shared remote forward map for the given session.
    pub fn get_remote_forward_map(&self, session_id: &str) -> Option<RemoteForwardMap> {
        self.sessions
            .get(session_id)
            .map(|s| s.connection.remote_forwards.clone())
    }

    /// Returns the IDs of all sessions with an active connection.
    pub fn connected_session_ids(&self) -> Vec<String> {
        self.sessions
            .iter()
            .filter(|(_, s)| s.is_connected())
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// The IDs of all registered sessions, including ones about to be reported lost.
    pub fn session_ids(&self) -> Vec<String> {
        self.sessions.keys().cloned().collect()
    }
}

impl ActiveSession {
    fn is_connected(&self) -> bool {
        self.connection.is_connected()
            && self
                .connection
                .handle()
                .is_some_and(|handle| !handle.is_closed())
    }

    fn transport(&self) -> Option<Transport> {
        Some(Transport {
            handle: self.connection.handle()?.clone(),
            closed: self.connection.closed.clone(),
            remote_forwards: self.connection.remote_forwards.clone(),
            #[cfg(unix)]
            x11: self.connection.x11_display.clone(),
            #[cfg(not(unix))]
            x11: (),
            generation: self.generation,
        })
    }

    fn retire(self) -> RetiredSession {
        RetiredSession {
            connection: self.connection,
            generation: self.generation,
        }
    }
}

impl Default for SessionManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_session_manager_new() {
        let mgr = SessionManager::new();
        assert!(!mgr.is_connected("nonexistent"));
    }

    #[test]
    fn test_session_manager_default() {
        let mgr = SessionManager::default();
        assert!(!mgr.is_connected("nonexistent"));
    }

    #[test]
    fn test_is_connected_empty() {
        let mgr = SessionManager::new();
        assert!(!mgr.is_connected("any-id"));
    }

    #[test]
    fn test_get_handle_nonexistent() {
        let mgr = SessionManager::new();
        assert!(mgr.get_handle("nonexistent").is_none());
    }

    #[test]
    fn test_get_remote_forward_map_nonexistent() {
        let mgr = SessionManager::new();
        assert!(mgr.get_remote_forward_map("nonexistent").is_none());
    }

    #[tokio::test]
    async fn test_disconnect_nonexistent() {
        let mut mgr = SessionManager::new();
        let result = mgr.disconnect("nonexistent").await;
        assert!(result.is_ok());
    }

    #[test]
    fn test_open_shell_nonexistent() {
        let mgr = SessionManager::new();
        let result = mgr.prepare_shell("nonexistent", "ch1", 80, 24);
        assert!(matches!(result, Err(SshError::NotConnected)));
    }

    #[test]
    fn test_shell_write_nonexistent() {
        let mgr = SessionManager::new();
        let result = mgr.shell_write("nonexistent", "ch1", b"test");
        assert!(matches!(result, Err(SshError::NotConnected)));
        let queued = mgr.shells().write("nonexistent", "ch1", b"test".to_vec());
        assert!(queued.unwrap_err().to_string().contains("closed"));
    }

    #[test]
    fn test_shell_resize_nonexistent() {
        let mgr = SessionManager::new();
        let result = mgr.shell_resize("nonexistent", "ch1", 120, 40);
        assert!(matches!(result, Err(SshError::NotConnected)));
    }

    #[test]
    fn test_close_shell_nonexistent() {
        let mgr = SessionManager::new();
        mgr.close_shell("nonexistent", "ch1");
        mgr.shells().acknowledge("ch1", 10);
    }

    #[tokio::test]
    async fn test_open_sftp_channel_nonexistent() {
        let mgr = SessionManager::new();
        let result = mgr.open_sftp_channel("nonexistent").await;
        assert!(result.is_err());
        assert!(matches!(result.unwrap_err(), SshError::NotConnected));
    }

    #[test]
    fn test_connect_result_serialization() {
        let result = ConnectResult {
            session_id: "test-123".to_string(),
            host_key_status: "Trusted".to_string(),
            host_key_fingerprint: Some("SHA256:abc123".to_string()),
        };
        let json = serde_json::to_string(&result).unwrap();
        assert!(json.contains("test-123"));
        assert!(json.contains("Trusted"));
        assert!(json.contains("SHA256:abc123"));
    }

    #[test]
    fn test_connect_result_debug() {
        let result = ConnectResult {
            session_id: "s1".to_string(),
            host_key_status: "Unknown".to_string(),
            host_key_fingerprint: None,
        };
        let debug = format!("{:?}", result);
        assert!(debug.contains("s1"));
    }

    #[test]
    fn test_connect_result_clone() {
        let result = ConnectResult {
            session_id: "s1".to_string(),
            host_key_status: "Trusted".to_string(),
            host_key_fingerprint: Some("fp".to_string()),
        };
        let cloned = result.clone();
        assert_eq!(cloned.session_id, "s1");
        assert_eq!(cloned.host_key_status, "Trusted");
        assert_eq!(cloned.host_key_fingerprint, Some("fp".to_string()));
    }
}
