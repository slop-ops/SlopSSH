//! Remote tools against a real OpenSSH server.
#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use slopssh_core::session::info::SessionInfo;
use slopssh_core::ssh::auth::AuthMethod;
use slopssh_core::ssh::connection::{ConnectionOptions, HostKeyDecision, HostKeyPrompt};
use slopssh_core::ssh::session_manager::SessionManager;
use slopssh_core::tools::logs::{self, PAGE_BYTES, PageMode, SEARCH_MATCHES};
use slopssh_core::tools::remote_exec::{ExecEnd, ExecLimits, RemoteExecutor};
use slopssh_core::tools::snapshot::{self, SnapshotKind};
use slopssh_core::tools::{ToolError, ToolHandle, capabilities, files, sh_command};

const GIB: u64 = 1 << 30;

fn variable(name: &str) -> String {
    std::env::var(name).expect("run through scripts/run-tools-fixture.py")
}

fn never() -> std::future::Pending<()> {
    std::future::pending()
}

async fn connect(port: &str, fingerprint: &str) -> (SessionManager, Arc<ToolHandle>) {
    let expected = variable(fingerprint);
    let prompt = HostKeyPrompt(Arc::new(move |question| {
        let approved = question.fingerprint == expected;
        Box::pin(async move {
            if approved {
                HostKeyDecision::TrustOnce
            } else {
                HostKeyDecision::Reject
            }
        })
    }));
    let options = ConnectionOptions {
        host_key_prompt: Some(prompt),
        known_hosts: Some(PathBuf::from(variable("SLOP_TOOLS_WORK")).join(port)),
        ..Default::default()
    };
    let session = SessionInfo {
        id: port.into(),
        host: "127.0.0.1".into(),
        port: variable(port).parse().unwrap(),
        username: variable("SLOP_TOOLS_USERNAME"),
        ..Default::default()
    };
    let auth = AuthMethod::PublicKey {
        key_path: PathBuf::from(variable("SLOP_TOOLS_KEY")),
        passphrase: None,
    };
    let mut manager = SessionManager::new();
    manager
        .connect_with_options(session, auth, options, &HashMap::new())
        .await
        .unwrap();
    let handle = manager.get_handle(port).unwrap();
    (manager, handle)
}

async fn shell() -> (SessionManager, Arc<ToolHandle>) {
    connect("SLOP_TOOLS_PORT", "SLOP_TOOLS_FINGERPRINT").await
}

