//! An SFTP channel dedicated to one operation, so that a long copy never blocks
//! browsing or other transfers.

use std::collections::VecDeque;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use russh::client::Handle;
use russh_sftp::client::RawSftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{FileAttributes, FileType, OpenFlags, Packet, StatusCode};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::endpoint::{CHUNK_SIZE, ChunkReader, ChunkWriter, Endpoint, Kind, Meta, Result};
use super::error::{ErrorKind, TransferError};
use crate::ssh::connection::ClientHandler;

/// Requests kept in flight per file.
const WINDOW: usize = 8;
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const POSIX_RENAME: &str = "posix-rename@openssh.com";
const FSYNC: &str = "fsync@openssh.com";

pub trait SftpStream: AsyncRead + AsyncWrite + Unpin + Send + 'static {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> SftpStream for T {}

/// Opens a fresh SFTP byte stream. Called again for every attempt, so a retry
/// uses the current connection.
#[async_trait]
pub trait Connector: Send + Sync {
    async fn open(&self) -> Result<Box<dyn SftpStream>>;
}

pub type SshHandle = Arc<Handle<ClientHandler>>;

type HandleLookup =
    Box<dyn Fn() -> Pin<Box<dyn Future<Output = Option<SshHandle>> + Send>> + Send + Sync>;

/// Opens channels on whatever connection the lookup returns at that moment.
pub struct SshConnector {
    lookup: HandleLookup,
}

impl SshConnector {
    pub fn new<F>(lookup: impl Fn() -> F + Send + Sync + 'static) -> Self
    where
        F: Future<Output = Option<SshHandle>> + Send + 'static,
    {
        Self {
            lookup: Box::new(move || Box::pin(lookup())),
        }
    }
}

#[async_trait]
impl Connector for SshConnector {
    async fn open(&self) -> Result<Box<dyn SftpStream>> {
        let handle = (self.lookup)()
            .await
            .ok_or_else(|| TransferError::new(ErrorKind::Lost, "Not connected to this host"))?;
        open_channel(&handle).await
    }
}

/// Opens an `sftp` subsystem channel on an established SSH connection.
pub async fn open_channel(handle: &Handle<ClientHandler>) -> Result<Box<dyn SftpStream>> {
    let lost = |step: &str, error: russh::Error| {
        TransferError::new(ErrorKind::Lost, format!("{step}: {error}"))
    };
    let open = async {
        let channel = handle
            .channel_open_session()
            .await
            .map_err(|error| lost("Cannot open an SFTP channel", error))?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(|error| lost("Cannot start SFTP", error))?;
        Ok::<Box<dyn SftpStream>, TransferError>(Box::new(channel.into_stream()))
    };
    tokio::time::timeout(Duration::from_secs(30), open)
        .await
        .map_err(|_| TransferError::new(ErrorKind::Lost, "Timed out opening an SFTP channel"))?
}

/// Reports end of stream so pending requests fail at once instead of timing out.
struct Watched {
    stream: Box<dyn SftpStream>,
    lost: watch::Sender<bool>,
}

impl AsyncRead for Watched {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let wanted = buf.remaining() > 0;
        let poll = Pin::new(&mut self.stream).poll_read(cx, buf);
        match &poll {
            Poll::Ready(Err(_)) => {
                self.lost.send_replace(true);
            }
            Poll::Ready(Ok(())) if wanted && buf.filled().len() == before => {
                self.lost.send_replace(true);
            }
            _ => {}
        }
        poll
    }
}

