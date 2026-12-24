//! Authentication, routes and port forwarding against in-process SSH servers.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::keys::PrivateKey;
use russh::keys::ssh_key::private::{Ed25519Keypair, Ed25519PrivateKey, KeypairData};
use russh::server::{self, Auth, ChannelOpenHandle, Msg, Response, Session, VerifiedPublicKey};
use russh::{Channel, ChannelOpenFailure, MethodKind, MethodSet};
use slopssh_core::session::{AuthType, info::SessionInfo};
use slopssh_core::ssh::auth::{AuthChallenge, AuthMethod, AuthPrompt, ChallengeKind};
use slopssh_core::ssh::connection::{
    ConnectionOptions, HostKeyDecision, HostKeyPrompt, HostKeyQuestion, HostResolver, SshError,
};
use slopssh_core::ssh::jump_host::JumpHost;
use slopssh_core::ssh::port_forward::{ForwardEntry, PortForwardRule};
use slopssh_core::ssh::session_manager::SessionManager;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout};

/// Generous bound for something that must happen right away.
const PROMPT: Duration = Duration::from_secs(3);

/// One keyboard-interactive round and the answers the server expects.
#[derive(Clone)]
struct Round {
    name: &'static str,
    instructions: &'static str,
    prompts: &'static [(&'static str, bool)],
    answers: &'static [&'static str],
}

#[derive(Clone, Default)]
struct Script {
    /// The accepted password, if the server takes passwords at all.
    password: Option<&'static str>,
    /// The accepted public key.
    key: Option<russh::keys::PublicKey>,
    rounds: Vec<Round>,
    /// The right password is only the first factor; the rounds follow.
    password_is_partial: bool,
    host_key_seed: u8,
}

#[derive(Default)]
struct Counters {
    passwords: AtomicUsize,
    keys: AtomicUsize,
    challenges_started: AtomicUsize,
    /// Connections that have not ended yet.
    live: AtomicUsize,
}

struct Connection {
    script: Arc<Script>,
    counters: Arc<Counters>,
    round: usize,
    listeners: HashMap<u32, JoinHandle<()>>,
    /// Every relayed connection, so that dropping the server ends them.
    relays: Vec<JoinHandle<()>>,
}

impl Drop for Connection {
    fn drop(&mut self) {
        for task in self.listeners.values().chain(&self.relays) {
            task.abort();
        }
    }
}

fn methods(script: &Script) -> MethodSet {
    let mut set = MethodSet::empty();
    if script.password.is_some() {
        set.push(MethodKind::Password);
    }
    if script.key.is_some() {
        set.push(MethodKind::PublicKey);
    }
    if !script.rounds.is_empty() {
        set.push(MethodKind::KeyboardInteractive);
    }
    set
}

fn reject(script: &Script) -> Auth {
    Auth::Reject {
        proceed_with_methods: Some(methods(script)),
        partial_success: false,
    }
}

impl server::Handler for Connection {
    type Error = russh::Error;

    async fn auth_password(&mut self, _: &str, password: &str) -> Result<Auth, Self::Error> {
        self.counters.passwords.fetch_add(1, Ordering::SeqCst);
        if self.script.password == Some(password) && self.script.password_is_partial {
            let mut next = MethodSet::empty();
            next.push(MethodKind::KeyboardInteractive);
            return Ok(Auth::Reject {
                proceed_with_methods: Some(next),
                partial_success: true,
            });
        }
        Ok(if self.script.password == Some(password) {
            Auth::Accept
        } else {
            reject(&self.script)
        })
    }

