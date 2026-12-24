//! Records staged files before they are created, so that partial files left by
//! a crash or a lost connection can be listed and removed later. Only files
//! recorded here are ever deleted.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use super::endpoint::{Endpoint, Kind, Local, Result};
use super::error::{ErrorKind, TransferError};
use super::paths::STAGE_MARKER;

/// Who a staged file belongs to.
#[derive(Debug, Clone, Default)]
pub struct Owner {
    /// Saved session for remote files.
    pub session_id: String,
    /// `user@host:port`, checked before deleting a remote file.
    pub host: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Partial {
    pub id: String,
    pub local: bool,
    pub session_id: String,
    pub host: String,
    /// The staged file.
    pub path: String,
    /// What it was going to replace or create.
    pub destination: String,
    pub created: i64,
}

pub struct Journal {
    file: PathBuf,
    /// Serialises read-modify-write cycles of the journal file only.
    io: tokio::sync::Mutex<()>,
    /// Entries whose operation is still running in this process.
    live: Mutex<HashSet<String>>,
}

impl Journal {
    pub fn new(file: PathBuf) -> Self {
        Self {
            file,
            io: tokio::sync::Mutex::new(()),
            live: Mutex::default(),
        }
    }

    /// The journal in the application configuration directory.
    pub fn default_location() -> PathBuf {
        crate::config::paths::config_dir()
            .unwrap_or_else(|_| std::env::temp_dir())
            .join("staged_transfers.json")
    }

    async fn read(&self) -> Result<Vec<Partial>> {
        let data = match tokio::fs::read(&self.file).await {
            Ok(data) => data,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(TransferError::io("Cannot read the transfer journal", error)),
        };
        match serde_json::from_slice(&data) {
            Ok(entries) => Ok(entries),
            Err(error) => {
                // Keep the unreadable file for the user and start afresh.
                tracing::warn!(%error, "Transfer journal is corrupt");
                let backup = self.file.with_extension("corrupt");
                tokio::fs::rename(&self.file, backup)
                    .await
                    .map_err(|error| TransferError::io("Cannot back up the journal", error))?;
                Ok(Vec::new())
            }
        }
    }

    async fn write(&self, entries: &[Partial]) -> Result<()> {
        let failed = |error| TransferError::io("Cannot write the transfer journal", error);
        let data = serde_json::to_vec_pretty(entries)
            .map_err(|error| TransferError::other(error.to_string()))?;
        if let Some(dir) = self.file.parent() {
            tokio::fs::create_dir_all(dir).await.map_err(failed)?;
        }
        let next = self.file.with_extension("tmp");
        tokio::fs::write(&next, data).await.map_err(failed)?;
        tokio::fs::rename(&next, &self.file).await.map_err(failed)
    }

    /// Records a staged file that is about to be created.
    pub async fn add(
        &self,
        local: bool,
        owner: &Owner,
        path: &str,
        destination: &str,
    ) -> Result<String> {
        let entry = Partial {
            id: uuid::Uuid::new_v4().to_string(),
            local,
            session_id: owner.session_id.clone(),
            host: owner.host.clone(),
            path: path.to_string(),
            destination: destination.to_string(),
            created: jiff::Timestamp::now().as_second(),
        };
        let id = entry.id.clone();
        let _guard = self.io.lock().await;
        let mut entries = self.read().await?;
        entries.push(entry);
        self.set_live(&id, true);
        self.write(&entries).await?;
        Ok(id)
    }

    fn set_live(&self, id: &str, live: bool) {
        let mut set = self
            .live
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if live {
            set.insert(id.to_string());
        } else {
            set.remove(id);
        }
    }

    fn is_live(&self, id: &str) -> bool {
        self.live
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .contains(id)
    }

    /// Marks an entry as no longer being worked on, keeping it for cleanup.
    pub fn release(&self, id: &str) {
        self.set_live(id, false);
    }

    /// Drops an entry. The file itself is not touched.
    pub async fn forget(&self, id: &str) {
        let _guard = self.io.lock().await;
        let result = match self.read().await {
            Ok(mut entries) => {
                entries.retain(|entry| entry.id != id);
                self.write(&entries).await
            }
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            // The entry stays and is pruned when its file is found to be gone.
            tracing::warn!(%error, "Could not update the transfer journal");
        }
        self.set_live(id, false);
    }

    /// Partial files that nothing is working on. Local entries whose file no
    /// longer exists are pruned.
    pub async fn abandoned(&self) -> Result<Vec<Partial>> {
        let entries = {
            let _guard = self.io.lock().await;
            self.read().await?
        };
        let mut abandoned = Vec::new();
        for entry in entries {
            if self.is_live(&entry.id) {
                continue;
            }
            if entry.local && matches!(Local.lstat(&entry.path).await, Ok(None)) {
                self.forget(&entry.id).await;
                continue;
            }
            abandoned.push(entry);
        }
        Ok(abandoned)
    }

    pub async fn get(&self, id: &str) -> Result<Partial> {
        self.abandoned()
            .await?
            .into_iter()
            .find(|entry| entry.id == id)
            .ok_or_else(|| {
                TransferError::new(ErrorKind::NotFound, "That partial file is no longer listed")
            })
    }

    /// Deletes a partial file through `endpoint` and drops its entry. Refuses
    /// anything that is not a regular file with our staging name.
    pub async fn delete(&self, entry: &Partial, endpoint: &dyn Endpoint) -> Result<()> {
        let name = entry
            .path
            .rsplit(['/', std::path::MAIN_SEPARATOR])
            .next()
            .unwrap_or_default();
        if endpoint.is_local() != entry.local || !name.contains(STAGE_MARKER) {
            return Err(TransferError::new(
                ErrorKind::Unsupported,
                "Refusing to delete a file this application did not stage",
            ));
        }
        match endpoint.lstat(&entry.path).await? {
            Some(meta) if meta.kind == Kind::File => endpoint.remove_file(&entry.path).await?,
            Some(_) => {
                return Err(TransferError::new(
                    ErrorKind::Unsupported,
                    format!("{} is no longer a regular file", entry.path),
                ));
            }
            None => {}
        }
        self.forget(&entry.id).await;
        Ok(())
    }
}
