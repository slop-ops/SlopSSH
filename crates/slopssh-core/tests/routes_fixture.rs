//! Every advertised route against real OpenSSH servers.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use russh_sftp::client::SftpSession;
use slopssh_core::session::{AuthType, ProxyType as SavedProxy, info::SessionInfo};
use slopssh_core::ssh::auth::{AuthMethod, AuthPrompt, ChallengeKind};
use slopssh_core::ssh::connection::{ConnectionOptions, HostKeyDecision, HostKeyPrompt, SshError};
use slopssh_core::ssh::jump_host::JumpHost;
use slopssh_core::ssh::port_forward::{ForwardEntry, PortForwardRule};
use slopssh_core::ssh::proxy::{ProxyConfig, ProxyType};
use slopssh_core::ssh::session_manager::SessionManager;
use slopssh_core::tools::remote_exec::RemoteExecutor;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{sleep, timeout};

const SCRIPT: &str = "start the disposable servers with scripts/run-routes-fixture.py";

fn variable(name: &str) -> String {
    std::env::var(format!("SLOP_ROUTES_{name}")).expect(SCRIPT)
}

fn port(name: &str) -> u16 {
    variable(name).parse().unwrap()
}

fn session(id: &str, port: u16) -> SessionInfo {
    SessionInfo {
        id: id.into(),
        host: "127.0.0.1".into(),
        port,
        username: variable("USERNAME"),
        ..Default::default()
    }
}

fn key_auth() -> AuthMethod {
    AuthMethod::PublicKey {
        key_path: variable("KEY").into(),
        passphrase: None,
    }
}

fn jump(port: u16) -> String {
    serde_json::to_string(&JumpHost {
        host: "127.0.0.1".into(),
        port,
        username: variable("USERNAME"),
        auth_type: AuthType::PublicKey,
        password_key: None,
        private_key_path: Some(variable("KEY").into()),
    })
    .unwrap()
}

/// Trusts every key once and records which hops were asked about.
fn options(name: &str, hops: &Arc<Mutex<Vec<Option<usize>>>>) -> ConnectionOptions {
    let hops = hops.clone();
    ConnectionOptions {
        known_hosts: Some(PathBuf::from(variable("ROOT")).join(format!("known_{name}"))),
        host_key_prompt: Some(HostKeyPrompt(Arc::new(move |question| {
            hops.lock().unwrap().push(question.hop);
            Box::pin(async { HostKeyDecision::TrustOnce })
        }))),
        ..Default::default()
    }
}

/// Upper-cases one request once the client has half-closed.
async fn shouting_target() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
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
    port
}

async fn round_trip(port: u16) {
    let request: Vec<u8> = (0..4 * 1024 * 1024_u32)
        .map(|i| b'a' + (i.wrapping_mul(2_654_435_761) >> 27) as u8 % 26)
        .collect();
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut reply = Vec::new();
    timeout(Duration::from_secs(30), async {
        socket.write_all(&request).await.unwrap();
        socket.shutdown().await.unwrap();
        socket.read_to_end(&mut reply).await.unwrap();
    })
    .await
    .expect("the reply never ended");
    assert_eq!(reply.len(), request.len(), "data was lost on half-close");
    assert!(reply == request.to_ascii_uppercase());
}