    async fn auth_publickey(
        &mut self,
        _: &str,
        offered: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        let key = offered.public_key;
        self.counters.keys.fetch_add(1, Ordering::SeqCst);
        if self.script.key.as_ref().map(|k| k.key_data()) != Some(key.key_data()) {
            return Ok(reject(&self.script));
        }
        Ok(Auth::Accept)
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        _: &str,
        _: &str,
        response: Option<Response<'a>>,
    ) -> Result<Auth, Self::Error> {
        match response {
            None => {
                self.round = 0;
                self.counters
                    .challenges_started
                    .fetch_add(1, Ordering::SeqCst);
            }
            Some(answers) => {
                let answers: Vec<String> = answers
                    .map(|a| String::from_utf8_lossy(&a).into_owned())
                    .collect();
                if answers != self.script.rounds[self.round].answers {
                    return Ok(reject(&self.script));
                }
                self.round += 1;
            }
        }
        let Some(round) = self.script.rounds.get(self.round) else {
            return Ok(Auth::Accept);
        };
        Ok(Auth::Partial {
            name: round.name.into(),
            instructions: round.instructions.into(),
            prompts: round
                .prompts
                .iter()
                .map(|(text, echo)| ((*text).into(), *echo))
                .collect::<Vec<_>>()
                .into(),
        })
    }

    async fn channel_open_session(
        &mut self,
        _: Channel<Msg>,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        _: &str,
        _: u32,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        let Ok(mut target) = TcpStream::connect((host, port as u16)).await else {
            reply.reject(ChannelOpenFailure::ConnectFailed).await;
            return Ok(());
        };
        reply.accept().await;
        self.relays.push(tokio::spawn(async move {
            let _ = tokio::io::copy_bidirectional(&mut channel.into_stream(), &mut target).await;
        }));
        Ok(())
    }

    async fn tcpip_forward(
        &mut self,
        address: &str,
        port: &mut u32,
        session: &mut Session,
    ) -> Result<bool, Self::Error> {
        let Ok(listener) = TcpListener::bind(("127.0.0.1", *port as u16)).await else {
            return Ok(false);
        };
        *port = listener.local_addr().unwrap().port().into();
        let (handle, address, port) = (session.handle(), address.to_owned(), *port);
        let accepting = tokio::spawn(async move {
            while let Ok((mut socket, peer)) = listener.accept().await {
                let (handle, address) = (handle.clone(), address.clone());
                tokio::spawn(async move {
                    let Ok(channel) = handle
                        .channel_open_forwarded_tcpip(
                            address,
                            port,
                            peer.ip().to_string(),
                            peer.port().into(),
                        )
                        .await
                    else {
                        return;
                    };
                    let _ = tokio::io::copy_bidirectional(&mut socket, &mut channel.into_stream())
                        .await;
                });
            }
        });
        self.listeners.insert(port, accepting);
        Ok(true)
    }

    async fn cancel_tcpip_forward(
        &mut self,
        _: &str,
        port: u32,
        _: &mut Session,
    ) -> Result<bool, Self::Error> {
        let Some(listener) = self.listeners.remove(&port) else {
            return Ok(false);
        };
        listener.abort();
        let _ = listener.await;
        Ok(true)
    }
}

fn host_key(seed: u8) -> PrivateKey {
    PrivateKey::new(
        KeypairData::Ed25519(Ed25519Keypair::from(Ed25519PrivateKey::from_bytes(
            &[seed; 32],
        ))),
        "test",
    )
    .unwrap()
}

struct Server {
    port: u16,
    counters: Arc<Counters>,
    accept: JoinHandle<()>,
    /// Second handles on the accepted sockets.
    sockets: Arc<Mutex<Vec<std::net::TcpStream>>>,
}

impl Server {
    async fn start(script: Script) -> Self {
        Self::on(0, script).await
    }

