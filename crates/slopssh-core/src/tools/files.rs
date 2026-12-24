//! Bounded file search and directory size scans.

use std::future::Future;

use serde::Serialize;

use super::remote_exec::{ExecEnd, ExecLimits};
use super::{ToolError, path_arg, run_tool, sh_command};
use crate::ssh::connection::ClientHandler;

/// Prints NUL-terminated paths prefixed with `d` or `f`.
const EMIT: &str = r#"-exec sh -c 'for p; do if [ -d "$p" ]; then printf "d%s\000" "$p"; else printf "f%s\000" "$p"; fi; done' sh {} +"#;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FoundEntry {
    pub path: String,
    pub is_dir: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResults {
    pub entries: Vec<FoundEntry>,
    pub truncated: bool,
    pub timed_out: bool,
    /// Some directories or files could not be read.
    pub denied: bool,
}

fn parse_entries(output: &[u8]) -> Vec<FoundEntry> {
    output
        .split_inclusive(|byte| *byte == 0)
        // A record cut off by a bound has no terminator.
        .filter_map(|record| record.strip_suffix(b"\0"))
        .filter_map(|record| {
            let (kind, path) = record.split_first()?;
            Some(FoundEntry {
                path: String::from_utf8_lossy(path).into_owned(),
                is_dir: *kind == b'd',
            })
        })
        .collect()
}

fn denied(stderr: &str) -> bool {
    stderr.contains("Permission denied")
}

fn search_command(directory: &str, pattern: &str, content: &str) -> Result<String, ToolError> {
    let mut directory = path_arg(directory)?;
    if !directory.starts_with('/') && !directory.starts_with("./") && directory != "." {
        directory = format!("./{directory}");
    }
    if pattern.is_empty() || pattern.contains('\0') || content.contains('\0') {
        return Err(ToolError::Invalid("Invalid remote search input".into()));
    }
    let filter = if content.is_empty() {
        ""
    } else {
        r#"-type f -exec grep -q -e "$3" -- {} \; "#
    };
    let script = format!(
        r#"[ -d "$1" ] || exit 66
LC_ALL=C find "$1" -name "$2" {filter}{EMIT}"#
    );
    Ok(sh_command(&script, &[&directory, pattern, content]))
}

/// Finds entries by name, optionally keeping only files matching `content`.
pub async fn search_files(
    handle: &russh::client::Handle<ClientHandler>,
    directory: &str,
    pattern: &str,
    content: &str,
    limit: u32,
    cancel: impl Future<Output = ()>,
) -> Result<SearchResults, ToolError> {
    if !(1..=10_000).contains(&limit) {
        return Err(ToolError::Invalid("Invalid result limit".into()));
    }
    let content = if content.trim().is_empty() {
        ""
    } else {
        content
    };
    let command = search_command(directory, pattern, content)?;
    let limits = ExecLimits {
        max_records: Some((0, limit as usize + 1)),
        ..ExecLimits::timeout_secs(60)
    };
    let result = run_tool(handle, &command, limits, cancel).await?;
    if result.exit_code == 66 {
        return Err(ToolError::NotFound);
    }
    let mut entries = parse_entries(&result.stdout);
    let truncated = entries.len() > limit as usize || result.end == ExecEnd::OutputLimit;
    entries.truncate(limit as usize);
    Ok(SearchResults {
        entries,
        truncated,
        timed_out: result.end == ExecEnd::TimedOut,
        denied: denied(&result.stderr_string()),
    })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryScan {
    /// `du -k -d 1` output.
    pub stdout: String,
    pub truncated: bool,
    pub timed_out: bool,
    pub denied: bool,
}

/// Sizes the direct children of `path`, returning partial output on timeout.
pub async fn scan_directory(
    handle: &russh::client::Handle<ClientHandler>,
    path: &str,
    cancel: impl Future<Output = ()>,
) -> Result<DirectoryScan, ToolError> {
    let path = path_arg(path)?;
    let command = sh_command(
        "[ -d \"$1\" ] || exit 66\nLC_ALL=C du -k -d 1 -- \"$1\"",
        &[&path],
    );
    let result = run_tool(handle, &command, ExecLimits::timeout_secs(30), cancel).await?;
    if result.exit_code == 66 {
        return Err(ToolError::NotFound);
    }
    Ok(DirectoryScan {
        stdout: result.stdout_string(),
        truncated: result.end == ExecEnd::OutputLimit,
        timed_out: result.end == ExecEnd::TimedOut,
        denied: denied(&result.stderr_string()),
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn hostile_names_survive_a_real_find() {
        let root = std::env::temp_dir().join(format!("slopssh-find-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("sub dir")).unwrap();
        let names = [
            "-rf",
            "a b.log",
            "new\nline.log",
            "q'uote $(id).log",
            "ü.log",
        ];
        for name in names {
            std::fs::write(root.join(name), "needle\n").unwrap();
        }
        let command = search_command(root.to_str().unwrap(), "*", "needle").unwrap();
        let output = std::process::Command::new("sh")
            .args(["-c", &command])
            .output()
            .unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        let mut found: Vec<String> = parse_entries(&output.stdout)
            .into_iter()
            .map(|entry| entry.path.rsplit('/').next().unwrap().to_string())
            .collect();
        found.sort();
        let mut expected: Vec<String> = names.iter().map(|name| name.to_string()).collect();
        expected.sort();
        assert_eq!(found, expected);
    }

    #[test]
    fn incomplete_records_are_dropped() {
        assert_eq!(
            parse_entries(b"d/a\0f/b\0f/cu"),
            [
                FoundEntry {
                    path: "/a".into(),
                    is_dir: true
                },
                FoundEntry {
                    path: "/b".into(),
                    is_dir: false
                }
            ]
        );
    }

    #[test]
    fn rejects_unusable_input() {
        assert!(search_command("/tmp", "", "").is_err());
        assert!(search_command("", "*", "").is_err());
        assert!(search_command("/tmp", "a\0", "").is_err());
    }
}
