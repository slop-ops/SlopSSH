//! SSH local and remote port forwarding.
//!
//! Each connection is copied both ways and each end of file is passed on, so a
//! peer can finish sending and still receive the reply. Stopping a forward also
//! ends the connections it accepted.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use russh::client::Msg;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};

use super::connection::{ClientHandler, RemoteForwardMap, SshError};

/// How long the server may take to start or stop a remote listener.
const REPLY_TIMEOUT: Duration = Duration::from_secs(15);
/// Ended forwards remembered until the user dismisses them.
const ENDED_LIMIT: usize = 50;

/// Direction of a port forwarding rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForwardDirection {
    /// Local port forward (`-L`): local listener → remote target.
    Local,
    /// Remote port forward (`-R`): remote listener → local target.
    Remote,
}

/// A single port forwarding rule with bind/target addresses and direction.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortForwardRule {
    /// Unique identifier for this rule.
    pub id: String,
    /// Address to bind the listener on.
    pub bind_host: String,
    /// Port to bind the listener on.
    pub bind_port: u16,
    /// Target host to forward traffic to.
    pub target_host: String,
    /// Target port to forward traffic to.
    pub target_port: u16,
    /// Whether this is a local or remote forward.
    pub direction: ForwardDirection,
}

impl PortForwardRule {
    /// Validates the rule fields, returning an error message if invalid.
    /// A bind port of 0 asks for any free port.
    pub fn validate(&self) -> Result<(), String> {
        if self.bind_host.trim().is_empty() {
            return Err("Bind host cannot be empty".to_string());
        }
        if self.target_host.trim().is_empty() {
            return Err("Target host cannot be empty".to_string());
        }
        if self.target_port == 0 {
            return Err("Target port cannot be 0".to_string());
        }
        Ok(())
    }

    /// Whether only this machine (or, for a remote forward, only the server)
    /// can reach the listener.
    pub fn binds_loopback_only(&self) -> bool {
        let host = self.bind_host.trim_matches(['[', ']']);
        host.eq_ignore_ascii_case("localhost")
            || host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|address| address.is_loopback())
    }

    /// Creates a new local port forward rule with a generated ID.
    pub fn new_local(bind_host: &str, bind_port: u16, target_host: &str, target_port: u16) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            bind_host: bind_host.to_string(),
            bind_port,
            target_host: target_host.to_string(),
            target_port,
            direction: ForwardDirection::Local,
        }
    }

    /// Creates a new remote port forward rule with a generated ID.
    pub fn new_remote(
        bind_host: &str,
        bind_port: u16,
        target_host: &str,
        target_port: u16,
    ) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            bind_host: bind_host.to_string(),
            bind_port,
            target_host: target_host.to_string(),
            target_port,
            direction: ForwardDirection::Remote,
        }
    }
}

/// The most recent failure of one of a forward's connections.
#[derive(Debug, Clone, Default)]
struct LastError(Arc<Mutex<Option<String>>>);

impl LastError {
    fn set(&self, error: String) {
        tracing::debug!(%error, "Port forward connection failed");
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(error);
    }

