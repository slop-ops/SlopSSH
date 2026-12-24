//! SSH key discovery, generation, and deployment.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Metadata about an SSH key pair.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SshKeyInfo {
    /// Filesystem path to the private key.
    pub path: String,
    /// Filename of the key.
    pub name: String,
    /// Key format (e.g. "OpenSSH", "RSA (PEM)").
    pub key_type: String,
    /// SHA-256 fingerprint of the public key, if available.
    pub fingerprint: Option<String>,
    /// Whether a `.pub` companion file exists.
    pub has_public_key: bool,
}

/// Utility for listing, generating, and deploying SSH keys.
pub struct KeyManager;

impl KeyManager {
    /// Lists all SSH private keys found in `~/.ssh/`.
    pub fn list_local_keys() -> anyhow::Result<Vec<SshKeyInfo>> {
        let ssh_dir = Self::ssh_dir()?;
        Ok(Self::list_local_keys_sync(&ssh_dir))
    }

    /// Lists public keys from the remote host's `authorized_keys`.
    pub async fn list_remote_keys(
        handle: &russh::client::Handle<super::connection::ClientHandler>,
    ) -> anyhow::Result<Vec<SshKeyInfo>> {
        let command = crate::tools::sh_command(
            "[ -e \"$HOME/.ssh/authorized_keys\" ] || exit 0\nhead -c 262144 \"$HOME/.ssh/authorized_keys\"",
            &[],
        );
        let result = crate::tools::remote_exec::RemoteExecutor::execute(handle, &command, 10)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to list remote keys: {}", e))?;
        if result.exit_code != 0 {
            anyhow::bail!(
                "Failed to read authorized_keys: {}",
                result.stderr_string().trim()
            );
        }

        Ok(Self::parse_authorized_keys(&result.stdout_string()))
    }

    /// Parses `authorized_keys`, including entries with options before the key.
    fn parse_authorized_keys(content: &str) -> Vec<SshKeyInfo> {
        content
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .filter_map(|line| {
                let (key_type, rest) = Self::split_key(line)?;
                let (blob, comment) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
                let comment = comment.trim();
                Some(SshKeyInfo {
                    path: "~/.ssh/authorized_keys".to_string(),
                    name: if comment.is_empty() { "key" } else { comment }.to_string(),
                    key_type: key_type.to_string(),
                    fingerprint: Some(Self::truncate_fingerprint(blob)),
                    has_public_key: true,
                })
            })
            .collect()
    }

    /// Finds the key type outside quoted options and returns it with the rest.
    fn split_key(line: &str) -> Option<(&str, &str)> {
        let mut quoted = false;
        let mut escaped = false;
        let mut start = 0;
        for (index, character) in line.char_indices() {
            match character {
                '\\' if !escaped => {
                    escaped = true;
                    continue;
                }
                '"' if !escaped => quoted = !quoted,
                ' ' | '\t' if !quoted => {
                    let word = &line[start..index];
                    if Self::is_key_type(word) {
                        return Some((word, line[index..].trim_start()));
                    }
                    start = index + 1;
                }
                _ => {}
            }
            escaped = false;
        }
        None
    }

    fn is_key_type(word: &str) -> bool {
        ["ssh-", "ecdsa-sha2-", "sk-ssh-", "sk-ecdsa-"]
            .iter()
            .any(|prefix| word.starts_with(prefix))
    }

