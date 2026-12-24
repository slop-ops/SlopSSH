use slopssh_core::credentials::store::{CredentialStore, StorageMode};

#[test]
#[ignore = "requires an accessible native credential store; uses a temporary fixture entry"]
fn native_store_saves_and_forgets_a_fixture_credential() {
    let store = CredentialStore::new_keyring_with_fallback();
    let session_id = format!("fixture-{}", uuid::Uuid::new_v4());
    let saved = store.save_credential(&session_id, "password", "native keyring fixture");
    let mode_after_save = store.storage_mode();
    let loaded = store.get_credential(&session_id, "password");
    let deleted = store.delete_all_for_session(&session_id);
    let load_after_delete = store.get_credential(&session_id, "password");

    saved.unwrap();
    deleted.unwrap();
    assert_eq!(mode_after_save, StorageMode::Keyring);
    assert_eq!(loaded.unwrap().as_deref(), Some("native keyring fixture"));
    assert_eq!(load_after_delete.unwrap(), None);
}
