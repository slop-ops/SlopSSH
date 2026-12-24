//! Staged transfers, editor saves and archives against a real OpenSSH server.
#![cfg(unix)]

use std::collections::HashMap;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use sha2::{Digest, Sha256};
use slopssh_core::file_transfer::editor::{self, SaveMode, SaveOutcome, SaveRequest};
use slopssh_core::file_transfer::endpoint::{Endpoint, Result};
use slopssh_core::file_transfer::engine::{NewTransfer, TransferEngine};
use slopssh_core::file_transfer::error::ErrorKind;
use slopssh_core::file_transfer::journal::{Journal, Owner};
use slopssh_core::file_transfer::progress::{
    ConflictResolution, TransferDirection, TransferProgress, TransferRequest, TransferStatus,
};
use slopssh_core::file_transfer::sftp::{Connector, Remote, SftpStream, open_channel};
use slopssh_core::filesystem::archive;
use slopssh_core::session::{AuthType, info::SessionInfo};
use slopssh_core::ssh::auth::AuthMethod;
use slopssh_core::ssh::connection::{
    ClientHandler, ConnectionOptions, HostKeyDecision, HostKeyPrompt,
};
use slopssh_core::ssh::session_manager::SessionManager;

use ConflictResolution::{Overwrite, Prompt, Rename};

fn variable(name: &str) -> String {
    std::env::var(name).expect("run through scripts/run-sftp-files-fixture.py")
}

struct Ssh(Arc<russh::client::Handle<ClientHandler>>);

#[async_trait::async_trait]
impl Connector for Ssh {
    async fn open(&self) -> Result<Box<dyn SftpStream>> {
        open_channel(&self.0).await
    }
}

async fn connect(manager: &mut SessionManager) -> (String, Arc<Ssh>) {
    let fingerprint = variable("SLOP_FIXTURE_TARGET_FINGERPRINT");
    let session = SessionInfo {
        id: "openssh-files".into(),
        host: "127.0.0.1".into(),
        port: variable("SLOP_FIXTURE_TARGET_PORT").parse().unwrap(),
        username: variable("SLOP_FIXTURE_USERNAME"),
        auth_type: AuthType::PublicKey,
        ..Default::default()
    };
    let auth = AuthMethod::PublicKey {
        key_path: variable("SLOP_FIXTURE_KEY").into(),
        passphrase: None,
    };
    let options = ConnectionOptions {
        known_hosts: Some(PathBuf::from(variable("SLOP_FIXTURE_ROOT")).join("known_hosts")),
        host_key_prompt: Some(HostKeyPrompt(Arc::new(move |question| {
            assert_eq!(question.fingerprint, fingerprint);
            Box::pin(async { HostKeyDecision::TrustOnce })
        }))),
        ..Default::default()
    };
    let id = manager
        .connect_with_options(session, auth, options, &HashMap::new())
        .await
        .unwrap()
        .session_id;
    let handle = manager.get_handle(&id).unwrap();
    (id, Arc::new(Ssh(handle)))
}

struct Fixture {
    engine: TransferEngine,
    local: PathBuf,
    remote: PathBuf,
    next: std::cell::Cell<u32>,
}

impl Fixture {
    fn local(&self, name: &str) -> String {
        self.local.join(name).to_string_lossy().into_owned()
    }

    fn remote(&self, name: &str) -> String {
        self.remote.join(name).to_string_lossy().into_owned()
    }

    async fn start(
        &self,
        ssh: &Arc<Ssh>,
        direction: TransferDirection,
        name: &str,
        policy: ConflictResolution,
    ) -> String {
        self.next.set(self.next.get() + 1);
        let id = format!("t{}", self.next.get());
        let (source, destination) = match direction {
            TransferDirection::Upload => (self.local(name), self.remote(name)),
            TransferDirection::Download => (self.remote(name), self.local(name)),
        };
        self.engine
            .enqueue(NewTransfer {
                request: TransferRequest {
                    id: id.clone(),
                    session_id: "openssh-files".into(),
                    direction,
                    source_path: source,
                    dest_path: destination,
                    file_size: 0,
                    conflict_resolution: policy,
                    expected: None,
                },
                host: "fixture".into(),
                connector: ssh.clone(),
                observer: Arc::new(|_| {}),
                temporary_source: false,
            })
            .await
            .unwrap();
        id
    }

