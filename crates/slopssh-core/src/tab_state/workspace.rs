//! Versioned workspace layout: tabs, each holding a recursive split tree.
//!
//! Only layout metadata is modelled here. Input, secrets, snippets and
//! scrollback have no field, so they are dropped even if a caller sends them.
//!
//! The file is `workspace.json`, separate from the 0.5.2 `tab_state.json`,
//! which is only read (to migrate) while `workspace.json` does not exist.

use std::collections::HashSet;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use super::TabState;
use crate::config::paths;

pub const VERSION: u64 = 2;
/// Limits shared with `frontend/src/lib/workspace/tree.ts`.
pub const MAX_DEPTH: usize = 16;
pub const MAX_LEAVES_PER_TAB: usize = 16;
pub const MAX_TABS: usize = 64;
pub const MIN_RATIO: f64 = 0.05;
pub const MAX_RATIO: f64 = 0.95;

const FILE_NAME: &str = "workspace.json";
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_TITLE_CHARS: usize = 256;
const MAX_CWD_BYTES: usize = 4096;
const MAX_PROFILE_ID_BYTES: usize = 256;

/// Serialises every read and write of the workspace file in this process.
static FILE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    pub version: u64,
    pub tabs: Vec<Tab>,
    pub active_tab_id: Option<String>,
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            version: VERSION,
            tabs: Vec::new(),
            active_tab_id: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tab {
    pub id: String,
    pub title: String,
    pub root: Node,
    pub focused_leaf_id: String,
    pub zoomed_leaf_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Node {
    Split(Split),
    Leaf(Leaf),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Split {
    pub id: String,
    pub direction: Direction,
    pub ratio: f64,
    pub first: Box<Node>,
    pub second: Box<Node>,
}

/// `Row` places children side by side, `Column` stacks them.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Row,
    Column,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Leaf {
    pub id: String,
    pub terminal_id: String,
    pub kind: LeafKind,
    /// Saved session id. `None` for local shells. Never a live handle.
    pub profile_id: Option<String>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LeafKind {
    Local,
    Ssh,
}

/// Something the user should be told about the stored layout.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    pub kind: NoticeKind,
    pub backup_path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum NoticeKind {
    /// The file could not be parsed and was set aside.
    Corrupt,
    /// Invalid entries were fixed or dropped; the original was copied.
    Repaired,
    /// Written by a newer release; left as it is and never overwritten.
    NewerVersion,
    /// The file exists but could not be read; it will not be overwritten.
    Unreadable,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Loaded {
    pub state: Workspace,
    pub notice: Option<Notice>,
}

#[derive(Debug, thiserror::Error)]
pub enum WorkspaceError {
    #[error("the workspace file was written by a newer version and was not overwritten")]
    NewerVersion,
    #[error("unsupported workspace version {0}")]
    UnsupportedVersion(u64),
    #[error("workspace layout is too large to save")]
    TooLarge,
    #[error("workspace file error: {0}")]
    Io(#[from] std::io::Error),
    #[error("workspace encoding error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    ConfigDir(String),
}

/// Loads the layout from the config directory.
pub fn load() -> Result<Loaded, WorkspaceError> {
    let dir = config_dir()?;
    Ok(load_from(&dir))
}

/// Validates and atomically saves the layout to the config directory.
pub fn save(state: Workspace) -> Result<(), WorkspaceError> {
    let dir = config_dir()?;
    save_to(&dir, state)
}

fn config_dir() -> Result<PathBuf, WorkspaceError> {
    paths::config_dir().map_err(|e| WorkspaceError::ConfigDir(e.to_string()))
}

fn lock() -> MutexGuard<'static, ()> {
    // The guarded data is the file itself, which is only replaced atomically.
    FILE_LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Loads `workspace.json` from `dir`, migrating `tab_state.json` if needed.
pub fn load_from(dir: &Path) -> Loaded {
    let _guard = lock();
    let path = dir.join(FILE_NAME);
    match read_bounded(&path) {
        Ok(Some(bytes)) => parse_current(&path, &bytes),
        Ok(None) => load_legacy(&dir.join("tab_state.json")),
        Err(error) => read_failure(&path, error),
    }
}

/// Saves to `dir`. Refuses to replace a newer or unreadable file.
pub fn save_to(dir: &Path, mut state: Workspace) -> Result<(), WorkspaceError> {
    if state.version != VERSION {
        return Err(WorkspaceError::UnsupportedVersion(state.version));
    }
    sanitize(&mut state);
    let content = serde_json::to_vec_pretty(&state)?;
    if content.len() as u64 > MAX_FILE_BYTES {
        return Err(WorkspaceError::TooLarge);
    }

    let _guard = lock();
    let path = dir.join(FILE_NAME);
    match read_bounded(&path) {
        Ok(Some(existing)) if stored_version(&existing).is_some_and(|v| v > VERSION) => {
            return Err(WorkspaceError::NewerVersion);
        }
        Ok(_) => {}
        // Oversized: not something this version wrote; load sets it aside.
        Err(error) if error.kind() == ErrorKind::InvalidData => {}
        Err(error) => return Err(error.into()),
    }
    write_atomic(&path, &content)?;
    Ok(())
}

fn read_bounded(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(std::io::Error::new(ErrorKind::InvalidData, "too large"));
    }
    Ok(Some(bytes))
}

fn stored_version(bytes: &[u8]) -> Option<u64> {
    #[derive(Deserialize)]
    struct Header {
        version: u64,
    }
    serde_json::from_slice::<Header>(bytes)
        .ok()
        .map(|header| header.version)
}

fn empty_with(kind: NoticeKind, backup: Option<PathBuf>) -> Loaded {
    Loaded {
        state: Workspace::default(),
        notice: Some(Notice {
            kind,
            backup_path: backup.map(|p| p.display().to_string()),
        }),
    }
}

fn read_failure(path: &Path, error: std::io::Error) -> Loaded {
    tracing::warn!(path = %path.display(), %error, "Could not read workspace file");
    if error.kind() == ErrorKind::InvalidData {
        set_aside(path)
    } else {
        empty_with(NoticeKind::Unreadable, None)
    }
}

/// Moves a malformed file to a timestamped backup.
fn set_aside(path: &Path) -> Loaded {
    let backup = backup_path(path);
    match std::fs::rename(path, &backup) {
        Ok(()) => empty_with(NoticeKind::Corrupt, Some(backup)),
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "Could not back up workspace file");
            empty_with(NoticeKind::Unreadable, None)
        }
    }
}

fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(
        ".backup-{}",
        jiff::Timestamp::now().strftime("%Y%m%dT%H%M%S%.6f")
    ));
    path.with_file_name(name)
}

