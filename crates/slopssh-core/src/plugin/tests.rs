//! Behaviour of the plugin runtime against real guests written in WAT.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::manifest::{MANIFEST_FILE, MODULE_FILE};
use super::service::connection_event;
use super::*;

const NOTIFY: &str = "(drop (call $notify (i32.const 16) (i32.const 29))) (i32.const 0)";

/// A guest whose handlers run `body`.
fn guest(body: &str) -> Vec<u8> {
    wat::parse_str(format!(
        r#"(module
          (import "slopssh" "notify" (func $notify (param i32 i32) (result i32)))
          (memory (export "memory") 2)
          (data (i32.const 16) "{{\"title\":\"Hi\",\"body\":\"there\"}}")
          (func (export "alloc") (param i32) (result i32) (i32.const 4096))
          (func (export "dealloc") (param i32 i32))
          (func (export "on_event") (param i32 i32) (result i32) {body})
          (func (export "run_command") (param i32 i32) (result i32) {body}))"#
    ))
    .unwrap()
}

fn manifest(id: &str) -> String {
    format!(
        r#"id = "{id}"
name = "Test {id}"
version = "1.0.0"
abi_version = 1
permissions = ["notifications", "connection-events"]
events = ["connection"]
[[commands]]
id = "go"
title = "Go"
"#
    )
}

struct Fixture {
    root: PathBuf,
    received: Arc<Mutex<Vec<Notification>>>,
}

impl Fixture {
    fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("slopssh-plugin-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("plugins")).unwrap();
        Self {
            root,
            received: Arc::default(),
        }
    }

    fn plugins(&self) -> PathBuf {
        self.root.join("plugins")
    }