    async fn on(port: u16, script: Script) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", port)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut config = server::Config::default();
        config.keys = vec![host_key(script.host_key_seed + 1)];
        config.methods = methods(&script);
        config.auth_rejection_time = Duration::ZERO;
        config.auth_rejection_time_initial = Some(Duration::ZERO);
        let config = Arc::new(config);
        let script = Arc::new(script);
        let counters = Arc::<Counters>::default();
        let sockets = Arc::<Mutex<Vec<std::net::TcpStream>>>::default();
        let (shared, counted, running) = (script.clone(), counters.clone(), sockets.clone());
        let accept = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let config = config.clone();
                let handler = Connection {
                    script: shared.clone(),
                    counters: counted.clone(),
                    round: 0,
                    listeners: HashMap::new(),
                    relays: Vec::new(),
                };
                let counters = counted.clone();
                counters.live.fetch_add(1, Ordering::SeqCst);
                let socket = socket.into_std().unwrap();
                running.lock().unwrap().push(socket.try_clone().unwrap());
                let socket = TcpStream::from_std(socket).unwrap();
                tokio::spawn(async move {
                    if let Ok(session) = server::run_stream(config, socket, handler).await {
                        let _ = session.await;
                    }
                    counters.live.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        Self {
            port,
            counters,
            accept,
            sockets,
        }
    }

    fn password() -> Script {
        Script {
            password: Some("secret"),
            ..Default::default()
        }
    }

    /// Cuts every connection, as a crashed host would.
    fn kill(&self) {
        self.accept.abort();
        for socket in self.sockets.lock().unwrap().iter() {
            let _ = socket.shutdown(std::net::Shutdown::Both);
        }
    }

    async fn all_closed(&self) {
        timeout(PROMPT, async {
            while self.counters.live.load(Ordering::SeqCst) != 0 {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("a connection was left open");
    }
}

/// Records every question and answers challenges from a queue. An exhausted
/// queue cancels, like the user closing the dialog.
#[derive(Clone, Default)]
struct User {
    host_keys: Arc<Mutex<Vec<HostKeyQuestion>>>,
    challenges: Arc<Mutex<Vec<AuthChallenge>>>,
    answers: Arc<Mutex<std::collections::VecDeque<Vec<&'static str>>>>,
}

impl User {
    fn answering(answers: &[&[&'static str]]) -> Self {
        let user = Self::default();
        user.answers
            .lock()
            .unwrap()
            .extend(answers.iter().map(|a| a.to_vec()));
        user
    }

    fn options(&self) -> ConnectionOptions {
        let host_keys = self.host_keys.clone();
        let challenges = self.challenges.clone();
        let answers = self.answers.clone();
        ConnectionOptions {
            host_key_prompt: Some(HostKeyPrompt(Arc::new(move |question| {
                host_keys.lock().unwrap().push(question);
                Box::pin(async { HostKeyDecision::TrustOnce })
            }))),
            auth_prompt: Some(AuthPrompt(Arc::new(move |challenge| {
                challenges.lock().unwrap().push(challenge);
                let answer = answers.lock().unwrap().pop_front();
                Box::pin(async move { answer.map(|a| a.iter().map(|&s| s.to_owned()).collect()) })
            }))),
            known_hosts: Some(
                std::env::temp_dir().join(format!("slopssh-routes-{}", uuid::Uuid::new_v4())),
            ),
            connection_timeout_secs: 5,
            ..Default::default()
        }
    }

    fn asked(&self) -> Vec<AuthChallenge> {
        self.challenges.lock().unwrap().clone()
    }
}

fn session(port: u16) -> SessionInfo {
    SessionInfo {
        id: "s".into(),
        host: "127.0.0.1".into(),
        port,
        username: "fixture".into(),
        ..Default::default()
    }
}

fn jump(port: u16) -> String {
    serde_json::to_string(&JumpHost {
        host: "127.0.0.1".into(),
        port,
        username: "bastion".into(),
        auth_type: AuthType::Password,
        password_key: None,
        private_key_path: None,
    })
    .unwrap()
}

async fn connect(
    manager: &mut SessionManager,
    session: SessionInfo,
    auth: AuthMethod,
    options: ConnectionOptions,
) -> Result<(), SshError> {
    timeout(
        Duration::from_secs(20),
        manager.connect_with_options(session, auth, options, &HashMap::new()),
    )
    .await
    .expect("connecting hung")
    .map(drop)
}

fn password(value: &str) -> AuthMethod {
    AuthMethod::Password {
        password: value.into(),
    }
}

const OTP: &[Round] = &[
    Round {
        name: "Login\u{1b}[31m",
        instructions: "Two steps\u{202e}\r\nfollow",
        prompts: &[("Username: ", true), ("Password: ", false)],
        answers: &["fixture", "secret"],
    },
    Round {
        name: "",
        instructions: "",
        prompts: &[("Code: ", false)],
        answers: &["123456"],
    },
];

fn challenge_server() -> Script {
    Script {
        rounds: OTP.to_vec(),
        ..Default::default()
    }
}

#[tokio::test]
async fn keyboard_interactive_runs_every_round_with_echo_flags_and_plain_text() {
    let server = Server::start(challenge_server()).await;
    let user = User::answering(&[&["fixture", "secret"], &["123456"]]);
    let mut manager = SessionManager::new();
    connect(
        &mut manager,
        session(server.port),
        AuthMethod::KeyboardInteractive,
        user.options(),
    )
    .await
    .unwrap();

    let asked = user.asked();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0].kind, ChallengeKind::KeyboardInteractive);
    assert_eq!(
        (asked[0].host.as_str(), asked[0].port, asked[0].hop),
        ("127.0.0.1", server.port, None)
    );
    assert_eq!(asked[0].name, "Login[31m");
    assert_eq!(asked[0].instructions, "Two steps\nfollow");
    let echo: Vec<_> = asked[0].prompts.iter().map(|p| p.echo).collect();
    assert_eq!(echo, [true, false]);
    assert!(!asked[1].retry);
}

#[tokio::test]
async fn wrong_challenge_answers_are_asked_again_and_give_up_after_three_tries() {
    let server = Server::start(challenge_server()).await;
    let user = User::answering(&[&["no", "no"], &["no", "no"], &["no", "no"], &["no", "no"]]);
    let mut manager = SessionManager::new();
    let error = connect(
        &mut manager,
        session(server.port),
        AuthMethod::KeyboardInteractive,
        user.options(),
    )
    .await
    .unwrap_err();
    assert!(matches!(error, SshError::AuthFailed(_)), "{error}");
    let retries: Vec<_> = user.asked().iter().map(|c| c.retry).collect();
    assert_eq!(retries, [false, true, true]);
    assert_eq!(server.counters.challenges_started.load(Ordering::SeqCst), 3);
    assert_eq!(user.host_keys.lock().unwrap().len(), 1);
    server.all_closed().await;
}

#[tokio::test]
async fn cancelling_a_challenge_ends_the_attempt() {
    let server = Server::start(challenge_server()).await;
    let user = User::answering(&[&["fixture", "secret"]]);
    let mut manager = SessionManager::new();
    let error = connect(
        &mut manager,
        session(server.port),
        AuthMethod::KeyboardInteractive,
        user.options(),
    )
    .await
    .unwrap_err();
    assert!(matches!(error, SshError::AuthCancelled(_)), "{error}");
    assert!(!manager.is_connected("s"));
    server.all_closed().await;
}

#[tokio::test]
async fn endless_challenge_rounds_are_cut_off() {
    const ROUND: Round = Round {
        name: "",
        instructions: "",
        prompts: &[("Again: ", true)],
        answers: &["y"],
    };
    let server = Server::start(Script {
        rounds: vec![ROUND; 50],
        ..Default::default()
    })
    .await;
    let user = User::answering(&[&["y"] as &[_]; 50]);
    let mut manager = SessionManager::new();
    let error = connect(
        &mut manager,
        session(server.port),
        AuthMethod::KeyboardInteractive,
        user.options(),
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("too many"), "{error}");
    assert_eq!(user.asked().len(), 10);
}

#[tokio::test]
async fn a_wrong_password_is_asked_again_without_a_new_trust_question() {
    let server = Server::start(Server::password()).await;
    let user = User::answering(&[&["secret"]]);
    let mut manager = SessionManager::new();
    connect(
        &mut manager,
        session(server.port),
        password("stale"),
        user.options(),
    )
    .await
    .unwrap();
    assert_eq!(server.counters.passwords.load(Ordering::SeqCst), 2);
    assert_eq!(user.host_keys.lock().unwrap().len(), 1);
    let asked = user.asked();
    assert_eq!(asked[0].kind, ChallengeKind::Password);
    assert!(asked[0].retry);
}

#[tokio::test]
async fn password_tries_are_bounded_and_nothing_is_resent_by_itself() {
    let server = Server::start(Server::password()).await;
    let user = User::answering(&[&["a"], &["b"], &["c"], &["d"]]);
    let mut manager = SessionManager::new();
    let error = connect(
        &mut manager,
        session(server.port),
        AuthMethod::AskPassword,
        user.options(),
    )
    .await
    .unwrap_err();
    assert!(matches!(error, SshError::AuthFailed(_)), "{error}");
    assert_eq!(server.counters.passwords.load(Ordering::SeqCst), 3);

    // Without anybody to ask, a stored password is sent exactly once.
    let mut options = user.options();
    options.auth_prompt = None;
    let error = connect(&mut manager, session(server.port), password("a"), options)
        .await
        .unwrap_err();
    assert!(matches!(error, SshError::AuthFailed(_)), "{error}");
    assert_eq!(server.counters.passwords.load(Ordering::SeqCst), 4);
}

#[tokio::test]
async fn a_password_accepted_in_part_continues_with_the_challenge() {
    let server = Server::start(Script {
        password: Some("secret"),
        password_is_partial: true,
        ..challenge_server()
    })
    .await;
    let user = User::answering(&[&["fixture", "secret"], &["123456"]]);
    let mut manager = SessionManager::new();
    connect(
        &mut manager,
        session(server.port),
        password("secret"),
        user.options(),
    )
    .await
    .unwrap();
    assert_eq!(server.counters.passwords.load(Ordering::SeqCst), 1);
    let asked = user.asked();
    assert_eq!(asked.len(), 2);
    assert!(
        asked
            .iter()
            .all(|c| c.kind == ChallengeKind::KeyboardInteractive && !c.retry)
    );
}

#[tokio::test]
async fn a_server_without_password_auth_gets_the_challenge_shown_to_the_user() {
    let server = Server::start(challenge_server()).await;
    let user = User::answering(&[&["fixture", "secret"], &["123456"]]);
    let mut manager = SessionManager::new();
    connect(
        &mut manager,
        session(server.port),
        password("stored"),
        user.options(),
    )
    .await
    .unwrap();
    assert!(
        user.asked()
            .iter()
            .all(|c| c.kind == ChallengeKind::KeyboardInteractive)
    );
}

struct Keys {
    directory: std::path::PathBuf,
}

impl Keys {
    fn new() -> Self {
        let directory = std::env::temp_dir().join(format!("slopssh-keys-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&directory).unwrap();
        Self { directory }
    }

    /// Writes a key made by ssh-keygen and returns it with its public half.
    fn generate(
        &self,
        name: &str,
        passphrase: &str,
    ) -> (std::path::PathBuf, russh::keys::PublicKey) {
        let path = self.directory.join(name);
        let status = std::process::Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", passphrase, "-f"])
            .arg(&path)
            .status()
            .expect("ssh-keygen is needed for this test");
        assert!(status.success());
        let public = russh::keys::load_public_key(path.with_extension("pub")).unwrap();
        (path, public)
    }
}

impl Drop for Keys {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

fn key_auth(path: &std::path::Path, passphrase: Option<&str>) -> AuthMethod {
    AuthMethod::PublicKey {
        key_path: path.to_path_buf(),
        passphrase: passphrase.map(str::to_owned),
    }
}

#[tokio::test]
async fn an_encrypted_key_asks_for_its_passphrase_and_tells_it_apart_from_a_rejected_key() {
    let keys = Keys::new();
    let (encrypted, public) = keys.generate("encrypted", "open sesame");
    let (other, _) = keys.generate("other", "");
    let server = Server::start(Script {
        key: Some(public),
        ..Default::default()
    })
    .await;
    let mut manager = SessionManager::new();

    let user = User::answering(&[&["wrong"], &["open sesame"]]);
    connect(
        &mut manager,
        session(server.port),
        key_auth(&encrypted, None),
        user.options(),
    )
    .await
    .unwrap();
    let asked = user.asked();
    assert_eq!(asked[0].kind, ChallengeKind::Passphrase);
    assert_eq!(asked[0].key_path.as_deref(), encrypted.to_str());
    assert_eq!(
        asked.iter().map(|c| c.retry).collect::<Vec<_>>(),
        [false, true]
    );
    // Nothing reaches the server until the key is decrypted.
    assert_eq!(server.counters.keys.load(Ordering::SeqCst), 1);

    let user = User::answering(&[&["1"], &["2"], &["3"], &["open sesame"]]);
    let error = connect(
        &mut manager,
        session(server.port),
        key_auth(&encrypted, Some("stale")),
        user.options(),
    )
    .await
    .unwrap_err();
    assert!(matches!(error, SshError::WrongPassphrase(_)), "{error}");
    assert_eq!(user.asked().len(), 2);

    let error = connect(
        &mut manager,
        session(server.port),
        key_auth(&encrypted, None),
        User::default().options(),
    )
    .await
    .unwrap_err();
    assert!(matches!(error, SshError::AuthCancelled(_)), "{error}");

    let error = connect(
        &mut manager,
        session(server.port),
        key_auth(&other, None),
        User::default().options(),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(&error, SshError::AuthFailed(message) if message.contains("rejected the key")),
        "{error}"
    );
}

/// Echoes one connection at a time: reads until the client stops sending, then
/// replies with everything in upper case and closes.
async fn shouting_target() -> SocketAddr {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut request = Vec::new();
                if socket.read_to_end(&mut request).await.is_ok() {
                    request.make_ascii_uppercase();
                    let _ = socket.write_all(&request).await;
                }
            });
        }
    });
    address
}

/// Sends, half-closes and expects the whole reply.
async fn round_trip(port: u16) {
    let request: Vec<u8> = (0..3 * 1024 * 1024_u32)
        .map(|i| b'a' + (i % 26) as u8)
        .collect();
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut reply = Vec::new();
    timeout(Duration::from_secs(20), async {
        socket.write_all(&request).await.unwrap();
        socket.shutdown().await.unwrap();
        socket.read_to_end(&mut reply).await.unwrap();
    })
    .await
    .expect("the reply never ended");
    assert_eq!(reply.len(), request.len(), "data was lost on half-close");
    assert!(reply == request.to_ascii_uppercase());
}

/// A service that keeps its connections open until the peer goes away.
async fn holding_target() -> SocketAddr {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut byte = [0];
                while socket.read(&mut byte).await.is_ok_and(|n| n > 0) {
                    let _ = socket.write_all(&byte).await;
                }
            });
        }
    });
    address
}