    fn get(&self) -> Option<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// Where the connections of one remote forward go.
#[derive(Debug, Clone)]
pub struct RemoteTarget {
    host: String,
    port: u16,
    /// Closed once the forward is stopped.
    stopped: watch::Receiver<()>,
    error: LastError,
}

impl RemoteTarget {
    /// Connects a channel the server opened to the local target.
    pub(crate) async fn serve(
        mut self,
        channel: russh::Channel<Msg>,
        mut connection: watch::Receiver<()>,
    ) {
        // Dropping the stream closes the channel.
        let mut stream = channel.into_stream();
        let copy = async {
            match TcpStream::connect((self.host.as_str(), self.port)).await {
                Ok(mut socket) => pipe(&mut socket, &mut stream).await,
                Err(error) => self
                    .error
                    .set(format!("Cannot reach {}:{}: {error}", self.host, self.port)),
            }
        };
        tokio::select! {
            biased;
            _ = self.stopped.changed() => {}
            _ = connection.changed() => {}
            () = copy => {}
        }
    }
}

/// Copies both ways until both directions have ended or one of them fails.
pub(crate) async fn pipe(
    socket: &mut (impl AsyncRead + AsyncWrite + Unpin),
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
) {
    if let Err(error) = tokio::io::copy_bidirectional(socket, stream).await {
        tracing::debug!(%error, "Forwarded connection ended");
    }
}

/// One running forward. Dropping it stops the local listener and the accepted
/// connections; [`Self::cancel`] also asks the server to stop listening.
pub struct ForwardEntry {
    /// The rule, with the port that is actually listening.
    rule: PortForwardRule,
    /// The accept loop of a local forward, which owns its connections.
    listener: Option<JoinHandle<()>>,
    remote: Option<RemoteForward>,
    error: LastError,
}

struct RemoteForward {
    forward_map: RemoteForwardMap,
    handle: Arc<russh::client::Handle<ClientHandler>>,
    /// Taken when stopping, which ends the connections.
    running: Option<watch::Sender<()>>,
}

impl ForwardEntry {
    /// Starts a local (`-L` style) port forward once the listener is bound.
    pub async fn local(
        handle: Arc<russh::client::Handle<ClientHandler>>,
        rule: &PortForwardRule,
    ) -> Result<Self, SshError> {
        let cannot_listen = |error: std::io::Error| {
            SshError::ChannelError(format!(
                "Cannot listen on {}:{}: {error}",
                rule.bind_host, rule.bind_port
            ))
        };
        let listener = TcpListener::bind((rule.bind_host.as_str(), rule.bind_port))
            .await
            .map_err(cannot_listen)?;
        let mut rule = rule.clone();
        rule.bind_port = listener.local_addr().map_err(cannot_listen)?.port();
        tracing::info!(host = %rule.bind_host, port = rule.bind_port, "Local port forward listening");

        let error = LastError::default();
        let failures = error.clone();
        let target_host = rule.target_host.clone();
        let target_port = rule.target_port;
        let task = tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => match accepted {
                        Ok((mut socket, peer)) => {
                            let handle = handle.clone();
                            let host = target_host.clone();
                            let failures = failures.clone();
                            connections.spawn(async move {
                                match handle
                                    .channel_open_direct_tcpip(
                                        &host,
                                        target_port.into(),
                                        peer.ip().to_string(),
                                        peer.port().into(),
                                    )
                                    .await
                                {
                                    Ok(channel) => {
                                        pipe(&mut socket, &mut channel.into_stream()).await
                                    }
                                    Err(error) => failures.set(format!(
                                        "The server cannot reach {host}:{target_port}: {error}"
                                    )),
                                }
                            });
                        }
                        // Usually out of file descriptors; wait for some to free up.
                        Err(error) => {
                            failures.set(format!("Cannot accept a connection: {error}"));
                            tokio::time::sleep(Duration::from_millis(200)).await;
                        }
                    },
                    Some(_) = connections.join_next() => {}
                }
            }
        });

        Ok(Self {
            rule,
            listener: Some(task),
            remote: None,
            error,
        })
    }

    /// Asks the server to listen for a remote (`-R` style) port forward.
    pub async fn remote(
        handle: Arc<russh::client::Handle<ClientHandler>>,
        rule: &PortForwardRule,
        forward_map: RemoteForwardMap,
    ) -> Result<Self, SshError> {
        let requested = u32::from(rule.bind_port);
        let error = LastError::default();
        let (running, stopped) = watch::channel(());
        let target = RemoteTarget {
            host: rule.target_host.clone(),
            port: rule.target_port,
            stopped,
            error: error.clone(),
        };
        let at = format!("{}:{}", rule.bind_host, rule.bind_port);
        // Registered first, so that no early connection is turned away.
        if requested != 0 {
            let mut map = forward_map.lock().await;
            let key = (rule.bind_host.clone(), requested);
            if map
                .get(&key)
                .is_some_and(|active| active.stopped.has_changed().is_ok())
            {
                return Err(SshError::ChannelError(format!(
                    "{at} is already forwarded on this connection"
                )));
            }
            map.insert(key, target.clone());
        }

        let reply = tokio::time::timeout(
            REPLY_TIMEOUT,
            handle.tcpip_forward(&rule.bind_host, requested),
        )
        .await;
        // The reply only carries a port when the server chose it.
        let port = match reply {
            Ok(Ok(_)) if requested != 0 => Ok(requested),
            Ok(Ok(allocated)) => Ok(allocated),
            Ok(Err(cause)) => Err(format!(
                "The server refused to listen on {at}. The port may be in use, or remote forwarding is not allowed ({cause})"
            )),
            Err(_) => Err(format!(
                "The server did not answer the request to listen on {at}"
            )),
        };
        let port = port.and_then(|port| {
            u16::try_from(port)
                .ok()
                .filter(|port| *port != 0)
                .ok_or_else(|| format!("The server did not say which port it opened for {at}"))
        });
        let port = match port {
            Ok(port) => port,
            Err(message) => {
                forward_map
                    .lock()
                    .await
                    .remove(&(rule.bind_host.clone(), requested));
                return Err(SshError::ChannelError(message));
            }
        };
        if requested == 0 {
            forward_map
                .lock()
                .await
                .insert((rule.bind_host.clone(), port.into()), target);
        }

        let mut rule = rule.clone();
        rule.bind_port = port;
        Ok(Self {
            rule,
            listener: None,
            remote: Some(RemoteForward {
                forward_map,
                handle,
                running: Some(running),
            }),
            error,
        })
    }

    /// The rule, with the port that is actually listening.
    pub fn rule(&self) -> &PortForwardRule {
        &self.rule
    }

    /// Stops listening and ends the accepted connections. When the server does
    /// not confirm, this can be called again.
    pub async fn stop(&mut self) -> Result<(), SshError> {
        if let Some(listener) = self.listener.take() {
            listener.abort();
            // The port is free once the task is gone.
            let _ = listener.await;
        }
        let Some(remote) = self.remote.as_mut() else {
            return Ok(());
        };
        let key = (self.rule.bind_host.clone(), u32::from(self.rule.bind_port));
        if remote.running.take().is_some() {
            remote.forward_map.lock().await.remove(&key);
        }
        let failed = |reason: String| {
            SshError::ChannelError(format!(
                "The server did not stop the remote forward: {reason}"
            ))
        };
        tokio::time::timeout(
            REPLY_TIMEOUT,
            remote.handle.cancel_tcpip_forward(&key.0, key.1),
        )
        .await
        .map_err(|_| failed("no answer".into()))?
        .map_err(|error| failed(error.to_string()))?;
        self.remote = None;
        Ok(())
    }

    /// Stops the forward and reports a server that refused to close its listener.
    pub async fn cancel(mut self) -> Result<(), SshError> {
        self.stop().await
    }

    fn info(&self, id: &str, session_id: &str) -> ForwardInfo {
        ForwardInfo {
            id: id.to_owned(),
            session_id: session_id.to_owned(),
            direction: self.rule.direction.clone(),
            bind_host: self.rule.bind_host.clone(),
            bind_port: self.rule.bind_port,
            target_host: self.rule.target_host.clone(),
            target_port: self.rule.target_port,
            state: ForwardState::Active,
            error: self.error.get(),
        }
    }
}