/// Sanitises a parsed layout, copying the source file first if anything changed.
fn finish(path: &Path, mut state: Workspace, mut changed: bool) -> Loaded {
    changed |= sanitize(&mut state);
    if !changed {
        return Loaded {
            state,
            notice: None,
        };
    }
    let backup = backup_path(path);
    match std::fs::copy(path, &backup) {
        Ok(_) => Loaded {
            state,
            notice: Some(Notice {
                kind: NoticeKind::Repaired,
                backup_path: Some(backup.display().to_string()),
            }),
        },
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "Could not back up workspace file");
            // Without a copy, saving would lose the dropped entries.
            Loaded {
                state,
                notice: Some(Notice {
                    kind: NoticeKind::Unreadable,
                    backup_path: None,
                }),
            }
        }
    }
}

fn parse_current(path: &Path, bytes: &[u8]) -> Loaded {
    match stored_version(bytes) {
        Some(version) if version > VERSION => empty_with(NoticeKind::NewerVersion, None),
        Some(VERSION) => match serde_json::from_slice::<Workspace>(bytes) {
            Ok(state) => finish(path, state, false),
            Err(_) => set_aside(path),
        },
        _ => set_aside(path),
    }
}

fn load_legacy(path: &Path) -> Loaded {
    let bytes = match read_bounded(path) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => {
            return Loaded {
                state: Workspace::default(),
                notice: None,
            };
        }
        Err(error) => return read_failure(path, error),
    };
    match serde_json::from_slice::<TabState>(&bytes) {
        Ok(legacy) => {
            let (state, dropped) = migrate(legacy);
            finish(path, state, dropped)
        }
        Err(_) => set_aside(path),
    }
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Converts the 0.5.2 flat list: one single-pane tab per saved terminal.
/// Returns whether any entry could not be carried over.
fn migrate(legacy: TabState) -> (Workspace, bool) {
    // 0.5.2 stored a session id (or "__local__") in `active_tab_id`.
    let active_session = legacy.active_tab_id;
    let mut state = Workspace::default();
    let mut dropped = false;
    for old in legacy.tabs {
        if !old.is_local && old.session_id.is_empty() {
            dropped = true;
            continue;
        }
        let leaf_id = new_id();
        let tab_id = new_id();
        let is_active = state.active_tab_id.is_none()
            && active_session.as_deref().is_some_and(|active| {
                if old.is_local {
                    active == "__local__"
                } else {
                    active == old.session_id
                }
            });
        if is_active {
            state.active_tab_id = Some(tab_id.clone());
        }
        state.tabs.push(Tab {
            id: tab_id,
            title: old.title.clone(),
            focused_leaf_id: leaf_id.clone(),
            zoomed_leaf_id: None,
            root: Node::Leaf(Leaf {
                id: leaf_id,
                terminal_id: new_id(),
                kind: if old.is_local {
                    LeafKind::Local
                } else {
                    LeafKind::Ssh
                },
                profile_id: (!old.is_local).then_some(old.session_id),
                title: old.title,
                cwd: None,
            }),
        });
    }
    if state.active_tab_id.is_none() {
        state.active_tab_id = state.tabs.first().map(|tab| tab.id.clone());
    }
    (state, dropped)
}

fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[derive(Default)]
struct Sanitizer {
    ids: HashSet<String>,
    terminal_ids: HashSet<String>,
    leaves: usize,
    changed: bool,
}

impl Sanitizer {
    /// Replaces an invalid or already used id.
    fn unique(changed: &mut bool, seen: &mut HashSet<String>, id: &mut String) {
        if !valid_id(id) || seen.contains(id.as_str()) {
            *id = new_id();
            *changed = true;
        }
        seen.insert(id.clone());
    }

    fn title(&mut self, title: &mut String) {
        let clean: String = title
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_TITLE_CHARS)
            .collect();
        if clean != *title {
            *title = clean;
            self.changed = true;
        }
    }

    /// Returns `None` when nothing valid remains; a split with one surviving
    /// child collapses to that child.
    fn node(&mut self, node: Node, depth: usize) -> Option<Node> {
        match node {
            Node::Leaf(mut leaf) => {
                let profile_ok = leaf.profile_id.as_ref().is_some_and(|id| {
                    !id.is_empty()
                        && id.len() <= MAX_PROFILE_ID_BYTES
                        && !id.chars().any(char::is_control)
                });
                if self.leaves >= MAX_LEAVES_PER_TAB || (leaf.kind == LeafKind::Ssh && !profile_ok)
                {
                    self.changed = true;
                    return None;
                }
                self.leaves += 1;
                if leaf.kind == LeafKind::Local && leaf.profile_id.take().is_some() {
                    self.changed = true;
                }
                Self::unique(&mut self.changed, &mut self.ids, &mut leaf.id);
                Self::unique(
                    &mut self.changed,
                    &mut self.terminal_ids,
                    &mut leaf.terminal_id,
                );
                self.title(&mut leaf.title);
                if leaf
                    .cwd
                    .as_ref()
                    .is_some_and(|cwd| cwd.len() > MAX_CWD_BYTES || cwd.contains('\0'))
                {
                    leaf.cwd = None;
                    self.changed = true;
                }
                Some(Node::Leaf(leaf))
            }
            Node::Split(mut split) => {
                if depth >= MAX_DEPTH {
                    self.changed = true;
                    return None;
                }
                let first = self.node(*split.first, depth + 1);
                let second = self.node(*split.second, depth + 1);
                match (first, second) {
                    (Some(first), Some(second)) => {
                        Self::unique(&mut self.changed, &mut self.ids, &mut split.id);
                        let ratio = if split.ratio.is_finite() {
                            split.ratio.clamp(MIN_RATIO, MAX_RATIO)
                        } else {
                            0.5
                        };
                        if ratio != split.ratio {
                            split.ratio = ratio;
                            self.changed = true;
                        }
                        split.first = Box::new(first);
                        split.second = Box::new(second);
                        Some(Node::Split(split))
                    }
                    (only, None) | (None, only) => {
                        self.changed = true;
                        only
                    }
                }
            }
        }
    }
}

