//! Editor open and save against an in-process SFTP server.
#![cfg(unix)]

mod support;

use std::os::unix::fs::symlink;
use std::time::Duration;

use slopssh_core::file_transfer::editor::{
    self, Document, MAX_EDIT_SIZE, SaveMode, SaveOutcome, SaveRequest,
};
use slopssh_core::file_transfer::endpoint::Result;
use slopssh_core::file_transfer::error::ErrorKind;
use slopssh_core::file_transfer::journal::{Journal, Owner};
use slopssh_core::file_transfer::sftp::Remote;
use support::{Op, Server, TempDir};

struct Editor {
    server: Server,
    remote: Remote,
    files: TempDir,
    state: TempDir,
}

impl Editor {
    async fn new() -> Self {
        Self::with(Server::new()).await
    }

    async fn with(server: Server) -> Self {
        let remote = Remote::new(server.stream().await, Duration::from_secs(10))
            .await
            .unwrap();
        Self {
            server,
            remote,
            files: TempDir::new(),
            state: TempDir::new(),
        }
    }

    async fn open(&self, name: &str) -> Result<Document> {
        editor::open(&self.remote, &self.files.path(name)).await
    }

    async fn save(
        &self,
        name: &str,
        text: &str,
        opened: &Document,
        mode: SaveMode,
    ) -> Result<SaveOutcome> {
        let journal = Journal::new(self.state.0.join("journal.json"));
        let result = editor::save(
            &self.remote,
            &journal,
            &Owner::default(),
            SaveRequest {
                path: &self.files.path(name),
                text,
                format: opened.format,
                baseline: &opened.version,
                mode,
            },
        )
        .await;
        assert!(journal.abandoned().await.unwrap().is_empty());
        result
    }
}

#[tokio::test]
async fn saves_with_the_original_encoding_and_line_endings() {
    let editor = Editor::new().await;
    editor
        .files
        .write("ünï.conf", b"\xEF\xBB\xBFone\r\ntwo\r\n");
    let opened = editor.open("ünï.conf").await.unwrap();
    assert_eq!(opened.text, "one\ntwo\n");
    let saved = editor
        .save("ünï.conf", "one\nchanged\n", &opened, SaveMode::Check)
        .await
        .unwrap();
    let SaveOutcome::Saved { path, version } = saved else {
        panic!("{saved:?}");
    };
    assert_eq!(path, editor.files.path("ünï.conf"));
    assert_eq!(
        editor.files.read("ünï.conf"),
        b"\xEF\xBB\xBFone\r\nchanged\r\n"
    );
    // The returned version is the baseline of the next save.
    assert_eq!(version, editor.open("ünï.conf").await.unwrap().version);
    assert_eq!(editor.files.names(), ["ünï.conf"]);
}

#[tokio::test]
async fn detects_a_change_that_keeps_size_and_time() {
    let editor = Editor::new().await;
    let path = editor.files.write("file", b"aaaa");
    let opened = editor.open("file").await.unwrap();
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    editor.files.write("file", b"bbbb");
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified)
        .unwrap();

    let outcome = editor
        .save("file", "mine", &opened, SaveMode::Check)
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        SaveOutcome::Conflict { current: Some(_) }
    ));
    assert_eq!(editor.files.read("file"), b"bbbb");

    let copy = editor
        .save("file", "mine", &opened, SaveMode::Copy)
        .await
        .unwrap();
    assert!(matches!(copy, SaveOutcome::Saved { path, .. } if path.ends_with("file (1)")));
    assert_eq!(editor.files.read("file"), b"bbbb");
    assert_eq!(editor.files.read("file (1)"), b"mine");

    editor
        .save("file", "mine", &opened, SaveMode::Overwrite)
        .await
        .unwrap();
    assert_eq!(editor.files.read("file"), b"mine");
}

#[tokio::test]
async fn a_deleted_file_is_a_conflict_until_overwritten() {
    let editor = Editor::new().await;
    editor.files.write("file", b"text");
    let opened = editor.open("file").await.unwrap();
    std::fs::remove_file(editor.files.path("file")).unwrap();
    let outcome = editor
        .save("file", "mine", &opened, SaveMode::Check)
        .await
        .unwrap();
    assert!(matches!(outcome, SaveOutcome::Conflict { current: None }));
    assert!(editor.files.names().is_empty());
    editor
        .save("file", "mine", &opened, SaveMode::Overwrite)
        .await
        .unwrap();
    assert_eq!(editor.files.read("file"), b"mine");
}

#[tokio::test]
async fn a_change_during_the_save_is_reported_and_kept() {
    let editor = Editor::new().await;
    editor.files.write("file", b"text");
    let opened = editor.open("file").await.unwrap();
    let gate = editor.server.gate(Op::Fsync, 0);
    let edit = async {
        gate.wait().await;
        editor.files.write("file", b"a newer version");
        gate.release();
    };
    let (outcome, ()) = tokio::join!(
        editor.save("file", "mine", &opened, SaveMode::Check),
        edit
    );
    assert!(matches!(
        outcome.unwrap(),
        SaveOutcome::Conflict { current: Some(_) }
    ));
    assert_eq!(editor.files.read("file"), b"a newer version");
    assert_eq!(editor.files.names(), ["file"]);
}

#[tokio::test]
async fn failed_saves_keep_the_original() {
    for fault in 0..3 {
        let server = Server::new();
        server.set(|faults| match fault {
            0 => faults.write_limit = Some(10),
            1 => faults.deny_rename = true,
            _ => faults.posix_rename = false,
        });
        let editor = Editor::with(server).await;
        editor.files.write("file", b"original");
        let opened = editor.open("file").await.unwrap();
        let text = "x".repeat(100_000);
        let error = editor
            .save("file", &text, &opened, SaveMode::Check)
            .await
            .unwrap_err();
        if fault == 2 {
            assert_eq!(error.kind, ErrorKind::NoAtomicReplace);
        }
        assert_eq!(editor.files.read("file"), b"original");
        assert_eq!(editor.files.names(), ["file"]);
    }
}

#[tokio::test]
async fn saving_through_a_link_keeps_the_link() {
    let editor = Editor::new().await;
    editor.files.write("target", b"old");
    symlink("target", editor.files.path("link")).unwrap();
    let opened = editor.open("link").await.unwrap();
    assert_eq!(opened.link_target.as_deref(), Some("target"));
    editor
        .save("link", "new", &opened, SaveMode::Check)
        .await
        .unwrap();
    assert!(
        std::fs::symlink_metadata(editor.files.path("link"))
            .unwrap()
            .is_symlink()
    );
    assert_eq!(editor.files.read("target"), b"new");
}

#[tokio::test]
async fn refuses_binary_undecodable_oversized_and_special_files() {
    let editor = Editor::new().await;
    editor.files.write("binary", b"a\0b");
    editor.files.write("latin1", b"caf\xe9");
    std::fs::File::create(editor.files.path("huge"))
        .unwrap()
        .set_len(MAX_EDIT_SIZE + 1)
        .unwrap();
    std::fs::create_dir(editor.files.path("folder")).unwrap();
    for name in ["binary", "latin1", "huge", "folder"] {
        let error = editor.open(name).await.unwrap_err();
        assert_eq!(error.kind, ErrorKind::Unsupported, "{name}: {error}");
    }
    assert_eq!(
        editor.open("absent").await.unwrap_err().kind,
        ErrorKind::NotFound
    );
    assert!(editor.server.logged("Read") < 10, "the huge file was never read");
}