    fn install(&self, directory: &str, manifest: &str, module: Option<&[u8]>) -> PathBuf {
        let dir = self.plugins().join(directory);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(MANIFEST_FILE), manifest).unwrap();
        if let Some(module) = module {
            std::fs::write(dir.join(MODULE_FILE), module).unwrap();
        }
        dir
    }

    fn start_with(&self, safe_mode: bool, limits: Limits) -> PluginService {
        let received = self.received.clone();
        PluginService::start(
            ServiceConfig {
                plugins_dir: self.plugins(),
                grants_file: self.root.join("plugin_grants.json"),
                safe_mode,
                limits,
            },
            move |note| received.lock().unwrap().push(note),
        )
        .unwrap()
    }

    fn start(&self) -> PluginService {
        self.start_with(false, Limits::default())
    }

    fn take(&self) -> Vec<Notification> {
        std::mem::take(&mut self.received.lock().unwrap())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

async fn summary(service: &PluginService, id: &str) -> PluginSummary {
    let listing = service.list().await.unwrap();
    listing
        .plugins
        .into_iter()
        .find(|p| p.id == id)
        .unwrap_or_else(|| panic!("{id} not listed: {:?}", listing.problems))
}

async fn consent(service: &PluginService, id: &str) -> Result<(), PluginError> {
    let hash = summary(service, id).await.content_hash;
    service.grant(id.into(), hash).await
}

/// Sends a connection event and waits until the plugin thread has handled it.
async fn connect(service: &PluginService) {
    service.connection_changed(ConnectionState::Connected, "Build box", "10.0.0.1", "ops");
    service.commands().await.unwrap();
}

#[tokio::test]
async fn nothing_runs_until_the_user_consents() {
    let fixture = Fixture::new();
    fixture.install("one", &manifest("one"), Some(&guest(NOTIFY)));
    let service = fixture.start();

    connect(&service).await;
    assert!(service.commands().await.unwrap().is_empty());
    assert!(matches!(
        service.run_command("one".into(), "go".into()).await,
        Err(PluginError::NeedsConsent)
    ));
    assert!(matches!(
        service.set_enabled("one".into(), true).await,
        Err(PluginError::NeedsConsent)
    ));
    assert!(fixture.take().is_empty());

    consent(&service, "one").await.unwrap();
    connect(&service).await;
    assert_eq!(
        fixture.take(),
        [Notification {
            plugin_id: "one".into(),
            plugin_name: "Test one".into(),
            title: "Hi".into(),
            body: "there".into(),
        }]
    );
    let commands = service.commands().await.unwrap();
    assert_eq!(commands[0].command_id, "go");
    service
        .run_command("one".into(), "go".into())
        .await
        .unwrap();
    assert_eq!(fixture.take().len(), 1);
    assert!(matches!(
        service.run_command("one".into(), "missing".into()).await,
        Err(PluginError::NotFound)
    ));
}

#[tokio::test]
async fn disabling_and_revoking_survive_a_restart() {
    let fixture = Fixture::new();
    fixture.install("one", &manifest("one"), Some(&guest(NOTIFY)));
    let service = fixture.start();
    consent(&service, "one").await.unwrap();

    // Consent survives a restart, and events arrive without opening settings.
    drop(service);
    let service = fixture.start();
    connect(&service).await;
    assert_eq!(fixture.take().len(), 1);

    service.set_enabled("one".into(), false).await.unwrap();
    drop(service);
    let service = fixture.start();
    connect(&service).await;
    assert!(fixture.take().is_empty());
    assert_eq!(
        summary(&service, "one").await.status,
        PluginStatus::Disabled
    );

    service.set_enabled("one".into(), true).await.unwrap();
    service.revoke("one".into()).await.unwrap();
    drop(service);
    let service = fixture.start();
    connect(&service).await;
    assert!(fixture.take().is_empty());
    assert_eq!(
        summary(&service, "one").await.status,
        PluginStatus::NeedsConsent
    );
}

#[tokio::test]
async fn changed_binary_or_version_needs_new_consent() {
    let fixture = Fixture::new();
    let dir = fixture.install("one", &manifest("one"), Some(&guest(NOTIFY)));
    let service = fixture.start();
    let seen = summary(&service, "one").await.content_hash;
    consent(&service, "one").await.unwrap();

    std::fs::write(
        dir.join(MODULE_FILE),
        guest(&format!("(drop (i32.const 1)) {NOTIFY}")),
    )
    .unwrap();
    let changed = summary(&service, "one").await;
    assert_eq!(changed.status, PluginStatus::NeedsConsent);
    assert!(changed.changed);
    connect(&service).await;
    assert!(fixture.take().is_empty());
    // The hash the user saw earlier no longer approves anything.
    assert!(matches!(
        service.grant("one".into(), seen).await,
        Err(PluginError::Changed)
    ));

    consent(&service, "one").await.unwrap();
    std::fs::write(
        dir.join(MANIFEST_FILE),
        manifest("one").replace("1.0.0", "1.0.1"),
    )
    .unwrap();
    assert_eq!(
        summary(&service, "one").await.status,
        PluginStatus::NeedsConsent
    );
}

#[tokio::test]
async fn misbehaving_guests_are_disabled_without_affecting_others() {
    let cases = [
        ("looping", "(loop $l (br $l)) (i32.const 0)", "budget"),
        (
            "hungry",
            "(drop (memory.grow (i32.const 1000))) (i32.const 0)",
            "",
        ),
        (
            "loud",
            "(drop (call $notify (i32.const 0) (i32.const 2000))) (i32.const 0)",
            "output",
        ),
        (
            "stray",
            "(drop (call $notify (i32.const -16) (i32.const 64))) (i32.const 0)",
            "bounds",
        ),
        (
            "spam",
            "(local $i i32)
             (loop $l
               (drop (call $notify (i32.const 16) (i32.const 29)))
               (local.set $i (i32.add (local.get $i) (i32.const 1)))
               (br_if $l (i32.lt_u (local.get $i) (i32.const 100))))
             (i32.const 0)",
            "host calls",
        ),
        ("broken", "unreachable", "trapped"),
    ];
    let fixture = Fixture::new();
    fixture.install("good", &manifest("good"), Some(&guest(NOTIFY)));
    for (id, body, _) in cases {
        fixture.install(id, &manifest(id), Some(&guest(body)));
    }
    let service = fixture.start();
    consent(&service, "good").await.unwrap();
    for (id, _, _) in cases {
        consent(&service, id).await.unwrap();
    }

    connect(&service).await;
    let delivered = fixture.take();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(delivered[0].plugin_id, "good");
    for (id, _, reason) in cases {
        let plugin = summary(&service, id).await;
        assert_eq!(plugin.status, PluginStatus::Faulted, "{id}");
        assert!(
            plugin.fault.as_deref().unwrap().contains(reason),
            "{id}: {:?}",
            plugin.fault
        );
    }

    // The fault is remembered; only an explicit enable clears it.
    drop(service);
    let service = fixture.start();
    assert_eq!(
        summary(&service, "looping").await.status,
        PluginStatus::Faulted
    );
    assert_eq!(service.commands().await.unwrap().len(), 1);
    service.set_enabled("looping".into(), true).await.unwrap();
    assert!(matches!(
        service.run_command("looping".into(), "go".into()).await,
        Err(PluginError::Fault(_))
    ));
}

#[tokio::test]
async fn the_clock_stops_a_guest_that_has_fuel_left() {
    let fixture = Fixture::new();
    fixture.install(
        "slow",
        &manifest("slow"),
        Some(&guest("(loop $l (br $l)) (i32.const 0)")),
    );
    let service = fixture.start_with(
        false,
        Limits {
            fuel: u64::MAX,
            deadline: Duration::from_millis(50),
            ..Limits::default()
        },
    );
    consent(&service, "slow").await.unwrap();
    let outcome = tokio::time::timeout(
        Duration::from_secs(10),
        service.run_command("slow".into(), "go".into()),
    )
    .await
    .expect("the deadline did not interrupt the guest");
    assert!(
        matches!(&outcome, Err(PluginError::Fault(reason)) if reason.contains("time limit")),
        "{outcome:?}"
    );
}

#[tokio::test]
async fn a_bad_allocator_and_a_guest_error_are_contained() {
    let fixture = Fixture::new();
    let bad_alloc = wat::parse_str(
        r#"(module (memory (export "memory") 1)
          (func (export "alloc") (param i32) (result i32) (i32.const 2147483000))
          (func (export "dealloc") (param i32 i32))
          (func (export "on_event") (param i32 i32) (result i32) (i32.const 0))
          (func (export "run_command") (param i32 i32) (result i32) (i32.const 0)))"#,
    )
    .unwrap();
    fixture.install("alloc", &manifest("alloc"), Some(&bad_alloc));
    fixture.install(
        "refuses",
        &manifest("refuses"),
        Some(&guest("(i32.const 7)")),
    );
    let service = fixture.start();
    consent(&service, "alloc").await.unwrap();
    consent(&service, "refuses").await.unwrap();

    assert!(matches!(
        service.run_command("alloc".into(), "go".into()).await,
        Err(PluginError::Fault(reason)) if reason.contains("bounds")
    ));
    assert!(matches!(
        service.run_command("refuses".into(), "go".into()).await,
        Err(PluginError::Guest(7))
    ));
    assert_eq!(
        summary(&service, "refuses").await.status,
        PluginStatus::Enabled
    );
}

