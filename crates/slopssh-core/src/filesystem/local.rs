use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use tokio::fs;
use tokio::io::AsyncWriteExt;

use super::types::{DirEntry, FileAttributes, FileSystem, FileSystemError, FileType};

pub struct LocalFileSystem {
    root: Option<PathBuf>,
}

impl LocalFileSystem {
    pub fn new() -> Self {
        Self { root: None }
    }

    pub fn with_root(root: PathBuf) -> Self {
        Self { root: Some(root) }
    }

    pub fn get_home_dir() -> String {
        dirs::home_dir()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| "/".to_string())
    }

    pub fn get_root_drives() -> Vec<String> {
        #[cfg(windows)]
        {
            let mut drives = Vec::new();
            for c in b'A'..=b'Z' {
                let path_str = format!("{}:\\", c as char);
                if std::path::Path::new(&path_str).exists() {
                    drives.push(path_str);
                }
            }
            if drives.is_empty() {
                drives.push("C:\\".to_string());
            }
            drives
        }
        #[cfg(not(windows))]
        {
            vec!["/".to_string()]
        }
    }

    fn resolve(&self, path: &str) -> PathBuf {
        let p = Path::new(path);
        if p.is_absolute() {
            p.to_path_buf()
        } else if let Some(root) = &self.root {
            root.join(path)
        } else {
            p.to_path_buf()
        }
    }
}

impl Default for LocalFileSystem {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(unix)]
fn permissions(metadata: &std::fs::Metadata) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    Some(metadata.permissions().mode() & 0o7777)
}

#[cfg(not(unix))]
fn permissions(_: &std::fs::Metadata) -> Option<u32> {
    None
}

#[async_trait::async_trait]
impl FileSystem for LocalFileSystem {
    async fn list_dir(&self, path: &str) -> Result<Vec<DirEntry>, FileSystemError> {
        let full_path = self.resolve(path);
        let mut entries = Vec::new();
        let mut dir = fs::read_dir(&full_path)
            .await
            .map_err(FileSystemError::from)?;

        while let Some(entry) = dir.next_entry().await.map_err(FileSystemError::from)? {
            let name = entry.file_name().to_string_lossy().to_string();
            if name == "." || name == ".." {
                continue;
            }

            // Does not follow links, so links are listed as links.
            let metadata = match entry.metadata().await {
                Ok(m) => m,
                Err(_) => continue,
            };

            let file_type = if metadata.is_dir() {
                FileType::Directory
            } else if metadata.is_symlink() {
                FileType::Symlink
            } else {
                FileType::File
            };

            let modified = metadata
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64);

            let entry_path = full_path.join(&name).to_string_lossy().to_string();

            entries.push(DirEntry {
                name,
                path: entry_path,
                attributes: FileAttributes {
                    size: metadata.len(),
                    file_type,
                    modified,
                    permissions: permissions(&metadata),
                    uid: None,
                    gid: None,
                },
            });
        }

        entries.sort_by(
            |a, b| match (&a.attributes.file_type, &b.attributes.file_type) {
                (FileType::Directory, FileType::File) => std::cmp::Ordering::Less,
                (FileType::File, FileType::Directory) => std::cmp::Ordering::Greater,
                _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            },
        );

