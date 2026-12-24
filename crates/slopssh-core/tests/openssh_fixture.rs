use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use russh_sftp::client::SftpSession;
use sha2::{Digest, Sha256};
use slopssh_core::session::{AuthType, info::SessionInfo};
use slopssh_core::ssh::auth::AuthMethod;
use slopssh_core::ssh::connection::{ConnectionOptions, HostKeyDecision, HostKeyPrompt, SshError};
use slopssh_core::ssh::jump_host::JumpHost;
use slopssh_core::ssh::session_manager::SessionManager;
use slopssh_core::terminal::{ExitReason, TerminalExit};

#[tokio::test]
#[ignore = "start the disposable servers with scripts/run-openssh-fixture.py"]
async fn verifies_each_hop_and_round_trips_sftp() {
    fn variable(name: &str) -> String {
        std::env::var(name).expect("run through scripts/run-openssh-fixture.py")
    }

    let target_port = variable("SLOP_FIXTURE_TARGET_PORT").parse().unwrap();
    let jump_port = variable("SLOP_FIXTURE_JUMP_PORT").parse().unwrap();
    let username = variable("SLOP_FIXTURE_USERNAME");
    let key_path = PathBuf::from(variable("SLOP_FIXTURE_KEY"));
    let known_hosts = PathBuf::from(variable("SLOP_FIXTURE_KNOWN_HOSTS"));
    let questions = Arc::new(Mutex::new(Vec::new()));
    let recorded = questions.clone();
    let expected_jump = variable("SLOP_FIXTURE_JUMP_FINGERPRINT");
    let expected_target = variable("SLOP_FIXTURE_TARGET_FINGERPRINT");
    let prompt = HostKeyPrompt(Arc::new(move |question| {
        let expected = if question.hop.is_some() {
            &expected_jump
        } else {
            &expected_target
        };
        let approved = &question.fingerprint == expected;
        recorded.lock().unwrap().push((question.hop, question.port));
        Box::pin(async move {
            if approved {
                HostKeyDecision::Remember
            } else {
                HostKeyDecision::Reject
            }
        })
    }));
    let options = ConnectionOptions {
        host_key_prompt: Some(prompt),
        known_hosts: Some(known_hosts.clone()),
        ..Default::default()
    };
    let auth = AuthMethod::PublicKey {
        key_path: key_path.clone(),
        passphrase: None,
    };
    let jump = JumpHost {
        host: "127.0.0.1".into(),
        port: jump_port,
        username: username.clone(),
        auth_type: AuthType::PublicKey,
        password_key: None,
        private_key_path: Some(key_path),
    };
    let session = SessionInfo {
        id: "openssh-fixture".into(),
        host: "127.0.0.1".into(),
        port: target_port,
        username,
        jump_hosts: vec![serde_json::to_string(&jump).unwrap()],
        ..Default::default()
    };
    let mut manager = SessionManager::new();
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        let result = manager
            .connect_with_options(
                session.clone(),
                auth.clone(),
                options.clone(),
                &HashMap::new(),
            )
            .await
            .unwrap();
        assert_eq!(
            *questions.lock().unwrap(),
            [(Some(1), jump_port), (None, target_port)]
        );
        let channel = manager.open_sftp_channel(&result.session_id).await.unwrap();
        let sftp = SftpSession::new(channel.into_stream()).await.unwrap();
        let path = variable("SLOP_FIXTURE_UPLOAD");
        {
            use tokio::io::AsyncWriteExt;
            let mut file = sftp.create(&path).await.unwrap();
            file.write_all(b"isolated fixture\n").await.unwrap();
            file.shutdown().await.unwrap();
        }
        assert_eq!(sftp.read(&path).await.unwrap(), b"isolated fixture\n");
        sftp.close().await.unwrap();
        manager.disconnect(&result.session_id).await.unwrap();

        manager
            .connect_with_options(
                session.clone(),
                auth.clone(),
                options.clone(),
                &HashMap::new(),
            )
            .await
            .unwrap();
        assert_eq!(questions.lock().unwrap().len(), 2);
        manager.disconnect(&result.session_id).await.unwrap();

        let stored = std::fs::read_to_string(&known_hosts).unwrap();
        let jump_pin = stored
            .lines()
            .find(|line| line.starts_with(&format!("[127.0.0.1]:{jump_port} ")))
            .unwrap();
        let wrong_pin =
            jump_pin.replacen(&format!("]:{jump_port} "), &format!("]:{target_port} "), 1);
        std::fs::write(&known_hosts, format!("{jump_pin}\n{wrong_pin}\n")).unwrap();
        let error = manager
            .connect_with_options(session, auth, options, &HashMap::new())
            .await
            .unwrap_err();
        assert!(matches!(error, SshError::HostKeyError(message) if message.contains("changed")));
        assert_eq!(questions.lock().unwrap().len(), 2);
    })
    .await
    .expect("OpenSSH fixture timed out");
}

