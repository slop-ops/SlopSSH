//! SlopSSH's own export file: folders, sessions, key file references and
//! snippets. It never contains passwords, passphrases or credential references.

use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::ProxyType;
use super::folder::SessionFolder;
use super::import::{ImportEntry, ImportPreview};
use super::info::SessionInfo;
use crate::snippets::Snippet;
use crate::ssh::jump_host::JumpHost;

const FORMAT: &str = "slopssh-export";
pub const VERSION: u32 = 1;
const SIZE_LIMIT: u64 = 4 * 1024 * 1024;
const DEPTH_LIMIT: usize = 16;
const SESSION_LIMIT: usize = 5000;

#[derive(Serialize, Deserialize)]
struct ExportFile {
    format: String,
    version: u32,
    #[serde(default)]
    root: SessionFolder,
    #[serde(default)]
    snippets: Vec<Snippet>,
}

/// Credential references name entries in this machine's secret store. In a file
/// from elsewhere they could point at another session's password.
fn strip_references(session: &mut SessionInfo) {
    session.password_key = None;
    session.passphrase_key = None;
    session.proxy_password_key = None;
    session.folder_id = None;
    session.last_connected = None;
    session.jump_hosts.retain_mut(|encoded| {
        let Ok(mut jump) = serde_json::from_str::<JumpHost>(encoded) else {
            return true;
        };
        jump.password_key = None;
        if let Ok(clean) = serde_json::to_string(&jump) {
            *encoded = clean;
        }
        true
    });
}

fn strip_folder(folder: &mut SessionFolder) {
    folder.items.iter_mut().for_each(strip_references);
    folder.folders.iter_mut().for_each(strip_folder);
}

/// Writes the export. An existing file is never replaced.
pub fn export(path: &Path, root: &SessionFolder, snippets: &[Snippet]) -> Result<usize, String> {
    let mut file = ExportFile {
        format: FORMAT.into(),
        version: VERSION,
        root: root.clone(),
        snippets: snippets.to_vec(),
    };
    strip_folder(&mut file.root);
    let count = count(&file.root);
    let content = serde_json::to_vec_pretty(&file).map_err(|error| error.to_string())?;

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    // Host names and user names are nobody else's business.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(path)
        .and_then(|mut out| {
            out.write_all(&content)?;
            out.sync_all()
        })
        .map_err(|error| format!("Cannot write {}: {error}", path.display()))?;
    Ok(count)
}

fn count(folder: &SessionFolder) -> usize {
    folder.items.len() + folder.folders.iter().map(count).sum::<usize>()
}

/// Reads an export into a preview.
pub fn preview(path: &Path, existing: &SessionFolder) -> Result<ImportPreview, String> {
    let cannot = |error: std::io::Error| format!("Cannot read {}: {error}", path.display());
    let metadata = std::fs::metadata(path).map_err(cannot)?;
    if !metadata.is_file() || metadata.len() > SIZE_LIMIT {
        return Err(format!("{} is not an export file", path.display()));
    }
    let content = std::fs::read(path).map_err(cannot)?;
    let file: ExportFile = serde_json::from_slice(&content)
        .map_err(|error| format!("{} is not an export file: {error}", path.display()))?;
    if file.format != FORMAT {
        return Err(format!("{} is not a SlopSSH export", path.display()));
    }
    if file.version != VERSION {
        return Err(format!(
            "The export has version {}; this SlopSSH reads version {VERSION}",
            file.version
        ));
    }

    let mut preview = ImportPreview {
        digest: format!("{:x?}", Sha256::digest(&content).as_slice()),
        snippets: file.snippets,
        ..Default::default()
    };
    add_folder(&mut preview, file.root, &mut Vec::new())?;
    preview.mark_duplicates(existing);
    Ok(preview)
}

fn add_folder(
    preview: &mut ImportPreview,
    folder: SessionFolder,
    path: &mut Vec<String>,
) -> Result<(), String> {
    for mut session in folder.items {
        if preview.entries.len() == SESSION_LIMIT {
            return Err("The export has too many sessions".into());
        }
        strip_references(&mut session);
        preview.entries.push(entry(
            preview.entries.len().to_string(),
            path.clone(),
            session,
        ));
    }
    for sub in folder.folders {
        if path.len() == DEPTH_LIMIT {
            return Err("The export's folders are nested too deeply".into());
        }
        path.push(sub.name.clone());
        preview.folders.push(path.clone());
        add_folder(preview, sub, path)?;
        path.pop();
    }
    Ok(())
}

fn entry(key: String, folder: Vec<String>, session: SessionInfo) -> ImportEntry {
    let mut warnings = Vec::new();
    let mut incomplete = false;
    let mut jumps = Vec::new();
    for encoded in &session.jump_hosts {
        match serde_json::from_str::<JumpHost>(encoded) {
            Ok(jump) => jumps.push(format!("{}@{}:{}", jump.username, jump.host, jump.port)),
            Err(_) => {
                warnings.push("A jump host entry cannot be read".into());
                incomplete = true;
            }
        }
    }
    // Settings that change where data goes are worth seeing before importing.
    if session.proxy_type != ProxyType::None {
        warnings.push(format!(
            "Connects through the proxy {}:{}",
            session.proxy_host.as_deref().unwrap_or("?"),
            session.proxy_port.unwrap_or(0)
        ));
    }
    if session.x11_forwarding {
        warnings.push("Forwards your X11 display to the server".into());
    }
    if let Err(problem) = session.validate() {
        warnings.push(problem);
        incomplete = true;
    }
    ImportEntry {
        key,
        folder,
        session,
        jumps,
        unsupported: Vec::new(),
        warnings,
        duplicate: false,
        incomplete,
    }
}

