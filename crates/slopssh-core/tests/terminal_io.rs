//! Shell I/O, flow control and connection lifetime against an in-process SSH
//! server, reached through a relay that can stall or cut the link.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::keys::PrivateKey;
use russh::keys::ssh_key::private::{Ed25519Keypair, Ed25519PrivateKey, KeypairData};
use russh::server::{self, Auth, ChannelOpenHandle, Msg, Session};
use russh::{Channel, ChannelId, ChannelOpenFailure, Sig};
use slopssh_core::session::info::SessionInfo;
use slopssh_core::ssh::auth::AuthMethod;
use slopssh_core::ssh::connection::{ConnectionOptions, HostKeyDecision, HostKeyPrompt, SshError};
use slopssh_core::ssh::port_forward::{ForwardEntry, PortForwardRule};
use slopssh_core::ssh::session_manager::{SessionManager, ShellRegistry};
use slopssh_core::terminal::{ExitReason, PAUSE_ABOVE, TerminalExit};
use slopssh_core::tools::remote_exec::RemoteExecutor;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, mpsc, watch};
use tokio::time::{Instant, timeout};

/// Generous bound for an operation that must not wait on a stalled peer.
const PROMPT: Duration = Duration::from_secs(2);
const PATIENCE: Duration = Duration::from_secs(20);

#[derive(Default)]
struct ServerState {
    max_channels: usize,
    connections: AtomicUsize,
    open_channels: AtomicUsize,
    hold_opens: AtomicBool,
    open_requested: Notify,
    release_open: Notify,
    pty_sizes: Mutex<Vec<(u32, u32)>>,
    window_changes: Mutex<Vec<(u32, u32)>>,
    cancelled_forwards: Mutex<Vec<u32>>,
    refuse_cancel: AtomicBool,
}

struct Connection(Arc<ServerState>);

fn pattern(offset: usize) -> u8 {
    (offset % 251) as u8
}

impl server::Handler for Connection {
    type Error = russh::Error;

    async fn auth_password(&mut self, _: &str, _: &str) -> Result<Auth, Self::Error> {
        Ok(Auth::Accept)
    }

