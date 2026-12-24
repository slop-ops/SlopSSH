//! Persistent credential storage backends (OS keyring and encrypted file).

use serde::{Deserialize, Serialize};

/// Trait for credential persistence backends.
pub trait CredentialBackend: Send + Sync {
    /// Persists a key/value pair.
    fn save(&self, key: &str, value: &str) -> anyhow::Result<()>;
    /// Retrieves the value for a key, returning `None` if not found.
    fn get(&self, key: &str) -> anyhow::Result<Option<String>>;
    /// Deletes a credential entry. Succeeds even if the key does not exist.
    fn delete(&self, key: &str) -> anyhow::Result<()>;
}

pub struct KeyringBackend;

impl CredentialBackend for KeyringBackend {
    fn save(&self, key: &str, value: &str) -> anyhow::Result<()> {
        let entry = keyring_core::Entry::new("slopssh", key)?;
        entry.set_password(value)?;
        Ok(())
    }

    fn get(&self, key: &str) -> anyhow::Result<Option<String>> {
        let entry = keyring_core::Entry::new("slopssh", key)?;
        match entry.get_password() {
            Ok(val) => Ok(Some(val)),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(e) => Err(anyhow::anyhow!("Keyring error: {}", e)),
        }
    }

    fn delete(&self, key: &str) -> anyhow::Result<()> {
        let entry = keyring_core::Entry::new("slopssh", key)?;
        match entry.delete_credential() {
            Ok(()) => Ok(()),
            Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(e) => Err(anyhow::anyhow!("Keyring error: {}", e)),
        }
    }
}

/// Credential backend backed by an AES-256-GCM encrypted JSON file.
pub struct FileBackend;

/// A single key/value entry in the file-based credential store.
#[derive(Serialize, Deserialize)]
struct CredentialEntry {
    key: String,
    value: String,
}

impl CredentialBackend for FileBackend {
    fn save(&self, key: &str, value: &str) -> anyhow::Result<()> {
        let path = credentials_file()?;
        let mut creds = load_all(&path)?;
        let encrypted = crate::utils::encrypt_value(value)?;
        if let Some(existing) = creds.iter_mut().find(|c| c.key == key) {
            existing.value = encrypted;
        } else {
            creds.push(CredentialEntry {
                key: key.to_string(),
                value: encrypted,
            });
        }
        let content = serde_json::to_string_pretty(&creds)?;
        crate::storage::write_atomic(&path, content.as_bytes())?;
        Ok(())
    }

    fn get(&self, key: &str) -> anyhow::Result<Option<String>> {
        let path = credentials_file()?;
        let creds = load_all(&path)?;
        if let Some(entry) = creds.into_iter().find(|c| c.key == key) {
            crate::utils::decrypt_value(&entry.value)
                .map(Some)
                .map_err(|_| anyhow::anyhow!("Could not decrypt saved credential"))
        } else {
            Ok(None)
        }
    }

    fn delete(&self, key: &str) -> anyhow::Result<()> {
        let path = credentials_file()?;
        let mut creds = load_all(&path)?;
        let before = creds.len();
        creds.retain(|c| c.key != key);
        if creds.len() < before {
            let content = serde_json::to_string_pretty(&creds)?;
            crate::storage::write_atomic(&path, content.as_bytes())?;
        }
        Ok(())
    }
}

fn credentials_file() -> anyhow::Result<std::path::PathBuf> {
    let dir = crate::config::paths::config_dir()?;
    Ok(dir.join("credentials.json"))
}

fn load_all(path: &std::path::Path) -> anyhow::Result<Vec<CredentialEntry>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let content = std::fs::read_to_string(path)?;
    let creds: Vec<CredentialEntry> = serde_json::from_str(&content)?;
    Ok(creds)
}

#[derive(Default)]
struct MemoryBackend(std::sync::Mutex<std::collections::HashMap<String, String>>);

impl CredentialBackend for MemoryBackend {
    fn save(&self, key: &str, value: &str) -> anyhow::Result<()> {
        self.0
            .lock()
            .map_err(|_| anyhow::anyhow!("Credential storage unavailable"))?
            .insert(key.to_owned(), value.to_owned());
        Ok(())
    }