    async fn wait(&self, id: &str, done: impl Fn(&TransferProgress) -> bool) -> TransferProgress {
        tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                let progress = self.engine.get_progress(id).await.unwrap();
                if done(&progress) {
                    return progress;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .expect("transfer timed out")
    }

    async fn finished(&self, id: &str) -> TransferProgress {
        self.wait(id, |progress| progress.status.is_final()).await
    }

    async fn run(
        &self,
        ssh: &Arc<Ssh>,
        direction: TransferDirection,
        name: &str,
        policy: ConflictResolution,
    ) -> TransferProgress {
        let id = self.start(ssh, direction, name, policy).await;
        self.finished(&id).await
    }
}

fn names(dir: &PathBuf) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn digest(path: &str) -> Vec<u8> {
    Sha256::digest(std::fs::read(path).unwrap()).to_vec()
}

#[tokio::test]
#[ignore = "start the disposable server with scripts/run-sftp-files-fixture.py"]
async fn files_survive_real_openssh_failures() {
    use TransferDirection::{Download, Upload};
    use TransferStatus::{Cancelled, Committed, Failed};

    let root = PathBuf::from(variable("SLOP_FIXTURE_ROOT"));
    let journal = Arc::new(Journal::new(root.join("journal.json")));
    let fixture = Fixture {
        engine: TransferEngine::with_options(journal.clone(), 2, Duration::from_secs(20)),
        local: root.join("local"),
        remote: root.join("remote"),
        next: Default::default(),
    };
    std::fs::create_dir(&fixture.local).unwrap();
    let mut manager = SessionManager::new();
    let (session, ssh) = connect(&mut manager).await;

    // Round trips with hashes in both directions.
    for (name, length) in [
        ("empty", 0usize),
        ("Ünïcode 文件 'q' $(x).bin", 300_001),
        ("large", 40 * 1024 * 1024),
    ] {
        let data: Vec<u8> = (0..length).map(|i| (i * 31 + i / 4093) as u8).collect();
        std::fs::write(fixture.local(name), &data).unwrap();
        let up = fixture.run(&ssh, Upload, name, Prompt).await;
        assert_eq!(up.status, Committed, "{:?}", up.error);
        assert_eq!(
            digest(&fixture.remote(name)),
            Sha256::digest(&data).to_vec()
        );
        std::fs::remove_file(fixture.local(name)).unwrap();
        let down = fixture.run(&ssh, Download, name, Prompt).await;
        assert_eq!(down.status, Committed, "{:?}", down.error);
        assert_eq!(digest(&fixture.local(name)), Sha256::digest(&data).to_vec());
    }

    // Replacement through posix-rename keeps permissions; plain rename never replaces.
    std::fs::write(fixture.remote("file"), "original").unwrap();
    std::fs::set_permissions(
        fixture.remote("file"),
        std::fs::Permissions::from_mode(0o640),
    )
    .unwrap();
    std::fs::write(fixture.local("file"), "replacement").unwrap();
    assert_eq!(
        fixture.run(&ssh, Upload, "file", Prompt).await.error_kind,
        Some(ErrorKind::Exists)
    );
    let remote = Remote::new(ssh.open().await.unwrap(), Duration::from_secs(20))
        .await
        .unwrap();
    std::fs::write(fixture.remote("other"), "other").unwrap();
    assert!(
        remote
            .rename_new(&fixture.remote("other"), &fixture.remote("file"))
            .await
            .is_err()
    );
    assert_eq!(std::fs::read(fixture.remote("file")).unwrap(), b"original");
    let replaced = fixture.run(&ssh, Upload, "file", Overwrite).await;
    assert_eq!(replaced.status, Committed, "{:?}", replaced.error);
    assert_eq!(
        std::fs::read(fixture.remote("file")).unwrap(),
        b"replacement"
    );
    let mode = std::fs::metadata(fixture.remote("file"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o7777, 0o640);
    let both = fixture.run(&ssh, Upload, "file", Rename).await;
    assert_eq!(both.dest_path, fixture.remote("file (1)"));

    // A link destination stays a link.
    symlink("file", fixture.remote("link")).unwrap();
    std::fs::write(fixture.local("link"), "through the link").unwrap();
    let linked = fixture.run(&ssh, Upload, "link", Overwrite).await;
    assert_eq!(linked.status, Committed, "{:?}", linked.error);
    assert!(
        std::fs::symlink_metadata(fixture.remote("link"))
            .unwrap()
            .is_symlink()
    );
    assert_eq!(
        std::fs::read(fixture.remote("file")).unwrap(),
        b"through the link"
    );

    // A read-only folder refuses the staged file and keeps the original.
    let locked = fixture.remote.join("locked");
    std::fs::create_dir(&locked).unwrap();
    std::fs::write(locked.join("f"), "keep").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
    std::fs::create_dir(fixture.local.join("locked")).unwrap();
    std::fs::write(fixture.local("locked/f"), "new").unwrap();
    let denied = fixture.run(&ssh, Upload, "locked/f", Overwrite).await;
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(denied.error_kind, Some(ErrorKind::Permission));
    assert_eq!(std::fs::read(locked.join("f")).unwrap(), b"keep");
    assert_eq!(names(&locked), ["f"]);

    // Editor: line endings survive and a concurrent change is reported.
    std::fs::write(fixture.remote("notes"), "a\r\nb\r\n").unwrap();
    let opened = editor::open(&remote, &fixture.remote("notes"))
        .await
        .unwrap();
    let request = |text| SaveRequest {
        path: "",
        text,
        format: opened.format,
        baseline: &opened.version,
        mode: SaveMode::Check,
    };
    let path = fixture.remote("notes");
    let saved = editor::save(
        &remote,
        &journal,
        &Owner::default(),
        SaveRequest {
            path: &path,
            ..request("a\nc\n")
        },
    )
    .await
    .unwrap();
    assert!(matches!(saved, SaveOutcome::Saved { .. }));
    assert_eq!(std::fs::read(&path).unwrap(), b"a\r\nc\r\n");
    let stale = editor::save(
        &remote,
        &journal,
        &Owner::default(),
        SaveRequest {
            path: &path,
            ..request("mine")
        },
    )
    .await
    .unwrap();
    assert!(matches!(stale, SaveOutcome::Conflict { .. }));
    assert_eq!(std::fs::read(&path).unwrap(), b"a\r\nc\r\n");

    // Archives keep hostile names as data and never overwrite.
    let packed = fixture.remote.join("pack me");
    std::fs::create_dir(&packed).unwrap();
    std::fs::write(packed.join("-rf"), "dash").unwrap();
    std::fs::write(packed.join("$(touch pwned) 'x'"), "quote").unwrap();
    let sources = [packed.to_string_lossy().into_owned()];
    let requested = fixture.remote("pack me.tar.gz");
    std::fs::write(&requested, "an existing archive").unwrap();
    let created = archive::create(
        &ssh.0,
        &remote,
        &journal,
        &Owner::default(),
        &sources,
        &requested,
    )
    .await
    .unwrap();
    assert_eq!(created, fixture.remote("pack me (1).tar.gz"));
    assert_eq!(std::fs::read(&requested).unwrap(), b"an existing archive");
    let extracted = archive::extract(&ssh.0, &remote, &created).await.unwrap();
    assert_eq!(extracted, fixture.remote("pack me (1)"));
    assert_eq!(
        names(&PathBuf::from(&extracted).join("pack me")),
        ["$(touch pwned) 'x'", "-rf"]
    );
    assert!(!fixture.remote.join("pwned").exists());
    assert!(
        !names(&fixture.remote)
            .iter()
            .any(|name| name.contains("slopssh-part"))
    );

    // Cancel midway over the real connection.
    std::fs::write(fixture.remote("big"), "precious").unwrap();
    std::fs::File::create(fixture.local("big"))
        .unwrap()
        .set_len(400 * 1024 * 1024)
        .unwrap();
    let before = names(&fixture.remote);
    let id = fixture.start(&ssh, Upload, "big", Overwrite).await;
    fixture.wait(&id, |p| p.bytes_transferred > 0).await;
    assert!(fixture.engine.cancel(&id).await);
    assert_eq!(fixture.finished(&id).await.status, Cancelled);
    assert_eq!(std::fs::read(fixture.remote("big")).unwrap(), b"precious");
    assert_eq!(names(&fixture.remote), before);
    assert!(journal.abandoned().await.unwrap().is_empty());

    // Lose the whole SSH connection midway, then clean up after reconnecting.
    let id = fixture.start(&ssh, Upload, "big", Overwrite).await;
    fixture.wait(&id, |p| p.bytes_transferred > 0).await;
    manager.disconnect(&session).await.unwrap();
    let lost = fixture.finished(&id).await;
    assert_eq!(lost.status, Failed);
    assert_eq!(lost.error_kind, Some(ErrorKind::Lost), "{:?}", lost.error);
    assert_eq!(std::fs::read(fixture.remote("big")).unwrap(), b"precious");
    let abandoned = journal.abandoned().await.unwrap();
    assert_eq!(abandoned.len(), 1);
    let (session, ssh) = connect(&mut manager).await;
    let remote = Remote::new(ssh.open().await.unwrap(), Duration::from_secs(20))
        .await
        .unwrap();
    journal.delete(&abandoned[0], &remote).await.unwrap();
    assert_eq!(names(&fixture.remote), before);
    manager.disconnect(&session).await.unwrap();
}
