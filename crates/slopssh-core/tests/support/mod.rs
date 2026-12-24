//! An in-process SFTP server over real files in a temporary directory, with
//! fault injection at chosen operations.
#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh_sftp::protocol::{
    Attrs, Data, ExtendedReply, File, FileAttributes, Handle, Name, OpenFlags, Packet, SftpHandle,
    Status, StatusCode, Version,
};
use sha2::{Digest, Sha256};
use slopssh_core::file_transfer::endpoint::Result;
use slopssh_core::file_transfer::engine::{NewTransfer, TransferEngine};
use slopssh_core::file_transfer::journal::Journal;
use slopssh_core::file_transfer::progress::{
    ConflictResolution, TransferDirection, TransferProgress, TransferRequest, TransferStatus,
};
use slopssh_core::file_transfer::sftp::{Connector, SftpStream};
use tokio::sync::{Notify, Semaphore, watch};

pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new() -> Self {
        let path = std::env::temp_dir().join(format!("slopssh-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        Self(std::fs::canonicalize(path).unwrap())
    }

    pub fn path(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }

    pub fn write(&self, name: &str, data: &[u8]) -> String {
        std::fs::write(self.0.join(name), data).unwrap();
        self.path(name)
    }

    pub fn read(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.0.join(name)).unwrap()
    }

    /// Sorted file names, to prove that nothing was left behind.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn sha(data: &[u8]) -> Vec<u8> {
    Sha256::digest(data).to_vec()
}

/// Deterministic, non-repeating content.
pub fn content(length: usize, seed: u64) -> Vec<u8> {
    let mut state = seed | 1;
    (0..length)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Open,
    Read,
    Write,
    Fsync,
    Rename,
}

/// Pauses the server at an operation until the test lets it continue.
#[derive(Default)]
pub struct Gate {
    reached: Notify,
    released: Option<Semaphore>,
}

impl Gate {
    pub async fn wait(&self) {
        tokio::time::timeout(Duration::from_secs(20), self.reached.notified())
            .await
            .expect("the server never reached the gate");
    }

    pub fn release(&self) {
        self.released.as_ref().unwrap().add_permits(1_000_000);
    }
}

pub struct Faults {
    pub posix_rename: bool,
    pub write_limit: Option<u64>,
    pub deny_create: bool,
    pub deny_rename: bool,
    pub deny_setstat: bool,
    /// Returns at most this many bytes per read.
    pub short_read: Option<usize>,
    /// Advertises `limits@openssh.com` with this read and write length.
    pub request_limit: Option<u64>,
    gate: Option<(Op, u32, Arc<Gate>)>,
    pub log: Vec<String>,
}

impl Default for Faults {
    fn default() -> Self {
        Self {
            posix_rename: true,
            write_limit: None,
            deny_create: false,
            deny_rename: false,
            deny_setstat: false,
            short_read: None,
            request_limit: None,
            gate: None,
            log: Vec::new(),
        }
    }
}

#[derive(Clone)]
pub struct Server {
    pub faults: Arc<Mutex<Faults>>,
    cut: Arc<watch::Sender<bool>>,
}

impl Server {
    pub fn new() -> Self {
        Self {
            faults: Arc::default(),
            cut: Arc::new(watch::channel(false).0),
        }
    }

    pub fn set(&self, change: impl FnOnce(&mut Faults)) {
        change(&mut self.faults.lock().unwrap());
    }

    /// Arms a gate that closes after `skip` matching operations.
    pub fn gate(&self, op: Op, skip: u32) -> Arc<Gate> {
        let gate = Arc::new(Gate {
            reached: Notify::new(),
            released: Some(Semaphore::new(0)),
        });
        self.set(|faults| faults.gate = Some((op, skip, gate.clone())));
        gate
    }

    /// Drops every connection, like a dead network.
    pub fn cut(&self) {
        self.cut.send_replace(true);
    }

    pub fn restore(&self) {
        self.cut.send_replace(false);
    }

    pub fn logged(&self, prefix: &str) -> usize {
        self.faults
            .lock()
            .unwrap()
            .log
            .iter()
            .filter(|line| line.starts_with(prefix))
            .count()
    }