fn work(name: &str) -> PathBuf {
    let directory = PathBuf::from(variable("SLOP_TOOLS_WORK")).join(name);
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

async fn wait_until(mut condition: impl FnMut() -> bool) {
    let started = Instant::now();
    while !condition() {
        assert!(started.elapsed() < Duration::from_secs(5), "timed out");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
#[ignore = "start the disposable servers with scripts/run-tools-fixture.py"]
async fn detects_shell_and_sftp_only_accounts() {
    let (_manager, handle) = shell().await;
    let found = capabilities::detect(&handle, never()).await.unwrap();
    assert!(found.exec && found.sftp);
    assert_eq!(found.system, "Linux");
    for utility in ["ps", "find", "tail", "stat", "grep-offsets", "procfs"] {
        assert!(
            found.utilities.iter().any(|name| name == utility),
            "{utility}"
        );
    }

    let (_restricted, handle) =
        connect("SLOP_TOOLS_SFTP_PORT", "SLOP_TOOLS_SFTP_FINGERPRINT").await;
    let started = Instant::now();
    let found = capabilities::detect(&handle, never()).await.unwrap();
    assert!(!found.exec, "{found:?}");
    assert!(found.sftp);
    assert!(
        logs::read_page(&handle, "/etc/hosts", PageMode::Tail, 0, never())
            .await
            .is_err()
    );
    assert!(started.elapsed() < Duration::from_secs(20));
}

#[tokio::test]
#[ignore = "start the disposable servers with scripts/run-tools-fixture.py"]
async fn pages_a_whole_file_backwards_and_searches_past_the_first_page() {
    let (_manager, handle) = shell().await;
    let path = work("paging").join("app.log");
    let expected: Vec<String> = (0..20_000)
        .map(|index| {
            let marker = if index % 50 == 0 { " NEEDLE" } else { "" };
            format!("line {index:06} {}{marker}", "-".repeat(index % 70))
        })
        .collect();
    std::fs::write(&path, format!("{}\n", expected.join("\n"))).unwrap();

    let mut page = logs::read_page(&handle, text(&path), PageMode::Tail, 0, never())
        .await
        .unwrap();
    assert!(page.start > 0);
    let mut lines: Vec<String> = Vec::new();
    loop {
        assert!(page.transferred <= PAGE_BYTES + 256);
        lines.splice(0..0, page.lines.iter().map(|line| line.text.clone()));
        if page.start == 0 {
            break;
        }
        page = logs::read_page(&handle, text(&path), PageMode::Before, page.start, never())
            .await
            .unwrap();
    }
    assert_eq!(lines, expected);

    let first = logs::search(&handle, text(&path), "needle", 0, never())
        .await
        .unwrap();
    assert_eq!(first.matches.len(), SEARCH_MATCHES);
    let rest = logs::search(
        &handle,
        text(&path),
        "needle",
        first.next_offset.unwrap(),
        never(),
    )
    .await
    .unwrap();
    assert_eq!(first.matches.len() + rest.matches.len(), 400);
    assert_eq!(rest.next_offset, None);

    let early = &first.matches[1];
    let around = logs::read_page(
        &handle,
        text(&path),
        PageMode::Around,
        early.offset,
        never(),
    )
    .await
    .unwrap();
    assert!(
        around
            .lines
            .iter()
            .any(|line| line.offset == early.offset && line.text == early.text)
    );
}

#[tokio::test]
#[ignore = "start the disposable servers with scripts/run-tools-fixture.py"]
async fn follows_growth_rotation_and_truncation() {
    let (_manager, handle) = shell().await;
    let directory = work("rotation");
    let path = directory.join("app.log");
    std::fs::write(&path, "one\ntwo\n").unwrap();
    let read = |mode, offset| logs::read_page(&handle, text(&path), mode, offset, never());

    let first = read(PageMode::Tail, 0).await.unwrap();
    std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"three\n")
        .unwrap();
    let appended = read(PageMode::After, first.end).await.unwrap();
    assert_eq!(appended.inode, first.inode);
    assert_eq!(appended.lines[0].text, "three");

    std::fs::rename(&path, directory.join("app.log.1")).unwrap();
    std::fs::write(&path, "rotated\n").unwrap();
    let rotated = read(PageMode::After, appended.end).await.unwrap();
    assert_ne!(rotated.inode, first.inode);

    std::fs::write(&path, "x\n").unwrap();
    let truncated = read(PageMode::After, rotated.size).await.unwrap();
    assert!(truncated.size < rotated.size);

    std::fs::remove_file(&path).unwrap();
    assert!(matches!(
        read(PageMode::Tail, 0).await,
        Err(ToolError::NotFound)
    ));
}

#[tokio::test]
#[ignore = "start the disposable servers with scripts/run-tools-fixture.py"]
async fn a_one_gib_log_is_read_and_searched_in_bounded_transfers() {
    let (_manager, handle) = shell().await;
    let path = work("large").join("huge.log");
    let mut file = std::fs::File::create(&path).unwrap();
    // Sparse: one newline per MiB, so every "line" is about 1 MiB of NULs.
    for megabyte in 1..1024u64 {
        file.seek(SeekFrom::Start(megabyte << 20)).unwrap();
        file.write_all(b"\n").unwrap();
    }
    file.seek(SeekFrom::Start(GIB / 2 + 1)).unwrap();
    file.write_all(b"the-needle-in-the-middle\n").unwrap();
    file.seek(SeekFrom::Start(GIB)).unwrap();
    file.write_all(b"\nfinal line\n").unwrap();
    drop(file);
    let size = std::fs::metadata(&path).unwrap().len();
    let bound = PAGE_BYTES + 256;

    let tail = logs::read_page(&handle, text(&path), PageMode::Tail, 0, never())
        .await
        .unwrap();
    assert_eq!(tail.size, size);
    assert!(tail.transferred <= bound, "{}", tail.transferred);
    assert_eq!(tail.lines.last().unwrap().text, "final line");
    let start = logs::read_page(&handle, text(&path), PageMode::After, 0, never())
        .await
        .unwrap();
    assert!(start.transferred <= bound);
    assert!(start.lines[0].truncated);

    let found = logs::search(&handle, text(&path), "needle-in-the-middle", 0, never())
        .await
        .unwrap();
    assert!(!found.timed_out);
    assert!(found.transferred < 2048, "{}", found.transferred);
    assert_eq!(found.matches[0].offset, GIB / 2 + 1);
    let around = logs::read_page(
        &handle,
        text(&path),
        PageMode::Around,
        found.matches[0].offset,
        never(),
    )
    .await
    .unwrap();
    assert!(around.transferred <= bound);
    assert_eq!(around.lines[0].offset, found.matches[0].offset);
    assert!(around.lines[0].text.starts_with("the-needle-in-the-middle"));
}

#[tokio::test]
#[ignore = "start the disposable servers with scripts/run-tools-fixture.py"]
async fn hostile_names_are_data_and_permissions_are_reported() {
    use std::os::unix::fs::PermissionsExt;
    let (_manager, handle) = shell().await;
    let directory = work("hostile names");
    let canary = work("canary").join("ran");
    let inject = format!("$(touch {})", text(&canary).replace('/', "\u{2215}"));
    let names = [
        "-n",
        "--help",
        "a b.log",
        "new\nline.log",
        "q'uo\"te.log",
        "ü 日本.log",
        "; touch ran",
        "`touch ran`",
        inject.as_str(),
    ];
    for name in names {
        std::fs::write(directory.join(name), "needle here\n").unwrap();
        let path = directory.join(name);
        let page = logs::read_page(&handle, text(&path), PageMode::Tail, 0, never())
            .await
            .unwrap();
        assert_eq!(page.lines[0].text, "needle here", "{name:?}");
        let found = logs::search(&handle, text(&path), "needle", 0, never())
            .await
            .unwrap();
        assert_eq!(found.matches.len(), 1, "{name:?}");
    }
    let found = files::search_files(&handle, text(&directory), "*", "needle", 100, never())
        .await
        .unwrap();
    assert_eq!(found.entries.len(), names.len());
    assert!(!canary.exists());
    let limited = files::search_files(&handle, text(&directory), "*", "", 3, never())
        .await
        .unwrap();
    assert_eq!(limited.entries.len(), 3);
    assert!(limited.truncated);

    // Option-like and shell-like queries are searched for literally.
    for query in ["-e", "$(id)", "'"] {
        let path = directory.join("-n");
        let found = logs::search(&handle, text(&path), query, 0, never())
            .await
            .unwrap();
        assert!(found.matches.is_empty(), "{query}");
    }

    let locked = directory.join("locked.log");
    std::fs::write(&locked, "secret\n").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    // Root can read anything, so only assert for ordinary users.
    if std::fs::read(&locked).is_err() {
        assert!(matches!(
            logs::read_page(&handle, text(&locked), PageMode::Tail, 0, never()).await,
            Err(ToolError::PermissionDenied)
        ));
    }
    let scan = files::scan_directory(&handle, text(&directory), never())
        .await
        .unwrap();
    assert!(scan.stdout.contains("hostile names"));
}

#[tokio::test]
#[ignore = "start the disposable servers with scripts/run-tools-fixture.py"]
async fn cancellation_timeout_and_output_bounds_stop_the_remote_process() {
    let (_manager, handle) = shell().await;
    let directory = work("cancel");
    let alive = |pid: &str| Path::new(&format!("/proc/{pid}")).exists();
    let spawn_silent = |file: &Path| sh_command("echo $$ > \"$1\"; exec sleep 60", &[text(file)]);

    let pid_file = directory.join("cancelled");
    let command = spawn_silent(&pid_file);
    let (sender, receiver) = tokio::sync::oneshot::channel::<()>();
    let limits = ExecLimits::default();
    let (result, ()) = tokio::join!(
        RemoteExecutor::run(&handle, &command, limits, async {
            let _ = receiver.await;
        }),
        async {
            wait_until(|| std::fs::read_to_string(&pid_file).is_ok_and(|s| s.ends_with('\n')))
                .await;
            sender.send(()).unwrap();
        }
    );
    assert_eq!(result.unwrap().end, ExecEnd::Cancelled);
    let pid = std::fs::read_to_string(&pid_file).unwrap();
    wait_until(|| !alive(pid.trim())).await;

    let pid_file = directory.join("timed-out");
    let limits = ExecLimits::timeout_secs(1);
    let result = RemoteExecutor::run(&handle, &spawn_silent(&pid_file), limits, never())
        .await
        .unwrap();
    assert_eq!(result.end, ExecEnd::TimedOut);
    let pid = std::fs::read_to_string(&pid_file).unwrap();
    wait_until(|| !alive(pid.trim())).await;

    let limits = ExecLimits {
        max_stdout: 1000,
        ..ExecLimits::default()
    };
    let result = RemoteExecutor::run(&handle, "yes", limits, never())
        .await
        .unwrap();
    assert_eq!(result.end, ExecEnd::OutputLimit);
    assert_eq!(result.stdout.len(), 1000);

    let failed = RemoteExecutor::execute(&handle, "echo oops >&2; exit 7", 10)
        .await
        .unwrap();
    assert_eq!((failed.exit_code, failed.stdout.len()), (7, 0));
    assert_eq!(failed.stderr_string(), "oops\n");
}

#[tokio::test]
#[ignore = "start the disposable servers with scripts/run-tools-fixture.py"]
async fn snapshots_run_and_signals_check_process_identity() {
    let (_manager, handle) = shell().await;
    for kind in [
        SnapshotKind::Processes,
        SnapshotKind::Ports,
        SnapshotKind::Partitions,
        SnapshotKind::Load,
        SnapshotKind::Sysinfo,
    ] {
        let taken = snapshot::take(&handle, kind, never()).await.unwrap();
        assert!(!taken.stdout.is_empty(), "{kind:?}: {}", taken.stderr);
        assert!(!taken.timed_out);
        if let Ok(directory) = std::env::var("SLOP_TOOLS_DUMP") {
            std::fs::write(format!("{directory}/{kind:?}.txt"), &taken.stdout).unwrap();
        }
    }

    let mut child = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let stat = std::fs::read_to_string(format!("/proc/{}/stat", child.id())).unwrap();
    let start = stat[stat.rfind(')').unwrap() + 2..]
        .split(' ')
        .nth(19)
        .unwrap()
        .to_string();
    assert!(
        snapshot::signal_process(&handle, child.id(), 9, Some("1"))
            .await
            .is_err()
    );
    assert!(child.try_wait().unwrap().is_none());
    snapshot::signal_process(&handle, child.id(), 9, Some(&start))
        .await
        .unwrap();
    assert!(!child.wait().unwrap().success());
}
