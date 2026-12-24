//! Archive commands run on the server. Names are data: every path is quoted,
//! and neither creating nor extracting can overwrite anything.

use std::time::Duration;

use russh::ChannelMsg;
use russh::client::Handle;

use crate::file_transfer::endpoint::{Endpoint, Result};
use crate::file_transfer::error::{ErrorKind, TransferError};
use crate::file_transfer::journal::{Journal, Owner};
use crate::file_transfer::paths;
use crate::file_transfer::sftp::Remote;
use crate::ssh::channel::open_session_channel;
use crate::ssh::connection::ClientHandler;
use crate::utils::shell_escape;

const TIMEOUT: Duration = Duration::from_secs(600);
const OUTPUT_LIMIT: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Tar,
    TarGz,
    TarBz2,
    TarXz,
    Zip,
}

const SUFFIXES: [(&str, Format); 8] = [
    (".tar.gz", Format::TarGz),
    (".tgz", Format::TarGz),
    (".tar.bz2", Format::TarBz2),
    (".tbz2", Format::TarBz2),
    (".tar.xz", Format::TarXz),
    (".txz", Format::TarXz),
    (".tar", Format::Tar),
    (".zip", Format::Zip),
];

/// The format and the name without its archive suffix.
pub fn detect(name: &str) -> Option<(Format, &str)> {
    let lower = name.to_ascii_lowercase();
    SUFFIXES.iter().find_map(|(suffix, format)| {
        lower
            .ends_with(suffix)
            .then(|| (*format, &name[..name.len() - suffix.len()]))
    })
}

fn invalid(message: impl Into<String>) -> TransferError {
    TransferError::new(ErrorKind::Unsupported, message)
}

fn absolute(path: &str) -> Result<()> {
    if path.starts_with('/') && !path.contains('\0') {
        Ok(())
    } else {
        Err(invalid(format!("{path:?} is not an absolute remote path")))
    }
}

/// Packs entries of one directory into `output`, storing relative names.
pub fn create_command(format: Format, sources: &[String], output: &str) -> Result<String> {
    absolute(output)?;
    let mut parent = None;
    let mut names = Vec::new();
    for source in sources {
        absolute(source)?;
        let (dir, name) = paths::split(source, false)?;
        if parent.get_or_insert_with(|| dir.clone()) != &dir {
            return Err(invalid("Archived items must be in the same folder"));
        }
        // The prefix keeps a leading dash from being read as an option.
        names.push(shell_escape(&format!("./{name}")));
    }
    let parent = parent.ok_or_else(|| invalid("Nothing to archive"))?;
    let tool = match format {
        Format::Tar => "tar -cf",
        Format::TarGz => "tar -czf",
        Format::TarBz2 => "tar -cjf",
        Format::TarXz => "tar -cJf",
        Format::Zip => "zip -qry",
    };
    let separator = if format == Format::Zip { "" } else { "-- " };
    Ok(format!(
        "cd {} && {tool} {} {separator}{}",
        shell_escape(&parent),
        shell_escape(output),
        names.join(" ")
    ))
}

/// Unpacks into a directory that must not exist yet.
pub fn extract_command(format: Format, archive: &str, target: &str) -> Result<String> {
    absolute(archive)?;
    absolute(target)?;
    let into = shell_escape(target);
    let unpack = match format {
        Format::Zip => {
            // unzip treats the archive name as a wildcard pattern.
            let (dir, name) = paths::split(archive, false)?;
            let literal = name
                .replace('[', "[[]")
                .replace('*', "[*]")
                .replace('?', "[?]");
            let pattern = paths::remote_join(&dir, &literal);
            format!("unzip -q -n {} -d {into}", shell_escape(&pattern))
        }
        _ => {
            let flag = match format {
                Format::TarGz => "-z",
                Format::TarBz2 => "-j",
                Format::TarXz => "-J",
                _ => "",
            };
            format!("tar {flag} -xf {} -C {into}", shell_escape(archive))
        }
    };
    Ok(format!("mkdir {into} && {unpack}"))
}

/// Runs a command and waits for its exit status, which servers may send after
/// the end of the output.
async fn execute(handle: &Handle<ClientHandler>, command: &str, what: &str) -> Result<()> {
    let lost = |error: russh::Error| {
        TransferError::new(ErrorKind::Lost, format!("{what} failed: {error}"))
    };
    let run = async {
        let mut channel = open_session_channel(handle)
            .await
            .map_err(|error| TransferError::other(format!("{what} failed: {error}")))?;
        channel.exec(true, command).await.map_err(lost)?;
        let mut output = Vec::new();
        let mut status = None;
        while let Some(message) = channel.wait().await {
            match message {
                ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => {
                    // Only the start is shown; keep the buffer bounded.
                    let room = OUTPUT_LIMIT.saturating_sub(output.len());
                    output.extend_from_slice(&data[..data.len().min(room)]);
                }
                ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
                _ => {}
            }
        }
        Ok((status, output))
    };
    let (status, output) = tokio::time::timeout(TIMEOUT, run)
        .await
        .map_err(|_| TransferError::new(ErrorKind::Lost, format!("{what} timed out")))??;
    let text = String::from_utf8_lossy(&output);
    match status {
        Some(0) => Ok(()),
        Some(status) => Err(TransferError::other(format!(
            "{what} failed (exit {status}): {}",
            text.trim()
        ))),
        None => Err(TransferError::new(
            ErrorKind::Lost,
            format!("{what} ended without a status: {}", text.trim()),
        )),
    }
}

