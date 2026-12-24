//! Staged transfers against an in-process SFTP server. The destination must
//! survive every failed or cancelled replacement.
#![cfg(unix)]

mod support;

use std::os::unix::fs::{PermissionsExt, symlink};

use slopssh_core::file_transfer::endpoint::Local;
use slopssh_core::file_transfer::error::ErrorKind;
use slopssh_core::file_transfer::progress::{ConflictResolution, Stamp, TransferStatus};
use slopssh_core::file_transfer::sftp::Remote;
use support::{Harness, Op, content, sha};

use ConflictResolution::{Overwrite, Prompt, Rename};
use TransferStatus::{Cancelled, Cancelling, Committed, Failed, Queued, Running};

const ORIGINAL: &[u8] = b"the original content";

fn mode(path: &str) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

fn set_mode(path: &str, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// A new source on one side and an existing destination on the other.
fn replacement(harness: &Harness, upload: bool) {
    let (source, destination) = if upload {
        (&harness.local, &harness.remote)
    } else {
        (&harness.remote, &harness.local)
    };
    source.write("file", &content(3_000_000, 7));
    destination.write("file", ORIGINAL);
}

fn assert_untouched(harness: &Harness, upload: bool) {
    let destination = if upload {
        &harness.remote
    } else {
        &harness.local
    };
    assert_eq!(destination.read("file"), ORIGINAL);
    assert_eq!(destination.names(), ["file"], "a partial file was left");
}

async fn start(harness: &Harness, upload: bool) {
    if upload {
        harness.upload("t", "file", Overwrite).await;
    } else {
        harness.download("t", "file", Overwrite).await;
    }
}

#[tokio::test]
async fn round_trips_empty_small_large_and_unicode_files() {
    let harness = Harness::new();
    for (name, length) in [
        ("empty", 0),
        ("small", 17),
        ("exact-plain-request", 32 * 1024),
        ("exact-chunk", 64 * 1024),
        ("large.bin", 24 * 1024 * 1024),
        ("Ünïcode – 文件 🚀.txt", 100_000),
        ("-rf $(touch x) 'quoted'", 12),
    ] {
        let data = content(length, length as u64 + 3);
        harness.local.write(name, &data);
        harness.upload(name, name, Prompt).await;
        let uploaded = harness.finished(name).await;
        assert_eq!(uploaded.status, Committed, "{name}: {:?}", uploaded.error);
        assert_eq!(uploaded.bytes_transferred, length as u64);
        assert_eq!(sha(&harness.remote.read(name)), sha(&data), "up {name}");

        std::fs::remove_file(harness.local.path(name)).unwrap();
        let id = format!("down-{name}");
        harness.download(&id, name, Prompt).await;
        let downloaded = harness.finished(&id).await;
        assert_eq!(
            downloaded.status, Committed,
            "{name}: {:?}",
            downloaded.error
        );
        assert_eq!(sha(&harness.local.read(name)), sha(&data), "down {name}");
    }
    assert_eq!(harness.remote.names().len(), 7);
    assert_eq!(harness.local.names(), harness.remote.names());
    assert_eq!(harness.abandoned().await, 0);
}

#[tokio::test]
async fn downloads_completely_when_the_server_returns_short_reads() {
    let harness = Harness::new();
    let data = content(200_000, 1);
    harness.remote.write("file", &data);
    harness.server.set(|faults| faults.short_read = Some(1000));
    harness.download("t", "file", Prompt).await;
    assert_eq!(harness.finished("t").await.status, Committed);
    assert_eq!(sha(&harness.local.read("file")), sha(&data));
}

#[tokio::test]
async fn requests_are_as_long_as_the_server_allows() {
    const KIB: u64 = 1024;
    for (limit, length) in [
        (None, 32 * KIB),
        (Some(16 * KIB), 16 * KIB),
        (Some(1024 * KIB), 64 * KIB),
    ] {
        let harness = Harness::new();
        let data = content(1_000_000, 4);
        harness.local.write("file", &data);
        harness.server.set(|faults| faults.request_limit = limit);
        harness.upload("up", "file", Prompt).await;
        assert_eq!(harness.finished("up").await.status, Committed);
        std::fs::remove_file(harness.local.path("file")).unwrap();
        harness.download("down", "file", Prompt).await;
        assert_eq!(harness.finished("down").await.status, Committed);
        assert_eq!(sha(&harness.local.read("file")), sha(&data), "{limit:?}");
        for request in ["Write", "Read"] {
            let count = harness.server.logged(&format!("{request} "));
            // Reads end with one that only reports the end of the file.
            let needed = data.len().div_ceil(length as usize);
            assert!(
                count >= needed && count <= needed + 2,
                "{limit:?}: {count} {request} requests"
            );
        }
    }
}

#[tokio::test]
async fn cancelling_a_queued_transfer_never_touches_the_destination() {
    let harness = Harness::with_limit(1);
    replacement(&harness, true);
    harness.local.write("first", b"first");
    let gate = harness.server.gate(Op::Write, 0);
    harness.upload("first", "first", Prompt).await;
    gate.wait().await;
    harness.upload("t", "file", Overwrite).await;
    assert!(harness.engine.cancel("t").await);
    assert_eq!(harness.finished("t").await.status, Cancelled);
    assert_eq!(harness.states("t"), [Queued, Cancelling, Cancelled]);
    gate.release();
    assert_eq!(harness.finished("first").await.status, Committed);
    assert_eq!(harness.remote.read("file"), ORIGINAL);
    assert_eq!(harness.remote.names(), ["file", "first"]);
    assert_eq!(harness.abandoned().await, 0);
    assert!(!harness.engine.cancel("t").await, "already final");
}

#[tokio::test]
async fn cancelling_midway_keeps_the_original_and_removes_the_partial_file() {
    for upload in [true, false] {
        let harness = Harness::new();
        replacement(&harness, upload);
        let gate = harness
            .server
            .gate(if upload { Op::Write } else { Op::Read }, 3);
        start(&harness, upload).await;
        gate.wait().await;
        assert!(harness.engine.cancel("t").await);
        gate.release();
        assert_eq!(harness.finished("t").await.status, Cancelled, "{upload}");
        assert_eq!(
            harness.states("t"),
            [Queued, Running, Cancelling, Cancelled]
        );
        assert_untouched(&harness, upload);
        assert_eq!(harness.abandoned().await, 0);
    }
}

#[tokio::test]
async fn cancelling_just_before_commit_keeps_the_original() {
    let harness = Harness::new();
    replacement(&harness, true);
    // Every byte has been sent when the staged file is synced.
    let gate = harness.server.gate(Op::Fsync, 0);
    start(&harness, true).await;
    gate.wait().await;
    assert!(harness.engine.cancel("t").await);
    gate.release();
    assert_eq!(harness.finished("t").await.status, Cancelled);
    assert_untouched(&harness, true);
    assert_eq!(harness.server.logged("Rename"), 0);
}

#[tokio::test]
async fn cancellation_is_refused_once_the_commit_started() {
    let harness = Harness::new();
    replacement(&harness, true);
    let gate = harness.server.gate(Op::Rename, 0);
    start(&harness, true).await;
    gate.wait().await;
    assert!(!harness.engine.cancel("t").await);
    gate.release();
    assert_eq!(harness.finished("t").await.status, Committed);
    assert_eq!(harness.remote.read("file"), content(3_000_000, 7));
}

#[tokio::test]
async fn losing_the_server_midway_keeps_the_original_and_lists_the_partial_file() {
    for upload in [true, false] {
        let harness = Harness::new();
        replacement(&harness, upload);
        let gate = harness
            .server
            .gate(if upload { Op::Write } else { Op::Read }, 3);
        start(&harness, upload).await;
        gate.wait().await;
        harness.server.cut();
        let failed = harness.finished("t").await;
        gate.release();
        assert_eq!(failed.status, Failed);
        assert_eq!(
            failed.error_kind,
            Some(ErrorKind::Lost),
            "{:?}",
            failed.error
        );

        if !upload {
            // The local side was reachable, so the partial file is gone.
            assert_untouched(&harness, false);
            continue;
        }
        assert_eq!(harness.remote.read("file"), ORIGINAL);
        let journal = harness.engine.journal();
        let abandoned = journal.abandoned().await.unwrap();
        assert_eq!(abandoned.len(), 1);
        assert_eq!(harness.remote.names().len(), 2);

        // A later run reads the journal from disk and cleans up exactly that file.
        harness.remote.write("unrelated.slopssh-part-mine", b"keep");
        let reopened = slopssh_core::file_transfer::journal::Journal::new(
            harness.state.0.join("journal.json"),
        );
        harness.server.restore();
        let remote = Remote::new(
            harness.server.stream().await,
            std::time::Duration::from_secs(5),
        )
        .await
        .unwrap();
        let entry = reopened.get(&abandoned[0].id).await.unwrap();
        assert!(reopened.delete(&entry, &Local).await.is_err());
        reopened.delete(&entry, &remote).await.unwrap();
        assert_eq!(
            harness.remote.names(),
            ["file", "unrelated.slopssh-part-mine"]
        );
        assert!(reopened.abandoned().await.unwrap().is_empty());
    }
}

#[tokio::test]
async fn retry_after_a_lost_connection_succeeds() {
    let harness = Harness::new();
    replacement(&harness, true);
    let gate = harness.server.gate(Op::Write, 1);
    start(&harness, true).await;
    gate.wait().await;
    harness.server.cut();
    assert_eq!(harness.finished("t").await.status, Failed);
    gate.release();
    harness.server.restore();
    harness.events.lock().unwrap().clear();
    harness.engine.retry("t", None).await.unwrap();
    let retried = harness.finished("t").await;
    assert_eq!(retried.status, Committed, "{:?}", retried.error);
    assert_eq!(harness.remote.read("file"), content(3_000_000, 7));
    assert!(harness.engine.retry("t", None).await.is_err());
}

#[tokio::test]
async fn losing_the_connection_during_the_rename_reports_an_unknown_commit() {
    let harness = Harness::new();
    replacement(&harness, true);
    let gate = harness.server.gate(Op::Rename, 0);
    start(&harness, true).await;
    gate.wait().await;
    harness.server.cut();
    let failed = harness.finished("t").await;
    assert_eq!(failed.status, Failed);
    assert_eq!(failed.error_kind, Some(ErrorKind::CommitUnknown));
    // Whatever the server did, the destination holds one complete version.
    gate.release();
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    let now = harness.remote.read("file");
    assert!(now == ORIGINAL || now == content(3_000_000, 7));
}

#[tokio::test]
async fn full_disk_and_permission_failures_keep_the_original() {
    type Fault = fn(&mut support::Faults);
    let faults: [(&str, Fault, ErrorKind); 4] = [
        (
            "disk full",
            |faults| faults.write_limit = Some(100_000),
            ErrorKind::Other,
        ),
        (
            "create denied",
            |faults| faults.deny_create = true,
            ErrorKind::Permission,
        ),
        (
            "rename denied",
            |faults| faults.deny_rename = true,
            ErrorKind::Permission,
        ),
        (
            "chmod denied",
            |faults| faults.deny_setstat = true,
            ErrorKind::Permission,
        ),
    ];
    for (name, fault, kind) in faults {
        let harness = Harness::new();
        replacement(&harness, true);
        harness.server.set(fault);
        start(&harness, true).await;
        let failed = harness.finished("t").await;
        assert_eq!(failed.status, Failed, "{name}");
        assert_eq!(failed.error_kind, Some(kind), "{name}: {:?}", failed.error);
        assert_untouched(&harness, true);
        assert_eq!(harness.abandoned().await, 0, "{name}");
    }
}

#[tokio::test]
async fn a_failed_download_keeps_the_local_original() {
    let harness = Harness::new();
    replacement(&harness, false);
    set_mode(&harness.local.0.to_string_lossy(), 0o500);
    start(&harness, false).await;
    let failed = harness.finished("t").await;
    set_mode(&harness.local.0.to_string_lossy(), 0o700);
    assert_eq!(failed.status, Failed);
    assert_eq!(failed.error_kind, Some(ErrorKind::Permission));
    assert_untouched(&harness, false);
}

#[tokio::test]
async fn an_edit_of_the_destination_during_the_copy_is_not_overwritten() {
    for upload in [true, false] {
        let harness = Harness::new();
        replacement(&harness, upload);
        let gate = harness
            .server
            .gate(if upload { Op::Fsync } else { Op::Read }, 0);
        start(&harness, upload).await;
        gate.wait().await;
        let destination = if upload {
            &harness.remote
        } else {
            &harness.local
        };
        destination.write("file", b"somebody else's newer work");
        gate.release();
        let failed = harness.finished("t").await;
        assert_eq!(failed.status, Failed);
        assert_eq!(failed.error_kind, Some(ErrorKind::Changed));
        assert_eq!(destination.read("file"), b"somebody else's newer work");
        assert_eq!(destination.names(), ["file"]);
    }
}

#[tokio::test]
async fn a_destination_that_appears_during_the_copy_is_not_overwritten() {
    let harness = Harness::new();
    harness.local.write("file", &content(100_000, 2));
    let gate = harness.server.gate(Op::Fsync, 0);
    harness.upload("t", "file", Prompt).await;
    gate.wait().await;
    harness.remote.write("file", ORIGINAL);
    gate.release();
    assert_eq!(
        harness.finished("t").await.error_kind,
        Some(ErrorKind::Exists)
    );
    assert_untouched(&harness, true);
}

#[tokio::test]
async fn a_source_that_changes_during_the_copy_is_not_committed() {
    let harness = Harness::new();
    replacement(&harness, true);
    let gate = harness.server.gate(Op::Write, 0);
    start(&harness, true).await;
    gate.wait().await;
    harness.local.write("file", &content(3_100_000, 8));
    gate.release();
    let failed = harness.finished("t").await;
    assert_eq!(failed.error_kind, Some(ErrorKind::SourceChanged));
    assert_untouched(&harness, true);
}

#[tokio::test]
async fn a_growing_file_can_be_downloaded_as_a_snapshot() {
    let harness = Harness::new();
    let mut log = content(300_000, 3);
    harness.remote.write("file", &log);

    for snapshot in [false, true] {
        let gate = harness.server.gate(Op::Read, 0);
        if snapshot {
            harness.events.lock().unwrap().clear();
            harness.engine.retry_snapshot("t").await.unwrap();
        } else {
            harness.download("t", "file", Prompt).await;
        }
        gate.wait().await;
        let at_open = log.clone();
        log.extend_from_slice(b"one more line\n");
        harness.remote.write("file", &log);
        gate.release();
        let finished = harness.finished("t").await;
        if snapshot {
            assert_eq!(finished.status, Committed, "{:?}", finished.error);
            assert_eq!(finished.total_bytes, at_open.len() as u64);
            assert_eq!(harness.local.read("file"), at_open);
        } else {
            // Without the explicit choice a changing source is never committed.
            assert_eq!(finished.error_kind, Some(ErrorKind::SourceChanged));
            assert!(harness.local.names().is_empty());
        }
    }
}

#[tokio::test]
async fn a_snapshot_of_a_file_that_shrinks_is_not_committed() {
    let harness = Harness::new();
    harness.local.write("file", ORIGINAL);
    harness.remote.write("file", &content(300_000, 3));

    for snapshot in [false, true] {
        harness.remote.write("file", &content(300_000, 3));
        let gate = harness.server.gate(Op::Read, 0);
        if snapshot {
            harness.events.lock().unwrap().clear();
            harness.engine.retry_snapshot("t").await.unwrap();
        } else {
            harness.download("t", "file", Overwrite).await;
        }
        gate.wait().await;
        harness.remote.write("file", b"rotated");
        gate.release();
        let failed = harness.finished("t").await;
        assert_eq!(failed.error_kind, Some(ErrorKind::SourceChanged));
        assert_eq!(harness.local.read("file"), ORIGINAL);
        assert_eq!(harness.local.names(), ["file"]);
    }
}

#[tokio::test]
async fn only_a_download_with_a_changed_source_can_be_a_snapshot() {
    let harness = Harness::new();
    harness.local.write("file", ORIGINAL);
    harness.upload("up", "file", Prompt).await;
    harness.finished("up").await;
    assert!(harness.engine.retry_snapshot("up").await.is_err());
    harness.download("down", "file", Prompt).await;
    assert_eq!(
        harness.finished("down").await.error_kind,
        Some(ErrorKind::Exists)
    );
    assert!(harness.engine.retry_snapshot("down").await.is_err());
}

#[tokio::test]
async fn existing_destinations_need_an_explicit_choice() {
    let harness = Harness::new();
    replacement(&harness, true);
    harness.upload("t", "file", Prompt).await;
    assert_eq!(
        harness.finished("t").await.error_kind,
        Some(ErrorKind::Exists)
    );
    assert_untouched(&harness, true);

    harness.upload("both", "file", Rename).await;
    let both = harness.finished("both").await;
    assert_eq!(both.status, Committed);
    assert_eq!(both.dest_path, harness.remote.path("file (1)"));
    assert_eq!(harness.remote.read("file"), ORIGINAL);
    assert_eq!(harness.remote.read("file (1)"), content(3_000_000, 7));

    // An approval for a different version of the file is not an approval.
    harness.events.lock().unwrap().clear();
    let stale = Stamp {
        size: 1,
        modified_ms: 1,
    };
    harness
        .engine
        .retry("t", Some((Overwrite, Some(stale))))
        .await
        .unwrap();
    assert_eq!(
        harness.finished("t").await.error_kind,
        Some(ErrorKind::Changed)
    );
    assert_eq!(harness.remote.read("file"), ORIGINAL);

    harness.events.lock().unwrap().clear();
    harness
        .engine
        .retry("t", Some((Overwrite, None)))
        .await
        .unwrap();
    assert_eq!(harness.finished("t").await.status, Committed);
    assert_eq!(harness.remote.read("file"), content(3_000_000, 7));
}

#[tokio::test]
async fn refuses_to_replace_without_atomic_rename_support() {
    let harness = Harness::new();
    replacement(&harness, true);
    harness.server.set(|faults| faults.posix_rename = false);
    start(&harness, true).await;
    let failed = harness.finished("t").await;
    assert_eq!(failed.error_kind, Some(ErrorKind::NoAtomicReplace));
    assert!(failed.error.unwrap().contains("posix-rename"));
    assert_untouched(&harness, true);
    assert_eq!(harness.server.logged("Write"), 0);

    // New files and copies never need to replace anything.
    harness.upload("both", "file", Rename).await;
    assert_eq!(harness.finished("both").await.status, Committed);
    harness.local.write("new", b"new");
    harness.upload("new", "new", Overwrite).await;
    assert_eq!(harness.finished("new").await.status, Committed);
    assert_eq!(harness.remote.read("file"), ORIGINAL);
}

#[tokio::test]
async fn replacing_preserves_permissions() {
    for (upload, wanted) in [(true, 0o640), (true, 0o4755), (false, 0o750)] {
        let harness = Harness::new();
        replacement(&harness, upload);
        let destination = if upload {
            &harness.remote
        } else {
            &harness.local
        };
        set_mode(&destination.path("file"), wanted);
        start(&harness, upload).await;
        assert_eq!(harness.finished("t").await.status, Committed);
        assert_eq!(mode(&destination.path("file")), wanted);
    }
}

#[tokio::test]
async fn overwriting_a_link_changes_its_target_and_keeps_the_link() {
    for upload in [true, false] {
        let harness = Harness::new();
        let (source, destination) = if upload {
            (&harness.local, &harness.remote)
        } else {
            (&harness.remote, &harness.local)
        };
        source.write("file", b"new");
        destination.write("target", ORIGINAL);
        symlink("target", destination.path("file")).unwrap();
        start(&harness, upload).await;
        assert_eq!(harness.finished("t").await.status, Committed);
        assert!(
            std::fs::symlink_metadata(destination.path("file"))
                .unwrap()
                .is_symlink()
        );
        assert_eq!(destination.read("target"), b"new");

        std::fs::remove_file(destination.path("target")).unwrap();
        harness.events.lock().unwrap().clear();
        harness.engine.clear_completed().await;
        start(&harness, upload).await;
        let dangling = harness.finished("t").await;
        assert_eq!(dangling.error_kind, Some(ErrorKind::Unsupported));
        assert_eq!(destination.names(), ["file"]);
    }
}

#[tokio::test]
async fn runs_at_most_two_transfers_per_host() {
    let harness = Harness::new();
    let gate = harness.server.gate(Op::Write, 0);
    for index in 0..5 {
        let name = format!("file{index}");
        harness.local.write(&name, b"data");
        harness.upload(&name, &name, Prompt).await;
    }
    gate.wait().await;
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    let count = |status: TransferStatus| {
        let engine = &harness.engine;
        async move {
            engine
                .list_progress()
                .await
                .iter()
                .filter(|progress| progress.status == status)
                .count()
        }
    };
    assert_eq!(count(Running).await, 2);
    assert_eq!(count(Queued).await, 3);
    gate.release();
    for index in 0..5 {
        let name = format!("file{index}");
        assert_eq!(harness.finished(&name).await.status, Committed);
    }
    assert_eq!(count(Committed).await, 5);
}

#[tokio::test]
async fn a_changed_limit_decides_what_starts_next() {
    let harness = Harness::new();
    let running = || async {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let progress = harness.engine.list_progress().await;
        progress.iter().filter(|p| p.status == Running).count()
    };
    let queue = |batch: &'static str| {
        let harness = &harness;
        async move {
            let names: Vec<String> = (0..4).map(|index| format!("{batch}{index}")).collect();
            for name in &names {
                harness.local.write(name, b"data");
                harness.upload(name, name, Prompt).await;
            }
            names
        }
    };

    let gate = harness.server.gate(Op::Write, 0);
    let first = queue("first").await;
    gate.wait().await;
    assert_eq!(running().await, 2);
    harness.engine.set_per_host(3);
    assert_eq!(running().await, 3);
    // Lowering leaves what runs alone and applies from then on.
    harness.engine.set_per_host(1);
    assert_eq!(running().await, 3);
    gate.release();
    for name in &first {
        assert_eq!(harness.finished(name).await.status, Committed);
    }

    let gate = harness.server.gate(Op::Write, 0);
    let second = queue("second").await;
    gate.wait().await;
    assert_eq!(running().await, 1);
    // Out of range values are bounded, so the queue can never stall.
    harness.engine.set_per_host(0);
    gate.release();
    for name in &second {
        assert_eq!(harness.finished(name).await.status, Committed);
    }
}

#[tokio::test]
async fn folders_and_missing_sources_fail_without_creating_anything() {
    let harness = Harness::new();
    std::fs::create_dir(harness.local.path("folder")).unwrap();
    harness.upload("folder", "folder", Prompt).await;
    harness.upload("absent", "absent", Prompt).await;
    assert_eq!(
        harness.finished("folder").await.error_kind,
        Some(ErrorKind::Unsupported)
    );
    assert_eq!(
        harness.finished("absent").await.error_kind,
        Some(ErrorKind::NotFound)
    );
    assert!(harness.remote.names().is_empty());
}
