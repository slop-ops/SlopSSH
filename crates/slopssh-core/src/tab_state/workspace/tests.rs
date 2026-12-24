use super::*;
use serde_json::{Value, json};

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("slopssh-workspace-{}", new_id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn write(&self, name: &str, content: &str) {
        std::fs::write(self.0.join(name), content).unwrap();
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).unwrap()
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn leaf(id: &str) -> Value {
    json!({"type": "leaf", "id": id, "terminalId": format!("t-{id}"), "kind": "local",
           "profileId": null, "title": id})
}

fn split(id: &str, ratio: f64, first: Value, second: Value) -> Value {
    json!({"type": "split", "id": id, "direction": "row", "ratio": ratio,
           "first": first, "second": second})
}

fn document(root: Value) -> Value {
    json!({"version": 2, "activeTabId": "tab",
           "tabs": [{"id": "tab", "title": "T", "root": root,
                     "focusedLeafId": "a", "zoomedLeafId": null}]})
}

fn leaves_of(tab: &Tab) -> Vec<&str> {
    let mut out = Vec::new();
    leaf_ids(&tab.root, &mut out);
    out
}

#[test]
fn saved_layout_round_trips_without_extra_fields() {
    let dir = TempDir::new();
    let mut input = document(split("s", 0.3, leaf("a"), leaf("b")));
    input["tabs"][0]["root"]["first"]["scrollback"] = json!("secret output");
    input["password"] = json!("hunter2");
    let state: Workspace = serde_json::from_value(input).unwrap();

    save_to(&dir.0, state.clone()).unwrap();
    let text = dir.read(FILE_NAME);
    assert!(!text.contains("secret output") && !text.contains("hunter2"));
    let loaded = load_from(&dir.0);
    assert_eq!(loaded.notice, None);
    assert_eq!(loaded.state, state);
}

#[test]
fn missing_files_load_as_an_empty_workspace() {
    let dir = TempDir::new();
    let loaded = load_from(&dir.0);
    assert_eq!(loaded.state, Workspace::default());
    assert_eq!(loaded.notice, None);
    assert!(dir.names().is_empty());
}

#[test]
fn migrates_the_052_flat_format_without_losing_sessions() {
    let dir = TempDir::new();
    let legacy = r#"{"tabs":[
        {"session_id":"","channel_id":"c0","title":"Local 1","is_local":true},
        {"session_id":"prod","channel_id":"c1","title":"prod","is_local":false},
        {"session_id":"db","channel_id":"c2","title":"db","is_local":false},
        {"session_id":"db","channel_id":"c3","title":"db 2","is_local":false}
    ],"active_tab_id":"db"}"#;
    dir.write("tab_state.json", legacy);

    let loaded = load_from(&dir.0);
    assert_eq!(loaded.notice, None);
    let state = loaded.state;
    assert_eq!(state.tabs.len(), 4);
    assert_eq!(state.active_tab_id.as_ref(), Some(&state.tabs[2].id));
    let profiles: Vec<_> = state
        .tabs
        .iter()
        .map(|tab| match &tab.root {
            Node::Leaf(leaf) => (leaf.kind, leaf.profile_id.clone()),
            Node::Split(_) => panic!("migrated tabs have one pane"),
        })
        .collect();
    assert_eq!(profiles[0], (LeafKind::Local, None));
    assert_eq!(profiles[1], (LeafKind::Ssh, Some("prod".into())));
    assert_eq!(profiles[3], (LeafKind::Ssh, Some("db".into())));
    // Old channel ids are live handles and are not carried over.
    assert!(!serde_json::to_string(&state).unwrap().contains("\"c1\""));
    assert_eq!(dir.read("tab_state.json"), legacy);
}

#[test]
fn migration_selects_the_local_tab_and_reports_unusable_entries() {
    let dir = TempDir::new();
    dir.write(
        "tab_state.json",
        r#"{"tabs":[
            {"session_id":"","channel_id":"x","title":"lost","is_local":false},
            {"session_id":"prod","channel_id":"c1","title":"prod","is_local":false},
            {"session_id":"","channel_id":"c0","title":"Local","is_local":true}
        ],"active_tab_id":"__local__"}"#,
    );
    let loaded = load_from(&dir.0);
    assert_eq!(loaded.state.tabs.len(), 2);
    assert_eq!(
        loaded.state.active_tab_id.as_ref(),
        Some(&loaded.state.tabs[1].id)
    );
    assert_eq!(loaded.notice.unwrap().kind, NoticeKind::Repaired);
}

#[test]
fn saved_v2_file_takes_precedence_over_the_legacy_file() {
    let dir = TempDir::new();
    dir.write(
        "tab_state.json",
        r#"{"tabs":[{"session_id":"","channel_id":"c","title":"old","is_local":true}],"active_tab_id":null}"#,
    );
    save_to(&dir.0, Workspace::default()).unwrap();
    assert!(load_from(&dir.0).state.tabs.is_empty());
}