    /// Generates a new SSH key pair using `ssh-keygen`.
    pub async fn generate_key_pair(
        algorithm: &str,
        path: &str,
        passphrase: Option<&str>,
    ) -> anyhow::Result<SshKeyInfo> {
        let key_path = PathBuf::from(path);
        let pub_path = key_path.with_extension("pub");

        let alg = match algorithm {
            "ed25519" => "ed25519",
            "ecdsa" => "ecdsa",
            "rsa" => "rsa",
            _ => "ed25519",
        };

        let bits = if alg == "rsa" {
            " -b 4096"
        } else if alg == "ecdsa" {
            " -b 521"
        } else {
            ""
        };

        let mut cmd = std::process::Command::new("ssh-keygen");
        cmd.arg("-t")
            .arg(alg)
            .arg("-f")
            .arg(&key_path)
            .arg("-N")
            .arg(passphrase.unwrap_or(""))
            .arg("-C")
            .arg("slopssh-generated");

        if !bits.is_empty() {
            cmd.arg("-b");
            let b = bits.trim_start_matches(" -b ");
            cmd.arg(b);
        }

        let output = tokio::task::spawn_blocking(move || cmd.output())
            .await
            .map_err(|e| anyhow::anyhow!("Key generation failed: {}", e))?
            .map_err(|e| anyhow::anyhow!("Key generation failed: {}", e))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(anyhow::anyhow!("ssh-keygen failed: {}", stderr));
        }

        let fingerprint = Self::read_public_key_fingerprint(&pub_path);

