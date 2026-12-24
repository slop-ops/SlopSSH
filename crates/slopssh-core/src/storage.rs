//! Crash-safe files in the configuration directory.
//!
//! Every file is replaced through a synced sibling and a rename, so an
//! interrupted or failed save leaves the previous one intact. Files that cannot
//! be recreated also keep numbered backups and are recovered from them when
//! damaged; what was done is recorded in [`notices`] for the user.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::Serialize;

const MAX_BACKUPS: usize = 5;
const MAX_LINKS: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum NoticeKind {
    /// The file was damaged and a backup was loaded.
    Recovered,
    /// The file was damaged and no backup could be read.
    Lost,
    /// The file could not be read or set aside; it is not written in this run.
    Unreadable,
}

/// Something the user should be told about a stored file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Notice {
    pub kind: NoticeKind,
    pub file: String,
    pub backup: Option<String>,
    pub damaged: Option<String>,
}

#[derive(Default)]
struct State {
    /// Files that must not be written during this run.
    blocked: HashSet<PathBuf>,
    /// Files whose backups must be left exactly as they are during this run.
    frozen: HashSet<PathBuf>,
    notices: Vec<Notice>,
}

/// Also serialises every write made through this module.
static STATE: Mutex<Option<State>> = Mutex::new(None);

fn lock() -> MutexGuard<'static, Option<State>> {
    // The files are only ever replaced whole, so a panic leaves nothing half done.
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What happened to stored files since the application started.
pub fn notices() -> Vec<Notice> {
    lock()
        .as_ref()
        .map(|state| state.notices.clone())
        .unwrap_or_default()
}

fn record(
    state: &mut State,
    kind: NoticeKind,
    path: &Path,
    backup: Option<&Path>,
    damaged: Option<&Path>,
) {
    let show = |path: &Path| path.display().to_string();
    let notice = Notice {
        kind,
        file: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        backup: backup.map(show),
        damaged: damaged.map(show),
    };
    if !state.notices.contains(&notice) {
        state.notices.push(notice);
    }
}

/// Tells the user that `path` is left alone for the rest of this run.
pub fn refuse(path: &Path) {
    let mut guard = lock();
    let state = guard.get_or_insert_default();
    state.blocked.insert(path.to_path_buf());
    record(state, NoticeKind::Unreadable, path, None, None);
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name: OsString = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

fn backup(path: &Path, number: usize) -> PathBuf {
    sibling(path, &format!(".bak.{number}"))
}

/// A name that rotation never touches.
fn damaged_name(path: &Path) -> PathBuf {
    let time = jiff::Timestamp::now().strftime("%Y%m%dT%H%M%S%.6f");
    sibling(path, &format!(".damaged-{time}"))
}

/// Follows symbolic links, so that a linked file is replaced and not the link.
fn link_target(path: &Path) -> io::Result<PathBuf> {
    let mut current = path.to_path_buf();
    for _ in 0..MAX_LINKS {
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                let link = std::fs::read_link(&current)?;
                current = match current.parent() {
                    Some(dir) => dir.join(link),
                    None => link,
                };
            }
            Ok(_) => return Ok(current),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(current),
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("too many symbolic links"))
}

/// Content written and synced beside its destination, not yet in place.
struct Staged {
    temp: PathBuf,
    target: PathBuf,
}

impl Staged {
    fn new(path: &Path, write: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<Self> {
        let target = link_target(path)?;
        let dir = target
            .parent()
            .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "no parent directory"))?;
        std::fs::create_dir_all(dir)?;
        let temp = sibling(&target, &format!(".tmp-{}", std::process::id()));
        // One may be left from a crash of a process that had the same id.
        let _ = std::fs::remove_file(&temp);

        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&temp)?;
        // From here on, dropping removes the temporary file.
        let staged = Self { temp, target };
        write(&mut file)?;
        #[cfg(unix)]
        if let Ok(existing) = std::fs::metadata(&staged.target)
            && existing.is_file()
        {
            file.set_permissions(existing.permissions())?;
        }
        file.sync_all()?;
        Ok(staged)
    }

    fn commit(self) -> io::Result<()> {
        std::fs::rename(&self.temp, &self.target)?;
        // Makes the rename itself durable; Windows cannot open directories. The
        // new content is already in place, so a failure here is not a failed save.
        #[cfg(unix)]
        if let Some(dir) = self.target.parent()
            && let Err(error) = File::open(dir).and_then(|dir| dir.sync_all())
        {
            tracing::warn!(%error, "Could not sync the directory");
        }
        Ok(())
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        // Already gone after a successful rename.
        let _ = std::fs::remove_file(&self.temp);
    }
}

fn replace(path: &Path, content: &[u8]) -> io::Result<()> {
    Staged::new(path, |file| file.write_all(content))?.commit()
}