/// Creates an archive next to `requested`, or under a numbered name if that is
/// taken, and returns the path used.
pub async fn create(
    handle: &Handle<ClientHandler>,
    remote: &Remote,
    journal: &Journal,
    owner: &Owner,
    sources: &[String],
    requested: &str,
) -> Result<String> {
    let (dir, name) = paths::split(requested, false)?;
    let (format, _) = detect(&name).ok_or_else(|| invalid("Unsupported archive format"))?;
    // zip adds ".zip" to a name without an extension, so keep the suffix last.
    let temp_name = match format {
        Format::Zip => format!("{}.zip", paths::staged_name(&name)),
        _ => paths::staged_name(&name),
    };
    let temp = paths::remote_join(&dir, &temp_name);
    let command = create_command(format, sources, &temp)?;
    let entry = journal.add(false, owner, &temp, requested).await?;
    let result = async {
        execute(handle, &command, "Archive creation").await?;
        for index in 0..1000 {
            let candidate = paths::remote_join(&dir, &paths::numbered(&name, index));
            if remote.lstat(&candidate).await?.is_some() {
                continue;
            }
            match remote.rename_new(&temp, &candidate).await {
                Ok(()) => return Ok(candidate),
                Err(error) => {
                    if remote.lstat(&candidate).await?.is_none() {
                        return Err(error);
                    }
                }
            }
        }
        Err(TransferError::other("No free archive name is left"))
    }
    .await;
    match remote.remove_file(&temp).await {
        Err(error) if error.kind != ErrorKind::NotFound => {
            tracing::warn!(%error, "A partial archive was left behind");
            journal.release(&entry);
        }
        _ => journal.forget(&entry).await,
    }
    result
}

/// Unpacks into a new folder named after the archive and returns its path.
pub async fn extract(
    handle: &Handle<ClientHandler>,
    remote: &Remote,
    archive: &str,
) -> Result<String> {
    let (dir, name) = paths::split(archive, false)?;
    let (format, stem) = detect(&name).ok_or_else(|| invalid("Unsupported archive format"))?;
    let stem = if stem.is_empty() { "extracted" } else { stem };
    for index in 0..1000 {
        let target = paths::remote_join(&dir, &paths::numbered(stem, index));
        if remote.lstat(&target).await?.is_some() {
            continue;
        }
        let command = extract_command(format, archive, &target)?;
        execute(handle, &command, "Extraction")
            .await
            .map_err(|error| error.context(format!("Partial output may remain in {target}")))?;
        return Ok(target);
    }
    Err(TransferError::other("No free folder name is left"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_hostile_names() {
        let sources = [
            "/srv/a b/-rf".to_string(),
            "/srv/a b/$(reboot) 'x'".to_string(),
        ];
        let command = create_command(Format::TarGz, &sources, "/srv/out.tar.gz").unwrap();
        assert_eq!(
            command,
            r"cd '/srv/a b' && tar -czf /srv/out.tar.gz -- ./-rf './$(reboot) '\''x'\'''"
        );
    }

    #[test]
    fn rejects_mixed_folders_relative_paths_and_empty_selections() {
        let mixed = ["/a/x".to_string(), "/b/y".to_string()];
        assert!(create_command(Format::Tar, &mixed, "/o.tar").is_err());
        assert!(create_command(Format::Tar, &[], "/o.tar").is_err());
        assert!(create_command(Format::Tar, &["rel".to_string()], "/o.tar").is_err());
        assert!(extract_command(Format::Tar, "/a.tar", "rel").is_err());
    }

    #[test]
    fn extraction_needs_a_new_folder_and_literal_zip_names() {
        assert_eq!(
            extract_command(Format::Zip, "/d/a[1]*.zip", "/d/out").unwrap(),
            "mkdir /d/out && unzip -q -n '/d/a[[]1][*].zip' -d /d/out"
        );
        let tar = extract_command(Format::TarXz, "/d/a.txz", "/d/a").unwrap();
        assert_eq!(tar, "mkdir /d/a && tar -J -xf /d/a.txz -C /d/a");
        assert_eq!(detect("A.TAR.GZ"), Some((Format::TarGz, "A")));
        assert_eq!(detect("notes.txt"), None);
    }
}