impl AsyncWrite for Watched {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

fn convert(error: SftpError) -> TransferError {
    match error {
        SftpError::Status(status) => {
            let kind = match status.status_code {
                StatusCode::NoSuchFile => ErrorKind::NotFound,
                StatusCode::PermissionDenied => ErrorKind::Permission,
                StatusCode::NoConnection | StatusCode::ConnectionLost => ErrorKind::Lost,
                _ => ErrorKind::Other,
            };
            let mut message = format!("Server reported: {}", status.error_message);
            if status.status_code == StatusCode::Failure && status.error_message == "Failure" {
                message.push_str(" (the disk or quota may be full)");
            }
            TransferError::new(kind, message)
        }
        SftpError::Timeout => TransferError::new(ErrorKind::Lost, "The server stopped answering"),
        other @ (SftpError::Limited(_) | SftpError::UnexpectedPacket) => {
            TransferError::other(format!("SFTP protocol error: {other}"))
        }
        other => TransferError::new(ErrorKind::Lost, format!("SFTP connection failed: {other}")),
    }
}

fn meta(attrs: &FileAttributes) -> Meta {
    let kind = match attrs.permissions.map(|_| attrs.file_type()) {
        Some(FileType::Dir) => Kind::Directory,
        Some(FileType::Symlink) => Kind::Symlink,
        Some(FileType::Other) => Kind::Other,
        Some(FileType::File) | None => Kind::File,
    };
    Meta {
        kind,
        size: attrs.size.unwrap_or(0),
        modified_ms: u64::from(attrs.mtime.unwrap_or(0)) * 1000,
        mode: attrs.permissions.map(|bits| bits & 0o7777),
        uid: attrs.uid,
        gid: attrs.gid,
    }
}

#[derive(Clone)]
pub struct Remote {
    session: Arc<RawSftpSession>,
    lost: watch::Receiver<bool>,
    posix_rename: bool,
    fsync: bool,
}

impl Remote {
    pub async fn new(stream: Box<dyn SftpStream>, timeout: Duration) -> Result<Self> {
        let (sender, lost) = watch::channel(false);
        let session = RawSftpSession::new(Watched {
            stream,
            lost: sender,
        });
        session.set_timeout(timeout.as_secs().max(1));
        let mut remote = Self {
            session: Arc::new(session),
            lost,
            posix_rename: false,
            fsync: false,
        };
        let version = remote.call(remote.session.init()).await?;
        let has = |name: &str| version.extensions.get(name).is_some_and(|v| v == "1");
        remote.posix_rename = has(POSIX_RENAME);
        remote.fsync = has(FSYNC);
        Ok(remote)
    }

    pub async fn connect(connector: &dyn Connector, timeout: Duration) -> Result<Self> {
        Self::new(connector.open().await?, timeout).await
    }

    /// Runs one request, failing as soon as the stream ends.
    async fn call<T>(
        &self,
        request: impl Future<Output = std::result::Result<T, SftpError>>,
    ) -> Result<T> {
        let mut lost = self.lost.clone();
        tokio::select! {
            biased;
            result = request => result.map_err(convert),
            _ = lost.wait_for(|lost| *lost) => {
                Err(TransferError::new(ErrorKind::Lost, "The connection to the server was lost"))
            }
        }
    }

    pub async fn canonicalize(&self, path: &str) -> Result<String> {
        let name = self.call(self.session.realpath(path)).await?;
        name.files
            .first()
            .map(|file| file.filename.clone())
            .ok_or_else(|| TransferError::other("The server returned no path"))
    }

    fn found(result: Result<russh_sftp::protocol::Attrs>, path: &str) -> Result<Option<Meta>> {
        match result {
            Ok(reply) => Ok(Some(meta(&reply.attrs))),
            Err(error) if error.kind == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.context(path)),
        }
    }
}

/// The offset of a read in flight and its result.
type PendingRead = (u64, JoinHandle<Result<Option<Vec<u8>>>>);

struct RemoteReader {
    remote: Remote,
    handle: String,
    next_offset: u64,
    size_hint: u64,
    pending: VecDeque<PendingRead>,
    done: bool,
}

impl Remote {
    /// Reads at an offset; `None` means end of file.
    async fn read_at(&self, handle: &str, offset: u64, len: usize) -> Result<Option<Vec<u8>>> {
        let request = async {
            match self.session.read(handle, offset, len as u32).await {
                Ok(data) => Ok(Some(data.data)),
                Err(SftpError::Status(status)) if status.status_code == StatusCode::Eof => Ok(None),
                Err(error) => Err(error),
            }
        };
        self.call(request).await
    }