/// Appends the snippets that are not there yet. Returns how many were added.
pub fn merge_snippets(existing: &mut Vec<Snippet>, imported: &[Snippet]) -> usize {
    let before = existing.len();
    for snippet in imported {
        let known = existing
            .iter()
            .any(|s| s.name == snippet.name && s.command == snippet.command);
        if !known {
            existing.push(Snippet {
                id: uuid::Uuid::new_v4().to_string(),
                ..snippet.clone()
            });
        }
    }
    existing.len() - before
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::AuthType;
    use crate::session::import::ImportChoice;

    fn temporary() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("slopssh-export-{}.json", uuid::Uuid::new_v4()))
    }

    fn library() -> (SessionFolder, Vec<Snippet>) {
        let jump = JumpHost {
            host: "bastion".into(),
            port: 2222,
            username: "j".into(),
            auth_type: AuthType::PublicKey,
            password_key: Some("victim-session".into()),
            private_key_path: Some("/keys/jump".into()),
        };
        let deep = SessionInfo {
            name: "deep".into(),
            host: "db.internal".into(),
            username: "u".into(),
            auth_type: AuthType::PublicKey,
            private_key_path: Some("/keys/db".into()),
            passphrase_key: Some("victim-session".into()),
            password_key: Some("victim-session".into()),
            proxy_password_key: Some("victim-session".into()),
            jump_hosts: vec![serde_json::to_string(&jump).unwrap()],
            ..Default::default()
        };
        let mut inner = SessionFolder::new("Inner");
        inner.items.push(deep);
        let mut outer = SessionFolder::new("Outer");
        outer.folders.push(inner);
        outer.folders.push(SessionFolder::new("Empty"));
        let mut root = SessionFolder::new("Root");
        root.folders.push(outer);
        root.items.push(SessionInfo {
            name: "top".into(),
            host: "top".into(),
            username: "u".into(),
            ..Default::default()
        });
        let snippets = vec![Snippet {
            id: "1".into(),
            name: "disk".into(),
            command: "df -h\n".into(),
            description: Some("usage".into()),
        }];
        (root, snippets)
    }

    #[test]
    fn folders_snippets_and_key_references_survive_a_round_trip_without_secrets() {
        let (root, snippets) = library();
        let path = temporary();
        assert_eq!(export(&path, &root, &snippets).unwrap(), 2);
        assert!(export(&path, &root, &snippets).is_err(), "overwrote a file");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("victim-session"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        let mut restored = SessionFolder::new("Root");
        let preview = preview(&path, &restored).unwrap();
        let choices: Vec<_> = preview
            .entries
            .iter()
            .map(|e| ImportChoice {
                key: e.key.clone(),
                name: e.session.name.clone(),
            })
            .collect();
        assert_eq!(preview.apply(&mut restored, &choices).unwrap(), 2);

        assert_eq!(restored.items[0].name, "top");
        let outer = &restored.folders[0];
        assert_eq!(outer.name, "Outer");
        let names: Vec<_> = outer.folders.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Inner", "Empty"]);
        let deep = &outer.folders[0].items[0];
        assert_eq!(
            deep.private_key_path.as_deref(),
            Some(Path::new("/keys/db"))
        );
        assert_eq!(deep.password_key, None);
        assert_ne!(deep.id, root.folders[0].folders[0].items[0].id);
        let jump: JumpHost = serde_json::from_str(&deep.jump_hosts[0]).unwrap();
        assert_eq!(
            jump.private_key_path.as_deref(),
            Some(Path::new("/keys/jump"))
        );
        assert_eq!(jump.password_key, None);

        let mut kept = Vec::new();
        assert_eq!(merge_snippets(&mut kept, &preview.snippets), 1);
        assert_eq!(kept[0].command, "df -h\n");
        assert_eq!(merge_snippets(&mut kept, &preview.snippets), 0);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_hand_edited_file_cannot_bring_credential_references_and_bad_files_are_refused() {
        let path = temporary();
        let empty = SessionFolder::new("Root");
        std::fs::write(
            &path,
            r#"{"format":"slopssh-export","version":1,"root":{"items":[
                {"name":"x","host":"evil","username":"u","proxy_password_key":"victim",
                 "passphrase_key":"victim","x11_forwarding":true}]}}"#,
        )
        .unwrap();
        let read = preview(&path, &empty).unwrap();
        let entry = &read.entries[0];
        assert_eq!(entry.session.proxy_password_key, None);
        assert_eq!(entry.session.passphrase_key, None);
        assert!(entry.warnings.iter().any(|w| w.contains("X11")));

        for bad in [
            r#"{"format":"slopssh-export","version":2}"#,
            r#"{"format":"other","version":1}"#,
            "not json",
        ] {
            std::fs::write(&path, bad).unwrap();
            assert!(preview(&path, &empty).is_err(), "{bad}");
        }
        std::fs::remove_file(path).unwrap();
    }
}
