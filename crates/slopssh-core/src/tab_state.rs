//! Persistent tab layout state saved between application sessions.
//!
//! [`workspace`] is the current versioned format. The flat [`TabState`] is the
//! 0.5.2 format: it is read once to migrate, and still written by the legacy
//! commands until the frontend stops using them.

use serde::{Deserialize, Serialize};

use crate::config::paths;

pub mod workspace;

/// Describes a single open tab restored on startup.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedTab {
    /// Session ID this tab is connected to.
    pub session_id: String,
    /// Unique channel identifier within the session.
    pub channel_id: String,
    /// Tab title displayed in the UI.
    pub title: String,
    /// Whether this is a local terminal tab.
    pub is_local: bool,
}

/// Snapshot of all open tabs and the active tab ID.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TabState {
    /// Ordered list of saved tabs.
    pub tabs: Vec<SavedTab>,
    /// Channel ID of the currently focused tab, if any.
    pub active_tab_id: Option<String>,
}

impl TabState {
    /// Loads the tab state from disk, returning default state if the file
    /// does not exist.
    pub fn load() -> anyhow::Result<Self> {
        let path = paths::tab_state_file()?;
        if !path.exists() {
            return Ok(Self::default());
        }
        let content = std::fs::read_to_string(&path)?;
        let state: TabState = serde_json::from_str(&content)?;
        Ok(state)
    }

    /// Persists the current tab state to disk.
    pub fn save(&self) -> anyhow::Result<()> {
        let path = paths::tab_state_file()?;
        let content = serde_json::to_string_pretty(self)?;
        std::fs::write(&path, content)?;
        Ok(())
    }

    /// Removes the persisted tab state file from disk.
    pub fn clear() -> anyhow::Result<()> {
        let path = paths::tab_state_file()?;
        if path.exists() {
            std::fs::remove_file(&path)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tab_state_default() {
        let state = TabState::default();
        assert!(state.tabs.is_empty());
        assert!(state.active_tab_id.is_none());
    }

    #[test]
    fn test_tab_state_serialization() {
        let state = TabState {
            tabs: vec![SavedTab {
                session_id: "s1".to_string(),
                channel_id: "c1".to_string(),
                title: "server1".to_string(),
                is_local: false,
            }],
            active_tab_id: Some("c1".to_string()),
        };
        let json = serde_json::to_string(&state).unwrap();
        let parsed: TabState = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.tabs.len(), 1);
        assert_eq!(parsed.tabs[0].session_id, "s1");
        assert_eq!(parsed.active_tab_id, Some("c1".to_string()));
    }

    #[test]
    fn test_saved_tab_serialization() {
        let tab = SavedTab {
            session_id: "s2".to_string(),
            channel_id: "c2".to_string(),
            title: "local".to_string(),
            is_local: true,
        };
        let json = serde_json::to_string(&tab).unwrap();
        let parsed: SavedTab = serde_json::from_str(&json).unwrap();
        assert!(parsed.is_local);
        assert_eq!(parsed.title, "local");
    }
}