        Ok(SshKeyInfo {
            path: key_path.to_string_lossy().to_string(),
            name: key_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("key")
                .to_string(),
            key_type: algorithm.to_string(),
            fingerprint,
            has_public_key: true,
        })
    }

    /// Appends a public key to the remote `authorized_keys` if it is absent.
    /// Existing lines keep their order and content.
    pub async fn deploy_public_key(
        handle: &russh::client::Handle<super::connection::ClientHandler>,
        public_key: &str,
    ) -> anyhow::Result<()> {
        let command = Self::deploy_command(public_key)?;
        let result = crate::tools::remote_exec::RemoteExecutor::execute(handle, &command, 15)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to deploy key: {}", e))?;

        if result.exit_code != 0 {
            return Err(anyhow::anyhow!(
                "Deploy failed with exit code {}: {}",
                result.exit_code,
                result.stderr_string().trim()
            ));
        }

        Ok(())
    }

    fn deploy_command(public_key: &str) -> anyhow::Result<String> {
        let key = public_key.trim();
        let valid = !key.chars().any(char::is_control)
            && key
                .split_once(' ')
                .is_some_and(|(kind, blob)| Self::is_key_type(kind) && !blob.is_empty());
        if !valid {
            anyhow::bail!("Not a single-line OpenSSH public key");
        }
        Ok(crate::tools::sh_command(
            r#"umask 077
file=$HOME/.ssh/authorized_keys
mkdir -p "$HOME/.ssh" && touch "$file" || exit 1
grep -qxF -e "$1" "$file" && exit 0
[ -z "$(tail -c 1 "$file")" ] || echo >> "$file"
printf '%s\n' "$1" >> "$file""#,
            &[key],
        ))
    }

    /// Reads the `.pub` file corresponding to the given private key path.
    pub fn read_public_key(path: &str) -> anyhow::Result<String> {
        let pub_path = PathBuf::from(path).with_extension("pub");
        Ok(std::fs::read_to_string(&pub_path)?.trim().to_string())
    }

    /// Returns the path to `~/.ssh/`, creating it if needed.
    fn ssh_dir() -> anyhow::Result<PathBuf> {
        let home = dirs::home_dir()
            .ok_or_else(|| anyhow::anyhow!("Could not determine home directory"))?;
        let ssh_dir = home.join(".ssh");
        if !ssh_dir.exists() {
            std::fs::create_dir_all(&ssh_dir)?;
        }
        Ok(ssh_dir)
    }

    /// Reads the fingerprint of a public key file using `ssh-keygen -lf`.
    fn read_public_key_fingerprint(pub_path: &PathBuf) -> Option<String> {
        if !pub_path.exists() {
            return None;
        }
        let output = std::process::Command::new("ssh-keygen")
            .arg("-lf")
            .arg(pub_path)
            .output()
            .ok()?;

        if !output.status.success() {
            return None;
        }

        let line = String::from_utf8_lossy(&output.stdout);
        Some(line.trim().to_string())
    }

    /// Truncates a fingerprint string to 20 characters with an ellipsis.
    fn truncate_fingerprint(hash: &str) -> String {
        if hash.len() > 20 {
            format!("{}...", &hash[..20])
        } else {
            hash.to_string()
        }
    }

    /// Synchronous implementation that scans a directory for SSH private keys.
    pub fn list_local_keys_sync(ssh_dir: &std::path::Path) -> Vec<SshKeyInfo> {
        let mut keys = Vec::new();
        let entries = match std::fs::read_dir(ssh_dir) {
            Ok(e) => e,
            Err(_) => return keys,
        };

        for entry in entries {
            let entry = match entry {
                Ok(e) => e,
                Err(_) => continue,
            };
            let path = entry.path();
            if !path.is_file() {
                continue;
            }

            let name = match path.file_name().and_then(|n| n.to_str()) {
                Some(n) => n.to_string(),
                None => continue,
            };

            if name.ends_with(".pub")
                || name.starts_with('.')
                || name == "known_hosts"
                || name == "authorized_keys"
                || name == "config"
                || name == "sshd_config"
            {
                continue;
            }

            let content = match std::fs::read_to_string(&path) {
                Ok(c) => c,
                Err(_) => continue,
            };

            if !content.contains("PRIVATE KEY") && !content.contains("SSH PRIVATE KEY") {
                continue;
            }

            let key_type = if content.contains("BEGIN OPENSSH PRIVATE KEY") {
                "OpenSSH".to_string()
            } else if content.contains("BEGIN RSA PRIVATE KEY") {
                "RSA (PEM)".to_string()
            } else if content.contains("BEGIN EC PRIVATE KEY") {
                "EC (PEM)".to_string()
            } else if content.contains("BEGIN PRIVATE KEY") {
                "PKCS8".to_string()
            } else {
                "Unknown".to_string()
            };

            let pub_path = path.with_extension("pub");
            let has_public_key = pub_path.exists();
            let fingerprint = Self::read_public_key_fingerprint(&pub_path);

            keys.push(SshKeyInfo {
                path: path.to_string_lossy().to_string(),
                name,
                key_type,
                fingerprint,
                has_public_key,
            });
        }

        keys.sort_by(|a, b| a.name.cmp(&b.name));
        keys
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ssh_key_info_serialization() {
        let info = SshKeyInfo {
            path: "/home/user/.ssh/id_rsa".to_string(),
            name: "id_rsa".to_string(),
            key_type: "RSA (PEM)".to_string(),
            fingerprint: Some("SHA256:abc123".to_string()),
            has_public_key: true,
        };
        let json = serde_json::to_string(&info).unwrap();
        assert!(json.contains("id_rsa"));
        let parsed: SshKeyInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.path, info.path);
        assert_eq!(parsed.name, "id_rsa");
        assert_eq!(parsed.key_type, "RSA (PEM)");
    }

    #[test]
    fn test_ssh_key_info_clone() {
        let info = SshKeyInfo {
            path: "/home/user/.ssh/id_ed25519".to_string(),
            name: "id_ed25519".to_string(),
            key_type: "OpenSSH".to_string(),
            fingerprint: None,
            has_public_key: false,
        };
        let cloned = info.clone();
        assert_eq!(cloned.path, info.path);
        assert_eq!(cloned.name, info.name);
        assert_eq!(cloned.fingerprint, None);
    }

    #[test]
    fn test_ssh_key_info_debug() {
        let info = SshKeyInfo {
            path: "/test".to_string(),
            name: "test_key".to_string(),
            key_type: "Ed25519".to_string(),
            fingerprint: Some("fp".to_string()),
            has_public_key: true,
        };
        let debug = format!("{:?}", info);
        assert!(debug.contains("test_key"));
    }

    #[test]
    fn test_truncate_fingerprint_short() {
        let result = KeyManager::truncate_fingerprint("short");
        assert_eq!(result, "short");
    }

    #[test]
    fn test_truncate_fingerprint_exactly_20() {
        let hash: String = "a".repeat(20);
        let result = KeyManager::truncate_fingerprint(&hash);
        assert_eq!(result, hash);
        assert_eq!(result.len(), 20);
    }

    #[test]
    fn test_truncate_fingerprint_long() {
        let hash: String = "a".repeat(50);
        let result = KeyManager::truncate_fingerprint(&hash);
        assert_eq!(result.len(), 23);
        assert!(result.ends_with("..."));
        assert_eq!(&result[..20], &hash[..20]);
    }

    #[test]
    fn test_truncate_fingerprint_empty() {
        let result = KeyManager::truncate_fingerprint("");
        assert_eq!(result, "");
    }

    #[test]
    fn test_read_public_key_nonexistent() {
        let result = KeyManager::read_public_key("/nonexistent/path/id_rsa");
        assert!(result.is_err());
    }

    #[test]
    fn test_ssh_key_info_no_fingerprint() {
        let info = SshKeyInfo {
            path: "/test/key".to_string(),
            name: "test".to_string(),
            key_type: "Unknown".to_string(),
            fingerprint: None,
            has_public_key: false,
        };
        assert!(info.fingerprint.is_none());
        assert!(!info.has_public_key);
    }

    #[test]
    fn test_ssh_key_info_key_types() {
        let types = vec!["OpenSSH", "RSA (PEM)", "EC (PEM)", "PKCS8", "Unknown"];
        for kt in types {
            let info = SshKeyInfo {
                path: "/test".to_string(),
                name: "key".to_string(),
                key_type: kt.to_string(),
                fingerprint: None,
                has_public_key: false,
            };
            assert_eq!(info.key_type, kt);
        }
    }

    #[test]
    fn test_truncate_fingerprint_realistic() {
        let fp = "SHA256:uNiVztksCsDhcc0u9e8BgrJXVGDewarHSa0ZnNd7N4k";
        let result = KeyManager::truncate_fingerprint(fp);
        assert!(result.ends_with("..."));
        assert_eq!(&result[..20], &fp[..20]);
    }

    #[test]
    fn test_list_local_keys_no_ssh_dir() {
        if std::env::var("HOME").is_ok() {
            let _ = KeyManager::list_local_keys();
        }
    }

    #[test]
    fn authorized_keys_with_options_and_spaced_comments_parse() {
        let keys = KeyManager::parse_authorized_keys(
            "# note ssh-rsa\n\nssh-ed25519 AAAAC3 ann@laptop work key\ncommand=\"echo ssh-rsa x\",no-pty ecdsa-sha2-nistp256 AAAAE2\ngarbage\n",
        );
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0].name, "ann@laptop work key");
        assert_eq!(keys[1].key_type, "ecdsa-sha2-nistp256");
        assert_eq!(keys[1].name, "key");
    }

    #[cfg(unix)]
    #[test]
    fn deploy_appends_once_without_touching_existing_lines() {
        let home = std::env::temp_dir().join(format!("slopssh-keys-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        let file = home.join(".ssh/authorized_keys");
        std::fs::write(&file, "ssh-rsa ZZZ old").unwrap();
        let command = KeyManager::deploy_command("ssh-ed25519 AAA it's $(new)\n").unwrap();
        for _ in 0..2 {
            let status = std::process::Command::new("sh")
                .args(["-c", &command])
                .env("HOME", &home)
                .status()
                .unwrap();
            assert!(status.success());
        }
        let content = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_dir_all(&home).unwrap();
        assert_eq!(content, "ssh-rsa ZZZ old\nssh-ed25519 AAA it's $(new)\n");
    }

    #[test]
    fn deploy_rejects_multiline_or_non_key_text() {
        assert!(KeyManager::deploy_command("ssh-rsa A\nssh-rsa B").is_err());
        assert!(KeyManager::deploy_command("rm -rf /").is_err());
    }
}