        Ok(entries)
    }

    async fn stat(&self, path: &str) -> Result<FileAttributes, FileSystemError> {
        let full_path = self.resolve(path);
        let metadata = fs::metadata(&full_path)
            .await
            .map_err(FileSystemError::from)?;

        let file_type = if metadata.is_dir() {
            FileType::Directory
        } else if metadata.is_symlink() {
            FileType::Symlink
        } else {
            FileType::File
        };

        let modified = metadata
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64);

        Ok(FileAttributes {
            size: metadata.len(),
            file_type,
            modified,
            permissions: None,
            uid: None,
            gid: None,
        })
    }

    async fn mkdir(&self, path: &str) -> Result<(), FileSystemError> {
        let full_path = self.resolve(path);
        fs::create_dir(&full_path)
            .await
            .map_err(FileSystemError::from)
    }

    async fn remove(&self, path: &str) -> Result<(), FileSystemError> {
        let full_path = self.resolve(path);
        // Of the entry itself: deleting a link must not touch what it points to.
        let metadata = fs::symlink_metadata(&full_path)
            .await
            .map_err(FileSystemError::from)?;
        if metadata.is_dir() {
            fs::remove_dir(&full_path)
                .await
                .map_err(FileSystemError::from)
        } else {
            fs::remove_file(&full_path)
                .await
                .map_err(FileSystemError::from)
        }
    }

    async fn rename(&self, from: &str, to: &str) -> Result<(), FileSystemError> {
        let from_path = self.resolve(from);
        let to_path = self.resolve(to);
        // A plain rename would silently replace an existing file. A change of
        // letter case on a case-insensitive disk names the same entry.
        let same_entry = from_path != to_path
            && from_path.to_string_lossy().to_lowercase()
                == to_path.to_string_lossy().to_lowercase()
            && std::fs::canonicalize(&from_path).ok() == std::fs::canonicalize(&to_path).ok();
        tokio::task::spawn_blocking(move || {
            if same_entry {
                std::fs::rename(&from_path, &to_path)
            } else {
                crate::file_transfer::endpoint::rename_no_clobber(&from_path, &to_path)
            }
        })
        .await
        .map_err(|error| FileSystemError::Other(error.to_string()))?
        .map_err(FileSystemError::from)
    }

    async fn read_file(&self, path: &str) -> Result<Vec<u8>, FileSystemError> {
        let full_path = self.resolve(path);
        fs::read(&full_path).await.map_err(FileSystemError::from)
    }

    async fn write_file(&self, path: &str, data: &[u8]) -> Result<(), FileSystemError> {
        let full_path = self.resolve(path);
        let mut file = fs::File::create(&full_path)
            .await
            .map_err(FileSystemError::from)?;
        file.write_all(data).await.map_err(FileSystemError::from)?;
        file.flush().await.map_err(FileSystemError::from)
    }

    async fn exists(&self, path: &str) -> Result<bool, FileSystemError> {
        let full_path = self.resolve(path);
        Ok(full_path.exists())
    }

    fn home_dir(&self) -> String {
        dirs::home_dir()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| "/".to_string())
    }

    fn separator(&self) -> char {
        std::path::MAIN_SEPARATOR
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_local_get_home_dir() {
        let home = LocalFileSystem::get_home_dir();
        assert!(!home.is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn rename_and_remove_never_damage_another_file() {
        let dir = std::env::temp_dir().join(format!("slopssh-local-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("folder")).unwrap();
        std::fs::write(dir.join("a"), "a").unwrap();
        std::fs::write(dir.join("b"), "b").unwrap();
        std::fs::write(dir.join("folder/kept"), "kept").unwrap();
        std::os::unix::fs::symlink("folder", dir.join("link")).unwrap();
        let fs = LocalFileSystem::new();
        let path = |name: &str| dir.join(name).to_string_lossy().into_owned();

        let taken = fs.rename(&path("a"), &path("b")).await;
        assert!(matches!(taken, Err(FileSystemError::AlreadyExists(_))));
        assert_eq!(std::fs::read(dir.join("a")).unwrap(), b"a");
        assert_eq!(std::fs::read(dir.join("b")).unwrap(), b"b");
        assert!(fs.rename(&path("folder"), &path("b")).await.is_err());
        fs.rename(&path("a"), &path("c")).await.unwrap();
        assert!(!dir.join("a").exists());

        fs.remove(&path("link")).await.unwrap();
        assert!(dir.join("folder/kept").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn test_local_get_root_drives() {
        let drives = LocalFileSystem::get_root_drives();
        assert!(!drives.is_empty());
    }
}