#[tokio::test]
async fn malformed_and_incompatible_modules_are_refused_before_activation() {
    let fixture = Fixture::new();
    fixture.install("garbage", &manifest("garbage"), Some(b"not wasm"));
    let exec = wat::parse_str(
        r#"(module (import "slopssh" "exec" (func (param i32 i32) (result i32)))
          (memory (export "memory") 1))"#,
    )
    .unwrap();
    fixture.install("exec", &manifest("exec"), Some(&exec));
    let wasi = wat::parse_str(
        r#"(module (import "wasi_snapshot_preview1" "proc_exit" (func (param i32))))"#,
    )
    .unwrap();
    fixture.install("wasi", &manifest("wasi"), Some(&wasi));
    let bare = wat::parse_str(r#"(module (memory (export "memory") 1))"#).unwrap();
    fixture.install("bare", &manifest("bare"), Some(&bare));

    let service = fixture.start();
    for (id, reason) in [
        ("garbage", "invalid Wasm"),
        ("exec", "slopssh.exec"),
        ("wasi", "unsupported import"),
        ("bare", "alloc"),
    ] {
        let error = consent(&service, id).await.unwrap_err().to_string();
        assert!(error.contains(reason), "{id}: {error}");
        assert_eq!(
            summary(&service, id).await.status,
            PluginStatus::NeedsConsent
        );
        assert!(validate_package(&fixture.plugins().join(id)).is_err());
    }
}