impl Drop for ForwardEntry {
    fn drop(&mut self) {
        if let Some(listener) = &self.listener {
            listener.abort();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ForwardState {
    Active,
    /// The server did not confirm that it stopped listening.
    StopFailed,
    /// The connection that carried it is gone.
    Ended,
}

/// Everything the UI shows about a forward.
#[derive(Debug, Clone, Serialize)]
pub struct ForwardInfo {
    pub id: String,
    pub session_id: String,
    pub direction: ForwardDirection,
    pub bind_host: String,
    pub bind_port: u16,
    pub target_host: String,
    pub target_port: u16,
    pub state: ForwardState,
    pub error: Option<String>,
}

/// A forward and the session generation whose transport carries it.
pub struct Tracked {
    id: String,
    session_id: String,
    generation: u64,
    pub entry: ForwardEntry,
    stop_error: Option<String>,
}

impl Tracked {
    fn info(&self) -> ForwardInfo {
        let mut info = self.entry.info(&self.id, &self.session_id);
        if let Some(error) = &self.stop_error {
            info.state = ForwardState::StopFailed;
            info.error = Some(error.clone());
        }
        info
    }
}

/// Tracks active local and remote port forwarding tunnels. Apart from `stop`,
/// its methods do no network I/O.
pub struct PortForwardManager {
    entries: Vec<Tracked>,
    ended: Vec<ForwardInfo>,
}

impl PortForwardManager {
    /// Creates an empty manager with no active forwards.
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            ended: Vec::new(),
        }
    }

    /// Tracks a started forward for its session.
    pub fn insert(
        &mut self,
        forward_id: String,
        session_id: String,
        generation: u64,
        entry: ForwardEntry,
    ) {
        self.entries.push(Tracked {
            id: forward_id,
            session_id,
            generation,
            entry,
            stop_error: None,
        });
    }

    /// Removes a forward so that it can be stopped outside any lock. Give it
    /// back with [`Self::stop_failed`] if the server does not confirm.
    pub fn take_tracked(&mut self, forward_id: &str) -> Result<Tracked, SshError> {
        let position = self
            .entries
            .iter()
            .position(|tracked| tracked.id == forward_id)
            .ok_or_else(|| SshError::ChannelError(format!("Forward {forward_id} not found")))?;
        Ok(self.entries.remove(position))
    }

    pub fn stop_failed(&mut self, mut tracked: Tracked, error: String) {
        tracked.stop_error = Some(error);
        self.entries.push(tracked);
    }

    /// Removes a forward without stopping it gracefully.
    pub fn take(&mut self, forward_id: &str) -> Result<ForwardEntry, SshError> {
        Ok(self.take_tracked(forward_id)?.entry)
    }

    /// Forgets a forward that already ended. Returns whether there was one.
    pub fn dismiss(&mut self, forward_id: &str) -> bool {
        let before = self.ended.len();
        self.ended.retain(|info| info.id != forward_id);
        before != self.ended.len()
    }

    /// Stops and forgets the forwards of a session up to `generation`, for a
    /// session the user disconnected.
    pub fn end_session(&mut self, session_id: &str, generation: u64) {
        self.entries
            .retain(|tracked| tracked.session_id != session_id || tracked.generation > generation);
        self.ended.retain(|info| info.session_id != session_id);
    }

    /// Stops the forwards of a lost or replaced connection, keeping them listed
    /// as ended.
    pub fn lose_session(&mut self, session_id: &str, generation: u64) {
        let (lost, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.entries)
            .into_iter()
            .partition(|tracked| {
                tracked.session_id == session_id && tracked.generation <= generation
            });
        self.entries = kept;
        self.ended.extend(lost.iter().map(|tracked| ForwardInfo {
            state: ForwardState::Ended,
            ..tracked.info()
        }));
        let excess = self.ended.len().saturating_sub(ENDED_LIMIT);
        self.ended.drain(..excess);
    }

    /// Stops a running forward by ID, cleaning up listeners and remote registrations.
    pub async fn stop(&mut self, forward_id: &str) -> Result<(), SshError> {
        self.take(forward_id)?.cancel().await
    }

    /// Drops every forward. Closing the connections releases remote listeners.
    pub fn stop_all(&mut self) {
        self.entries.clear();
        self.ended.clear();
    }

    /// Returns the IDs of all currently active forwards.
    pub fn list_active(&self) -> Vec<&str> {
        self.entries
            .iter()
            .map(|tracked| tracked.id.as_str())
            .collect()
    }

    /// The running and ended forwards of one session.
    pub fn list(&self, session_id: &str) -> Vec<ForwardInfo> {
        self.entries
            .iter()
            .map(Tracked::info)
            .chain(self.ended.iter().cloned())
            .filter(|info| info.session_id == session_id)
            .collect()
    }
}

impl Default for PortForwardManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_forward_direction_equality() {
        assert_eq!(ForwardDirection::Local, ForwardDirection::Local);
        assert_eq!(ForwardDirection::Remote, ForwardDirection::Remote);
        assert_ne!(ForwardDirection::Local, ForwardDirection::Remote);
    }

