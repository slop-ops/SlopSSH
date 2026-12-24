//! The operations a staged copy needs from either side of a transfer.

use std::path::Path;
use std::time::UNIX_EPOCH;

use async_trait::async_trait;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::error::{ErrorKind, TransferError};
use super::progress::Stamp;

pub const CHUNK_SIZE: usize = 32 * 1024;

pub type Result<T> = std::result::Result<T, TransferError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Directory,
    Symlink,
    Other,
}

#[derive(Debug, Clone, Copy)]
pub struct Meta {
    pub kind: Kind,
    pub size: u64,
    pub modified_ms: u64,
    /// Permission bits including setuid, setgid and sticky.
    pub mode: Option<u32>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
}

impl Meta {
    pub fn stamp(&self) -> Stamp {
        Stamp {
            size: self.size,
            modified_ms: self.modified_ms,
        }
    }
}

#[async_trait]
pub trait ChunkReader: Send {
    /// Returns `None` at the end of the file.
    async fn next(&mut self) -> Result<Option<Vec<u8>>>;
}

#[async_trait]
pub trait ChunkWriter: Send + Sync {
    async fn write(&mut self, data: Vec<u8>) -> Result<()>;
    /// Flushes to stable storage where supported and closes the file.
    async fn finish(self: Box<Self>) -> Result<()>;
    /// Closes the file without caring about its content.
    async fn abort(self: Box<Self>) {}
}

#[async_trait]
pub trait Endpoint: Send + Sync {
    fn is_local(&self) -> bool;
    /// Metadata of the path itself; `None` if nothing is there.
    async fn lstat(&self, path: &str) -> Result<Option<Meta>>;
    /// Metadata after following symbolic links.
    async fn stat(&self, path: &str) -> Result<Option<Meta>>;
    async fn read_link(&self, path: &str) -> Result<String>;
    async fn open_read(&self, path: &str, size_hint: u64) -> Result<Box<dyn ChunkReader>>;
    /// Creates a file that must not exist yet. `private` restricts it to the owner.
    async fn create_new(&self, path: &str, private: bool) -> Result<Box<dyn ChunkWriter>>;
    /// Gives `path` the permissions (and if allowed the owner) of a replaced file.
    async fn copy_attributes(&self, path: &str, from: &Meta) -> Result<()>;
    /// Whether an existing file can be replaced in one atomic step.
    fn can_replace(&self) -> bool;
    /// Atomically replaces `to` with `from`.
    async fn replace(&self, from: &str, to: &str) -> Result<()>;
    /// Renames without ever overwriting an existing `to`.
    async fn rename_new(&self, from: &str, to: &str) -> Result<()>;
    async fn remove_file(&self, path: &str) -> Result<()>;
    /// Makes a completed rename durable where the platform allows it.
    async fn sync_dir(&self, _dir: &str) {}
}

/// The local file system.
pub struct Local;

fn local_meta(metadata: &std::fs::Metadata) -> Meta {
    let file_type = metadata.file_type();
    let kind = if file_type.is_symlink() {
        Kind::Symlink
    } else if file_type.is_dir() {
        Kind::Directory
    } else if file_type.is_file() {
        Kind::File
    } else {
        Kind::Other
    };
    let modified_ms = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |age| age.as_millis() as u64);
    #[cfg(unix)]
    let (mode, uid, gid) = {
        use std::os::unix::fs::MetadataExt;
        (
            Some(metadata.mode() & 0o7777),
            Some(metadata.uid()),
            Some(metadata.gid()),
        )
    };
    #[cfg(not(unix))]
    let (mode, uid, gid) = (None, None, None);
    Meta {
        kind,
        size: metadata.len(),
        modified_ms,
        mode,
        uid,
        gid,
    }
}

fn found(path: &str, result: std::io::Result<std::fs::Metadata>) -> Result<Option<Meta>> {
    match result {
        Ok(metadata) => Ok(Some(local_meta(&metadata))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(TransferError::io(path, error)),
    }
}

/// Renames a local file or link without replacing anything at `to`.
pub fn rename_no_clobber(from: &Path, to: &Path) -> std::io::Result<()> {
    let from_meta = std::fs::symlink_metadata(from)?;
    if from_meta.is_dir() {
        // Directories cannot be hard linked, so check first.
        if std::fs::symlink_metadata(to).is_ok() {
            return Err(std::io::ErrorKind::AlreadyExists.into());
        }
        return std::fs::rename(from, to);
    }
    match std::fs::hard_link(from, to) {
        Ok(()) => {
            // The data is committed; a leftover source name is reported by the caller.
            if let Err(error) = std::fs::remove_file(from) {
                tracing::warn!(%error, "Could not remove the old name after linking");
            }
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Err(error),
        Err(_) => {
            // No hard links here: reserve the name, then rename over the reservation.
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(to)?;
            std::fs::rename(from, to).inspect_err(|_| {
                let _ = std::fs::remove_file(to);
            })
        }
    }
}

async fn blocking<T: Send + 'static>(
    context: &str,
    work: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| TransferError::other(error.to_string()))?
        .map_err(|error| TransferError::io(context, error))
}