#[tokio::test]
#[ignore = "start the disposable servers with scripts/run-openssh-fixture.py"]
async fn verifies_ssh_after_http_connect_and_socks_authentication() {
    use slopssh_core::ssh::connection::{ConnectionPhase, ConnectionProgress};
    use slopssh_core::ssh::proxy::{ProxyConfig, ProxyType};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    let target_port = std::env::var("SLOP_FIXTURE_TARGET_PORT")
        .unwrap()
        .parse::<u16>()
        .unwrap();
    let fingerprint = std::env::var("SLOP_FIXTURE_TARGET_FINGERPRINT").unwrap();
    let known_hosts = PathBuf::from(std::env::var("SLOP_FIXTURE_KNOWN_HOSTS").unwrap())
        .with_file_name("known_hosts_proxy");
    let session = SessionInfo {
        id: "openssh-proxy-fixture".into(),
        host: "127.0.0.1".into(),
        port: target_port,
        username: std::env::var("SLOP_FIXTURE_USERNAME").unwrap(),
        auth_type: AuthType::PublicKey,
        ..Default::default()
    };
    let auth = AuthMethod::PublicKey {
        key_path: std::env::var("SLOP_FIXTURE_KEY").unwrap().into(),
        passphrase: None,
    };
    let mut manager = SessionManager::new();

    for proxy_type in [ProxyType::Http, ProxyType::Socks5] {
        let proxy_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let proxy_port = proxy_listener.local_addr().unwrap().port();
        let relay_type = proxy_type.clone();
        let relay = tokio::spawn(async move {
            let (mut client, _) = proxy_listener.accept().await.unwrap();
            let mut upstream = TcpStream::connect(("127.0.0.1", target_port))
                .await
                .unwrap();

            let mut banner = Vec::new();
            while !banner.ends_with(b"\n") {
                banner.push(upstream.read_u8().await.unwrap());
                assert!(banner.len() < 1024);
            }
            assert!(banner.starts_with(b"SSH-2.0-"));
            let mut reply = if relay_type == ProxyType::Http {
                let mut header = Vec::new();
                while !header.ends_with(b"\r\n\r\n") {
                    header.push(client.read_u8().await.unwrap());
                    assert!(header.len() < 2048);
                }
                let header = String::from_utf8(header).unwrap();
                assert!(
                    header.starts_with(&format!("CONNECT 127.0.0.1:{target_port} HTTP/1.1\r\n"))
                );
                assert!(
                    header.contains(
                        "\r\nProxy-Authorization: Basic Zml4dHVyZTpmaXh0dXJlLXBhc3M=\r\n"
                    )
                );
                client.write_all(b"HTTP/1.1 200 ").await.unwrap();
                b"Connection established\r\n\r\n".to_vec()
            } else {
                let mut methods = [0; 3];
                client.read_exact(&mut methods).await.unwrap();
                assert_eq!(methods, [5, 1, 2]);
                client.write_all(&[5, 2]).await.unwrap();
                assert_eq!(client.read_u8().await.unwrap(), 1);
                for credential in [b"fixture".as_slice(), b"fixture-pass".as_slice()] {
                    let mut received = vec![0; usize::from(client.read_u8().await.unwrap())];
                    client.read_exact(&mut received).await.unwrap();
                    assert_eq!(received, credential);
                }
                client.write_all(&[1, 0]).await.unwrap();
                let mut request = [0; 5];
                client.read_exact(&mut request).await.unwrap();
                assert_eq!(request, [5, 1, 0, 3, 9]);
                let mut endpoint = [0; 11];
                client.read_exact(&mut endpoint).await.unwrap();
                assert_eq!(&endpoint[..9], b"127.0.0.1");
                assert_eq!(&endpoint[9..], &target_port.to_be_bytes());
                // A domain reply deliberately has a different length from an IPv4 reply.
                b"\x05\x00\x00\x03\x09localhost\x00\x00".to_vec()
            };
            reply.extend(banner);
            client.write_all(&reply).await.unwrap();
            let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
        });

        let expected = fingerprint.clone();
        let phases = Arc::new(Mutex::new(Vec::new()));
        let observed = phases.clone();
        let options = ConnectionOptions {
            known_hosts: Some(known_hosts.clone()),
            host_key_prompt: Some(HostKeyPrompt(Arc::new(move |question| {
                assert_eq!(question.fingerprint, expected);
                assert_eq!(question.port, target_port);
                Box::pin(async { HostKeyDecision::TrustOnce })
            }))),
            progress: Some(ConnectionProgress(Arc::new(move |phase| {
                observed.lock().unwrap().push(phase);
            }))),
            proxy: Some(ProxyConfig {
                proxy_type,
                host: "127.0.0.1".into(),
                port: proxy_port,
                username: Some("fixture".into()),
                password: Some("fixture-pass".into()),
            }),
            ..Default::default()
        };
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(8),
            manager.connect_with_options(session.clone(), auth.clone(), options, &HashMap::new()),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            *phases.lock().unwrap(),
            [
                ConnectionPhase::Verifying,
                ConnectionPhase::AwaitingDecision,
                ConnectionPhase::Authenticating,
            ]
        );
        assert!(
            !known_hosts.exists(),
            "Trust once unexpectedly changed known_hosts"
        );
        manager.disconnect(&result.session_id).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), relay)
            .await
            .unwrap()
            .unwrap();
    }
}