    #[test]
    fn test_forward_direction_serialize() {
        let json = serde_json::to_string(&ForwardDirection::Local).unwrap();
        assert!(json.contains("local"));
        let json = serde_json::to_string(&ForwardDirection::Remote).unwrap();
        assert!(json.contains("remote"));
    }

    #[test]
    fn test_port_forward_rule_new_local() {
        let rule = PortForwardRule::new_local("127.0.0.1", 8080, "10.0.0.1", 80);
        assert!(!rule.id.is_empty());
        assert_eq!(rule.bind_host, "127.0.0.1");
        assert_eq!(rule.bind_port, 8080);
        assert_eq!(rule.target_host, "10.0.0.1");
        assert_eq!(rule.target_port, 80);
        assert_eq!(rule.direction, ForwardDirection::Local);
    }

    #[test]
    fn test_port_forward_rule_new_remote() {
        let rule = PortForwardRule::new_remote("0.0.0.0", 9090, "localhost", 3000);
        assert!(!rule.id.is_empty());
        assert_eq!(rule.bind_host, "0.0.0.0");
        assert_eq!(rule.bind_port, 9090);
        assert_eq!(rule.target_host, "localhost");
        assert_eq!(rule.target_port, 3000);
        assert_eq!(rule.direction, ForwardDirection::Remote);
    }