fn leaf_ids<'a>(node: &'a Node, out: &mut Vec<&'a str>) {
    match node {
        Node::Leaf(leaf) => out.push(&leaf.id),
        Node::Split(split) => {
            leaf_ids(&split.first, out);
            leaf_ids(&split.second, out);
        }
    }
}

/// Enforces the layout invariants in place. Returns whether anything changed.
pub fn sanitize(state: &mut Workspace) -> bool {
    let mut sanitizer = Sanitizer::default();
    let mut tab_ids = HashSet::new();
    let mut tabs = Vec::new();
    for mut tab in std::mem::take(&mut state.tabs) {
        if tabs.len() >= MAX_TABS {
            sanitizer.changed = true;
            break;
        }
        sanitizer.leaves = 0;
        let Some(root) = sanitizer.node(tab.root, 0) else {
            sanitizer.changed = true;
            continue;
        };
        tab.root = root;
        Sanitizer::unique(&mut sanitizer.changed, &mut tab_ids, &mut tab.id);
        sanitizer.title(&mut tab.title);

        let mut leaves = Vec::new();
        leaf_ids(&tab.root, &mut leaves);
        if !leaves.contains(&tab.focused_leaf_id.as_str()) {
            tab.focused_leaf_id = leaves.first().map(|id| id.to_string()).unwrap_or_default();
            sanitizer.changed = true;
        }
        if tab
            .zoomed_leaf_id
            .as_ref()
            .is_some_and(|id| !leaves.contains(&id.as_str()))
        {
            tab.zoomed_leaf_id = None;
            sanitizer.changed = true;
        }
        tabs.push(tab);
    }
    state.tabs = tabs;

    let active_ok = match &state.active_tab_id {
        Some(active) => state.tabs.iter().any(|tab| &tab.id == active),
        None => state.tabs.is_empty(),
    };
    if !active_ok {
        state.active_tab_id = state.tabs.first().map(|tab| tab.id.clone());
        sanitizer.changed = true;
    }
    sanitizer.changed
}

/// Writes through a synced temporary file and a rename in the same directory,
/// so an interrupted save leaves the previous file intact.
fn write_atomic(path: &Path, content: &[u8]) -> std::io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| std::io::Error::new(ErrorKind::InvalidInput, "no parent directory"))?;
    std::fs::create_dir_all(dir)?;
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".tmp-{}", std::process::id()));
    let temp = dir.join(name);

    let result = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&temp)?;
        file.write_all(content)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, path)?;
        // Makes the rename itself durable; Windows cannot open directories.
        #[cfg(unix)]
        std::fs::File::open(dir)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        // Best effort: the original error is the one worth reporting.
        let _ = std::fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
mod tests;