    pub async fn stream(&self) -> Box<dyn SftpStream> {
        let (client, mut near) = tokio::io::duplex(1 << 16);
        let (mut far, server) = tokio::io::duplex(1 << 16);
        let mut cut = self.cut.subscribe();
        tokio::spawn(async move {
            tokio::select! {
                _ = cut.wait_for(|cut| *cut) => {}
                _ = tokio::io::copy_bidirectional(&mut near, &mut far) => {}
            }
        });
        let handler = Session {
            server: self.clone(),
            handles: HashMap::new(),
            next: 0,
            written: 0,
        };
        russh_sftp::server::run(server, handler).await;
        Box::new(client)
    }
}

#[async_trait::async_trait]
impl Connector for Server {
    async fn open(&self) -> Result<Box<dyn SftpStream>> {
        Ok(self.stream().await)
    }
}

pub struct Session {
    server: Server,
    handles: HashMap<SftpHandle, std::fs::File>,
    next: u64,
    written: u64,
}

fn status(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: "Ok".into(),
        language_tag: "en-US".into(),
    }
}

fn code(error: std::io::Error) -> StatusCode {
    match error.kind() {
        std::io::ErrorKind::NotFound => StatusCode::NoSuchFile,
        std::io::ErrorKind::PermissionDenied => StatusCode::PermissionDenied,
        _ => StatusCode::Failure,
    }
}

fn attributes(metadata: std::fs::Metadata) -> FileAttributes {
    FileAttributes::from(&metadata)
}

fn apply(path: &Path, attrs: &FileAttributes) -> std::result::Result<(), StatusCode> {
    if let Some(mode) = attrs.permissions {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode & 0o7777))
            .map_err(code)?;
    }
    Ok(())
}

fn take_string(data: &mut &[u8]) -> String {
    let (length, rest) = data.split_at(4);
    let (value, rest) = rest.split_at(u32::from_be_bytes(length.try_into().unwrap()) as usize);
    *data = rest;
    String::from_utf8(value.to_vec()).unwrap()
}

impl Session {
    async fn reach(&self, op: Op, what: &str) {
        let gate = {
            let mut faults = self.server.faults.lock().unwrap();
            faults.log.push(format!("{op:?} {what}"));
            match &mut faults.gate {
                Some((wanted, skip, gate)) if *wanted == op => {
                    if *skip > 0 {
                        *skip -= 1;
                        None
                    } else {
                        Some(gate.clone())
                    }
                }
                _ => None,
            }
        };
        if let Some(gate) = gate {
            gate.reached.notify_one();
            let _permit = gate.released.as_ref().unwrap().acquire().await.unwrap();
        }
    }

    fn file(&mut self, handle: &SftpHandle) -> std::result::Result<&mut std::fs::File, StatusCode> {
        self.handles.get_mut(handle).ok_or(StatusCode::Failure)
    }
}