    /// Closes a handle that is no longer needed, without blocking the caller.
    fn discard_handle(&self, handle: String) {
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let session = self.session.clone();
            runtime.spawn(async move {
                let _ = session.close(handle).await;
            });
        }
    }
}

#[async_trait]
impl ChunkReader for RemoteReader {
    async fn next(&mut self) -> Result<Option<Vec<u8>>> {
        if self.done {
            return Ok(None);
        }
        while self.pending.len() < WINDOW
            && (self.next_offset < self.size_hint || self.pending.is_empty())
        {
            let (remote, handle) = (self.remote.clone(), self.handle.clone());
            let offset = self.next_offset;
            self.pending.push_back((
                offset,
                tokio::spawn(async move { remote.read_at(&handle, offset, CHUNK_SIZE).await }),
            ));
            self.next_offset += CHUNK_SIZE as u64;
        }
        let Some((offset, task)) = self.pending.pop_front() else {
            return Ok(None);
        };
        let first = task
            .await
            .map_err(|error| TransferError::other(error.to_string()))??;
        let Some(mut data) = first.filter(|data| !data.is_empty()) else {
            self.done = true;
            return Ok(None);
        };
        // Servers may return less than requested before the end of the file.
        while data.len() < CHUNK_SIZE {
            let at = offset + data.len() as u64;
            match self
                .remote
                .read_at(&self.handle, at, CHUNK_SIZE - data.len())
                .await?
            {
                Some(more) if !more.is_empty() => data.extend(more),
                _ => {
                    self.done = true;
                    break;
                }
            }
        }
        Ok(Some(data))
    }
}

impl Drop for RemoteReader {
    fn drop(&mut self) {
        for (_, task) in &self.pending {
            task.abort();
        }
        self.remote.discard_handle(std::mem::take(&mut self.handle));
    }
}

struct RemoteWriter {
    remote: Remote,
    handle: Option<String>,
    offset: u64,
    pending: VecDeque<JoinHandle<Result<()>>>,
}

impl RemoteWriter {
    async fn reap(&mut self) -> Result<()> {
        if let Some(task) = self.pending.pop_front() {
            task.await
                .map_err(|error| TransferError::other(error.to_string()))??;
        }
        Ok(())
    }
}

#[async_trait]
impl ChunkWriter for RemoteWriter {
    async fn write(&mut self, data: Vec<u8>) -> Result<()> {
        let Some(handle) = self.handle.clone() else {
            return Err(TransferError::other("The remote file is closed"));
        };
        for chunk in data.chunks(CHUNK_SIZE) {
            if self.pending.len() >= WINDOW {
                self.reap().await?;
            }
            let (remote, handle, chunk) = (self.remote.clone(), handle.clone(), chunk.to_vec());
            let offset = self.offset;
            self.offset += chunk.len() as u64;
            self.pending.push_back(tokio::spawn(async move {
                remote
                    .call(remote.session.write(handle, offset, chunk))
                    .await
                    .map(|_| ())
            }));
        }
        Ok(())
    }

    async fn finish(mut self: Box<Self>) -> Result<()> {
        while !self.pending.is_empty() {
            self.reap().await?;
        }
        let Some(handle) = self.handle.clone() else {
            return Err(TransferError::other("The remote file is closed"));
        };
        if self.remote.fsync {
            self.remote
                .call(self.remote.session.fsync(handle.as_str()))
                .await
                .map_err(|error| error.context("Sync failed"))?;
        }
        self.handle = None;
        self.remote
            .call(self.remote.session.close(handle))
            .await
            .map_err(|error| error.context("Close failed"))?;
        Ok(())
    }

    async fn abort(mut self: Box<Self>) {
        // Let writes already on the wire settle before closing the handle.
        while !self.pending.is_empty() {
            if let Err(error) = self.reap().await {
                tracing::debug!(%error, "Write failed while aborting");
            }
        }
        if let Some(handle) = self.handle.take()
            && let Err(error) = self.remote.call(self.remote.session.close(handle)).await
        {
            tracing::debug!(%error, "Close failed while aborting");
        }
    }
}