    #[test]
    fn test_port_forward_rule_unique_ids() {
        let r1 = PortForwardRule::new_local("127.0.0.1", 8080, "10.0.0.1", 80);
        let r2 = PortForwardRule::new_local("127.0.0.1", 8080, "10.0.0.1", 80);
        assert_ne!(r1.id, r2.id);
    }

    #[test]
    fn test_port_forward_rule_serialize_deserialize() {
        let rule = PortForwardRule::new_local("127.0.0.1", 8080, "10.0.0.1", 80);
        let json = serde_json::to_string(&rule).unwrap();
        let parsed: PortForwardRule = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.id, rule.id);
        assert_eq!(parsed.bind_host, "127.0.0.1");
        assert_eq!(parsed.bind_port, 8080);
        assert_eq!(parsed.target_host, "10.0.0.1");
        assert_eq!(parsed.target_port, 80);
        assert_eq!(parsed.direction, ForwardDirection::Local);
    }

    fn entry() -> ForwardEntry {
        ForwardEntry {
            rule: PortForwardRule::new_local("127.0.0.1", 8080, "10.0.0.1", 80),
            listener: None,
            remote: None,
            error: LastError::default(),
        }
    }

    #[test]
    fn lost_forwards_stay_listed_until_dismissed_or_disconnected() {
        let mut mgr = PortForwardManager::new();
        mgr.insert("lost".into(), "a".into(), 1, entry());
        mgr.insert("live".into(), "a".into(), 2, entry());
        mgr.lose_session("a", 1);
        let states: Vec<_> = mgr.list("a").into_iter().map(|f| (f.id, f.state)).collect();
        assert_eq!(
            states,
            [
                ("live".to_string(), ForwardState::Active),
                ("lost".to_string(), ForwardState::Ended)
            ]
        );
        assert_eq!(mgr.list_active(), ["live"]);
        assert!(mgr.dismiss("lost"));
        assert!(!mgr.dismiss("lost"));
        mgr.lose_session("a", 2);
        mgr.end_session("a", 2);
        assert!(mgr.list("a").is_empty());
    }

    #[test]
    fn only_loopback_addresses_need_no_confirmation() {
        for (host, loopback) in [
            ("127.0.0.1", true),
            ("127.1.2.3", true),
            ("::1", true),
            ("[::1]", true),
            ("localhost", true),
            ("0.0.0.0", false),
            ("::", false),
            ("192.168.1.4", false),
            ("example.com", false),
            ("*", false),
        ] {
            let rule = PortForwardRule::new_local(host, 1, "x", 1);
            assert_eq!(rule.binds_loopback_only(), loopback, "{host}");
        }
    }

    #[tokio::test]
    async fn ending_a_session_generation_spares_newer_forwards_and_other_hosts() {
        let mut mgr = PortForwardManager::new();

        mgr.insert("old".into(), "a".into(), 1, entry());
        mgr.insert("new".into(), "a".into(), 2, entry());
        mgr.insert("other".into(), "b".into(), 1, entry());
        mgr.end_session("a", 1);
        assert_eq!(mgr.list_active(), ["new", "other"]);
        assert!(mgr.take("old").is_err());
    }

    #[test]
    fn test_port_forward_manager_new() {
        let mgr = PortForwardManager::new();
        assert!(mgr.list_active().is_empty());
    }

    #[test]
    fn test_port_forward_manager_default() {
        let mgr = PortForwardManager::default();
        assert!(mgr.list_active().is_empty());
    }

    #[test]
    fn test_port_forward_rule_validate_valid() {
        let rule = PortForwardRule::new_local("127.0.0.1", 8080, "10.0.0.1", 80);
        assert!(rule.validate().is_ok());
    }

    #[test]
    fn test_port_forward_rule_validate_empty_bind_host() {
        let mut rule = PortForwardRule::new_local("127.0.0.1", 8080, "10.0.0.1", 80);
        rule.bind_host = String::new();
        assert!(rule.validate().is_err());
    }

    #[test]
    fn test_port_forward_rule_validate_zero_bind_port() {
        // Port 0 asks for any free port.
        let mut rule = PortForwardRule::new_local("127.0.0.1", 8080, "10.0.0.1", 80);
        rule.bind_port = 0;
        assert!(rule.validate().is_ok());
    }

    #[test]
    fn test_port_forward_rule_validate_empty_target_host() {
        let mut rule = PortForwardRule::new_local("127.0.0.1", 8080, "10.0.0.1", 80);
        rule.target_host = String::new();
        assert!(rule.validate().is_err());
    }

    #[test]
    fn test_port_forward_rule_validate_zero_target_port() {
        let mut rule = PortForwardRule::new_local("127.0.0.1", 8080, "10.0.0.1", 80);
        rule.target_port = 0;
        assert!(rule.validate().is_err());
    }

    #[test]
    fn test_port_forward_rule_validate_remote_valid() {
        let rule = PortForwardRule::new_remote("0.0.0.0", 9090, "localhost", 3000);
        assert!(rule.validate().is_ok());
    }

    #[tokio::test]
    async fn test_port_forward_manager_stop_nonexistent() {
        let mut mgr = PortForwardManager::new();
        let result = mgr.stop("nonexistent").await;
        assert!(result.is_err());
        if let Err(SshError::ChannelError(msg)) = result {
            assert!(msg.contains("nonexistent"));
        } else {
            panic!("Expected ChannelError");
        }
    }

    #[test]
    fn test_port_forward_manager_stop_all_empty() {
        let mut mgr = PortForwardManager::new();
        mgr.stop_all();
        assert!(mgr.list_active().is_empty());
    }
}
