use slopssh_core::credentials::store::CredentialStore;
use slopssh_core::session::ProxyType;
use slopssh_core::session::folder::SessionFolder;
use slopssh_core::session::info::SessionInfo;
use slopssh_core::session::secrets::{self, SecretRef};
use slopssh_core::session::store::SessionStore;
use slopssh_core::ssh::jump_host::JumpHost;
use tauri::State;
use tokio::sync::Mutex;

use crate::AppState;
use crate::commands::ssh_cmds::find_session;

const MAX_JUMP_HOSTS: usize = 8;

#[tauri::command]
pub async fn list_sessions(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    tracing::debug!("list_sessions");
    let session_store = state.session_store.lock().await;
    serde_json::to_value(session_store.root()).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn create_session(
    state: State<'_, AppState>,
    session: serde_json::Value,
) -> Result<String, String> {
    tracing::debug!("create_session");
    let mut session_store = state.session_store.lock().await;
    let mut info: SessionInfo = serde_json::from_value(session).map_err(|e| e.to_string())?;
    if info.id.is_empty() {
        info.id = uuid::Uuid::new_v4().to_string();
    }
    check(&info)?;
    let id = info.id.clone();
    let folder_id = info.folder_id.clone();
    session_store.add_session(folder_id.as_deref(), info);
    session_store.save().map_err(|e| e.to_string())?;
    tracing::info!(session_id = %id, "Session created");
    Ok(id)
}

/// Saves an edited session. Secrets that belonged to what the edit changed are
/// removed first, so a password never follows a host to another address.
#[tauri::command]
pub async fn update_session(
    state: State<'_, AppState>,
    session: serde_json::Value,
) -> Result<(), String> {
    tracing::debug!("update_session");
    let updated: SessionInfo = serde_json::from_value(session).map_err(|e| e.to_string())?;
    replace_session(&state.session_store, &state.credential_store, updated).await
}

/// Deletes a session and its secrets. Returns a warning when a secret could not
/// be removed.
#[tauri::command]
pub async fn delete_session(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<Option<String>, String> {
    tracing::info!(session_id = %session_id, "delete_session");
    remove_session(&state.session_store, &state.credential_store, &session_id).await
}

/// What a session must satisfy to be written, beyond being connectable.
fn check(session: &SessionInfo) -> Result<(), String> {
    session
        .validate()
        .map_err(|e| format!("Invalid session: {e}"))?;
    if session.jump_hosts.len() > MAX_JUMP_HOSTS {
        return Err(format!("At most {MAX_JUMP_HOSTS} jump hosts are supported"));
    }
    if session.proxy_type != ProxyType::None && !session.jump_hosts.is_empty() {
        return Err("A proxy cannot be combined with jump hosts".into());
    }
    for jump in &session.jump_hosts {
        let jump: JumpHost =
            serde_json::from_str(jump).map_err(|e| format!("Invalid jump host: {e}"))?;
        if jump.host.trim().is_empty() || jump.port == 0 || jump.username.trim().is_empty() {
            return Err("Every jump host needs a host, port and username".into());
        }
    }
    Ok(())
}

fn all_sessions(folder: &SessionFolder) -> Vec<&SessionInfo> {
    let mut all: Vec<&SessionInfo> = folder.items.iter().collect();
    for sub in &folder.folders {
        all.extend(all_sessions(sub));
    }
    all
}

/// Drops the entries another session also refers to.
fn unshared(root: &SessionFolder, owner: &str, wanted: Vec<SecretRef>) -> Vec<SecretRef> {
    let others: Vec<SecretRef> = all_sessions(root)
        .into_iter()
        .filter(|session| session.id != owner)
        .flat_map(secrets::references)
        .collect();
    wanted
        .into_iter()
        .filter(|secret| !others.contains(secret))
        .collect()
}

/// Tries every entry and reports whether all of them are gone.
async fn delete_secrets(credentials: &Mutex<CredentialStore>, gone: &[SecretRef]) -> bool {
    let store = credentials.lock().await;
    let mut deleted = true;
    for secret in gone {
        if let Err(error) = store.delete_credential(&secret.id, secret.field) {
            tracing::warn!(%error, field = secret.field, "Could not delete a credential");
            deleted = false;
        }
    }
    deleted
}

async fn replace_session(
    sessions: &Mutex<SessionStore>,
    credentials: &Mutex<CredentialStore>,
    updated: SessionInfo,
) -> Result<(), String> {
    check(&updated)?;
    let gone = {
        let store = sessions.lock().await;
        let old = find_session(store.root(), &updated.id).ok_or("The session no longer exists")?;
        unshared(store.root(), &updated.id, secrets::outdated(old, &updated))
    };
    if !delete_secrets(credentials, &gone).await {
        return Err(
            "The saved password could not be removed from the keyring, so nothing was changed"
                .into(),
        );
    }
    let mut store = sessions.lock().await;
    let previous = store.root().clone();
    // An unchanged folder keeps the session where it is in the list.
    let folder = updated.folder_id.as_deref();
    let root = store.root_mut();
    let target = match folder.and_then(|id| find_folder_mut(root, id)) {
        Some(folder) => folder,
        None => root,
    };
    if let Some(slot) = target.items.iter_mut().find(|item| item.id == updated.id) {
        *slot = updated;
    } else {
        remove_session_from_tree(store.root_mut(), &updated.id);
        let folder = updated.folder_id.clone();
        store.add_session(folder.as_deref(), updated);
    }
    store.save().map_err(|error| {
        *store.root_mut() = previous;
        error.to_string()
    })
}

async fn remove_session(
    sessions: &Mutex<SessionStore>,
    credentials: &Mutex<CredentialStore>,
    session_id: &str,
) -> Result<Option<String>, String> {
    let gone = {
        let store = sessions.lock().await;
        match find_session(store.root(), session_id) {
            Some(session) => unshared(store.root(), session_id, secrets::references(session)),
            None => Vec::new(),
        }
    };
    {
        let mut store = sessions.lock().await;
        remove_session_from_tree(store.root_mut(), session_id);
        store.save().map_err(|e| e.to_string())?;
    }
    Ok((!delete_secrets(credentials, &gone).await).then(|| {
        "The host was deleted, but its saved password could not be removed from the keyring"
            .to_owned()
    }))
}

#[tauri::command]
pub async fn create_folder(
    state: State<'_, AppState>,
    name: String,
    parent_id: Option<String>,
) -> Result<String, String> {
    tracing::debug!(name = %name, "create_folder");
    let mut session_store = state.session_store.lock().await;
    let folder = SessionFolder::new(&name);
    let id = folder.id.clone();
    session_store.add_folder(parent_id.as_deref(), folder);
    session_store.save().map_err(|e| e.to_string())?;
    Ok(id)
}

#[tauri::command]
pub async fn move_session(
    state: State<'_, AppState>,
    session_id: String,
    target_folder_id: Option<String>,
) -> Result<(), String> {
    tracing::debug!(session_id = %session_id, "move_session");
    let mut session_store = state.session_store.lock().await;
    let root = session_store.root_mut();

    let mut session: Option<SessionInfo> = None;
    extract_session_from_tree(root, &session_id, &mut session);

    let Some(session) = session else {
        return Err(format!("Session {} not found", session_id));
    };

    if let Some(fid) = target_folder_id.as_deref() {
        if let Some(folder) = find_folder_mut(root, fid) {
            folder.items.push(session);
        } else {
            root.items.push(session);
        }
    } else {
        root.items.push(session);
    }

    session_store.save().map_err(|e| e.to_string())
}

fn extract_session_from_tree(
    folder: &mut SessionFolder,
    id: &str,
    out: &mut Option<SessionInfo>,
) -> bool {
    let before = folder.items.len();
    folder.items.retain(|item| {
        if item.id == id {
            *out = Some(item.clone());
            false
        } else {
            true
        }
    });
    if folder.items.len() < before {
        return true;
    }
    for sub in &mut folder.folders {
        if extract_session_from_tree(sub, id, out) {
            return true;
        }
    }
    false
}

fn find_folder_mut<'a>(folder: &'a mut SessionFolder, id: &str) -> Option<&'a mut SessionFolder> {
    if folder.id == id {
        return Some(folder);
    }
    for sub in &mut folder.folders {
        if let Some(found) = find_folder_mut(sub, id) {
            return Some(found);
        }
    }
    None
}

