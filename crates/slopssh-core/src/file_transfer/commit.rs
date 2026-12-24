//! Staged replacement: write a sibling file, verify it, then rename it over the
//! destination. Every failure before the rename leaves the destination as it was.

use std::path::Path;

use super::endpoint::{ChunkWriter, Endpoint, Kind, Meta, Result};
use super::error::{ErrorKind, TransferError};
use super::journal::{Journal, Owner};
use super::paths;
use super::progress::{ConflictResolution, Stamp};

/// Where a path leads once symbolic links are followed.
#[derive(Debug, Clone)]
pub struct Target {
    pub path: String,
    pub meta: Option<Meta>,
    /// The first link target, when the requested path is a symbolic link.
    pub link: Option<String>,
}

/// Follows links so that writing through one changes its target and keeps the
/// link itself. Paths are not normalised: `..` must stay for the server or OS
/// to resolve physically.
pub async fn resolve(endpoint: &dyn Endpoint, path: &str) -> Result<Target> {
    let local = endpoint.is_local();
    let mut current = path.to_string();
    let mut link = None;
    for _ in 0..16 {
        let meta = endpoint.lstat(&current).await?;
        if meta.is_none_or(|meta| meta.kind != Kind::Symlink) {
            return Ok(Target {
                path: current,
                meta,
                link,
            });
        }
        let target = endpoint.read_link(&current).await?;
        let absolute = if local {
            Path::new(&target).is_absolute()
        } else {
            target.starts_with('/')
        };
        link.get_or_insert_with(|| target.clone());
        current = if absolute {
            target
        } else {
            let (dir, _) = paths::split(&current, local)?;
            paths::join(&dir, &target, local)
        };
    }
    Err(TransferError::new(
        ErrorKind::Unsupported,
        format!("{path} has too many levels of symbolic links"),
    ))
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub requested: String,
    /// The file that will be written, after following links.
    pub target: String,
    /// Metadata of the file being replaced.
    pub replacing: Option<Meta>,
    pub keep_both: bool,
}

/// Applies the user's choice to the current state of the destination, before
/// any data is copied.
pub async fn plan(
    endpoint: &dyn Endpoint,
    path: &str,
    policy: &ConflictResolution,
    expected: Option<Stamp>,
) -> Result<Plan> {
    let mut plan = Plan {
        requested: path.to_string(),
        target: path.to_string(),
        replacing: None,
        keep_both: *policy == ConflictResolution::Rename,
    };
    if plan.keep_both {
        return Ok(plan);
    }
    let found = resolve(endpoint, path).await?;
    let Some(meta) = found.meta else {
        if found.link.is_some() {
            return Err(TransferError::new(
                ErrorKind::Unsupported,
                format!("{path} is a link to a missing file"),
            ));
        }
        return Ok(plan);
    };
    match policy {
        ConflictResolution::Prompt | ConflictResolution::Rename => Err(TransferError::new(
            ErrorKind::Exists,
            format!("{path} already exists"),
        )),
        ConflictResolution::Skip => Err(TransferError::new(
            ErrorKind::Skipped,
            format!("{path} already exists and was skipped"),
        )),
        ConflictResolution::Overwrite => {
            if meta.kind != Kind::File {
                return Err(TransferError::new(
                    ErrorKind::Unsupported,
                    format!("{path} is a folder or special file and cannot be overwritten"),
                ));
            }
            if expected.is_some_and(|stamp| stamp != meta.stamp()) {
                return Err(changed(path));
            }
            if !endpoint.can_replace() {
                return Err(TransferError::new(
                    ErrorKind::NoAtomicReplace,
                    format!(
                        "This server cannot replace {path} safely (it lacks \
                         posix-rename@openssh.com). Keep both files, or remove the \
                         old one yourself first."
                    ),
                ));
            }
            plan.target = found.path;
            plan.replacing = Some(meta);
            Ok(plan)
        }
    }
}

fn changed(path: &str) -> TransferError {
    TransferError::new(
        ErrorKind::Changed,
        format!("{path} changed since it was checked; nothing was overwritten"),
    )
}

/// A partially or fully written sibling of the destination.
pub struct Staged<'a> {
    endpoint: &'a dyn Endpoint,
    journal: &'a Journal,
    entry: String,
    temp: String,
    plan: Plan,
    writer: Option<Box<dyn ChunkWriter>>,
    written: u64,
    settled: bool,
}

pub async fn stage<'a>(
    endpoint: &'a dyn Endpoint,
    journal: &'a Journal,
    owner: &Owner,
    plan: Plan,
) -> Result<Staged<'a>> {
    let local = endpoint.is_local();
    let (dir, name) = paths::split(&plan.target, local)?;
    let temp = paths::join(&dir, &paths::staged_name(&name), local);
    let entry = journal.add(local, owner, &temp, &plan.target).await?;
    let writer = match endpoint.create_new(&temp, plan.replacing.is_some()).await {
        Ok(writer) => writer,
        Err(error) => {
            if error.kind == ErrorKind::Lost {
                // The server may have created it before the reply was lost.
                journal.release(&entry);
            } else {
                journal.forget(&entry).await;
            }
            return Err(error);
        }
    };
    Ok(Staged {
        endpoint,
        journal,
        entry,
        temp,
        plan,
        writer: Some(writer),
        written: 0,
        settled: false,
    })
}

