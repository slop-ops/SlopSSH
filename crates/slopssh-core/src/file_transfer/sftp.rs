//! An SFTP channel dedicated to one operation, so that a long copy never blocks
//! browsing or other transfers.

use std::collections::VecDeque;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use russh_sftp::client::RawSftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::client::rawsession::PendingWrite;
use russh_sftp::protocol::{FileAttributes, FileType, OpenFlags, Packet, SftpHandle, StatusCode};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::endpoint::{CHUNK_SIZE, ChunkReader, ChunkWriter, Endpoint, Kind, Meta, Result};
use super::error::{ErrorKind, TransferError};
use crate::ssh::connection::SshError;
use crate::ssh::session_manager::Transport;

/// Bytes of one file on the wire at first, and the least later on.
const MIN_IN_FLIGHT: usize = 256 * 1024;
/// What OpenSSH's `sftp` keeps in flight.
const MAX_IN_FLIGHT: usize = 2 * 1024 * 1024;
/// Waiting beyond the quickest reply that means a queue is building up.
const QUEUE_DELAY: Duration = Duration::from_millis(50);
/// A request size every server accepts.
const PLAIN_REQUEST: usize = 32 * 1024;
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const POSIX_RENAME: &str = "posix-rename@openssh.com";
const FSYNC: &str = "fsync@openssh.com";
const LIMITS: &str = "limits@openssh.com";

pub trait SftpStream: AsyncRead + AsyncWrite + Unpin + Send + 'static {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> SftpStream for T {}

/// Opens a fresh SFTP byte stream. Called again for every attempt, so a retry
/// uses the current connection.
#[async_trait]
pub trait Connector: Send + Sync {
    async fn open(&self) -> Result<Box<dyn SftpStream>>;
}

type TransportLookup =
    Box<dyn Fn() -> Pin<Box<dyn Future<Output = Option<Transport>> + Send>> + Send + Sync>;

/// Opens channels on whatever connection the lookup returns at that moment.
pub struct SshConnector {
    lookup: TransportLookup,
}