async fn assert_no_listener(port: u16) {
    timeout(Duration::from_secs(5), async {
        while TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("something still listens on {port}"));
}

/// Connect, two channels, SFTP, both forwards, reconnect and close.
async fn exercise(info: SessionInfo, options: ConnectionOptions) {
    let id = info.id.clone();
    let mut manager = SessionManager::new();
    let mut forwarded = Vec::new();
    for attempt in 0..2 {
        manager
            .connect_with_options(info.clone(), key_auth(), options.clone(), &HashMap::new())
            .await
            .unwrap();
        let transport = manager.transport(&id).unwrap();
        for word in ["one", "two"] {
            let result = RemoteExecutor::execute(transport.handle(), &format!("echo {word}"), 10)
                .await
                .unwrap();
            assert_eq!(result.stdout_string().trim(), word);
        }
        let sftp = transport.open_sftp_channel().await.unwrap();
        let sftp = SftpSession::new(sftp.into_stream()).await.unwrap();
        assert!(
            !sftp
                .read_dir(variable("ROOT"))
                .await
                .unwrap()
                .count()
                .eq(&0)
        );
        sftp.close().await.unwrap();

        let shout = shouting_target().await;
        let local = ForwardEntry::local(
            transport.handle().clone(),
            &PortForwardRule::new_local("127.0.0.1", 0, "127.0.0.1", shout),
        )
        .await
        .unwrap();
        round_trip(local.rule().bind_port).await;
        let taken = PortForwardRule::new_local("127.0.0.1", local.rule().bind_port, "x", 1);
        assert!(
            ForwardEntry::local(transport.handle().clone(), &taken)
                .await
                .is_err()
        );

        let remote = ForwardEntry::remote(
            transport.handle().clone(),
            &PortForwardRule::new_remote("127.0.0.1", 0, "127.0.0.1", shout),
            transport.remote_forwards().clone(),
        )
        .await
        .unwrap();
        round_trip(remote.rule().bind_port).await;
        let busy = PortForwardRule::new_remote("127.0.0.1", port("FIRST_PORT"), "127.0.0.1", 1);
        assert!(
            ForwardEntry::remote(
                transport.handle().clone(),
                &busy,
                transport.remote_forwards().clone(),
            )
            .await
            .is_err()
        );
        forwarded = vec![local.rule().bind_port, remote.rule().bind_port];
        // The first time the forwards are stopped, the second only disconnected.
        if attempt == 0 {
            local.cancel().await.unwrap();
            remote.cancel().await.unwrap();
            for &port in &forwarded {
                assert_no_listener(port).await;
            }
            manager.disconnect(&id).await.unwrap();
        } else {
            manager.disconnect(&id).await.unwrap();
            drop((local, remote));
        }
        assert!(!manager.is_connected(&id));
    }
    for port in forwarded {
        assert_no_listener(port).await;
    }
}

#[tokio::test]
#[ignore = "run through scripts/run-routes-fixture.py"]
async fn direct_single_jump_and_double_jump_routes_work() {
    for (name, jumps, asked) in [
        ("direct", vec![], vec![None]),
        ("jump", vec![port("FIRST_PORT")], vec![Some(1), None]),
        (
            "double",
            vec![port("FIRST_PORT"), port("SECOND_PORT")],
            vec![Some(1), Some(2), None],
        ),
    ] {
        let hops = Arc::default();
        let mut info = session(name, port("TARGET_PORT"));
        info.jump_hosts = jumps.into_iter().map(jump).collect();
        timeout(
            Duration::from_secs(90),
            exercise(info, options(name, &hops)),
        )
        .await
        .unwrap_or_else(|_| panic!("the {name} route hung"));
        // Trust once was chosen, so the reconnect asked again.
        assert_eq!(*hops.lock().unwrap(), [asked.clone(), asked].concat());
    }
}

const PROXY_USER: &str = "proxy-user";
const PROXY_PASSWORD: &str = "proxy pass";

/// A minimal HTTP CONNECT or SOCKS5 proxy that requires the credentials above
/// when `authenticated`.
async fn proxy(kind: ProxyType, authenticated: bool) -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            tokio::spawn(relay(client, kind.clone(), authenticated));
        }
    });
    port
}