#[tokio::test]
async fn discovery_rejects_unsafe_packages() {
    let fixture = Fixture::new();
    let module = guest(NOTIFY);
    fixture.install("first", &manifest("twin"), Some(&module));
    fixture.install("second", &manifest("twin"), Some(&module));
    fixture.install(
        "future",
        &manifest("future").replace("abi_version = 1", "abi_version = 2"),
        Some(&module),
    );
    fixture.install("escape", &manifest("../escape"), Some(&module));
    fixture.install(
        "shell",
        &manifest("shell").replace("\"notifications\"", "\"execute-command\""),
        Some(&module),
    );
    fixture.install(
        "unknown-field",
        &format!("capabilities = []\n{}", manifest("unknown-field")),
        Some(&module),
    );
    fixture.install(
        "huge-manifest",
        &format!("{}#{}", manifest("huge-manifest"), "x".repeat(70_000)),
        Some(&module),
    );
    fixture.install(
        "huge-module",
        &manifest("huge-module"),
        Some(&vec![0; 4 * 1024 * 1024 + 1]),
    );
    fixture.install("no-module", &manifest("no-module"), None);
    std::fs::write(fixture.plugins().join("legacy.wasm"), &module).unwrap();
    #[cfg(unix)]
    {
        let outside = fixture.root.join("outside.wasm");
        std::fs::write(&outside, &module).unwrap();
        let dir = fixture.install("linked-module", &manifest("linked-module"), None);
        std::os::unix::fs::symlink(&outside, dir.join(MODULE_FILE)).unwrap();
        let elsewhere = fixture.root.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::write(elsewhere.join(MANIFEST_FILE), manifest("linked-dir")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, fixture.plugins().join("linked-dir")).unwrap();
    }

    let listing = fixture.start().list().await.unwrap();
    assert!(listing.plugins.is_empty(), "{:?}", listing.plugins);
    let reason = |location: &str| {
        listing
            .problems
            .iter()
            .find(|p| p.location == location)
            .map(|p| p.message.clone())
            .unwrap_or_else(|| panic!("no problem for {location}: {:?}", listing.problems))
    };
    for (location, expected) in [
        ("first", "duplicate"),
        ("second", "duplicate"),
        ("future", "incompatible ABI"),
        ("escape", "invalid id"),
        ("shell", "unknown variant"),
        ("unknown-field", "unknown field"),
        ("huge-manifest", "larger than"),
        ("huge-module", "larger than"),
        ("no-module", "require plugin.wasm"),
        ("legacy.wasm", "loose module"),
    ] {
        assert!(
            reason(location).contains(expected),
            "{location}: {}",
            reason(location)
        );
    }
    #[cfg(unix)]
    {
        assert!(reason("linked-module").contains("not a link"));
        assert!(reason("linked-dir").contains("not followed"));
    }
}

#[tokio::test]
async fn host_calls_need_the_granted_permission() {
    let fixture = Fixture::new();
    let quiet = manifest("quiet").replace("\"notifications\", ", "");
    // The guest traps unless notify answers DENIED.
    let body = "(if (i32.ne (call $notify (i32.const 16) (i32.const 29)) (i32.const -1))
                  (then unreachable))
                (i32.const 0)";
    fixture.install("quiet", &quiet, Some(&guest(body)));
    let service = fixture.start();
    consent(&service, "quiet").await.unwrap();
    connect(&service).await;
    assert!(fixture.take().is_empty());
    assert_eq!(
        summary(&service, "quiet").await.status,
        PluginStatus::Enabled
    );
}