impl SshConnector {
    pub fn new<F>(lookup: impl Fn() -> F + Send + Sync + 'static) -> Self
    where
        F: Future<Output = Option<Transport>> + Send + 'static,
    {
        Self {
            lookup: Box::new(move || Box::pin(lookup())),
        }
    }
}

#[async_trait]
impl Connector for SshConnector {
    async fn open(&self) -> Result<Box<dyn SftpStream>> {
        let transport = (self.lookup)()
            .await
            .ok_or_else(|| TransferError::new(ErrorKind::Lost, "Not connected to this host"))?;
        open_channel(&transport).await
    }
}

/// Opens an `sftp` subsystem channel on an established SSH connection.
pub async fn open_channel(transport: &Transport) -> Result<Box<dyn SftpStream>> {
    let channel = tokio::time::timeout(Duration::from_secs(30), transport.open_sftp_channel())
        .await
        .map_err(|_| TransferError::new(ErrorKind::Lost, "Timed out opening an SFTP channel"))?
        .map_err(|error| {
            // A refused channel leaves the connection usable.
            let kind = match error {
                SshError::ChannelLimit => ErrorKind::Other,
                _ => ErrorKind::Lost,
            };
            TransferError::new(kind, error.to_string())
        })?;
    Ok(Box::new(channel.into_stream()))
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

/// The request size for a limit the server advertised; zero means none.
fn request_length(advertised: u64) -> usize {
    match usize::try_from(advertised) {
        Ok(0) => PLAIN_REQUEST,
        // A tiny limit must not turn one file into millions of requests.
        Ok(length) => length.clamp(4 * 1024, CHUNK_SIZE),
        Err(_) => CHUNK_SIZE,
    }
}

/// How much of one file may be on the wire. More is faster, but keystrokes and
/// a cancel wait behind it, so it only grows while replies stay prompt.
struct Pace {
    window: usize,
    quickest: Duration,
}

impl Pace {
    fn new() -> Self {
        Self {
            window: MIN_IN_FLIGHT,
            quickest: Duration::MAX,
        }
    }

    /// Whether a request of `next` bytes may join `in_flight` others.
    fn admits(&self, in_flight: usize, next: usize) -> bool {
        in_flight + next <= self.window
    }

    /// Records how long the reply to a request of `bytes` took.
    fn observe(&mut self, took: Duration, bytes: usize) {
        self.quickest = self.quickest.min(took);
        self.window = if took > self.quickest.saturating_add(QUEUE_DELAY) {
            (self.window - self.window / 4).max(MIN_IN_FLIGHT)
        } else {
            (self.window + bytes).min(MAX_IN_FLIGHT)
        };
    }
}

#[derive(Clone)]
pub struct Remote {
    session: Arc<RawSftpSession>,
    lost: watch::Receiver<bool>,
    posix_rename: bool,
    fsync: bool,
    read_length: usize,
    write_length: usize,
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
            read_length: PLAIN_REQUEST,
            write_length: PLAIN_REQUEST,
        };
        let version = remote.call(remote.session.init()).await?;
        let has = |name: &str| version.extensions.get(name).is_some_and(|v| v == "1");
        remote.posix_rename = has(POSIX_RENAME);
        remote.fsync = has(FSYNC);
        if has(LIMITS) {
            match remote.call(remote.session.limits()).await {
                Ok(limits) => {
                    remote.read_length = request_length(limits.max_read_len);
                    remote.write_length = request_length(limits.max_write_len);
                }
                Err(error) if error.kind == ErrorKind::Lost => return Err(error),
                Err(error) => tracing::debug!(%error, "Ignoring the server's transfer limits"),
            }
        }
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

/// A read's data and how long the reply took.
type Reply = (Option<Vec<u8>>, Duration);

/// The offset of a read in flight and its result.
type PendingRead = (u64, JoinHandle<Result<Reply>>);

struct RemoteReader {
    remote: Remote,
    handle: SftpHandle,
    next_offset: u64,
    size_hint: u64,
    pace: Pace,
    pending: VecDeque<PendingRead>,
    done: bool,
}

impl Remote {
    /// Reads at an offset; `None` means end of file.
    async fn read_at(
        &self,
        handle: &SftpHandle,
        offset: u64,
        len: usize,
    ) -> Result<Option<Vec<u8>>> {
        let request = async {
            match self.session.read(handle.clone(), offset, len as u32).await {
                Ok(data) => Ok(Some(data.data)),
                Err(SftpError::Status(status)) if status.status_code == StatusCode::Eof => Ok(None),
                Err(error) => Err(error),
            }
        };
        self.call(request).await
    }

    /// Closes a handle that is no longer needed, without blocking the caller.
    fn discard_handle(&self, handle: SftpHandle) {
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
        let length = self.remote.read_length;
        while self.pace.admits(self.pending.len() * length, length)
            && (self.next_offset < self.size_hint || self.pending.is_empty())
        {
            let (remote, handle) = (self.remote.clone(), self.handle.clone());
            let offset = self.next_offset;
            self.pending.push_back((
                offset,
                tokio::spawn(async move {
                    let sent = Instant::now();
                    let data = remote.read_at(&handle, offset, length).await?;
                    Ok((data, sent.elapsed()))
                }),
            ));
            self.next_offset += length as u64;
        }
        let Some((offset, task)) = self.pending.pop_front() else {
            return Ok(None);
        };
        let (first, took) = task
            .await
            .map_err(|error| TransferError::other(error.to_string()))??;
        self.pace.observe(took, length);
        let Some(mut data) = first.filter(|data| !data.is_empty()) else {
            self.done = true;
            return Ok(None);
        };
        // Servers may return less than requested before the end of the file.
        while data.len() < length {
            let at = offset + data.len() as u64;
            match self
                .remote
                .read_at(&self.handle, at, length - data.len())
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
    handle: Option<SftpHandle>,
    offset: u64,
    pace: Pace,
    /// When each write in flight was sent, its length and its reply.
    pending: VecDeque<(Instant, usize, PendingWrite)>,
    in_flight: usize,
}

impl RemoteWriter {
    async fn reap(&mut self) -> Result<()> {
        if let Some((sent, length, reply)) = self.pending.pop_front() {
            self.in_flight -= length;
            self.remote.call(reply).await?;
            self.pace.observe(sent.elapsed(), length);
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
        for chunk in data.chunks(self.remote.write_length) {
            while !self.pace.admits(self.in_flight, chunk.len()) {
                self.reap().await?;
            }
            // Sent at once; the reply is collected later.
            let reply = self
                .remote
                .session
                .write_nowait(&handle, self.offset, chunk)
                .map_err(convert)?;
            self.offset += chunk.len() as u64;
            self.in_flight += chunk.len();
            self.pending.push_back((Instant::now(), chunk.len(), reply));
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
                .call(self.remote.session.fsync(handle.clone()))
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
            pace: Pace::new(),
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
            pace: Pace::new(),
            pending: VecDeque::new(),
            in_flight: 0,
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

#[cfg(test)]
mod tests {
    use super::*;

    const REQUEST: usize = CHUNK_SIZE;
    const QUICK: Duration = Duration::from_millis(2);

    #[test]
    fn prompt_replies_widen_the_window_up_to_its_bound() {
        let mut pace = Pace::new();
        assert!(!pace.admits(MIN_IN_FLIGHT, REQUEST));
        // A long path is not a queue: every reply takes as long.
        for _ in 0..100 {
            pace.observe(Duration::from_millis(300), REQUEST);
        }
        assert!(pace.admits(MAX_IN_FLIGHT - REQUEST, REQUEST));
        assert!(!pace.admits(MAX_IN_FLIGHT, REQUEST));
    }

    #[test]
    fn delayed_replies_narrow_the_window_but_never_below_the_start() {
        let mut pace = Pace::new();
        for _ in 0..100 {
            pace.observe(QUICK, REQUEST);
        }
        for _ in 0..100 {
            pace.observe(QUICK + QUEUE_DELAY * 2, REQUEST);
        }
        assert!(pace.admits(MIN_IN_FLIGHT - REQUEST, REQUEST));
        assert!(!pace.admits(MIN_IN_FLIGHT, REQUEST));
        pace.observe(QUICK, REQUEST);
        assert!(pace.admits(MIN_IN_FLIGHT, REQUEST));
    }

    #[test]
    fn request_sizes_follow_the_server_within_bounds() {
        assert_eq!(request_length(0), PLAIN_REQUEST);
        assert_eq!(request_length(16 * 1024), 16 * 1024);
        assert_eq!(request_length(261_120), CHUNK_SIZE);
        assert_eq!(request_length(u64::MAX), CHUNK_SIZE);
        assert_eq!(request_length(1), 4 * 1024);
    }
}