impl Staged<'_> {
    pub async fn write(&mut self, data: Vec<u8>) -> Result<()> {
        let length = data.len() as u64;
        let writer = self
            .writer
            .as_mut()
            .ok_or_else(|| TransferError::other("The staged file is closed"))?;
        writer.write(data).await?;
        self.written += length;
        Ok(())
    }

    pub fn written(&self) -> u64 {
        self.written
    }

    /// Flushes, closes and verifies the staged file and gives it the
    /// permissions of the file it replaces.
    pub async fn seal(&mut self) -> Result<()> {
        let writer = self
            .writer
            .take()
            .ok_or_else(|| TransferError::other("The staged file is closed"))?;
        writer.finish().await?;
        let size = self
            .endpoint
            .lstat(&self.temp)
            .await?
            .filter(|meta| meta.kind == Kind::File)
            .map(|meta| meta.size);
        if size != Some(self.written) {
            return Err(TransferError::other(format!(
                "The staged copy has {} bytes instead of {}",
                size.unwrap_or(0),
                self.written
            )));
        }
        if let Some(replaced) = &self.plan.replacing {
            self.endpoint
                .copy_attributes(&self.temp, replaced)
                .await?;
        }
        Ok(())
    }

    /// Removes the staged file. If that is not possible it stays listed in the
    /// journal.
    pub async fn discard(mut self) {
        if let Some(writer) = self.writer.take() {
            writer.abort().await;
        }
        self.settled = true;
        match self.endpoint.remove_file(&self.temp).await {
            Ok(()) => self.journal.forget(&self.entry).await,
            Err(error) if error.kind == ErrorKind::NotFound => {
                self.journal.forget(&self.entry).await
            }
            Err(error) => {
                tracing::warn!(%error, "A partial file was left behind");
                self.journal.release(&self.entry);
            }
        }
    }

    /// Renames the sealed file into place and returns the final path.
    pub async fn commit(mut self) -> Result<String> {
        match self.rename().await {
            Ok(path) => {
                self.settled = true;
                // A link based rename can leave the staged name behind.
                if matches!(self.endpoint.lstat(&self.temp).await, Ok(None)) {
                    self.journal.forget(&self.entry).await;
                } else {
                    self.journal.release(&self.entry);
                }
                if let Ok((dir, _)) = paths::split(&path, self.endpoint.is_local()) {
                    self.endpoint.sync_dir(&dir).await;
                }
                Ok(path)
            }
            Err(error) if error.kind == ErrorKind::CommitUnknown => Err(error),
            Err(error) => {
                self.discard().await;
                Err(error)
            }
        }
    }

    async fn rename(&self) -> Result<String> {
        let endpoint = self.endpoint;
        let requested = &self.plan.requested;
        if self.plan.keep_both {
            return self.rename_to_free_name().await;
        }
        let Some(replaced) = &self.plan.replacing else {
            let appeared = || {
                TransferError::new(
                    ErrorKind::Exists,
                    format!("{requested} was created by someone else; nothing was overwritten"),
                )
            };
            if endpoint.lstat(requested).await?.is_some() {
                return Err(appeared());
            }
            return match endpoint.rename_new(&self.temp, requested).await {
                Ok(()) => Ok(requested.clone()),
                Err(error) if error.kind == ErrorKind::Lost => Err(unknown(requested, error)),
                Err(error) => match endpoint.lstat(requested).await {
                    Ok(Some(_)) => Err(appeared()),
                    _ => Err(error),
                },
            };
        };
        let now = resolve(endpoint, requested).await?;
        let Some(current) = now.meta.filter(|meta| {
            now.path == self.plan.target
                && meta.kind == Kind::File
                && meta.stamp() == replaced.stamp()
        }) else {
            return Err(changed(requested));
        };
        if current.mode != replaced.mode {
            endpoint.copy_attributes(&self.temp, &current).await?;
        }
        match endpoint.replace(&self.temp, &self.plan.target).await {
            Ok(()) => Ok(self.plan.target.clone()),
            Err(error) if error.kind == ErrorKind::Lost => Err(unknown(requested, error)),
            Err(error) => Err(error),
        }
    }

    async fn rename_to_free_name(&self) -> Result<String> {
        let endpoint = self.endpoint;
        let local = endpoint.is_local();
        let (dir, name) = paths::split(&self.plan.requested, local)?;
        for index in 0..1000 {
            let candidate = paths::join(&dir, &paths::numbered(&name, index), local);
            if endpoint.lstat(&candidate).await?.is_some() {
                continue;
            }
            match endpoint.rename_new(&self.temp, &candidate).await {
                Ok(()) => return Ok(candidate),
                Err(error) if error.kind == ErrorKind::Lost => {
                    return Err(unknown(&candidate, error));
                }
                Err(error) => {
                    if endpoint.lstat(&candidate).await?.is_none() {
                        return Err(error);
                    }
                }
            }
        }
        Err(TransferError::new(
            ErrorKind::Exists,
            format!("No free name is left for {name}"),
        ))
    }
}

impl Drop for Staged<'_> {
    fn drop(&mut self) {
        if !self.settled {
            self.journal.release(&self.entry);
        }
    }
}

fn unknown(path: &str, error: TransferError) -> TransferError {
    TransferError::new(
        ErrorKind::CommitUnknown,
        format!(
            "The connection failed while saving {path}. Check the file: it is either \
             unchanged or completely replaced. ({})",
            error.message
        ),
    )
}
