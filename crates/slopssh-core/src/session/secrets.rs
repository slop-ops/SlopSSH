//! Which credential entries belong to a saved session, and which of them an
//! edit or a deletion must remove. A password is tied to the address it was
//! entered for: it is never carried over to another host, port or user.

use super::info::SessionInfo;
use super::{AuthType, ProxyType};
use crate::ssh::jump_host::JumpHost;

/// One credential entry, as the credential store addresses it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretRef {
    pub id: String,
    pub field: &'static str,
}

impl SecretRef {
    fn new(id: &str, field: &'static str) -> Self {
        Self {
            id: id.to_owned(),
            field,
        }
    }
}

fn jumps(session: &SessionInfo) -> impl Iterator<Item = JumpHost> + '_ {
    session
        .jump_hosts
        .iter()
        .filter_map(|jump| serde_json::from_str(jump).ok())
}

fn passphrase(session: &SessionInfo) -> SecretRef {
    let id = session.passphrase_key.as_deref().unwrap_or(&session.id);
    SecretRef::new(id, "passphrase")
}

fn proxy_password(session: &SessionInfo) -> SecretRef {
    let id = session.proxy_password_key.as_deref().unwrap_or(&session.id);
    SecretRef::new(id, "proxy_password")
}

fn same_host(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// Whether a password entered for `old` may still be sent for `new`.
pub fn same_destination(old: &SessionInfo, new: &SessionInfo) -> bool {
    same_host(&old.host, &new.host) && old.port == new.port && old.username == new.username
}

fn same_proxy(old: &SessionInfo, new: &SessionInfo) -> bool {
    new.proxy_type != ProxyType::None
        && same_host(
            old.proxy_host.as_deref().unwrap_or_default(),
            new.proxy_host.as_deref().unwrap_or_default(),
        )
        && old.proxy_port == new.proxy_port
        && old.proxy_user == new.proxy_user
}

/// Every entry a session may have stored.
pub fn references(session: &SessionInfo) -> Vec<SecretRef> {
    let mut all = vec![
        SecretRef::new(&session.id, "password"),
        passphrase(session),
        proxy_password(session),
    ];
    all.extend(
        jumps(session)
            .filter_map(|jump| jump.password_key)
            .map(|key| SecretRef::new(&key, "password")),
    );
    all
}

/// The entries of `old` that must not survive its replacement by `new`.
pub fn outdated(old: &SessionInfo, new: &SessionInfo) -> Vec<SecretRef> {
    let mut gone = Vec::new();
    if !same_destination(old, new) {
        gone.push(SecretRef::new(&old.id, "password"));
    }
    if old.private_key_path != new.private_key_path {
        gone.push(passphrase(old));
    }
    if old.proxy_type != ProxyType::None && !same_proxy(old, new) {
        gone.push(proxy_password(old));
    }
    let kept: Vec<JumpHost> = jumps(new).collect();
    for jump in jumps(old) {
        let Some(key) = &jump.password_key else {
            continue;
        };
        let mut users = kept
            .iter()
            .filter(|new| new.password_key.as_ref() == Some(key))
            .peekable();
        let still_valid = users.peek().is_some()
            && users.all(|new| {
                same_host(&new.host, &jump.host)
                    && new.port == jump.port
                    && new.username == jump.username
                    && new.auth_type == AuthType::Password
            });
        if !still_valid {
            gone.push(SecretRef::new(key, "password"));
        }
    }
    gone
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jump(host: &str, key: &str) -> String {
        serde_json::to_string(&JumpHost {
            host: host.into(),
            port: 22,
            username: "ops".into(),
            auth_type: AuthType::Password,
            password_key: Some(key.into()),
            private_key_path: None,
        })
        .unwrap()
    }

    fn session() -> SessionInfo {
        SessionInfo {
            id: "s".into(),
            host: "db.example".into(),
            username: "admin".into(),
            proxy_type: ProxyType::Http,
            proxy_host: Some("proxy".into()),
            proxy_port: Some(3128),
            proxy_user: Some("me".into()),
            jump_hosts: vec![jump("a", "key-a"), jump("b", "key-b")],
            ..Default::default()
        }
    }

    #[test]
    fn a_password_does_not_follow_a_new_host_port_or_user() {
        let old = session();
        let password = SecretRef::new("s", "password");
        for change in [
            (|s: &mut SessionInfo| s.host = "other.example".into()) as fn(&mut SessionInfo),
            |s| s.port = 2222,
            |s| s.username = "root".into(),
        ] {
            let mut new = old.clone();
            change(&mut new);
            assert!(outdated(&old, &new).contains(&password));
        }
        let mut renamed = old.clone();
        renamed.name = "Database".into();
        renamed.host = " DB.example".into();
        assert!(outdated(&old, &renamed).is_empty());
    }

    #[test]
    fn proxy_and_jump_passwords_are_tied_to_their_own_address() {
        let old = session();
        let mut new = old.clone();
        new.proxy_host = Some("elsewhere".into());
        // The first jump is removed and the second one moves.
        new.jump_hosts = vec![jump("c", "key-b")];
        assert_eq!(
            outdated(&old, &new),
            [
                SecretRef::new("s", "proxy_password"),
                SecretRef::new("key-a", "password"),
                SecretRef::new("key-b", "password"),
            ]
        );
        // Reordering keeps both; turning the proxy off drops its password.
        let mut new = old.clone();
        new.jump_hosts.reverse();
        new.proxy_type = ProxyType::None;
        assert_eq!(
            outdated(&old, &new),
            [SecretRef::new("s", "proxy_password")]
        );
    }

    #[test]
    fn a_shared_jump_key_is_dropped_if_any_user_of_it_moved() {
        let old = session();
        let mut new = old.clone();
        new.jump_hosts.push(jump("attacker", "key-a"));
        assert!(outdated(&old, &new).contains(&SecretRef::new("key-a", "password")));
    }
}
