//! Reusable command snippets with JSON persistence.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::storage;

/// A saved command snippet that can be executed on remote sessions.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snippet {
    /// Unique snippet identifier.
    pub id: String,
    /// User-visible snippet name.
    pub name: String,
    /// Shell command template.
    pub command: String,
    /// Optional human-readable description.
    pub description: Option<String>,
}

/// Load/save helper for snippet collections.
pub struct SnippetManager;

impl SnippetManager {
    /// Loads snippets from the configured `snippets.json` file.
    ///
    /// Returns an empty list when the file does not exist. A damaged file is
    /// recovered from its backups; see [`storage::notices`].
    pub fn load() -> anyhow::Result<Vec<Snippet>> {
        Ok(Self::load_from(&crate::config::paths::snippets_file()?))
    }

    fn load_from(path: &Path) -> Vec<Snippet> {
        storage::load(path, |bytes| serde_json::from_slice(bytes).ok()).unwrap_or_default()
    }

    /// Persists a snippet collection to the configured `snippets.json` file.
    pub fn save(snippets: &[Snippet]) -> anyhow::Result<()> {
        Self::save_to(&crate::config::paths::snippets_file()?, snippets)
    }

    fn save_to(path: &Path, snippets: &[Snippet]) -> anyhow::Result<()> {
        let content = serde_json::to_vec_pretty(snippets)?;
        storage::save(path, &content, |bytes| {
            serde_json::from_slice::<Vec<Snippet>>(bytes).is_ok()
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_snippet_serialization() {
        let snippet = Snippet {
            id: "test-id".to_string(),
            name: "Check Disk".to_string(),
            command: "df -h".to_string(),
            description: Some("Show disk usage".to_string()),
        };
        let json = serde_json::to_string(&snippet).unwrap();
        let parsed: Snippet = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.id, snippet.id);
        assert_eq!(parsed.name, snippet.name);
        assert_eq!(parsed.command, snippet.command);
        assert_eq!(parsed.description, snippet.description);
    }

    #[test]
    fn test_snippet_optional_description() {
        let snippet = Snippet {
            id: "test-id".to_string(),
            name: "List Files".to_string(),
            command: "ls -la".to_string(),
            description: None,
        };
        let json = serde_json::to_string(&snippet).unwrap();
        let parsed: Snippet = serde_json::from_str(&json).unwrap();
        assert!(parsed.description.is_none());
    }

    #[test]
    fn test_snippets_roundtrip() {
        let snippets = vec![
            Snippet {
                id: "1".to_string(),
                name: "First".to_string(),
                command: "echo first".to_string(),
                description: None,
            },
            Snippet {
                id: "2".to_string(),
                name: "Second".to_string(),
                command: "echo second".to_string(),
                description: Some("desc".to_string()),
            },
        ];
        let json = serde_json::to_string_pretty(&snippets).unwrap();
        let parsed: Vec<Snippet> = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].name, "First");
        assert_eq!(parsed[1].command, "echo second");
    }

    #[test]
    fn damaged_snippets_are_recovered_before_the_next_save() {
        let dir = std::env::temp_dir().join(format!("slopssh-snippets-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("snippets.json");
        let snippet = |id: &str| Snippet {
            id: id.into(),
            name: id.into(),
            command: "true".into(),
            description: None,
        };
        SnippetManager::save_to(&path, &[snippet("a")]).unwrap();
        SnippetManager::save_to(&path, &[snippet("a"), snippet("b")]).unwrap();
        std::fs::write(&path, "[{\"id\"").unwrap();

        let loaded = SnippetManager::load_from(&path);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, "a");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