async fn assert_ends(socket: &mut TcpStream) {
    let mut rest = Vec::new();
    let _ = timeout(PROMPT, socket.read_to_end(&mut rest))
        .await
        .expect("an accepted connection survived stopping the forward");
}

async fn open_through(port: u16) -> TcpStream {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    socket.write_all(b"x").await.unwrap();
    assert_eq!(
        timeout(PROMPT, socket.read_u8()).await.unwrap().unwrap(),
        b'x'
    );
    socket
}

async fn connected(server: &Server, jumps: Vec<String>) -> SessionManager {
    let user = User::answering(&[&["secret"] as &[_]; 8]);
    let mut manager = SessionManager::new();
    let mut info = session(server.port);
    info.jump_hosts = jumps;
    connect(&mut manager, info, password("secret"), user.options())
        .await
        .unwrap();
    manager
}

#[tokio::test]
async fn local_forwards_keep_half_closed_data_and_clean_up_completely() {
    let server = Server::start(Server::password()).await;
    let manager = connected(&server, Vec::new()).await;
    let handle = manager.transport("s").unwrap().handle().clone();

    let shout = shouting_target().await;
    let rule = PortForwardRule::new_local("127.0.0.1", 0, "127.0.0.1", shout.port());
    let forward = ForwardEntry::local(handle.clone(), &rule).await.unwrap();
    let port = forward.rule().bind_port;
    assert_ne!(port, 0);
    round_trip(port).await;

    let taken = PortForwardRule::new_local("127.0.0.1", port, "127.0.0.1", 1);
    let error = ForwardEntry::local(handle.clone(), &taken)
        .await
        .err()
        .expect("the port is taken");
    assert!(error.to_string().contains("Cannot listen"), "{error}");
    forward.cancel().await.unwrap();

    let hold = holding_target().await;
    let rule = PortForwardRule::new_local("127.0.0.1", port, "127.0.0.1", hold.port());
    let forward = ForwardEntry::local(handle, &rule).await.unwrap();
    let mut open = open_through(port).await;
    forward.cancel().await.unwrap();
    assert_ends(&mut open).await;
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
}