#[tokio::test]
async fn notifications_are_rate_limited_and_validated() {
    let fixture = Fixture::new();
    fixture.install("chatty", &manifest("chatty"), Some(&guest(NOTIFY)));
    // Offset 0 holds zero bytes, which are not a notification.
    let body = "(if (i32.ne (call $notify (i32.const 0) (i32.const 8)) (i32.const -3))
                  (then unreachable))
                (i32.const 0)";
    fixture.install("junk", &manifest("junk"), Some(&guest(body)));
    let service = fixture.start_with(
        false,
        Limits {
            notifications_per_minute: 3,
            ..Limits::default()
        },
    );
    consent(&service, "chatty").await.unwrap();
    consent(&service, "junk").await.unwrap();
    for _ in 0..5 {
        connect(&service).await;
    }
    assert_eq!(fixture.take().len(), 3);
    for id in ["chatty", "junk"] {
        assert_eq!(summary(&service, id).await.status, PluginStatus::Enabled);
    }
}

#[tokio::test]
async fn safe_mode_runs_nothing_but_allows_revocation() {
    let fixture = Fixture::new();
    fixture.install("one", &manifest("one"), Some(&guest(NOTIFY)));
    let service = fixture.start();
    consent(&service, "one").await.unwrap();
    drop(service);

    let service = fixture.start_with(true, Limits::default());
    assert!(service.list().await.unwrap().safe_mode);
    connect(&service).await;
    assert!(service.commands().await.unwrap().is_empty());
    assert!(matches!(
        service.run_command("one".into(), "go".into()).await,
        Err(PluginError::SafeMode)
    ));
    assert!(matches!(
        consent(&service, "one").await,
        Err(PluginError::SafeMode)
    ));
    assert!(matches!(
        service.set_enabled("one".into(), true).await,
        Err(PluginError::SafeMode)
    ));
    assert!(fixture.take().is_empty());
    service.revoke("one".into()).await.unwrap();
    assert_eq!(
        summary(&service, "one").await.status,
        PluginStatus::NeedsConsent
    );
}

#[tokio::test]
async fn uninstall_removes_the_files_and_the_consent() {
    let fixture = Fixture::new();
    let dir = fixture.install("one", &manifest("one"), Some(&guest(NOTIFY)));
    let service = fixture.start();
    consent(&service, "one").await.unwrap();
    service.uninstall("one".into()).await.unwrap();
    assert!(!dir.exists());
    assert!(matches!(
        service.uninstall("one".into()).await,
        Err(PluginError::NotFound)
    ));
    // Reinstalling the same bytes asks again.
    fixture.install("one", &manifest("one"), Some(&guest(NOTIFY)));
    assert_eq!(
        summary(&service, "one").await.status,
        PluginStatus::NeedsConsent
    );
}

#[tokio::test]
async fn unreadable_consent_grants_nothing_and_is_kept() {
    let fixture = Fixture::new();
    fixture.install("one", &manifest("one"), Some(&guest(NOTIFY)));
    std::fs::write(fixture.root.join("plugin_grants.json"), "{ not json").unwrap();
    let service = fixture.start();
    connect(&service).await;
    assert!(fixture.take().is_empty());
    let listing = service.list().await.unwrap();
    assert_eq!(listing.plugins[0].status, PluginStatus::NeedsConsent);
    assert!(listing.problems.iter().any(|p| p.location == "consent"));
    assert_eq!(
        std::fs::read_to_string(fixture.root.join("plugin_grants.json.bad")).unwrap(),
        "{ not json"
    );
}

#[tokio::test]
async fn consent_that_cannot_be_saved_does_not_enable() {
    let fixture = Fixture::new();
    fixture.install("one", &manifest("one"), Some(&guest(NOTIFY)));
    // A directory where the temporary file should go makes saving fail.
    std::fs::create_dir(fixture.root.join("plugin_grants.json.tmp")).unwrap();
    let service = fixture.start();
    assert!(matches!(
        consent(&service, "one").await,
        Err(PluginError::Io(_))
    ));
    connect(&service).await;
    assert!(fixture.take().is_empty());
}