async fn relay(mut client: TcpStream, kind: ProxyType, authenticated: bool) {
    let target = if kind == ProxyType::Http {
        let mut header = Vec::new();
        while !header.ends_with(b"\r\n\r\n") {
            header.push(client.read_u8().await.unwrap());
        }
        let header = String::from_utf8(header).unwrap();
        let credentials = base64::engine::general_purpose::STANDARD
            .encode(format!("{PROXY_USER}:{PROXY_PASSWORD}"));
        if authenticated
            && !header.contains(&format!("Proxy-Authorization: Basic {credentials}\r\n"))
        {
            let _ = client
                .write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n")
                .await;
            return;
        }
        header.split_whitespace().nth(1).unwrap().to_owned()
    } else {
        let mut greeting = [0; 3];
        client.read_exact(&mut greeting).await.unwrap();
        client
            .write_all(&[5, if authenticated { 2 } else { 0 }])
            .await
            .unwrap();
        if authenticated {
            client.read_u8().await.unwrap();
            let mut fields = Vec::new();
            for _ in 0..2 {
                let mut field = vec![0; usize::from(client.read_u8().await.unwrap())];
                client.read_exact(&mut field).await.unwrap();
                fields.push(field);
            }
            let accepted = fields == [PROXY_USER.as_bytes(), PROXY_PASSWORD.as_bytes()];
            client.write_all(&[1, u8::from(!accepted)]).await.unwrap();
            if !accepted {
                return;
            }
        }
        let mut request = [0; 5];
        client.read_exact(&mut request).await.unwrap();
        let mut name = vec![0; usize::from(request[4])];
        client.read_exact(&mut name).await.unwrap();
        let port = client.read_u16().await.unwrap();
        format!("{}:{port}", String::from_utf8(name).unwrap())
    };
    let mut upstream = TcpStream::connect(target).await.unwrap();
    let reply: &[u8] = if kind == ProxyType::Http {
        b"HTTP/1.1 200 OK\r\n\r\n"
    } else {
        &[5, 0, 0, 1, 127, 0, 0, 1, 0, 0]
    };
    client.write_all(reply).await.unwrap();
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
}

#[tokio::test]
#[ignore = "run through scripts/run-routes-fixture.py"]
async fn http_and_socks_proxy_routes_work_with_and_without_credentials() {
    for (name, kind, saved) in [
        ("http", ProxyType::Http, SavedProxy::Http),
        ("socks", ProxyType::Socks5, SavedProxy::Socks5),
    ] {
        for authenticated in [false, true] {
            let proxy_port = proxy(kind.clone(), authenticated).await;
            let mut info = session(name, port("TARGET_PORT"));
            info.proxy_type = saved.clone();
            let hops = Arc::default();
            let mut options = options(&format!("{name}-{authenticated}"), &hops);
            let config = ProxyConfig {
                proxy_type: kind.clone(),
                host: "127.0.0.1".into(),
                port: proxy_port,
                username: authenticated.then(|| PROXY_USER.into()),
                password: authenticated.then(|| PROXY_PASSWORD.into()),
            };
            if authenticated {
                options.proxy = Some(ProxyConfig {
                    password: Some("wrong".into()),
                    ..config.clone()
                });
                let refused = SessionManager::new()
                    .connect_with_options(
                        info.clone(),
                        key_auth(),
                        options.clone(),
                        &HashMap::new(),
                    )
                    .await;
                assert!(refused.is_err(), "{name} accepted a wrong proxy password");
                assert!(hops.lock().unwrap().is_empty());
            }
            options.proxy = Some(config);
            timeout(Duration::from_secs(90), exercise(info, options))
                .await
                .unwrap_or_else(|_| panic!("the {name} route hung"));
            assert_eq!(*hops.lock().unwrap(), [None, None]);
        }
    }
}