#[tokio::test]
async fn remote_forwards_reach_their_target_directly_and_through_two_jumps() {
    let target = Server::start(Server::password()).await;
    let first = Server::start(Server::password()).await;
    let second = Server::start(Server::password()).await;
    let shout = shouting_target().await;
    let hold = holding_target().await;

    for jumps in [
        Vec::new(),
        vec![jump(first.port)],
        vec![jump(first.port), jump(second.port)],
    ] {
        let mut manager = connected(&target, jumps.clone()).await;
        let transport = manager.transport("s").unwrap();
        let rule = PortForwardRule::new_remote("127.0.0.1", 0, "127.0.0.1", shout.port());
        let forward = ForwardEntry::remote(
            transport.handle().clone(),
            &rule,
            transport.remote_forwards().clone(),
        )
        .await
        .unwrap();
        assert_ne!(forward.rule().bind_port, 0);
        round_trip(forward.rule().bind_port).await;
        forward.cancel().await.unwrap();

        let rule = PortForwardRule::new_remote("127.0.0.1", 0, "127.0.0.1", hold.port());
        let forward = ForwardEntry::remote(
            transport.handle().clone(),
            &rule,
            transport.remote_forwards().clone(),
        )
        .await
        .unwrap();
        let port = forward.rule().bind_port;
        let mut open = open_through(port).await;
        forward.cancel().await.unwrap();
        assert_ends(&mut open).await;
        assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());

        let busy = PortForwardRule::new_remote("127.0.0.1", hold.port(), "127.0.0.1", 1);
        let error = ForwardEntry::remote(
            transport.handle().clone(),
            &busy,
            transport.remote_forwards().clone(),
        )
        .await
        .err()
        .expect("the server port is taken");
        assert!(error.to_string().contains("refused to listen"), "{error}");
        assert!(transport.remote_forwards().lock().await.is_empty());

        manager.disconnect("s").await.unwrap();
        target.all_closed().await;
        first.all_closed().await;
        second.all_closed().await;
    }
}