fn remove_session_from_tree(folder: &mut SessionFolder, id: &str) -> bool {
    let before = folder.items.len();
    folder.items.retain(|item| item.id != id);
    if folder.items.len() < before {
        return true;
    }
    for sub in &mut folder.folders {
        if remove_session_from_tree(sub, id) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use slopssh_core::session::AuthType;

    use super::*;

    fn jump(key: &str) -> String {
        serde_json::to_string(&JumpHost {
            host: "bastion".into(),
            port: 22,
            username: "ops".into(),
            auth_type: AuthType::Password,
            password_key: Some(key.into()),
            private_key_path: None,
        })
        .unwrap()
    }

    fn session(id: &str, jumps: Vec<String>) -> SessionInfo {
        SessionInfo {
            id: id.into(),
            host: "db".into(),
            username: "admin".into(),
            jump_hosts: jumps,
            ..Default::default()
        }
    }

    struct Dir(std::path::PathBuf);

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Two sessions on disk, with a password each and a jump password.
    fn fixture() -> (Dir, Mutex<SessionStore>, Mutex<CredentialStore>) {
        let dir = Dir(std::env::temp_dir().join(format!("slopssh-{}", uuid::Uuid::new_v4())));
        let mut store = SessionStore::load_from(&dir.0.join("sessions.json")).unwrap();
        store.add_session(None, session("one", vec![jump("jump-one"), jump("shared")]));
        store.add_session(None, session("two", vec![jump("shared")]));
        let credentials = CredentialStore::new_in_memory();
        for id in ["one", "two", "jump-one", "shared"] {
            credentials
                .save_credential(id, "password", "secret")
                .unwrap();
        }
        (dir, Mutex::new(store), Mutex::new(credentials))
    }

    async fn saved(credentials: &Mutex<CredentialStore>, id: &str) -> bool {
        let store = credentials.lock().await;
        store.get_credential(id, "password").unwrap().is_some()
    }

    #[tokio::test]
    async fn a_new_address_forgets_the_password_and_keeps_the_position() {
        let (_dir, sessions, credentials) = fixture();
        let mut edited = session("one", vec![jump("jump-one"), jump("shared")]);
        edited.name = "Renamed".into();
        replace_session(&sessions, &credentials, edited.clone())
            .await
            .unwrap();
        assert!(saved(&credentials, "one").await);

        edited.host = "elsewhere".into();
        replace_session(&sessions, &credentials, edited)
            .await
            .unwrap();
        assert!(!saved(&credentials, "one").await);
        assert!(saved(&credentials, "jump-one").await);
        let store = sessions.lock().await;
        assert_eq!(store.root().items[0].host, "elsewhere");
    }

    #[tokio::test]
    async fn a_rejected_edit_changes_neither_the_session_nor_its_secrets() {
        let (_dir, sessions, credentials) = fixture();
        let mut edited = session("one", vec![jump("jump-one")]);
        edited.host = "elsewhere".into();
        edited.proxy_type = ProxyType::Http;
        edited.proxy_host = Some("proxy".into());
        edited.proxy_port = Some(8080);
        let error = replace_session(&sessions, &credentials, edited)
            .await
            .unwrap_err();
        assert!(error.contains("proxy"));
        assert!(saved(&credentials, "one").await);
        assert_eq!(sessions.lock().await.root().items[0].host, "db");
    }

    #[tokio::test]
    async fn removing_a_jump_host_or_session_removes_only_its_own_secrets() {
        let (_dir, sessions, credentials) = fixture();
        replace_session(
            &sessions,
            &credentials,
            session("one", vec![jump("shared")]),
        )
        .await
        .unwrap();
        assert!(!saved(&credentials, "jump-one").await);

        assert_eq!(
            remove_session(&sessions, &credentials, "one").await,
            Ok(None)
        );
        assert!(!saved(&credentials, "one").await);
        assert!(saved(&credentials, "two").await);
        assert!(
            saved(&credentials, "shared").await,
            "another session uses it"
        );

        remove_session(&sessions, &credentials, "two")
            .await
            .unwrap();
        assert!(!saved(&credentials, "shared").await);
    }
}