    fn get(&self, key: &str) -> anyhow::Result<Option<String>> {
        Ok(self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("Credential storage unavailable"))?
            .get(key)
            .cloned())
    }

    fn delete(&self, key: &str) -> anyhow::Result<()> {
        self.0
            .lock()
            .map_err(|_| anyhow::anyhow!("Credential storage unavailable"))?
            .remove(key);
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageMode {
    Keyring,
    SessionOnly,
    LegacyFile,
}

struct RuntimeBackend {
    native: Option<Box<dyn CredentialBackend>>,
    memory: MemoryBackend,
    available: std::sync::atomic::AtomicBool,
}

impl RuntimeBackend {
    fn new(native: Option<Box<dyn CredentialBackend>>) -> Self {
        Self {
            available: std::sync::atomic::AtomicBool::new(native.is_some()),
            native,
            memory: MemoryBackend::default(),
        }
    }

    fn observe<T>(&self, result: anyhow::Result<T>) -> anyhow::Result<T> {
        self.available
            .store(result.is_ok(), std::sync::atomic::Ordering::Relaxed);
        result
    }
}

impl CredentialBackend for RuntimeBackend {
    fn save(&self, key: &str, value: &str) -> anyhow::Result<()> {
        if let Some(native) = &self.native
            && self.observe(native.save(key, value)).is_ok()
        {
            return self.memory.delete(key);
        }
        tracing::warn!("System keyring unavailable. Credential retained in memory for this run.");
        self.memory.save(key, value)
    }

    fn get(&self, key: &str) -> anyhow::Result<Option<String>> {
        if let Some(value) = self.memory.get(key)? {
            return Ok(Some(value));
        }
        Ok(self
            .native
            .as_ref()
            .and_then(|native| self.observe(native.get(key)).ok().flatten()))
    }

    fn delete(&self, key: &str) -> anyhow::Result<()> {
        self.memory.delete(key)?;
        if let Some(native) = &self.native {
            self.observe(native.delete(key)).map_err(|_| {
                anyhow::anyhow!("Could not delete the saved credential from the system keyring")
            })?;
        }
        Ok(())
    }
}

/// Makes the operating system's credential store the default one.
fn use_native_store() -> keyring_core::Result<()> {
    #[cfg(target_os = "macos")]
    let store = apple_native_keyring_store::keychain::Store::new()?;
    #[cfg(target_os = "windows")]
    let store = windows_native_keyring_store::Store::new()?;
    // Not the Linux kernel keyring, which forgets everything at reboot and after a
    // few days while the interface says the password was saved.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    let store = dbus_secret_service_keyring_store::Store::new()?;

    keyring_core::set_default_store(store);
    Ok(())
}

/// High-level credential store that delegates to a [`CredentialBackend`].
pub struct CredentialStore {
    backend: Box<dyn CredentialBackend>,
    runtime: Option<std::sync::Arc<RuntimeBackend>>,
}

impl CredentialStore {
    /// Creates a store backed by the OS keyring.
    pub fn new_keyring() -> Self {
        Self::with_runtime(Some(Box::new(KeyringBackend)))
    }

    /// Creates a store backed by an encrypted file.
    pub fn new_file() -> Self {
        Self {
            backend: Box::new(FileBackend),
            runtime: None,
        }
    }

    /// Creates a store backed by the OS keyring, falling back to in-memory
    /// storage if the keyring is unavailable.
    pub fn new_keyring_with_fallback() -> Self {
        if use_native_store().is_ok() {
            tracing::info!("Using OS keyring for credential storage");
            Self::new_keyring()
        } else {
            tracing::warn!("OS keyring unavailable, using in-memory credential storage");
            Self::with_runtime(None)
        }
    }

    /// Keeps credentials for this run only, without touching the system keyring.
    pub fn new_in_memory() -> Self {
        Self::with_runtime(None)
    }

    fn with_runtime(native: Option<Box<dyn CredentialBackend>>) -> Self {
        let runtime = std::sync::Arc::new(RuntimeBackend::new(native));
        Self {
            backend: Box::new(runtime.clone()),
            runtime: Some(runtime),
        }
    }

    pub fn storage_mode(&self) -> StorageMode {
        match &self.runtime {
            Some(runtime) if runtime.available.load(std::sync::atomic::Ordering::Relaxed) => {
                StorageMode::Keyring
            }
            Some(_) => StorageMode::SessionOnly,
            None => StorageMode::LegacyFile,
        }
    }

    pub fn has_legacy_file(&self) -> anyhow::Result<bool> {
        Ok(credentials_file()?.try_exists()?)
    }

    /// Explicitly copies old entries to the native store. The source survives
    /// unreadable entries, conflicts, and partial writes so migration is retryable.
    pub fn migrate_legacy(&self, remove_source: bool) -> anyhow::Result<usize> {
        let path = credentials_file()?;
        let native = self
            .runtime
            .as_ref()
            .and_then(|runtime| runtime.native.as_ref())
            .ok_or_else(|| {
                anyhow::anyhow!("The system keyring must be available to migrate credentials")
            })?;
        migrate_file(&path, native.as_ref(), remove_source)
    }

    /// Builds the composite key used to address a session credential field.
    pub fn key_for_session(session_id: &str, field: &str) -> String {
        format!("slopssh:{}:{}", session_id, field)
    }

    /// Persists a credential value for the given session and field.
    pub fn save_credential(
        &self,
        session_id: &str,
        field: &str,
        value: &str,
    ) -> anyhow::Result<()> {
        let key = Self::key_for_session(session_id, field);
        self.backend.save(&key, value)
    }

    /// Retrieves a credential value for the given session and field.
    pub fn get_credential(&self, session_id: &str, field: &str) -> anyhow::Result<Option<String>> {
        let key = Self::key_for_session(session_id, field);
        self.backend.get(&key)
    }

    /// Deletes a single credential for the given session and field.
    pub fn delete_credential(&self, session_id: &str, field: &str) -> anyhow::Result<()> {
        let key = Self::key_for_session(session_id, field);
        self.backend.delete(&key)
    }

    /// Removes all known credential fields (`password`, `passphrase`,
    /// `proxy_password`) for a session.
    pub fn delete_all_for_session(&self, session_id: &str) -> anyhow::Result<()> {
        let mut failure = None;
        for field in &[
            "password",
            "passphrase",
            "proxy_password",
            "private_key_path",
        ] {
            if let Err(error) = self.delete_credential(session_id, field) {
                failure = Some(error);
            }
        }
        failure.map_or(Ok(()), Err)
    }
}

impl CredentialBackend for std::sync::Arc<RuntimeBackend> {
    fn save(&self, key: &str, value: &str) -> anyhow::Result<()> {
        self.as_ref().save(key, value)
    }
    fn get(&self, key: &str) -> anyhow::Result<Option<String>> {
        self.as_ref().get(key)
    }
    fn delete(&self, key: &str) -> anyhow::Result<()> {
        self.as_ref().delete(key)
    }
}

fn migrate_file(
    path: &std::path::Path,
    native: &dyn CredentialBackend,
    remove_source: bool,
) -> anyhow::Result<usize> {
    let source = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(_) => anyhow::bail!("Could not read the legacy credential file"),
    };
    let entries: Vec<CredentialEntry> = serde_json::from_slice(&source)
        .map_err(|_| anyhow::anyhow!("The legacy credential file is invalid"))?;
    let mut decrypted = std::collections::BTreeMap::new();
    for entry in entries {
        let value = crate::utils::decrypt_value(&entry.value).map_err(|_| {
            anyhow::anyhow!("A legacy credential could not be decrypted on this device")
        })?;
        anyhow::ensure!(
            decrypted.insert(entry.key, value).is_none(),
            "The legacy file contains duplicate entries"
        );
    }
    for (key, value) in &decrypted {
        if let Some(existing) = native
            .get(key)
            .map_err(|_| anyhow::anyhow!("The system keyring is unavailable"))?
        {
            anyhow::ensure!(
                &existing == value,
                "A legacy entry conflicts with a credential already in the keyring"
            );
        }
    }
    for (key, value) in &decrypted {
        native
            .save(key, value)
            .map_err(|_| anyhow::anyhow!("Could not write to the system keyring"))?;
        let stored = native
            .get(key)
            .map_err(|_| anyhow::anyhow!("Could not verify the keyring entry"))?;
        anyhow::ensure!(
            stored.as_ref() == Some(value),
            "Could not verify the keyring entry"
        );
    }
    if remove_source {
        anyhow::ensure!(
            std::fs::read(path).is_ok_and(|contents| contents == source),
            "The legacy file changed during migration"
        );
        std::fs::remove_file(path).map_err(|_| {
            anyhow::anyhow!("Credentials were copied, but the legacy file could not be removed")
        })?;
    }
    Ok(decrypted.len())
}