#[tokio::test]
async fn jump_hosts_ask_on_their_own_hop_and_a_lost_one_ends_the_session() {
    let target = Server::start(Server::password()).await;
    let bastion = Server::start(challenge_server()).await;
    let user = User::answering(&[&["fixture", "secret"], &["123456"], &["secret"]]);
    let mut info = session(target.port);
    info.jump_hosts = vec![jump(bastion.port)];
    let mut manager = SessionManager::new();
    connect(&mut manager, info, AuthMethod::AskPassword, user.options())
        .await
        .unwrap();

    let asked: Vec<_> = user.asked().iter().map(|c| (c.hop, c.port)).collect();
    assert_eq!(
        asked,
        [
            (Some(1), bastion.port),
            (Some(1), bastion.port),
            (None, target.port)
        ]
    );
    let hops: Vec<_> = user
        .host_keys
        .lock()
        .unwrap()
        .iter()
        .map(|q| q.hop)
        .collect();
    assert_eq!(hops, [Some(1), None]);

    let lost = manager.transport("s").unwrap().closed();
    bastion.kill();
    timeout(PROMPT, lost)
        .await
        .expect("the loss went unnoticed");
    assert!(!manager.is_connected("s"));
    target.all_closed().await;
}

#[tokio::test]
async fn a_changed_identity_needs_a_fresh_decision_on_reconnect() {
    let server = Server::start(Server::password()).await;
    let port = server.port;
    let user = User::default();
    let options = user.options();
    let mut manager = SessionManager::new();
    connect(
        &mut manager,
        session(port),
        password("secret"),
        options.clone(),
    )
    .await
    .unwrap();
    manager.disconnect("s").await.unwrap();
    server.all_closed().await;
    server.kill();
    sleep(Duration::from_millis(50)).await;

    let _replaced = Server::on(
        port,
        Script {
            host_key_seed: 9,
            ..Server::password()
        },
    )
    .await;
    connect(&mut manager, session(port), password("secret"), options)
        .await
        .unwrap();
    let questions = user.host_keys.lock().unwrap();
    assert_eq!(questions.len(), 2);
    assert_ne!(questions[0].fingerprint, questions[1].fingerprint);
}