#[tokio::test]
async fn themes_need_no_wasm_and_colours_are_checked() {
    let theme = r##"id = "dusk"
name = "Dusk"
version = "1.0.0"
abi_version = 1
[[themes]]
id = "dusk"
name = "Dusk"
[themes.colors]
bg_primary = "#000000"
bg_secondary = "#111111"
bg_tertiary = "#222222"
text_primary = "#eeeeee"
text_secondary = "#cccccc"
accent = "#3574f0"
border = "#333333"
"##;
    let fixture = Fixture::new();
    fixture.install("dusk", theme, None);
    fixture.install(
        "inject",
        &theme
            .replace("id = \"dusk\"\nname", "id = \"inject\"\nname")
            .replace("#000000", "red;}"),
        None,
    );
    let service = fixture.start();
    consent(&service, "dusk").await.unwrap();
    let plugin = summary(&service, "dusk").await;
    assert_eq!(plugin.status, PluginStatus::Enabled);
    assert_eq!(
        serde_json::to_value(&plugin.themes[0].colors).unwrap()["bgPrimary"],
        "#000000"
    );
    let listing = service.list().await.unwrap();
    assert!(
        listing
            .problems
            .iter()
            .any(|p| p.location == "inject" && p.message.contains("#rrggbb"))
    );
}

#[test]
fn connection_events_carry_no_host_or_user() {
    assert_eq!(profile_label(" Build box ", "10.0.0.1", "ops"), "Build box");
    for revealing in [
        "ops@10.0.0.1",
        "10.0.0.1",
        "db.internal",
        "fe80::1",
        "Ops laptop",
        "my-gateway backup",
        "",
    ] {
        assert_eq!(
            profile_label(revealing, "my-gateway", "ops"),
            "SSH session",
            "{revealing}"
        );
    }
    let event: serde_json::Value = serde_json::from_str(&connection_event(
        ConnectionState::Disconnected,
        "SSH session",
    ))
    .unwrap();
    assert_eq!(
        event,
        serde_json::json!({
            "type": "connection",
            "state": "disconnected",
            "profile": "SSH session",
        })
    );
}

#[test]
fn safe_mode_comes_from_the_flag_or_the_variable() {
    let none: [std::ffi::OsString; 0] = [];
    assert!(!safe_mode_requested(none.clone(), None));
    assert!(!safe_mode_requested(none.clone(), Some("0".into())));
    assert!(!safe_mode_requested(none.clone(), Some("".into())));
    assert!(safe_mode_requested(none, Some("1".into())));
    assert!(safe_mode_requested(
        ["slopssh".into(), "--plugin-safe-mode".into()],
        None
    ));
}

/// The shipped example, built and installed by `scripts/build-plugins.sh`.
#[tokio::test]
#[ignore = "build with scripts/build-plugins.sh and set SLOPSSH_HELLO_PLUGIN_DIR"]
async fn hello_example_posts_one_notification_until_disabled() {
    let built = std::env::var("SLOPSSH_HELLO_PLUGIN_DIR")
        .expect("set SLOPSSH_HELLO_PLUGIN_DIR to the installed hello directory");
    let built = Path::new(&built);
    let fixture = Fixture::new();
    fixture.install(
        "hello",
        &std::fs::read_to_string(built.join(MANIFEST_FILE)).unwrap(),
        Some(&std::fs::read(built.join(MODULE_FILE)).unwrap()),
    );
    let service = fixture.start();
    consent(&service, "hello").await.unwrap();

    connect(&service).await;
    let delivered = fixture.take();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(delivered[0].body, "Connected to Build box");
    service.connection_changed(ConnectionState::Disconnected, "Build box", "h", "u");
    service
        .run_command("hello".into(), "greet".into())
        .await
        .unwrap();
    assert_eq!(fixture.take().len(), 1);

    service.set_enabled("hello".into(), false).await.unwrap();
    drop(service);
    let service = fixture.start();
    connect(&service).await;
    assert!(fixture.take().is_empty());
}