impl Default for CredentialStore {
    fn default() -> Self {
        Self::new_keyring_with_fallback()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    struct InMemoryBackend {
        store: Mutex<HashMap<String, String>>,
    }

    impl InMemoryBackend {
        fn new() -> Self {
            Self {
                store: Mutex::new(HashMap::new()),
            }
        }
    }

    impl CredentialBackend for InMemoryBackend {
        fn save(&self, key: &str, value: &str) -> anyhow::Result<()> {
            self.store
                .lock()
                .unwrap()
                .insert(key.to_string(), value.to_string());
            Ok(())
        }

        fn get(&self, key: &str) -> anyhow::Result<Option<String>> {
            Ok(self.store.lock().unwrap().get(key).cloned())
        }

        fn delete(&self, key: &str) -> anyhow::Result<()> {
            self.store.lock().unwrap().remove(key);
            Ok(())
        }
    }

    fn make_store(backend: InMemoryBackend) -> CredentialStore {
        CredentialStore {
            backend: Box::new(backend),
            runtime: None,
        }
    }

    #[test]
    fn unavailable_keyring_uses_session_memory_and_reports_failed_persistent_deletion() {
        struct Locked;
        impl CredentialBackend for Locked {
            fn save(&self, _: &str, _: &str) -> anyhow::Result<()> {
                anyhow::bail!("locked")
            }
            fn get(&self, _: &str) -> anyhow::Result<Option<String>> {
                anyhow::bail!("locked")
            }
            fn delete(&self, _: &str) -> anyhow::Result<()> {
                anyhow::bail!("locked")
            }
        }
        let store = CredentialStore::with_runtime(Some(Box::new(Locked)));
        assert_eq!(store.get_credential("fixture", "password").unwrap(), None);
        store
            .save_credential("fixture", "password", "temporary")
            .unwrap();
        assert_eq!(store.storage_mode(), StorageMode::SessionOnly);
        assert_eq!(
            store
                .get_credential("fixture", "password")
                .unwrap()
                .as_deref(),
            Some("temporary")
        );
        assert!(store.delete_credential("fixture", "password").is_err());
        assert_eq!(store.get_credential("fixture", "password").unwrap(), None);
    }

    #[test]
    fn legacy_migration_keeps_corrupt_source_and_removes_only_verified_entries() {
        let directory = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("credentials.json");
        let backend = InMemoryBackend::new();
        let key = CredentialStore::key_for_session("fixture", "password");
        std::fs::write(&path, "broken JSON").unwrap();
        assert!(migrate_file(&path, &backend, true).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "broken JSON");

        let valid = serde_json::to_vec(&vec![CredentialEntry {
            key: key.clone(),
            value: crate::utils::encrypt_value("fixture secret").unwrap(),
        }])
        .unwrap();
        std::fs::write(&path, &valid).unwrap();
        assert_eq!(migrate_file(&path, &backend, false).unwrap(), 1);
        assert_eq!(std::fs::read(&path).unwrap(), valid);
        assert_eq!(
            backend.get(&key).unwrap().as_deref(),
            Some("fixture secret")
        );
        assert_eq!(migrate_file(&path, &backend, true).unwrap(), 1);
        assert!(!path.exists());
        std::fs::remove_dir(&directory).unwrap();
    }

    #[test]
    fn test_key_for_session_format() {
        let key = CredentialStore::key_for_session("session-1", "password");
        assert_eq!(key, "slopssh:session-1:password");
    }

    #[test]
    fn test_key_for_session_different_fields() {
        let password_key = CredentialStore::key_for_session("s1", "password");
        let passphrase_key = CredentialStore::key_for_session("s1", "passphrase");
        let proxy_key = CredentialStore::key_for_session("s1", "proxy_password");
        assert_ne!(password_key, passphrase_key);
        assert_ne!(password_key, proxy_key);
        assert_ne!(passphrase_key, proxy_key);
    }

    #[test]
    fn test_key_for_session_different_sessions() {
        let k1 = CredentialStore::key_for_session("s1", "password");
        let k2 = CredentialStore::key_for_session("s2", "password");
        assert_ne!(k1, k2);
    }

    #[test]
    fn test_save_and_get_credential() {
        let store = make_store(InMemoryBackend::new());
        store.save_credential("s1", "password", "secret").unwrap();
        let val = store.get_credential("s1", "password").unwrap();
        assert_eq!(val, Some("secret".to_string()));
    }

    #[test]
    fn test_get_nonexistent_credential() {
        let store = make_store(InMemoryBackend::new());
        let val = store.get_credential("s1", "password").unwrap();
        assert!(val.is_none());
    }

    #[test]
    fn test_delete_credential() {
        let store = make_store(InMemoryBackend::new());
        store.save_credential("s1", "password", "secret").unwrap();
        store.delete_credential("s1", "password").unwrap();
        let val = store.get_credential("s1", "password").unwrap();
        assert!(val.is_none());
    }

    #[test]
    fn test_delete_nonexistent_credential() {
        let store = make_store(InMemoryBackend::new());
        assert!(store.delete_credential("s1", "password").is_ok());
    }

    #[test]
    fn test_save_overwrites_existing() {
        let store = make_store(InMemoryBackend::new());
        store.save_credential("s1", "password", "old").unwrap();
        store.save_credential("s1", "password", "new").unwrap();
        let val = store.get_credential("s1", "password").unwrap();
        assert_eq!(val, Some("new".to_string()));
    }

    #[test]
    fn test_delete_all_for_session() {
        let store = make_store(InMemoryBackend::new());
        store.save_credential("s1", "password", "p").unwrap();
        store.save_credential("s1", "passphrase", "pp").unwrap();
        store.save_credential("s1", "proxy_password", "px").unwrap();
        store.save_credential("s2", "password", "other").unwrap();

        store.delete_all_for_session("s1").unwrap();

        assert!(store.get_credential("s1", "password").unwrap().is_none());
        assert!(store.get_credential("s1", "passphrase").unwrap().is_none());
        assert!(
            store
                .get_credential("s1", "proxy_password")
                .unwrap()
                .is_none()
        );
        assert_eq!(
            store.get_credential("s2", "password").unwrap(),
            Some("other".to_string())
        );
    }

    #[test]
    fn test_load_all_empty_file() {
        let temp_dir = std::env::temp_dir().join("slopssh_test_creds_empty");
        let _ = std::fs::create_dir_all(&temp_dir);
        let path = temp_dir.join("creds.json");

        if path.exists() {
            std::fs::remove_file(&path).unwrap();
        }

        let result = load_all(&path);
        assert!(result.is_ok());
        let creds = result.unwrap();
        assert!(creds.is_empty());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_load_all_with_data() {
        let temp_dir = std::env::temp_dir().join("slopssh_test_creds_data");
        let _ = std::fs::create_dir_all(&temp_dir);
        let path = temp_dir.join("creds.json");

        let entries = vec![
            CredentialEntry {
                key: "k1".to_string(),
                value: "v1".to_string(),
            },
            CredentialEntry {
                key: "k2".to_string(),
                value: "v2".to_string(),
            },
        ];
        let content = serde_json::to_string_pretty(&entries).unwrap();
        std::fs::write(&path, &content).unwrap();

        let result = load_all(&path);
        assert!(result.is_ok());
        let creds = result.unwrap();
        assert_eq!(creds.len(), 2);
        assert_eq!(creds[0].key, "k1");
        assert_eq!(creds[1].value, "v2");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_credential_entry_serialize_deserialize() {
        let entry = CredentialEntry {
            key: "test-key".to_string(),
            value: "test-value".to_string(),
        };
        let json = serde_json::to_string(&entry).unwrap();
        let parsed: CredentialEntry = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.key, "test-key");
        assert_eq!(parsed.value, "test-value");
    }
}