impl russh_sftp::server::Handler for Session {
    type Error = StatusCode;

    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }

    async fn init(
        &mut self,
        _version: u32,
        _extensions: HashMap<String, String>,
    ) -> std::result::Result<Version, StatusCode> {
        let mut version = Version::new();
        version
            .extensions
            .insert("fsync@openssh.com".into(), "1".into());
        if self.server.faults.lock().unwrap().posix_rename {
            version
                .extensions
                .insert("posix-rename@openssh.com".into(), "1".into());
        }
        if self.server.faults.lock().unwrap().request_limit.is_some() {
            version
                .extensions
                .insert("limits@openssh.com".into(), "1".into());
        }
        Ok(version)
    }

    async fn open(
        &mut self,
        id: u32,
        filename: String,
        pflags: OpenFlags,
        attrs: FileAttributes,
    ) -> std::result::Result<Handle, StatusCode> {
        self.reach(Op::Open, &filename).await;
        let writing = pflags.contains(OpenFlags::WRITE);
        if writing && self.server.faults.lock().unwrap().deny_create {
            return Err(StatusCode::PermissionDenied);
        }
        let mut options = std::fs::OpenOptions::new();
        options
            .read(pflags.contains(OpenFlags::READ))
            .write(writing);
        if pflags.contains(OpenFlags::EXCLUDE) {
            options.create_new(true);
        } else {
            options
                .create(pflags.contains(OpenFlags::CREATE))
                .truncate(pflags.contains(OpenFlags::TRUNCATE));
        }
        if let Some(mode) = attrs.permissions {
            options.mode(mode & 0o7777);
        }
        let file = options.open(filename).map_err(code)?;
        self.next += 1;
        // Handles are opaque bytes: these are not valid UTF-8.
        let handle = SftpHandle::from(&[0xff, 0x00, self.next as u8]);
        self.handles.insert(handle.clone(), file);
        Ok(Handle { id, handle })
    }

    async fn close(
        &mut self,
        id: u32,
        handle: SftpHandle,
    ) -> std::result::Result<Status, StatusCode> {
        self.handles.remove(&handle).ok_or(StatusCode::Failure)?;
        Ok(status(id))
    }

    async fn read(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        len: u32,
    ) -> std::result::Result<Data, StatusCode> {
        self.reach(Op::Read, &offset.to_string()).await;
        let short = self.server.faults.lock().unwrap().short_read;
        let file = self.file(&handle)?;
        file.seek(SeekFrom::Start(offset)).map_err(code)?;
        let mut data = vec![0; short.map_or(len as usize, |short| short.min(len as usize))];
        let read = file.read(&mut data).map_err(code)?;
        if read == 0 {
            return Err(StatusCode::Eof);
        }
        data.truncate(read);
        Ok(Data { id, data })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> std::result::Result<Status, StatusCode> {
        self.reach(Op::Write, &offset.to_string()).await;
        self.written += data.len() as u64;
        let limit = self.server.faults.lock().unwrap().write_limit;
        if limit.is_some_and(|limit| self.written > limit) {
            return Err(StatusCode::Failure);
        }
        let file = self.file(&handle)?;
        file.seek(SeekFrom::Start(offset)).map_err(code)?;
        file.write_all(&data).map_err(code)?;
        Ok(status(id))
    }

    async fn stat(&mut self, id: u32, path: String) -> std::result::Result<Attrs, StatusCode> {
        let attrs = attributes(std::fs::metadata(path).map_err(code)?);
        Ok(Attrs { id, attrs })
    }

    async fn lstat(&mut self, id: u32, path: String) -> std::result::Result<Attrs, StatusCode> {
        let attrs = attributes(std::fs::symlink_metadata(path).map_err(code)?);
        Ok(Attrs { id, attrs })
    }

    async fn setstat(
        &mut self,
        id: u32,
        path: String,
        attrs: FileAttributes,
    ) -> std::result::Result<Status, StatusCode> {
        if self.server.faults.lock().unwrap().deny_setstat {
            return Err(StatusCode::PermissionDenied);
        }
        apply(Path::new(&path), &attrs)?;
        Ok(status(id))
    }

    async fn remove(&mut self, id: u32, path: String) -> std::result::Result<Status, StatusCode> {
        std::fs::remove_file(path).map_err(code)?;
        Ok(status(id))
    }

    async fn rename(
        &mut self,
        id: u32,
        oldpath: String,
        newpath: String,
    ) -> std::result::Result<Status, StatusCode> {
        self.reach(Op::Rename, &newpath).await;
        if self.server.faults.lock().unwrap().deny_rename {
            return Err(StatusCode::PermissionDenied);
        }
        // As OpenSSH does it: plain rename never replaces.
        std::fs::hard_link(&oldpath, newpath).map_err(code)?;
        std::fs::remove_file(oldpath).map_err(code)?;
        Ok(status(id))
    }

    async fn readlink(&mut self, id: u32, path: String) -> std::result::Result<Name, StatusCode> {
        let target = std::fs::read_link(path).map_err(code)?;
        Ok(Name {
            id,
            files: vec![File::dummy(target.to_string_lossy())],
        })
    }

    async fn extended(
        &mut self,
        id: u32,
        request: String,
        data: Vec<u8>,
    ) -> std::result::Result<Packet, StatusCode> {
        match request.as_str() {
            "fsync@openssh.com" => {
                self.reach(Op::Fsync, "").await;
                Ok(Packet::Status(status(id)))
            }
            "posix-rename@openssh.com" => {
                let mut rest = data.as_slice();
                let from = take_string(&mut rest);
                let to = take_string(&mut rest);
                self.reach(Op::Rename, &to).await;
                if self.server.faults.lock().unwrap().deny_rename {
                    return Err(StatusCode::PermissionDenied);
                }
                std::fs::rename(from, to).map_err(code)?;
                Ok(Packet::Status(status(id)))
            }
            "limits@openssh.com" => {
                let limit = self.server.faults.lock().unwrap().request_limit;
                let limit = limit.ok_or(StatusCode::OpUnsupported)?;
                let data: Vec<u8> = [256 * 1024, limit, limit, 0]
                    .iter()
                    .flat_map(|value: &u64| value.to_be_bytes())
                    .collect();
                Ok(Packet::ExtendedReply(ExtendedReply { id, data }))
            }
            _ => Err(StatusCode::OpUnsupported),
        }
    }
}