/// Accepts, sends the SSH banner and then stays silent. Reports when the client
/// closes its end.
async fn silent_server() -> (u16, tokio::sync::oneshot::Receiver<()>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (closed, watch_closed) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        socket.write_all(b"SSH-2.0-silent\r\n").await.unwrap();
        let mut sink = [0; 4096];
        while socket.read(&mut sink).await.is_ok_and(|n| n > 0) {}
        let _ = closed.send(());
    });
    (port, watch_closed)
}

#[tokio::test]
async fn a_stalled_handshake_times_out_or_cancels_and_leaves_no_socket() {
    for cancel in [true, false] {
        let (port, closed) = silent_server().await;
        let mut options = User::default().options();
        options.connection_timeout_secs = if cancel { 30 } else { 1 };
        let none = HashMap::new();
        let attempt = SessionManager::establish(session(port), password("secret"), options, &none);
        let started = Instant::now();
        if cancel {
            assert!(
                timeout(Duration::from_millis(300), attempt).await.is_err(),
                "the server never answers"
            );
        } else {
            let error = attempt.await.err().unwrap();
            assert!(matches!(error, SshError::TimedOut(_)), "{error}");
        }
        assert!(started.elapsed() < PROMPT);
        timeout(PROMPT, closed)
            .await
            .expect("the socket was left open")
            .unwrap();
    }
}

