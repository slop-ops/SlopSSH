//! Persisted consent. A grant covers one plugin id at one version and content
//! hash, so a changed manifest or binary needs new consent.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::manifest::{Package, Permission};

const FORMAT: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Grant {
    pub version: String,
    pub hash: String,
    pub permissions: Vec<Permission>,
    pub enabled: bool,
    /// Set when a trap disabled the plugin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fault: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct GrantFile {
    version: u32,
    grants: BTreeMap<String, Grant>,
}

pub(crate) struct GrantStore {
    path: PathBuf,
    grants: BTreeMap<String, Grant>,
    /// Why stored consent was discarded, if it was.
    pub warning: Option<String>,
}

impl GrantStore {
    /// A missing or unreadable file grants nothing. An unreadable file is kept
    /// aside for inspection.
    pub fn load(path: PathBuf) -> Self {
        let mut warning = None;
        let grants = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<GrantFile>(&bytes) {
                Ok(file) if file.version == FORMAT => file.grants,
                _ => {
                    let backup = path.with_extension("json.bad");
                    let kept = std::fs::rename(&path, &backup).is_ok();
                    warning = Some(if kept {
                        format!(
                            "Plugin consent could not be read and was moved to {}",
                            backup.display()
                        )
                    } else {
                        "Plugin consent could not be read".to_string()
                    });
                    BTreeMap::new()
                }
            },
            Err(error) => {
                if error.kind() != std::io::ErrorKind::NotFound {
                    warning = Some(format!("Plugin consent could not be read: {error}"));
                }
                BTreeMap::new()
            }
        };
        Self {
            path,
            grants,
            warning,
        }
    }

    /// The grant that covers exactly this package.
    pub fn matching(&self, package: &Package) -> Option<&Grant> {
        self.grants
            .get(&package.manifest.id)
            .filter(|g| g.version == package.manifest.version && g.hash == package.hash)
    }

    pub fn get(&self, id: &str) -> Option<&Grant> {
        self.grants.get(id)
    }

    /// Changes one grant and saves. The change stays in memory even when saving
    /// fails, so a revocation or fault still applies to this run.
    pub fn set(&mut self, id: &str, grant: Option<Grant>) -> std::io::Result<()> {
        match grant {
            Some(grant) => self.grants.insert(id.to_string(), grant),
            None => self.grants.remove(id),
        };
        self.save()
    }

    fn save(&self) -> std::io::Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = GrantFile {
            version: FORMAT,
            grants: self.grants.clone(),
        };
        let json = serde_json::to_vec_pretty(&file)?;
        let temporary = self.path.with_extension("json.tmp");
        std::fs::write(&temporary, json)?;
        std::fs::rename(&temporary, &self.path)
    }
}