impl Drop for RemoteWriter {
    fn drop(&mut self) {
        for task in &self.pending {
            task.abort();
        }
        if let Some(handle) = self.handle.take() {
            self.remote.discard_handle(handle);
        }
    }
}

fn wire_string(value: &str, into: &mut Vec<u8>) {
    into.extend_from_slice(&(value.len() as u32).to_be_bytes());
    into.extend_from_slice(value.as_bytes());
}

#[async_trait]
impl Endpoint for Remote {
    fn is_local(&self) -> bool {
        false
    }

    async fn lstat(&self, path: &str) -> Result<Option<Meta>> {
        Self::found(self.call(self.session.lstat(path)).await, path)
    }

    async fn stat(&self, path: &str) -> Result<Option<Meta>> {
        Self::found(self.call(self.session.stat(path)).await, path)
    }

    async fn read_link(&self, path: &str) -> Result<String> {
        let name = self.call(self.session.readlink(path)).await?;
        name.files
            .first()
            .map(|file| file.filename.clone())
            .ok_or_else(|| TransferError::other("The server returned no link target"))
    }

    async fn open_read(&self, path: &str, size_hint: u64) -> Result<Box<dyn ChunkReader>> {
        let handle = self
            .call(
                self.session
                    .open(path, OpenFlags::READ, FileAttributes::empty()),
            )
            .await
            .map_err(|error| error.context(format!("Cannot open {path}")))?
            .handle;
        Ok(Box::new(RemoteReader {
            remote: self.clone(),
            handle,
            next_offset: 0,
            size_hint,
            pending: VecDeque::new(),
            done: false,
        }))
    }

    async fn create_new(&self, path: &str, private: bool) -> Result<Box<dyn ChunkWriter>> {
        let mut attrs = FileAttributes::empty();
        if private {
            attrs.permissions = Some(0o600);
        }
        let flags = OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE;
        let handle = self
            .call(self.session.open(path, flags, attrs))
            .await
            .map_err(|error| error.context(format!("Cannot create {path}")))?
            .handle;
        Ok(Box::new(RemoteWriter {
            remote: self.clone(),
            handle: Some(handle),
            offset: 0,
            pending: VecDeque::new(),
        }))
    }

    async fn copy_attributes(&self, path: &str, from: &Meta) -> Result<()> {
        // Ownership first: changing it clears setuid and setgid bits.
        if from.uid.is_some() && from.gid.is_some() {
            let mut owner = FileAttributes::empty();
            owner.uid = from.uid;
            owner.gid = from.gid;
            if let Err(error) = self.call(self.session.setstat(path, owner)).await {
                tracing::debug!(%error, "Keeping the current owner of a replaced file");
            }
        }
        if let Some(mode) = from.mode {
            let mut permissions = FileAttributes::empty();
            permissions.permissions = Some(mode);
            self.call(self.session.setstat(path, permissions))
                .await
                .map_err(|error| error.context("Cannot preserve permissions"))?;
        }
        Ok(())
    }

    fn can_replace(&self) -> bool {
        self.posix_rename
    }

    async fn replace(&self, from: &str, to: &str) -> Result<()> {
        let mut data = Vec::new();
        wire_string(from, &mut data);
        wire_string(to, &mut data);
        let reply = self.call(self.session.extended(POSIX_RENAME, data)).await?;
        match reply {
            Packet::Status(status) if status.status_code == StatusCode::Ok => Ok(()),
            Packet::Status(status) => {
                Err(convert(SftpError::Status(status)).context(format!("Cannot replace {to}")))
            }
            _ => Err(TransferError::other("Unexpected reply to rename")),
        }
    }

    /// Plain SFTP rename fails when the target exists, which is what we want.
    async fn rename_new(&self, from: &str, to: &str) -> Result<()> {
        self.call(self.session.rename(from, to))
            .await
            .map(|_| ())
            .map_err(|error| error.context(format!("Cannot create {to}")))
    }

    async fn remove_file(&self, path: &str) -> Result<()> {
        self.call(self.session.remove(path))
            .await
            .map(|_| ())
            .map_err(|error| error.context(format!("Cannot remove {path}")))
    }
}