#[tokio::test]
async fn time_spent_answering_does_not_count_against_the_network_timeout() {
    let server = Server::start(Server::password()).await;
    let mut options = User::default().options();
    options.connection_timeout_secs = 1;
    options.host_key_prompt = Some(HostKeyPrompt(Arc::new(|_| {
        Box::pin(async {
            sleep(Duration::from_millis(1500)).await;
            HostKeyDecision::TrustOnce
        })
    })));
    options.auth_prompt = Some(AuthPrompt(Arc::new(|_| {
        Box::pin(async {
            sleep(Duration::from_millis(1500)).await;
            Some(vec!["secret".into()])
        })
    })));
    let mut manager = SessionManager::new();
    connect(
        &mut manager,
        session(server.port),
        AuthMethod::AskPassword,
        options,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn slow_name_resolution_times_out_and_can_be_cancelled() {
    let mut options = User::default().options();
    options.connection_timeout_secs = 1;
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    options.resolver = Some(HostResolver(Arc::new(move |_, _| {
        count.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::pending())
    })));
    let none = HashMap::new();
    let attempt =
        || SessionManager::establish(session(22), password("secret"), options.clone(), &none);
    assert!(
        timeout(Duration::from_millis(200), attempt())
            .await
            .is_err()
    );
    let error = attempt().await.err().unwrap();
    assert!(error.to_string().contains("resolving"), "{error}");
    // Each try is one lookup: nothing retries behind the user's back.
    assert_eq!(asked.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn keepalive_notices_a_peer_that_went_silent() {
    let server = Server::start(Server::password()).await;
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (silence, silenced) = tokio::sync::watch::channel(false);
    let target = server.port;
    // Relays until told to drop everything, without closing either socket.
    let relay = tokio::spawn(async move {
        let (mut client, _) = listener.accept().await.unwrap();
        let mut upstream = TcpStream::connect(("127.0.0.1", target)).await.unwrap();
        let mut silenced = silenced;
        tokio::select! {
            _ = tokio::io::copy_bidirectional(&mut client, &mut upstream) => {}
            _ = silenced.changed() => std::future::pending().await,
        }
    });

    let user = User::answering(&[]);
    let mut options = user.options();
    options.keep_alive_interval_secs = Some(1);
    options.keep_alive_max_count = 2;
    let mut manager = SessionManager::new();
    manager
        .connect_with_options(session(port), password("secret"), options, &HashMap::new())
        .await
        .unwrap();
    let closed = manager.transport("s").unwrap().closed();
    tokio::pin!(closed);
    assert!(
        timeout(Duration::from_secs(2), &mut closed).await.is_err(),
        "an answering server was dropped"
    );
    silence.send(true).unwrap();
    timeout(Duration::from_secs(10), closed)
        .await
        .expect("the silent peer went unnoticed");
    relay.abort();
}