    async fn channel_open_session(
        &mut self,
        _: Channel<Msg>,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        if self.0.hold_opens.load(Ordering::SeqCst) {
            self.0.open_requested.notify_one();
            self.0.release_open.notified().await;
        }
        if self.0.open_channels.load(Ordering::SeqCst) >= self.0.max_channels {
            reply
                .reject(ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return Ok(());
        }
        self.0.open_channels.fetch_add(1, Ordering::SeqCst);
        reply.accept().await;
        Ok(())
    }

    async fn channel_close(&mut self, _: ChannelId, _: &mut Session) -> Result<(), Self::Error> {
        self.0.open_channels.fetch_sub(1, Ordering::SeqCst);
        Ok(())
    }

    async fn pty_request(
        &mut self,
        _: ChannelId,
        _: &str,
        cols: u32,
        rows: u32,
        _: u32,
        _: u32,
        _: &[(russh::Pty, u32)],
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        self.0.pty_sizes.lock().unwrap().push((cols, rows));
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        Ok(())
    }

    async fn window_change_request(
        &mut self,
        channel: ChannelId,
        cols: u32,
        rows: u32,
        _: u32,
        _: u32,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.0.window_changes.lock().unwrap().push((cols, rows));
        session.data(channel, format!("<{cols}x{rows}>").into_bytes())?;
        Ok(())
    }

    async fn tcpip_forward(
        &mut self,
        _: &str,
        _: &mut u32,
        _: &mut Session,
    ) -> Result<bool, Self::Error> {
        Ok(true)
    }

    async fn cancel_tcpip_forward(
        &mut self,
        _: &str,
        port: u32,
        _: &mut Session,
    ) -> Result<bool, Self::Error> {
        self.0.cancelled_forwards.lock().unwrap().push(port);
        Ok(!self.0.refuse_cancel.load(Ordering::SeqCst))
    }

    /// Each write is a command or else is echoed.
    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let text = String::from_utf8_lossy(data);
        let mut words = text.split_whitespace();
        match (words.next(), words.next()) {
            (Some("flood"), Some(bytes)) => {
                let bytes: usize = bytes.parse().unwrap();
                let handle = session.handle();
                let state = self.0.clone();
                tokio::spawn(async move {
                    let mut sent = 0;
                    while sent < bytes {
                        let end = bytes.min(sent + 32 * 1024);
                        let chunk: Vec<u8> = (sent..end).map(pattern).collect();
                        if handle.data(channel, chunk).await.is_err() {
                            return;
                        }
                        sent = end;
                    }
                    let _ = handle.exit_status_request(channel, 0).await;
                    let _ = handle.eof(channel).await;
                    if handle.close(channel).await.is_ok() {
                        state.open_channels.fetch_sub(1, Ordering::SeqCst);
                    }
                });
                return Ok(());
            }
            (Some("exit"), Some(status)) => {
                session.data(channel, b"goodbye".to_vec())?;
                session.exit_status_request(channel, status.parse().unwrap())?;
            }
            (Some("signal"), _) => {
                session.exit_signal_request(channel, Sig::TERM, false, "terminated", "en")?;
            }
            (Some("close"), None) => {}
            (Some("stderr"), _) => {
                session.extended_data(channel, 1, b"warning".to_vec())?;
                return Ok(());
            }
            _ => {
                session.data(channel, data.to_vec())?;
                return Ok(());
            }
        }
        session.eof(channel)?;
        session.close(channel)?;
        // russh drops the channel here and does not report the client's reply,
        // which the OpenSSH fixture checks instead.
        self.0.open_channels.fetch_sub(1, Ordering::SeqCst);
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Link {
    Up,
    /// Bytes stop flowing while both sockets stay open.
    Stalled,
    Cut,
}

async fn relay(
    mut from: tokio::net::tcp::OwnedReadHalf,
    mut to: tokio::net::tcp::OwnedWriteHalf,
    mut link: watch::Receiver<Link>,
) {
    let mut buffer = vec![0; 16 * 1024];
    loop {
        let state = *link.borrow_and_update();
        match state {
            Link::Cut => return,
            Link::Stalled => {
                if link.changed().await.is_err() {
                    return;
                }
            }
            Link::Up => tokio::select! {
                _ = link.changed() => {}
                read = from.read(&mut buffer) => match read {
                    Ok(0) | Err(_) => return,
                    Ok(n) => if to.write_all(&buffer[..n]).await.is_err() { return },
                },
            },
        }
    }
}

struct Server {
    port: u16,
    state: Arc<ServerState>,
    link: watch::Sender<Link>,
}

impl Server {
    async fn start() -> Self {
        Self::with(100, 2 * 1024 * 1024).await
    }

    async fn with(max_channels: usize, window_size: u32) -> Self {
        let key = PrivateKey::new(
            KeypairData::Ed25519(Ed25519Keypair::from(Ed25519PrivateKey::from_bytes(
                &[42; 32],
            ))),
            "test fixture",
        )
        .unwrap();
        let mut config = server::Config::default();
        config.keys = vec![key];
        config.window_size = window_size;
        let config = Arc::new(config);
        let state = Arc::new(ServerState {
            max_channels,
            ..Default::default()
        });
        let (link, links) = watch::channel(Link::Up);
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepted = state.clone();
        tokio::spawn(async move {
            let backend = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            let address = backend.local_addr().unwrap();
            while let Ok((client, _)) = listener.accept().await {
                let (connected, accept) =
                    tokio::join!(TcpStream::connect(address), backend.accept());
                let (to_server, stream) = (connected.unwrap(), accept.unwrap().0);
                let (client_read, client_write) = client.into_split();
                let (server_read, server_write) = to_server.into_split();
                tokio::spawn(relay(client_read, server_write, links.clone()));
                tokio::spawn(relay(server_read, client_write, links.clone()));
                accepted.connections.fetch_add(1, Ordering::SeqCst);
                let (config, state) = (config.clone(), accepted.clone());
                tokio::spawn(async move {
                    if let Ok(session) = server::run_stream(config, stream, Connection(state)).await
                    {
                        let _ = session.await;
                    }
                });
            }
        });
        Self { port, state, link }
    }

    fn set_link(&self, link: Link) {
        self.link.send_replace(link);
    }
}

fn options() -> ConnectionOptions {
    ConnectionOptions {
        host_key_prompt: Some(HostKeyPrompt(Arc::new(|_| {
            Box::pin(async { HostKeyDecision::TrustOnce })
        }))),
        known_hosts: Some(
            std::env::temp_dir().join(format!("slopssh-test-{}", uuid::Uuid::new_v4())),
        ),
        ..Default::default()
    }
}

async fn connect_with(
    manager: &mut SessionManager,
    server: &Server,
    id: &str,
    options: ConnectionOptions,
) {
    let session = SessionInfo {
        id: id.into(),
        host: "127.0.0.1".into(),
        port: server.port,
        username: "fixture".into(),
        ..Default::default()
    };
    let auth = AuthMethod::Password {
        password: "fixture".into(),
    };
    manager
        .connect_with_options(session, auth, options, &HashMap::new())
        .await
        .unwrap();
}

async fn connect(manager: &mut SessionManager, server: &Server, id: &str) {
    connect_with(manager, server, id, options()).await;
}

enum Event {
    Output(Vec<u8>),
    Exit(TerminalExit),
}

struct Shell {
    registry: ShellRegistry,
    session: String,
    channel: String,
    events: mpsc::UnboundedReceiver<Event>,
}

type Opening = tokio::task::JoinHandle<Result<(), SshError>>;

/// Starts opening a shell, returning it before the server has answered.
fn start_shell(manager: &SessionManager, session: &str, channel: &str) -> (Shell, Opening) {
    let pending = manager.prepare_shell(session, channel, 80, 24).unwrap();
    let (events, received) = mpsc::unbounded_channel();
    let exits = events.clone();
    let opening = tokio::spawn(pending.open(
        move |data| {
            let _ = events.send(Event::Output(data));
        },
        move |exit| {
            let _ = exits.send(Event::Exit(exit));
        },
    ));
    let shell = Shell {
        registry: manager.shells(),
        session: session.into(),
        channel: channel.into(),
        events: received,
    };
    (shell, opening)
}

async fn open_shell(manager: &SessionManager, session: &str, channel: &str) -> Shell {
    let (shell, opening) = start_shell(manager, session, channel);
    timeout(PATIENCE, opening).await.unwrap().unwrap().unwrap();
    shell
}

impl Shell {
    fn write(&self, data: &str) -> Result<(), SshError> {
        self.registry
            .write(&self.session, &self.channel, data.as_bytes().to_vec())
    }

    fn acknowledge(&self, bytes: usize) {
        self.registry.acknowledge(&self.channel, bytes);
    }

    fn close(&self) {
        self.registry.close(&self.session, &self.channel);
    }

    async fn event(&mut self) -> Option<Event> {
        timeout(PATIENCE, self.events.recv())
            .await
            .expect("no terminal event")
    }

    async fn read_until(&mut self, wanted: &str) -> String {
        let mut seen = Vec::new();
        while !String::from_utf8_lossy(&seen).contains(wanted) {
            match self.event().await {
                Some(Event::Output(data)) => {
                    self.acknowledge(data.len());
                    seen.extend(data);
                }
                _ => panic!("terminal ended before {wanted:?}"),
            }
        }
        String::from_utf8_lossy(&seen).into_owned()
    }

    /// Collects output up to the exit report and checks nothing follows it.
    async fn read_to_exit(&mut self) -> (Vec<u8>, TerminalExit) {
        let mut output = Vec::new();
        loop {
            match self.event().await {
                Some(Event::Output(data)) => {
                    self.acknowledge(data.len());
                    output.extend(data);
                }
                Some(Event::Exit(exit)) => {
                    assert!(self.event().await.is_none(), "events after exit");
                    return (output, exit);
                }
                None => panic!("terminal ended without an exit report"),
            }
        }
    }

    /// Reads without acknowledging until output stops arriving.
    async fn read_until_paused(&mut self) -> Vec<u8> {
        let mut output = Vec::new();
        while let Ok(event) = timeout(Duration::from_millis(700), self.events.recv()).await {
            match event {
                Some(Event::Output(data)) => output.extend(data),
                _ => panic!("terminal ended while it should be paused"),
            }
        }
        output
    }

    async fn echo_is_prompt(&mut self, marker: &str) {
        let started = Instant::now();
        self.write(marker).unwrap();
        self.read_until(marker).await;
        assert!(started.elapsed() < PROMPT, "{:?}", started.elapsed());
    }
}

async fn eventually(what: &str, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !condition() {
        assert!(Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn typing_stays_responsive_while_another_host_stalls() {
    let (fast, slow) = (Server::start().await, Server::start().await);
    let silent = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    // The app keeps the manager behind one lock, so nothing may hold it across the network.
    let manager = Arc::new(tokio::sync::Mutex::new(SessionManager::new()));
    connect(&mut *manager.lock().await, &fast, "b").await;
    let mut b = open_shell(&*manager.lock().await, "b", "b1").await;

    // Connecting: the peer accepts TCP and never speaks.
    let session = SessionInfo {
        id: "a".into(),
        host: "127.0.0.1".into(),
        port: silent.local_addr().unwrap().port(),
        username: "fixture".into(),
        ..Default::default()
    };
    let connecting = tokio::spawn(async move {
        SessionManager::establish(session, AuthMethod::None, options(), &HashMap::new()).await
    });
    let _accepted = silent.accept().await.unwrap();
    b.echo_is_prompt("while-connecting").await;
    assert!(!connecting.is_finished());
    connecting.abort();

    // Opening: the server sits on the channel request.
    connect(&mut *manager.lock().await, &slow, "a").await;
    slow.state.hold_opens.store(true, Ordering::SeqCst);
    let (a, opening) = start_shell(&*manager.lock().await, "a", "a1");
    slow.state.open_requested.notified().await;
    b.echo_is_prompt("while-opening").await;
    assert!(!opening.is_finished());
    slow.state.hold_opens.store(false, Ordering::SeqCst);
    slow.state.release_open.notify_one();
    opening.await.unwrap().unwrap();

    // Disconnecting: the link is dead but the sockets are open.
    slow.set_link(Link::Stalled);
    a.write("into the void").unwrap();
    let retired = timeout(PROMPT, manager.lock())
        .await
        .unwrap()
        .remove("a")
        .unwrap();
    let shutdown = tokio::spawn(retired.shutdown());
    b.echo_is_prompt("while-disconnecting").await;
    shutdown.await.unwrap().ok();
}

#[tokio::test]
async fn input_keeps_its_order() {
    let server = Server::start().await;
    let mut manager = SessionManager::new();
    connect(&mut manager, &server, "s").await;
    // Input typed while the channel is still opening is kept.
    let (mut shell, opening) = start_shell(&manager, "s", "1");
    let mut expected = String::new();
    for index in 0..500 {
        let chunk = format!("{index};");
        shell.write(&chunk).unwrap();
        expected.push_str(&chunk);
    }
    opening.await.unwrap().unwrap();
    assert_eq!(shell.read_until("499;").await, expected);
}

#[tokio::test]
async fn a_blocked_write_window_stops_neither_output_nor_resize_nor_close() {
    // The server grants no window, so input can never be sent.
    let server = Server::with(100, 0).await;
    let mut manager = SessionManager::new();
    connect(&mut manager, &server, "s").await;
    let mut shell = open_shell(&manager, "s", "1").await;

    shell.write("stuck").unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    manager.shell_resize("s", "1", 100, 30).unwrap();
    shell.read_until("<100x30>").await;

    let chunk = "x".repeat(64 * 1024);
    let full = (0..100).find_map(|_| shell.write(&chunk).err());
    assert!(full.unwrap().to_string().contains("queue is full"));

    shell.close();
    eventually("channel not closed", || {
        server.state.open_channels.load(Ordering::SeqCst) == 0
    })
    .await;
    assert!(shell.write("late").is_err());
    assert!(shell.event().await.is_none(), "events after close");
}

#[tokio::test]
async fn resizes_are_coalesced_to_the_latest() {
    let server = Server::start().await;
    let mut manager = SessionManager::new();
    connect(&mut manager, &server, "s").await;

    // A resize during the open sets the PTY size.
    server.state.hold_opens.store(true, Ordering::SeqCst);
    let (mut shell, opening) = start_shell(&manager, "s", "1");
    server.state.open_requested.notified().await;
    manager.shell_resize("s", "1", 90, 20).unwrap();
    server.state.hold_opens.store(false, Ordering::SeqCst);
    server.state.release_open.notify_one();
    opening.await.unwrap().unwrap();
    shell.echo_is_prompt("ready").await;
    assert_eq!(*server.state.pty_sizes.lock().unwrap(), [(90, 20)]);
    assert!(server.state.window_changes.lock().unwrap().is_empty());

    // The test runtime has one thread, so the shell cannot run between these.
    for cols in 1..=200 {
        manager.shell_resize("s", "1", cols, 40).unwrap();
    }
    shell.read_until("<200x40>").await;
    assert_eq!(*server.state.window_changes.lock().unwrap(), [(200, 40)]);
}

#[tokio::test]
async fn each_way_a_shell_ends_is_reported_once_after_its_output() {
    let server = Server::start().await;
    let mut manager = SessionManager::new();
    connect(&mut manager, &server, "s").await;

    let mut shell = open_shell(&manager, "s", "1").await;
    shell.write("stderr").unwrap();
    shell.read_until("warning").await;
    shell.write("exit 7").unwrap();
    let (output, exit) = shell.read_to_exit().await;
    assert_eq!(output, b"goodbye");
    assert_eq!(exit.reason, ExitReason::Exited);
    assert_eq!(exit.status, Some(7));
    assert!(shell.write("late").is_err());

    // The ID can be reused after the exit.
    let mut shell = open_shell(&manager, "s", "1").await;
    shell.write("signal").unwrap();
    let (_, exit) = shell.read_to_exit().await;
    assert_eq!(exit.reason, ExitReason::Signal);
    assert_eq!(exit.signal.as_deref(), Some("TERM"));
    assert_eq!(exit.message.as_deref(), Some("terminated"));

    let mut shell = open_shell(&manager, "s", "1").await;
    shell.write("close").unwrap();
    let (_, exit) = shell.read_to_exit().await;
    assert_eq!(exit, TerminalExit::new(ExitReason::Closed));
    eventually("channels leaked", || {
        server.state.open_channels.load(Ordering::SeqCst) == 0
    })
    .await;
}

#[tokio::test]
async fn a_lost_connection_is_detected_while_idle_and_spares_other_hosts() {
    let (first, second) = (Server::start().await, Server::start().await);
    let mut manager = SessionManager::new();
    connect(&mut manager, &first, "a").await;
    connect(&mut manager, &second, "b").await;
    let mut a = open_shell(&manager, "a", "a1").await;
    let mut b = open_shell(&manager, "b", "b1").await;
    let lost = manager.transport("a").unwrap().closed();

    first.set_link(Link::Cut);
    timeout(PROMPT, lost).await.unwrap();
    let (_, exit) = a.read_to_exit().await;
    assert_eq!(exit.reason, ExitReason::TransportLost);
    assert!(!manager.is_connected("a"));
    let generation = manager.generation("a");
    assert!(manager.remove_lost("a", generation + 1).is_none());
    assert!(manager.remove_lost("a", generation).is_some());
    assert!(matches!(
        manager.transport("a"),
        Err(SshError::NotConnected)
    ));
    b.echo_is_prompt("still-here").await;
}

#[tokio::test]
async fn a_silent_loss_is_detected_by_keep_alives() {
    let server = Server::start().await;
    let mut manager = SessionManager::new();
    let quick = ConnectionOptions {
        keep_alive_interval_secs: Some(1),
        keep_alive_max_count: 1,
        ..options()
    };
    connect_with(&mut manager, &server, "s", quick).await;
    let mut shell = open_shell(&manager, "s", "1").await;
    let lost = manager.transport("s").unwrap().closed();

    server.set_link(Link::Stalled);
    timeout(PATIENCE, lost).await.unwrap();
    let (_, exit) = shell.read_to_exit().await;
    assert_eq!(exit.reason, ExitReason::TransportLost);
}

#[tokio::test]
async fn a_refused_channel_is_a_distinct_error() {
    let server = Server::with(2, 2 * 1024 * 1024).await;
    let mut manager = SessionManager::new();
    connect(&mut manager, &server, "s").await;
    let first = open_shell(&manager, "s", "1").await;
    let mut second = open_shell(&manager, "s", "2").await;

    let (mut third, opening) = start_shell(&manager, "s", "3");
    assert!(matches!(
        opening.await.unwrap(),
        Err(SshError::ChannelLimit)
    ));
    assert!(third.event().await.is_none());
    assert!(third.write("never").is_err());
    let transport = manager.transport("s").unwrap();
    assert!(matches!(
        transport.open_sftp_channel().await,
        Err(SshError::ChannelLimit)
    ));
    assert!(matches!(
        RemoteExecutor::execute(transport.handle(), "true", 5).await,
        Err(SshError::ChannelLimit)
    ));
    second.echo_is_prompt("unaffected").await;

    first.close();
    eventually("slot not released", || {
        server.state.open_channels.load(Ordering::SeqCst) == 1
    })
    .await;
    open_shell(&manager, "s", "3").await;
    assert_eq!(server.state.connections.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn reconnecting_ends_only_the_previous_generation() {
    let server = Server::start().await;
    let mut manager = SessionManager::new();
    connect(&mut manager, &server, "s").await;
    let old = manager.transport("s").unwrap();
    let mut old_shell = open_shell(&manager, "s", "1").await;

    connect(&mut manager, &server, "s").await;
    let new = manager.transport("s").unwrap();
    assert_eq!((old.generation(), new.generation()), (1, 2));
    let (_, exit) = old_shell.read_to_exit().await;
    assert_eq!(exit.reason, ExitReason::Closed);
    timeout(PROMPT, old.closed()).await.unwrap();
    assert!(manager.remove_lost("s", old.generation()).is_none());

    let mut new_shell = open_shell(&manager, "s", "1").await;
    new_shell.echo_is_prompt("second-generation").await;
    assert_eq!(server.state.connections.load(Ordering::SeqCst), 2);

    // A generation is never reused, even after disconnecting.
    manager.disconnect("s").await.unwrap();
    connect(&mut manager, &server, "s").await;
    assert_eq!(manager.generation("s"), 3);
}

#[tokio::test]
async fn closing_or_disconnecting_during_an_open_leaves_no_channel() {
    let server = Server::start().await;
    let mut manager = SessionManager::new();
    connect(&mut manager, &server, "s").await;

    for disconnect in [false, true] {
        server.state.hold_opens.store(true, Ordering::SeqCst);
        let (mut shell, opening) = start_shell(&manager, "s", "1");
        server.state.open_requested.notified().await;
        let retired = if disconnect {
            manager.remove("s")
        } else {
            manager.close_shell("s", "1");
            None
        };
        server.state.hold_opens.store(false, Ordering::SeqCst);
        server.state.release_open.notify_one();
        let result = timeout(PROMPT, opening).await.unwrap().unwrap();
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("closed while opening")
        );
        assert!(
            shell.event().await.is_none(),
            "events for an unopened shell"
        );
        eventually("channel leaked", || {
            server.state.open_channels.load(Ordering::SeqCst) == 0
        })
        .await;
        if let Some(retired) = retired {
            retired.shutdown().await.unwrap();
        }
    }
}

#[tokio::test]
async fn paused_output_resumes_byte_exact_and_leaves_siblings_responsive() {
    // More than the backlog and the SSH window hold, so the server has to wait.
    const BYTES: usize = 16 * 1024 * 1024;
    let server = Server::start().await;
    let mut manager = SessionManager::new();
    connect(&mut manager, &server, "s").await;
    let mut flood = open_shell(&manager, "s", "flood").await;
    let mut other = open_shell(&manager, "s", "other").await;

    flood.write(&format!("flood {BYTES}")).unwrap();
    let mut output = flood.read_until_paused().await;
    assert!(output.len() > PAUSE_ABOVE, "{}", output.len());
    assert!(output.len() <= PAUSE_ABOVE + 64 * 1024, "{}", output.len());
    other.echo_is_prompt("sibling").await;

    flood.acknowledge(output.len());
    let (rest, exit) = flood.read_to_exit().await;
    assert_eq!(exit.status, Some(0));
    output.extend(rest);
    assert_eq!(output.len(), BYTES);
    assert!(output.iter().enumerate().all(|(i, &b)| b == pattern(i)));
}

#[tokio::test]
async fn closing_a_paused_terminal_is_prompt_and_frees_the_connection() {
    let server = Server::start().await;
    let mut manager = SessionManager::new();
    connect(&mut manager, &server, "s").await;
    let mut flood = open_shell(&manager, "s", "flood").await;
    let mut other = open_shell(&manager, "s", "other").await;

    // Far more than the backlog, so the connection itself is waiting.
    flood.write("flood 67108864").unwrap();
    flood.read_until_paused().await;
    flood.write("accepted while paused").unwrap();
    manager.shell_resize("s", "flood", 50, 10).unwrap();

    flood.close();
    other.echo_is_prompt("released").await;
    assert!(flood.event().await.is_none(), "events after close");
    eventually("paused channel not closed", || {
        server.state.open_channels.load(Ordering::SeqCst) == 1
    })
    .await;
}

#[tokio::test]
async fn stopping_a_remote_forward_cancels_the_requested_port() {
    let server = Server::start().await;
    let mut manager = SessionManager::new();
    connect(&mut manager, &server, "s").await;
    let transport = manager.transport("s").unwrap();
    let rule = PortForwardRule::new_remote("127.0.0.1", 40123, "127.0.0.1", 80);

    for refuse in [false, true] {
        server.state.refuse_cancel.store(refuse, Ordering::SeqCst);
        let forward = ForwardEntry::remote(
            transport.handle().clone(),
            &rule,
            transport.remote_forwards().clone(),
        )
        .await
        .unwrap();
        assert_eq!(forward.cancel().await.is_err(), refuse);
        assert!(transport.remote_forwards().lock().await.is_empty());
    }
    assert_eq!(
        *server.state.cancelled_forwards.lock().unwrap(),
        [40123, 40123]
    );
}

#[tokio::test]
async fn a_local_forward_reports_a_taken_port_and_frees_its_own() {
    let server = Server::start().await;
    let mut manager = SessionManager::new();
    connect(&mut manager, &server, "s").await;
    let handle = manager.get_handle("s").unwrap();

    let taken = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = taken.local_addr().unwrap().port();
    let rule = PortForwardRule::new_local("127.0.0.1", port, "127.0.0.1", 80);
    assert!(ForwardEntry::local(handle.clone(), &rule).await.is_err());

    drop(taken);
    let forward = ForwardEntry::local(handle, &rule).await.unwrap();
    assert!(TcpListener::bind(("127.0.0.1", port)).await.is_err());
    drop(forward);
    let deadline = Instant::now() + PROMPT;
    while TcpListener::bind(("127.0.0.1", port)).await.is_err() {
        assert!(Instant::now() < deadline, "listener not released");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
