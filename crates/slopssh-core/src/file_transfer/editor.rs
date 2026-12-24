//! Editor open and save. Saving uses the same staged commit as transfers and
//! refuses to overwrite a file that changed since it was opened.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::commit;
use super::endpoint::{Endpoint, Kind, Meta, Result, missing};
use super::error::{ErrorKind, TransferError};
use super::journal::{Journal, Owner};
use super::progress::ConflictResolution;
use super::text::{self, Format};

pub const MAX_EDIT_SIZE: u64 = 10 * 1024 * 1024;

/// What the file looked like when it was read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    pub size: u64,
    pub modified_ms: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Document {
    pub text: String,
    pub format: Format,
    pub version: Version,
    /// Where the opened path points when it is a symbolic link.
    pub link_target: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SaveMode {
    /// Save only if the file is unchanged since it was opened.
    Check,
    /// Replace whatever is there now.
    Overwrite,
    /// Write next to the file under a new name.
    Copy,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum SaveOutcome {
    Saved {
        path: String,
        version: Version,
    },
    /// Nothing was written. `current` is `None` if the file is gone.
    Conflict {
        current: Option<Version>,
    },
}

fn too_large(size: u64) -> TransferError {
    TransferError::new(
        ErrorKind::Unsupported,
        format!(
            "File too large to edit ({:.1} MB, limit {} MB)",
            size as f64 / (1024.0 * 1024.0),
            MAX_EDIT_SIZE / (1024 * 1024)
        ),
    )
}

fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

struct Content {
    meta: Meta,
    bytes: Vec<u8>,
    link: Option<String>,
}

impl Content {
    fn version(&self) -> Version {
        Version {
            size: self.meta.size,
            modified_ms: self.meta.modified_ms,
            sha256: hash(&self.bytes),
        }
    }
}

/// Reads an editable file, or `None` if nothing is there.
async fn read(endpoint: &dyn Endpoint, path: &str) -> Result<Option<Content>> {
    let target = commit::resolve(endpoint, path).await?;
    let Some(meta) = target.meta else {
        return Ok(None);
    };
    if meta.kind != Kind::File {
        return Err(TransferError::new(
            ErrorKind::Unsupported,
            format!("{path} is not a regular file"),
        ));
    }
    if meta.size > MAX_EDIT_SIZE {
        return Err(too_large(meta.size));
    }
    let mut reader = endpoint.open_read(&target.path, meta.size).await?;
    let mut bytes = Vec::with_capacity(meta.size as usize);
    while let Some(chunk) = reader.next().await? {
        bytes.extend(chunk);
        if bytes.len() as u64 > MAX_EDIT_SIZE {
            return Err(too_large(bytes.len() as u64));
        }
    }
    Ok(Some(Content {
        meta,
        bytes,
        link: target.link,
    }))
}

pub async fn open(endpoint: &dyn Endpoint, path: &str) -> Result<Document> {
    let content = read(endpoint, path).await?.ok_or_else(|| missing(path))?;
    let (text, format) = text::decode(&content.bytes)?;
    Ok(Document {
        text,
        format,
        version: content.version(),
        link_target: content.link,
    })
}

pub struct SaveRequest<'a> {
    pub path: &'a str,
    pub text: &'a str,
    pub format: Format,
    /// The version the edits are based on.
    pub baseline: &'a Version,
    pub mode: SaveMode,
}

pub async fn save(
    endpoint: &dyn Endpoint,
    journal: &Journal,
    owner: &Owner,
    request: SaveRequest<'_>,
) -> Result<SaveOutcome> {
    let SaveRequest {
        path,
        text,
        format,
        baseline,
        mode,
    } = request;
    let current = match read(endpoint, path).await {
        Ok(current) => current,
        // It grew past the editable size, so it certainly changed.
        Err(error) if error.kind == ErrorKind::Unsupported && mode == SaveMode::Copy => None,
        Err(error) => return Err(error),
    };
    let version = current.as_ref().map(Content::version);
    if mode == SaveMode::Check && version.as_ref() != Some(baseline) {
        return Ok(SaveOutcome::Conflict { current: version });
    }
    let bytes = text::encode(
        text,
        format,
        current.as_ref().map(|content| content.bytes.as_slice()),
    );
    if bytes.len() as u64 > MAX_EDIT_SIZE {
        return Err(too_large(bytes.len() as u64));
    }
    let size = bytes.len() as u64;
    let sha256 = hash(&bytes);
    let plan = if mode == SaveMode::Copy {
        commit::plan(endpoint, path, &ConflictResolution::Rename, None).await
    } else {
        let expected = current.as_ref().map(|content| content.meta.stamp());
        commit::plan(endpoint, path, &ConflictResolution::Overwrite, expected).await
    };
    let saved = async {
        let mut staged = commit::stage(endpoint, journal, owner, plan?).await?;
        let written = async {
            staged.write(bytes).await?;
            staged.seal().await
        }
        .await;
        match written {
            Ok(()) => staged.commit().await,
            Err(error) => {
                staged.discard().await;
                Err(error)
            }
        }
    }
    .await;
    let saved_path = match saved {
        Ok(saved_path) => saved_path,
        Err(error) if matches!(error.kind, ErrorKind::Changed | ErrorKind::Exists) => {
            let current = read(endpoint, path).await?.map(|content| content.version());
            return Ok(SaveOutcome::Conflict { current });
        }
        Err(error) => return Err(error),
    };
    let meta = endpoint
        .stat(&saved_path)
        .await?
        .ok_or_else(|| missing(&saved_path))?;
    Ok(SaveOutcome::Saved {
        path: saved_path,
        version: Version {
            size,
            modified_ms: meta.modified_ms,
            sha256,
        },
    })
}
