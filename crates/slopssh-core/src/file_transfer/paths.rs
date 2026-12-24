//! Path rules. Remote paths are always POSIX; local paths follow the host OS.

use std::path::Path;

use super::error::{ErrorKind, TransferError};

/// Marker that identifies staged files created by this application.
pub const STAGE_MARKER: &str = ".slopssh-part-";

/// Accepts a single file name. Names can come from a remote server, so anything
/// that could escape the destination directory is rejected.
pub fn check_name(name: &str, local: bool) -> Result<(), TransferError> {
    let windows = local && cfg!(windows);
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains(['/', '\0'])
        || (windows && name.contains(['\\', ':', '*', '?', '"', '<', '>', '|']))
    {
        return Err(TransferError::new(
            ErrorKind::Unsupported,
            format!("{name:?} is not a valid file name"),
        ));
    }
    Ok(())
}

/// Joins a POSIX directory and name, whatever the host OS.
pub fn remote_join(dir: &str, name: &str) -> String {
    format!("{}/{name}", dir.trim_end_matches('/'))
}

/// Joins a local directory and a validated name.
pub fn local_join(dir: &str, name: &str) -> Result<String, TransferError> {
    check_name(name, true)?;
    Ok(Path::new(dir).join(name).to_string_lossy().into_owned())
}

/// Splits a path into directory and file name.
pub fn split(path: &str, local: bool) -> Result<(String, String), TransferError> {
    let separator = |c: char| c == '/' || (local && cfg!(windows) && c == '\\');
    let Some(at) = path.rfind(separator) else {
        check_name(path, local)?;
        return Ok((".".to_string(), path.to_string()));
    };
    let name = &path[at + 1..];
    check_name(name, local)?;
    let mut dir = &path[..at];
    // Keep the separator of a root such as "/" or "C:\".
    if dir.is_empty() || (local && cfg!(windows) && dir.ends_with(':')) {
        dir = &path[..=at];
    }
    Ok((dir.to_string(), name.to_string()))
}

/// Joins a directory returned by [`split`] with a name.
pub fn join(dir: &str, name: &str, local: bool) -> String {
    if local {
        Path::new(dir).join(name).to_string_lossy().into_owned()
    } else {
        remote_join(dir, name)
    }
}

/// `report.tar.gz` becomes `report (1).tar.gz`; index 0 is the name itself.
pub fn numbered(name: &str, index: u32) -> String {
    if index == 0 {
        return name.to_string();
    }
    // A leading dot marks a hidden file, not an extension.
    let body = name.strip_prefix('.').unwrap_or(name);
    let offset = name.len() - body.len();
    let split = body
        .rfind('.')
        .map(|dot| {
            let stem = &body[..dot];
            if stem.ends_with(".tar") {
                dot - ".tar".len()
            } else {
                dot
            }
        })
        .filter(|dot| *dot > 0)
        .map_or(name.len(), |dot| dot + offset);
    format!("{} ({index}){}", &name[..split], &name[split..])
}

/// A recognisable, unique sibling name that stays within file name limits.
pub fn staged_name(name: &str) -> String {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let mut keep = name.len().min(180);
    while !name.is_char_boundary(keep) {
        keep -= 1;
    }
    format!(".{}{STAGE_MARKER}{}", &name[..keep], &id[..12])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_names_that_leave_the_directory() {
        for name in ["", ".", "..", "a/b", "../x", "/etc/passwd", "a\0b"] {
            assert!(check_name(name, true).is_err(), "{name:?}");
            assert!(local_join("/tmp", name).is_err(), "{name:?}");
        }
        assert!(check_name("-rf $(x); 'ü'", false).is_ok());
    }

    #[test]
    fn splits_and_joins_posix_paths() {
        assert_eq!(split("/a/b", false).unwrap(), ("/a".into(), "b".into()));
        assert_eq!(split("/b", false).unwrap(), ("/".into(), "b".into()));
        assert_eq!(remote_join("/", "b"), "/b");
        assert_eq!(remote_join("/a/", "b"), "/a/b");
        // A backslash is an ordinary character in a remote file name.
        assert_eq!(
            split("/a/b\\c", false).unwrap(),
            ("/a".into(), "b\\c".into())
        );
        assert!(split("/a/", false).is_err());
    }

    #[test]
    fn numbers_copies_before_the_extension() {
        assert_eq!(numbered("a.txt", 1), "a (1).txt");
        assert_eq!(numbered("a.tar.gz", 2), "a (2).tar.gz");
        assert_eq!(numbered(".env", 1), ".env (1)");
        assert_eq!(numbered(".config.json", 1), ".config (1).json");
        assert_eq!(numbered("Makefile", 3), "Makefile (3)");
        assert_eq!(numbered("ü.é", 1), "ü (1).é");
    }

    #[test]
    fn staged_names_are_marked_unique_and_bounded() {
        let long = "é".repeat(120);
        let first = staged_name(&long);
        assert!(first.contains(STAGE_MARKER));
        assert!(first.len() <= 255);
        assert_ne!(first, staged_name(&long));
    }
}