enum ShellEvent {
    Output(Vec<u8>),
    Exit(TerminalExit),
}

struct Shell(tokio::sync::mpsc::UnboundedReceiver<ShellEvent>);

impl Shell {
    async fn open(
        manager: &SessionManager,
        session: &str,
        channel: &str,
    ) -> Result<Self, SshError> {
        let (events, received) = tokio::sync::mpsc::unbounded_channel();
        let exits = events.clone();
        manager
            .prepare_shell(session, channel, 80, 24)?
            .open(
                move |data| {
                    let _ = events.send(ShellEvent::Output(data));
                },
                move |exit| {
                    let _ = exits.send(ShellEvent::Exit(exit));
                },
            )
            .await?;
        Ok(Self(received))
    }

    /// Reads until `wanted` appears or, with `None`, until the exit report.
    async fn read(
        &mut self,
        wanted: Option<&str>,
        acknowledge: impl Fn(usize),
    ) -> (Vec<u8>, Option<TerminalExit>) {
        let mut output = Vec::new();
        loop {
            match self
                .0
                .recv()
                .await
                .expect("terminal ended without a report")
            {
                ShellEvent::Output(data) => {
                    acknowledge(data.len());
                    output.extend(data);
                    if wanted.is_some_and(|wanted| {
                        wanted.is_empty()
                            || output.windows(wanted.len()).any(|w| w == wanted.as_bytes())
                    }) {
                        return (output, None);
                    }
                }
                ShellEvent::Exit(exit) => return (output, Some(exit)),
            }
        }
    }
}