/// An engine with its own journal, plus everything a transfer reported.
pub struct Harness {
    pub server: Server,
    pub engine: TransferEngine,
    pub local: TempDir,
    pub remote: TempDir,
    pub state: TempDir,
    pub events: Arc<Mutex<Vec<TransferProgress>>>,
}

impl Harness {
    pub fn new() -> Self {
        Self::with_limit(2)
    }

    pub fn with_limit(per_host: usize) -> Self {
        let state = TempDir::new();
        let journal = Arc::new(Journal::new(state.0.join("journal.json")));
        Self {
            server: Server::new(),
            engine: TransferEngine::with_options(journal, per_host, Duration::from_secs(10)),
            local: TempDir::new(),
            remote: TempDir::new(),
            state,
            events: Arc::default(),
        }
    }

    pub async fn start(
        &self,
        id: &str,
        direction: TransferDirection,
        source: &str,
        destination: &str,
        policy: ConflictResolution,
    ) {
        let events = self.events.clone();
        self.engine
            .enqueue(NewTransfer {
                request: TransferRequest {
                    id: id.into(),
                    session_id: "session".into(),
                    direction,
                    source_path: source.into(),
                    dest_path: destination.into(),
                    file_size: 0,
                    conflict_resolution: policy,
                    expected: None,
                },
                host: "user@fixture:22".into(),
                connector: Arc::new(self.server.clone()),
                observer: Arc::new(move |progress| events.lock().unwrap().push(progress.clone())),
                temporary_source: false,
            })
            .await
            .unwrap();
    }

    pub async fn upload(&self, id: &str, name: &str, policy: ConflictResolution) {
        let (source, destination) = (self.local.path(name), self.remote.path(name));
        self.start(id, TransferDirection::Upload, &source, &destination, policy)
            .await;
    }

    pub async fn download(&self, id: &str, name: &str, policy: ConflictResolution) {
        let (source, destination) = (self.remote.path(name), self.local.path(name));
        self.start(
            id,
            TransferDirection::Download,
            &source,
            &destination,
            policy,
        )
        .await;
    }

    pub async fn finished(&self, id: &str) -> TransferProgress {
        for _ in 0..3000 {
            if let Some(progress) = self.engine.get_progress(id).await
                && progress.status.is_final()
            {
                // Let a wrongly duplicated report arrive before counting.
                tokio::time::sleep(Duration::from_millis(20)).await;
                assert_eq!(self.final_reports(id), 1, "final state of {id}");
                return progress;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!(
            "{id} never finished: {:?}",
            self.engine.get_progress(id).await
        );
    }

    pub fn final_reports(&self, id: &str) -> usize {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|event| event.id == id && event.status.is_final())
            .count()
    }

    pub fn states(&self, id: &str) -> Vec<TransferStatus> {
        let mut states: Vec<TransferStatus> = self
            .events
            .lock()
            .unwrap()
            .iter()
            .filter(|event| event.id == id)
            .map(|event| event.status.clone())
            .collect();
        states.dedup();
        states
    }

    pub async fn abandoned(&self) -> usize {
        self.engine.journal().abandoned().await.unwrap().len()
    }
}