#[test]
fn malformed_files_are_moved_to_a_backup_and_reported() {
    for (name, content) in [
        (FILE_NAME, "{ truncated".to_string()),
        (FILE_NAME, r#"{"version":2,"tabs":"no"}"#.to_string()),
        (FILE_NAME, r#"{"tabs":[]}"#.to_string()),
        (FILE_NAME, " ".repeat(MAX_FILE_BYTES as usize + 1)),
        (
            FILE_NAME,
            format!("{}{}", "[".repeat(100_000), "]".repeat(100_000)),
        ),
        ("tab_state.json", "not json".to_string()),
    ] {
        let dir = TempDir::new();
        dir.write(name, &content);
        let loaded = load_from(&dir.0);
        assert!(loaded.state.tabs.is_empty());
        let notice = loaded.notice.unwrap();
        assert_eq!(notice.kind, NoticeKind::Corrupt);
        let backup = PathBuf::from(notice.backup_path.unwrap());
        assert_eq!(std::fs::read_to_string(backup).unwrap(), content);
        assert!(!dir.0.join(name).exists());
    }
}

#[test]
fn newer_version_is_reported_and_never_overwritten() {
    let dir = TempDir::new();
    let newer = r#"{"version":3,"somethingNew":[1,2,3]}"#;
    dir.write(FILE_NAME, newer);
    let loaded = load_from(&dir.0);
    assert_eq!(loaded.notice.unwrap().kind, NoticeKind::NewerVersion);
    assert!(matches!(
        save_to(&dir.0, Workspace::default()),
        Err(WorkspaceError::NewerVersion)
    ));
    assert_eq!(dir.read(FILE_NAME), newer);
    assert_eq!(dir.names(), [FILE_NAME]);
}

#[test]
fn leftover_temp_from_an_interrupted_save_is_ignored() {
    let dir = TempDir::new();
    let state: Workspace = serde_json::from_value(document(leaf("a"))).unwrap();
    save_to(&dir.0, state.clone()).unwrap();
    let temp = format!("{FILE_NAME}.tmp-{}", std::process::id());
    dir.write(&temp, "{\"version\":2,\"ta");
    assert_eq!(load_from(&dir.0).state, state);
    // The next save replaces the stale temp and consumes it.
    save_to(&dir.0, state).unwrap();
    assert_eq!(dir.names(), [FILE_NAME]);
}

#[test]
fn failed_save_keeps_the_previous_file() {
    let dir = TempDir::new();
    let state: Workspace = serde_json::from_value(document(leaf("a"))).unwrap();
    save_to(&dir.0, state.clone()).unwrap();
    let before = dir.read(FILE_NAME);
    // A directory where the temp file goes makes the write fail midway.
    std::fs::create_dir(
        dir.0
            .join(format!("{FILE_NAME}.tmp-{}", std::process::id())),
    )
    .unwrap();
    assert!(save_to(&dir.0, Workspace::default()).is_err());
    assert_eq!(dir.read(FILE_NAME), before);
}

#[test]
fn failed_rename_removes_the_temp_file() {
    let dir = TempDir::new();
    std::fs::create_dir(dir.0.join("target")).unwrap();
    dir.write("target/keep", "x");
    assert!(write_atomic(&dir.0.join("target"), b"data").is_err());
    assert_eq!(dir.names(), ["target"]);
}

#[test]
fn unsupported_version_is_not_saved() {
    let dir = TempDir::new();
    let state = Workspace {
        version: 7,
        ..Workspace::default()
    };
    assert!(matches!(
        save_to(&dir.0, state),
        Err(WorkspaceError::UnsupportedVersion(7))
    ));
    assert!(dir.names().is_empty());
}

#[test]
fn invalid_values_are_repaired_and_the_original_kept() {
    let dir = TempDir::new();
    let mut input = document(split(
        "s",
        7.0,
        leaf("a"),
        split("s", -1.0, leaf("a"), leaf("bad id!")),
    ));
    input["tabs"][0]["focusedLeafId"] = json!("gone");
    input["tabs"][0]["zoomedLeafId"] = json!("gone");
    input["activeTabId"] = json!("gone");
    let content = input.to_string();
    dir.write(FILE_NAME, &content);

    let loaded = load_from(&dir.0);
    let notice = loaded.notice.unwrap();
    assert_eq!(notice.kind, NoticeKind::Repaired);
    assert_eq!(
        std::fs::read_to_string(notice.backup_path.unwrap()).unwrap(),
        content
    );
    let tab = &loaded.state.tabs[0];
    let ids = leaves_of(tab);
    assert_eq!(ids.len(), 3);
    assert_eq!(ids.iter().collect::<HashSet<_>>().len(), 3);
    assert!(ids.iter().all(|id| valid_id(id)));
    assert_eq!(tab.focused_leaf_id, "a");
    assert_eq!(tab.zoomed_leaf_id, None);
    assert_eq!(loaded.state.active_tab_id.as_deref(), Some("tab"));
    let Node::Split(root) = &tab.root else {
        panic!("root stays a split");
    };
    assert_eq!(root.ratio, MAX_RATIO);
    assert!(!sanitize(&mut loaded.state.clone()));
}

#[test]
fn depth_and_leaf_limits_are_enforced() {
    let mut root = leaf("a");
    for i in 0..40 {
        root = split(&format!("s{i}"), 0.5, root, leaf(&format!("l{i}")));
    }
    let mut state: Workspace = serde_json::from_value(document(root)).unwrap();
    assert!(sanitize(&mut state));
    let kept = leaves_of(&state.tabs[0]).len();
    assert!((1..=MAX_LEAVES_PER_TAB).contains(&kept), "kept {kept}");

    fn depth(node: &Node) -> usize {
        match node {
            Node::Leaf(_) => 0,
            Node::Split(s) => 1 + depth(&s.first).max(depth(&s.second)),
        }
    }
    assert!(depth(&state.tabs[0].root) <= MAX_DEPTH);
}

#[test]
fn ssh_leaf_without_a_profile_is_dropped() {
    let mut orphan = leaf("b");
    orphan["kind"] = json!("ssh");
    let mut state: Workspace =
        serde_json::from_value(document(split("s", 0.5, leaf("a"), orphan))).unwrap();
    assert!(sanitize(&mut state));
    assert_eq!(leaves_of(&state.tabs[0]), ["a"]);
}