#[tokio::test]
#[ignore = "run through scripts/run-routes-fixture.py"]
async fn encrypted_keys_and_partial_success_against_openssh() {
    let passphrase = variable("PASSPHRASE");
    let answers = Arc::new(Mutex::new(vec![passphrase, "not it".to_owned()]));
    let asked = Arc::new(Mutex::new(Vec::new()));
    let (next, record) = (answers.clone(), asked.clone());
    let mut options = options("auth", &Arc::default());
    options.auth_prompt = Some(AuthPrompt(Arc::new(move |challenge| {
        record
            .lock()
            .unwrap()
            .push((challenge.kind, challenge.retry));
        let answer = next.lock().unwrap().pop();
        Box::pin(async move { answer.map(|answer| vec![answer]) })
    })));
    let encrypted = AuthMethod::PublicKey {
        key_path: variable("ENCRYPTED_KEY").into(),
        passphrase: None,
    };
    let mut manager = SessionManager::new();
    manager
        .connect_with_options(
            session("encrypted", port("TARGET_PORT")),
            encrypted,
            options.clone(),
            &HashMap::new(),
        )
        .await
        .unwrap();
    manager.disconnect("encrypted").await.unwrap();
    assert_eq!(
        *asked.lock().unwrap(),
        [
            (ChallengeKind::Passphrase, false),
            (ChallengeKind::Passphrase, true)
        ]
    );

    // OpenSSH accepts the key and asks for another method: that is not a
    // rejected key, and SlopSSH says what it cannot provide.
    let error = manager
        .connect_with_options(
            session("two", port("TWO_FACTOR_PORT")),
            key_auth(),
            options,
            &HashMap::new(),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&error, SshError::AuthFailed(message) if message.contains("also requires publickey")),
        "{error}"
    );
}

/// Run on the server: connects to the forwarded display with the right or a
/// wrong cookie and reports the X server's answer.
const X_CLIENT: &str = r#"
import os, socket, struct, sys
number = int(os.environ["DISPLAY"].split(":")[1].split(".")[0])
line = [l for l in open(sys.argv[1]) if l.startswith("add ")][-1].split()
cookie = bytes.fromhex(line[3]) if sys.argv[2] == "right" else bytes(16)
name = line[2].encode()
pad = lambda b: b + bytes(-len(b) % 4)
s = socket.create_connection(("127.0.0.1", 6000 + number), timeout=10)
s.sendall(struct.pack("<BxHHHH2x", 0x6c, 11, 0, len(name), len(cookie)) + pad(name) + pad(cookie))
try:
    reply = s.recv(8)
except ConnectionError:
    reply = b""
print("X11" + "REPLY", sys.argv[2], reply[0] if reply else "closed", flush=True)
"#;

#[tokio::test]
#[ignore = "run through scripts/run-routes-fixture.py"]
async fn x11_reaches_the_local_display_only_with_the_cookie() {
    if std::env::var("SLOP_ROUTES_X11").is_err() {
        eprintln!("skipped: no local X display");
        return;
    }
    let script = PathBuf::from(variable("ROOT")).join("xclient.py");
    std::fs::write(&script, X_CLIENT).unwrap();
    // Also through a jump host, whose target handler must know the display.
    for (name, jumps) in [
        ("x11", vec![]),
        ("x11-jump", vec![jump(port("FIRST_PORT"))]),
    ] {
        let mut info = session(name, port("TARGET_PORT"));
        info.x11_forwarding = true;
        info.jump_hosts = jumps;
        let mut manager = SessionManager::new();
        manager
            .connect_with_options(
                info,
                key_auth(),
                options(name, &Arc::default()),
                &HashMap::new(),
            )
            .await
            .unwrap();
        let (output, mut received) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
        manager
            .prepare_shell(name, name, 200, 50)
            .unwrap()
            .open(
                move |data| {
                    let _ = output.send(data);
                },
                |_| {},
            )
            .await
            .unwrap();
        let command = format!(
            "exec /bin/sh\nfor c in right wrong; do python3 -I '{}' '{}' $c; done\n",
            script.display(),
            variable("XAUTH_LOG")
        );
        manager.shell_write(name, name, command.as_bytes()).unwrap();
        let mut text = String::new();
        timeout(Duration::from_secs(30), async {
            while !text.contains("X11REPLY wrong closed") {
                let data = received.recv().await.expect("the shell ended");
                text.push_str(&String::from_utf8_lossy(&data));
            }
        })
        .await
        .unwrap_or_else(|_| panic!("no X11 answer on {name}: {text}"));
        // 1 is the X11 protocol's "connection accepted".
        assert!(text.contains("X11REPLY right 1"), "{text}");
        manager.disconnect(name).await.unwrap();
    }
}