#[tokio::test]
#[ignore = "start the disposable servers with scripts/run-openssh-fixture.py"]
async fn shares_one_transport_between_shells_and_sftp() {
    fn variable(name: &str) -> String {
        std::env::var(name).expect("run through scripts/run-openssh-fixture.py")
    }
    let log = variable("SLOP_FIXTURE_TARGET_LOG");
    let logins = || {
        std::fs::read_to_string(&log)
            .unwrap()
            .matches("Accepted publickey")
            .count()
    };
    let session = SessionInfo {
        id: "openssh-shared".into(),
        host: "127.0.0.1".into(),
        port: variable("SLOP_FIXTURE_TARGET_PORT").parse().unwrap(),
        username: variable("SLOP_FIXTURE_USERNAME"),
        ..Default::default()
    };
    let auth = AuthMethod::PublicKey {
        key_path: variable("SLOP_FIXTURE_KEY").into(),
        passphrase: None,
    };
    let fingerprint = variable("SLOP_FIXTURE_TARGET_FINGERPRINT");
    let options = ConnectionOptions {
        known_hosts: Some(
            PathBuf::from(variable("SLOP_FIXTURE_KNOWN_HOSTS"))
                .with_file_name("known_hosts_shared"),
        ),
        host_key_prompt: Some(HostKeyPrompt(Arc::new(move |question| {
            let approved = question.fingerprint == fingerprint;
            Box::pin(async move {
                if approved {
                    HostKeyDecision::TrustOnce
                } else {
                    HostKeyDecision::Reject
                }
            })
        }))),
        ..Default::default()
    };
    // Eight megabytes of every byte value, well past the flow control window.
    let payload: Vec<u8> = (0..8 * 1024 * 1024_u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    let source = PathBuf::from(variable("SLOP_FIXTURE_UPLOAD")).with_file_name("payload");
    std::fs::write(&source, &payload).unwrap();

    let mut manager = SessionManager::new();
    let before = logins();
    tokio::time::timeout(std::time::Duration::from_secs(60), async {
        manager
            .connect_with_options(session, auth, options, &HashMap::new())
            .await
            .unwrap();
        let shells = manager.shells();
        let mut first = Shell::open(&manager, "openssh-shared", "1").await.unwrap();
        let mut second = Shell::open(&manager, "openssh-shared", "2").await.unwrap();
        let sftp = manager.open_sftp_channel("openssh-shared").await.unwrap();
        let sftp = SftpSession::new(sftp.into_stream()).await.unwrap();
        // The fixture servers allow three sessions per connection.
        assert!(matches!(
            Shell::open(&manager, "openssh-shared", "3").await,
            Err(SshError::ChannelLimit)
        ));
        assert_eq!(logins(), before + 1, "channels must share one login");
        assert_eq!(
            sftp.read(source.to_str().unwrap()).await.unwrap().len(),
            payload.len()
        );

        let command = format!(
            "exec /bin/sh -c \"stty raw -echo; printf 'BEG''IN'; cat '{}'; printf 'E''ND'; exit 3\"\n",
            source.display()
        );
        shells
            .write("openssh-shared", "1", command.into_bytes())
            .unwrap();
        let (output, exit) = first
            .read(None, |bytes| shells.acknowledge("1", bytes))
            .await;
        let exit = exit.unwrap();
        assert_eq!(exit.reason, ExitReason::Exited);
        assert_eq!(exit.status, Some(3));
        let start = output.windows(5).position(|w| w == b"BEGIN").unwrap() + 5;
        let end = output.windows(3).rposition(|w| w == b"END").unwrap();
        assert_eq!(end - start, payload.len());
        assert_eq!(
            Sha256::digest(&output[start..end]),
            Sha256::digest(&payload)
        );

        // The second shell outlives the first and reports how it was killed.
        shells
            .write("openssh-shared", "2", b"echo al''ive\n".to_vec())
            .unwrap();
        second
            .read(Some("alive"), |bytes| shells.acknowledge("2", bytes))
            .await;
        shells
            .write(
                "openssh-shared",
                "2",
                b"exec /bin/sh -c 'kill -TERM $$'\n".to_vec(),
            )
            .unwrap();
        let (_, exit) = second
            .read(None, |bytes| shells.acknowledge("2", bytes))
            .await;
        let exit = exit.unwrap();
        assert_eq!(exit.reason, ExitReason::Signal);
        assert_eq!(exit.signal.as_deref(), Some("TERM"));
        sftp.close().await.unwrap();

        // The server closed both shells. It frees a session only once the client
        // has answered, so more shells than the limit must fit one after another.
        for number in 4..12 {
            let channel = number.to_string();
            let mut shell = Shell::open(&manager, "openssh-shared", &channel)
                .await
                .unwrap();
            shells
                .write("openssh-shared", &channel, b"exit\n".to_vec())
                .unwrap();
            let (_, exit) = shell
                .read(None, |bytes| shells.acknowledge(&channel, bytes))
                .await;
            assert_eq!(exit.unwrap().reason, ExitReason::Exited);
        }
        manager.disconnect("openssh-shared").await.unwrap();
    })
    .await
    .expect("OpenSSH fixture timed out");
}

/// Restoring a split tab opens all of a host's shells the moment it connects.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "start the disposable servers with scripts/run-openssh-fixture.py"]
async fn shells_opened_at_the_same_moment_all_start() {
    fn variable(name: &str) -> String {
        std::env::var(name).expect("run through scripts/run-openssh-fixture.py")
    }
    let mut manager = SessionManager::new();
    for round in 0..30 {
        let session = SessionInfo {
            id: "openssh-burst".into(),
            host: "127.0.0.1".into(),
            port: variable("SLOP_FIXTURE_TARGET_PORT").parse().unwrap(),
            username: variable("SLOP_FIXTURE_USERNAME"),
            ..Default::default()
        };
        let auth = AuthMethod::PublicKey {
            key_path: variable("SLOP_FIXTURE_KEY").into(),
            passphrase: None,
        };
        let options = ConnectionOptions {
            known_hosts: Some(
                PathBuf::from(variable("SLOP_FIXTURE_KNOWN_HOSTS"))
                    .with_file_name("known_hosts_burst"),
            ),
            host_key_prompt: Some(HostKeyPrompt(Arc::new(|_| {
                Box::pin(async { HostKeyDecision::TrustOnce })
            }))),
            ..Default::default()
        };
        manager
            .connect_with_options(session, auth, options, &HashMap::new())
            .await
            .unwrap();
        // The fixture servers allow three sessions per connection.
        let opened = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            tokio::join!(
                Shell::open(&manager, "openssh-burst", "1"),
                Shell::open(&manager, "openssh-burst", "2"),
                Shell::open(&manager, "openssh-burst", "3"),
            )
        })
        .await
        .unwrap();
        for shell in [opened.0, opened.1, opened.2] {
            let mut shell = shell.unwrap_or_else(|error| panic!("round {round}: {error}"));
            // A prompt, whatever it looks like, and no exit.
            let (_, exit) = shell.read(Some(""), |_| {}).await;
            assert!(exit.is_none(), "round {round}: {exit:?}");
        }
        manager.disconnect("openssh-burst").await.unwrap();
    }
}
