//! Jump host (bastion) descriptions. The connection itself is made by
//! [`super::connection::SshConnection`], like every other route.

use std::collections::HashMap;

use super::auth::AuthMethod;
use super::connection::SshError;
use crate::session::AuthType;
use crate::session::info::SessionInfo;

/// The longest chain accepted, so that imported data cannot ask for hundreds of logins.
const MAX_HOPS: usize = 8;

/// Describes a single jump host in a connection chain.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct JumpHost {
    /// Jump host hostname or IP.
    pub host: String,
    /// Jump host SSH port.
    pub port: u16,
    /// Username for the jump host.
    pub username: String,
    /// Authentication type to use for this jump host.
    pub auth_type: AuthType,
    /// Key into the credentials map for password-based auth.
    pub password_key: Option<String>,
    /// Path to the private key file for public-key auth.
    pub private_key_path: Option<std::path::PathBuf>,
}

/// Reads the jump chain of a session.
pub struct JumpHostTunnel;

impl JumpHostTunnel {
    /// The jump hosts of a session, in the order they are connected.
    pub(crate) fn route(session: &SessionInfo) -> Result<Vec<JumpHost>, SshError> {
        if session.jump_hosts.len() > MAX_HOPS {
            return Err(SshError::Other(format!(
                "More than {MAX_HOPS} jump hosts are configured"
            )));
        }
        session
            .jump_hosts
            .iter()
            .map(|jump| {
                serde_json::from_str(jump).map_err(|error| {
                    SshError::Other(format!("Invalid jump host configuration: {error}"))
                })
            })
            .collect()
    }

    /// How to authenticate to a jump host. A secret that is not stored is asked for.
    pub(crate) fn auth_method(
        jump: &JumpHost,
        jump_credentials: &HashMap<String, String>,
    ) -> Result<AuthMethod, SshError> {
        Ok(match jump.auth_type {
            AuthType::Password => match Self::resolve_password(jump, jump_credentials) {
                Some(password) => AuthMethod::Password { password },
                None => AuthMethod::AskPassword,
            },
            AuthType::PublicKey => AuthMethod::PublicKey {
                key_path: jump.private_key_path.clone().ok_or_else(|| {
                    SshError::AuthFailed(format!("No private key path for jump host {}", jump.host))
                })?,
                passphrase: None,
            },
            AuthType::KeyboardInteractive => AuthMethod::KeyboardInteractive,
            AuthType::None => AuthMethod::None,
        })
    }

    /// Looks up a jump host password from the credentials map.
    fn resolve_password(
        jump: &JumpHost,
        jump_credentials: &HashMap<String, String>,
    ) -> Option<String> {
        jump.password_key
            .as_ref()
            .and_then(|pk| jump_credentials.get(pk).cloned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::AuthType;

    #[test]
    fn test_jump_host_serialization() {
        let jh = JumpHost {
            host: "jump.example.com".to_string(),
            port: 22,
            username: "admin".to_string(),
            auth_type: AuthType::Password,
            password_key: Some("jump-password".to_string()),
            private_key_path: None,
        };
        let json = serde_json::to_string(&jh).unwrap();
        assert!(json.contains("jump.example.com"));
        assert!(json.contains("admin"));
        let parsed: JumpHost = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.host, "jump.example.com");
        assert_eq!(parsed.port, 22);
        assert_eq!(parsed.username, "admin");
    }

    #[test]
    fn test_jump_host_with_public_key() {
        let jh = JumpHost {
            host: "bastion.io".to_string(),
            port: 2222,
            username: "deploy".to_string(),
            auth_type: AuthType::PublicKey,
            password_key: None,
            private_key_path: Some(std::path::PathBuf::from("/home/user/.ssh/id_rsa")),
        };
        let json = serde_json::to_string(&jh).unwrap();
        let parsed: JumpHost = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.auth_type, AuthType::PublicKey);
        assert_eq!(
            parsed.private_key_path,
            Some(std::path::PathBuf::from("/home/user/.ssh/id_rsa"))
        );
    }

    #[test]
    fn test_jump_host_clone() {
        let jh = JumpHost {
            host: "test.com".to_string(),
            port: 22,
            username: "user".to_string(),
            auth_type: AuthType::Password,
            password_key: Some("key".to_string()),
            private_key_path: None,
        };
        let cloned = jh.clone();
        assert_eq!(cloned.host, jh.host);
        assert_eq!(cloned.port, jh.port);
        assert_eq!(cloned.username, jh.username);
    }

    #[test]
    fn test_jump_host_debug() {
        let jh = JumpHost {
            host: "debug.com".to_string(),
            port: 22,
            username: "user".to_string(),
            auth_type: AuthType::None,
            password_key: None,
            private_key_path: None,
        };
        let debug = format!("{:?}", jh);
        assert!(debug.contains("debug.com"));
    }

    #[test]
    fn test_resolve_password_with_key() {
        let jh = JumpHost {
            host: "jump.com".to_string(),
            port: 22,
            username: "user".to_string(),
            auth_type: AuthType::Password,
            password_key: Some("cred-key-1".to_string()),
            private_key_path: None,
        };
        let mut creds = HashMap::new();
        creds.insert("cred-key-1".to_string(), "secret123".to_string());
        creds.insert("other-key".to_string(), "other".to_string());

        let result = JumpHostTunnel::resolve_password(&jh, &creds);
        assert_eq!(result, Some("secret123".to_string()));
    }

    #[test]
    fn test_resolve_password_no_key() {
        let jh = JumpHost {
            host: "jump.com".to_string(),
            port: 22,
            username: "user".to_string(),
            auth_type: AuthType::Password,
            password_key: None,
            private_key_path: None,
        };
        let creds = HashMap::new();
        let result = JumpHostTunnel::resolve_password(&jh, &creds);
        assert_eq!(result, None);
    }

    #[test]
    fn test_resolve_password_missing_credential() {
        let jh = JumpHost {
            host: "jump.com".to_string(),
            port: 22,
            username: "user".to_string(),
            auth_type: AuthType::Password,
            password_key: Some("nonexistent-key".to_string()),
            private_key_path: None,
        };
        let creds = HashMap::new();
        let result = JumpHostTunnel::resolve_password(&jh, &creds);
        assert_eq!(result, None);
    }

    #[test]
    fn test_resolve_password_empty_credentials() {
        let jh = JumpHost {
            host: "jump.com".to_string(),
            port: 22,
            username: "user".to_string(),
            auth_type: AuthType::Password,
            password_key: Some("key".to_string()),
            private_key_path: None,
        };
        let creds = HashMap::new();
        assert_eq!(JumpHostTunnel::resolve_password(&jh, &creds), None);
    }

    #[test]
    fn test_jump_host_auth_type_none() {
        let jh = JumpHost {
            host: "jump.com".to_string(),
            port: 22,
            username: "user".to_string(),
            auth_type: AuthType::None,
            password_key: None,
            private_key_path: None,
        };
        assert_eq!(jh.auth_type, AuthType::None);
        assert!(jh.password_key.is_none());
        assert!(jh.private_key_path.is_none());
    }

    #[test]
    fn test_jump_host_non_standard_port() {
        let jh = JumpHost {
            host: "jump.com".to_string(),
            port: 2222,
            username: "user".to_string(),
            auth_type: AuthType::Password,
            password_key: Some("pk".to_string()),
            private_key_path: None,
        };
        assert_eq!(jh.port, 2222);
        let json = serde_json::to_string(&jh).unwrap();
        assert!(json.contains("2222"));
    }
}