/// Replaces `path` with `content`, or leaves it as it was.
///
/// Keeps the permissions of an existing file (new files are private) and writes
/// through symbolic links.
pub fn write_atomic(path: &Path, content: &[u8]) -> io::Result<()> {
    let _guard = lock();
    replace(path, content)
}

/// Reads a file, recovering it from its backups if `parse` rejects it.
///
/// `None` means there is nothing to load: the file does not exist, or nothing
/// usable was found, in which case [`notices`] says why.
pub fn load<T>(path: &Path, parse: impl Fn(&[u8]) -> Option<T>) -> Option<T> {
    let mut guard = lock();
    let state = guard.get_or_insert_default();
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::error!(path = %path.display(), %error, "Could not read a stored file");
            state.blocked.insert(path.to_path_buf());
            record(state, NoticeKind::Unreadable, path, None, None);
            return None;
        }
    };
    if let Some(value) = parse(&bytes) {
        return Some(value);
    }

    // Already reported: snippets are read again each time they are listed.
    if state.frozen.contains(path) {
        return None;
    }
    let damaged = damaged_name(path);
    if let Err(error) = replace(&damaged, &bytes) {
        tracing::error!(path = %path.display(), %error, "Could not set a damaged file aside");
        state.blocked.insert(path.to_path_buf());
        record(state, NoticeKind::Unreadable, path, None, None);
        return None;
    }
    for number in 1..=MAX_BACKUPS {
        let candidate = backup(path, number);
        let Ok(bytes) = std::fs::read(&candidate) else {
            continue;
        };
        if let Some(value) = parse(&bytes) {
            // If this fails the damaged file stays, and is recovered again next time.
            if let Err(error) = replace(path, &bytes) {
                tracing::warn!(path = %path.display(), %error, "Could not restore the backup");
            }
            record(
                state,
                NoticeKind::Recovered,
                path,
                Some(&candidate),
                Some(&damaged),
            );
            return Some(value);
        }
    }
    state.frozen.insert(path.to_path_buf());
    record(state, NoticeKind::Lost, path, None, Some(&damaged));
    None
}

/// Saves a file that keeps numbered backups. `valid` tells whether content can
/// be loaded again.
pub fn save(path: &Path, content: &[u8], valid: impl Fn(&[u8]) -> bool) -> io::Result<()> {
    save_with(path, |file| file.write_all(content), valid)
}

