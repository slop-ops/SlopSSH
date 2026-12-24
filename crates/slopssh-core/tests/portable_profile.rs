use std::path::PathBuf;
use std::process::Command;

use slopssh_core::config::paths;
use slopssh_core::credentials::store::CredentialStore;

#[test]
fn portable_profile_persists_configuration_and_uses_its_own_legacy_file() {
    let directory = std::env::temp_dir().join(format!("SlopSSH portable {}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&directory).unwrap();
    let test = std::env::current_exe().unwrap();
    let copied = directory.join(test.file_name().unwrap());
    std::fs::copy(test, &copied).unwrap();
    std::fs::write(directory.join("portable.marker"), []).unwrap();

    let result = Command::new(&copied)
        .args([
            "--exact",
            "portable_profile_child",
            "--ignored",
            "--nocapture",
        ])
        .env("SLOPSSH_TEST_PORTABLE_ROOT", &directory)
        .output()
        .unwrap();
    std::fs::remove_dir_all(&directory).unwrap();
    assert!(
        result.status.success(),
        "portable child failed: {}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr),
    );
}

#[test]
#[ignore = "the parent launches this test from a disposable portable directory"]
fn portable_profile_child() {
    let root = PathBuf::from(std::env::var_os("SLOPSSH_TEST_PORTABLE_ROOT").unwrap());
    assert!(paths::is_portable());
    assert_eq!(
        paths::settings_file().unwrap(),
        root.join("config/settings.toml")
    );
    assert_eq!(paths::log_dir().unwrap(), root.join("logs"));

    // Exercise the legacy path only in the isolated portable profile.
    let store = CredentialStore::new_file();
    store
        .save_credential("fixture", "password", "test fixture password")
        .unwrap();
    let file = std::fs::read_to_string(root.join("config/credentials.json")).unwrap();
    assert!(!file.contains("test fixture password"));
    assert_eq!(
        store
            .get_credential("fixture", "password")
            .unwrap()
            .as_deref(),
        Some("test fixture password"),
    );
    store.delete_credential("fixture", "password").unwrap();
    assert!(
        store
            .get_credential("fixture", "password")
            .unwrap()
            .is_none()
    );
}