struct LocalReader(tokio::fs::File);

#[async_trait]
impl ChunkReader for LocalReader {
    async fn next(&mut self) -> Result<Option<Vec<u8>>> {
        let mut buffer = vec![0; CHUNK_SIZE];
        let read = self
            .0
            .read(&mut buffer)
            .await
            .map_err(|error| TransferError::io("Read failed", error))?;
        buffer.truncate(read);
        Ok((read > 0).then_some(buffer))
    }
}

struct LocalWriter(tokio::fs::File);

#[async_trait]
impl ChunkWriter for LocalWriter {
    async fn write(&mut self, data: Vec<u8>) -> Result<()> {
        self.0
            .write_all(&data)
            .await
            .map_err(|error| TransferError::io("Write failed", error))
    }

    async fn finish(mut self: Box<Self>) -> Result<()> {
        self.0
            .flush()
            .await
            .map_err(|error| TransferError::io("Flush failed", error))?;
        self.0
            .sync_all()
            .await
            .map_err(|error| TransferError::io("Sync failed", error))
    }
}

#[async_trait]
impl Endpoint for Local {
    fn is_local(&self) -> bool {
        true
    }

    async fn lstat(&self, path: &str) -> Result<Option<Meta>> {
        found(path, tokio::fs::symlink_metadata(path).await)
    }

    async fn stat(&self, path: &str) -> Result<Option<Meta>> {
        found(path, tokio::fs::metadata(path).await)
    }

    async fn read_link(&self, path: &str) -> Result<String> {
        tokio::fs::read_link(path)
            .await
            .map(|target| target.to_string_lossy().into_owned())
            .map_err(|error| TransferError::io(path, error))
    }

    async fn open_read(&self, path: &str, _size_hint: u64) -> Result<Box<dyn ChunkReader>> {
        let file = tokio::fs::File::open(path)
            .await
            .map_err(|error| TransferError::io(format!("Cannot open {path}"), error))?;
        Ok(Box::new(LocalReader(file)))
    }

    async fn create_new(&self, path: &str, private: bool) -> Result<Box<dyn ChunkWriter>> {
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        if private {
            options.mode(0o600);
        }
        #[cfg(not(unix))]
        let _ = private;
        let file = options
            .open(path)
            .await
            .map_err(|error| TransferError::io(format!("Cannot create {path}"), error))?;
        Ok(Box::new(LocalWriter(file)))
    }

    async fn copy_attributes(&self, path: &str, from: &Meta) -> Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Ownership first: changing it clears setuid and setgid bits.
            if let Err(error) = std::os::unix::fs::chown(path, from.uid, from.gid) {
                tracing::debug!(%error, "Keeping the current owner of a replaced file");
            }
            if let Some(mode) = from.mode {
                tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
                    .await
                    .map_err(|error| TransferError::io("Cannot preserve permissions", error))?;
            }
        }
        #[cfg(not(unix))]
        let _ = (path, from);
        Ok(())
    }

    fn can_replace(&self) -> bool {
        true
    }

    async fn replace(&self, from: &str, to: &str) -> Result<()> {
        tokio::fs::rename(from, to)
            .await
            .map_err(|error| TransferError::io(format!("Cannot replace {to}"), error))
    }

    async fn rename_new(&self, from: &str, to: &str) -> Result<()> {
        let (from, target) = (from.to_string(), to.to_string());
        blocking(&format!("Cannot create {to}"), move || {
            rename_no_clobber(Path::new(&from), Path::new(&target))
        })
        .await
    }

    async fn remove_file(&self, path: &str) -> Result<()> {
        tokio::fs::remove_file(path)
            .await
            .map_err(|error| TransferError::io(format!("Cannot remove {path}"), error))
    }

    async fn sync_dir(&self, dir: &str) {
        #[cfg(unix)]
        {
            let dir = dir.to_string();
            let synced = blocking("Directory sync failed", move || {
                std::fs::File::open(dir)?.sync_all()
            })
            .await;
            if let Err(error) = synced {
                tracing::debug!(%error, "Directory sync skipped");
            }
        }
        #[cfg(not(unix))]
        let _ = dir;
    }
}

/// Shorthand used when a source that should exist is gone.
pub fn missing(path: &str) -> TransferError {
    TransferError::new(ErrorKind::NotFound, format!("{path} does not exist"))
}