fn save_with(
    path: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
    valid: impl Fn(&[u8]) -> bool,
) -> io::Result<()> {
    let mut guard = lock();
    let state = guard.get_or_insert_default();
    if state.blocked.contains(path) {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            format!(
                "{} could not be read, so nothing is written to it until SlopSSH is restarted",
                path.display()
            ),
        ));
    }
    // Written first: a save that fails must not move the backups.
    let staged = Staged::new(path, write)?;
    if !state.frozen.contains(path) {
        match std::fs::read(path) {
            Ok(current) => rotate(path, &current, &valid)?,
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    staged.commit()
}

fn rotate(path: &Path, current: &[u8], valid: &impl Fn(&[u8]) -> bool) -> io::Result<()> {
    // Repeating a failed save must not fill the history with one version.
    if std::fs::read(backup(path, 1)).is_ok_and(|newest| newest == current) {
        return Ok(());
    }
    let oldest = backup(path, MAX_BACKUPS);
    match std::fs::read(&oldest) {
        Ok(bytes) if valid(&bytes) => std::fs::remove_file(&oldest)?,
        // It may be repairable by hand, so it is set aside and not deleted.
        Ok(_) => std::fs::rename(&oldest, damaged_name(path))?,
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    for number in (2..=MAX_BACKUPS).rev() {
        let newer = backup(path, number - 1);
        if newer.exists() {
            std::fs::rename(&newer, backup(path, number))?;
        }
    }
    replace(&backup(path, 1), current)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);

    impl Dir {
        fn new() -> Self {
            let dir =
                std::env::temp_dir().join(format!("slopssh-storage-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn file(&self) -> PathBuf {
            self.0.join("data.json")
        }
        fn names(&self) -> Vec<String> {
            let mut names: Vec<_> = std::fs::read_dir(&self.0)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn parse(bytes: &[u8]) -> Option<u32> {
        serde_json::from_slice::<Vec<u32>>(bytes)
            .ok()
            .and_then(|list| list.first().copied())
    }

    fn valid(bytes: &[u8]) -> bool {
        parse(bytes).is_some()
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    fn notice_for(path: &Path) -> Option<Notice> {
        let dir = path.parent().unwrap().display().to_string();
        notices().into_iter().find(|notice| {
            [&notice.backup, &notice.damaged]
                .into_iter()
                .flatten()
                .any(|named| named.starts_with(&dir))
        })
    }

    fn damaged_files(dir: &Dir) -> Vec<String> {
        dir.names()
            .into_iter()
            .filter(|name| name.contains(".damaged-"))
            .collect()
    }

    #[test]
    fn a_truncated_file_is_kept_and_the_newest_good_backup_loaded() {
        let dir = Dir::new();
        let path = dir.file();
        for content in ["[1]", "[2]", "[3]"] {
            save(&path, content.as_bytes(), valid).unwrap();
        }
        std::fs::write(&path, "[3").unwrap();
        std::fs::write(backup(&path, 1), "[").unwrap();

        assert_eq!(load(&path, parse), Some(1));
        assert_eq!(read(&path), "[1]");
        let kept = damaged_files(&dir);
        assert_eq!(kept.len(), 1);
        assert_eq!(read(&dir.0.join(&kept[0])), "[3");
        let notice = notice_for(&path).unwrap();
        assert_eq!(notice.kind, NoticeKind::Recovered);
        assert!(notice.backup.unwrap().ends_with("data.json.bak.2"));

        // Later saves never rotate the damaged copy.
        for number in 10..20 {
            save(&path, format!("[{number}]").as_bytes(), valid).unwrap();
        }
        assert_eq!(read(&dir.0.join(&kept[0])), "[3");
    }

    #[test]
    fn an_unreadable_file_is_never_written() {
        let dir = Dir::new();
        let path = dir.file();
        // Reading a directory fails for every user, including root.
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("kept"), "x").unwrap();
        std::fs::write(backup(&path, 1), "[1]").unwrap();

        assert_eq!(load(&path, parse), None);
        let error = save(&path, b"[9]", valid).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::PermissionDenied);
        assert_eq!(dir.names(), ["data.json", "data.json.bak.1"]);
        assert_eq!(read(&backup(&path, 1)), "[1]");
    }

    #[test]
    fn with_every_backup_damaged_none_is_rotated_or_overwritten() {
        let dir = Dir::new();
        let path = dir.file();
        std::fs::write(&path, "[").unwrap();
        for number in 1..=MAX_BACKUPS {
            std::fs::write(backup(&path, number), format!("broken {number}")).unwrap();
        }

        assert_eq!(load(&path, parse), None);
        assert_eq!(notice_for(&path).unwrap().kind, NoticeKind::Lost);
        // Reading it again neither copies nor reports it a second time.
        assert_eq!(load(&path, parse), None);
        assert_eq!(damaged_files(&dir).len(), 1);
        for content in ["[1]", "[2]", "[3]"] {
            save(&path, content.as_bytes(), valid).unwrap();
        }
        for number in 1..=MAX_BACKUPS {
            assert_eq!(read(&backup(&path, number)), format!("broken {number}"));
        }
        assert_eq!(read(&path), "[3]");
    }

    #[test]
    fn a_damaged_oldest_backup_is_set_aside_and_not_deleted() {
        let dir = Dir::new();
        let path = dir.file();
        std::fs::write(&path, "[1]").unwrap();
        std::fs::write(backup(&path, MAX_BACKUPS), "by hand").unwrap();
        save(&path, b"[2]", valid).unwrap();
        let kept = damaged_files(&dir);
        assert_eq!(read(&dir.0.join(&kept[0])), "by hand");
    }

    #[test]
    fn a_save_failing_midway_changes_nothing() {
        let dir = Dir::new();
        let path = dir.file();
        save(&path, b"[1]", valid).unwrap();
        save(&path, b"[2]", valid).unwrap();
        let before = dir.names();

        for _ in 0..8 {
            let failed = save_with(
                &path,
                |file| {
                    file.write_all(b"[3")?;
                    Err(io::Error::new(ErrorKind::StorageFull, "disk full"))
                },
                valid,
            );
            assert_eq!(failed.unwrap_err().kind(), ErrorKind::StorageFull);
        }
        assert_eq!(dir.names(), before);
        assert_eq!(read(&path), "[2]");
        assert_eq!(read(&backup(&path, 1)), "[1]");
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_file_stays_linked_and_keeps_its_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = Dir::new();
        let dotfiles = dir.0.join("dotfiles");
        std::fs::create_dir(&dotfiles).unwrap();
        let real = dotfiles.join("real.json");
        std::fs::write(&real, "[1]").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o640)).unwrap();
        let path = dir.file();
        // Relative, as dotfile managers usually make them.
        std::os::unix::fs::symlink("dotfiles/real.json", &path).unwrap();

        save(&path, b"[2]", valid).unwrap();
        assert!(std::fs::symlink_metadata(&path).unwrap().is_symlink());
        assert_eq!(read(&real), "[2]");
        assert_eq!(
            std::fs::metadata(&real).unwrap().permissions().mode() & 0o777,
            0o640
        );

        // Recovery writes through the link too.
        std::fs::write(&real, "[").unwrap();
        assert_eq!(load(&path, parse), Some(1));
        assert!(std::fs::symlink_metadata(&path).unwrap().is_symlink());
        assert_eq!(read(&real), "[1]");

        let new = dir.0.join("new.json");
        write_atomic(&new, b"x").unwrap();
        assert_eq!(
            std::fs::metadata(&new).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}
