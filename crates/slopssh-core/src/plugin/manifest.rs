//! The `plugin.toml` manifest and the on-disk package checks.
//!
//! Discovery and execution both read this one structure. Everything here runs
//! before any guest code is compiled.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Version of the manifest format and guest ABI understood by this build.
pub const ABI_VERSION: u32 = 1;
/// Manifest file name inside a plugin directory.
pub const MANIFEST_FILE: &str = "plugin.toml";
/// Module file name inside a plugin directory.
pub const MODULE_FILE: &str = "plugin.wasm";

const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
const MAX_MODULE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_PLUGINS: usize = 64;
const MAX_ENTRIES: usize = 16;

/// A host facility a plugin asks for. Unknown names reject the manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Permission {
    /// Post short in-app notifications.
    Notifications,
    /// Receive sanitised connection state changes.
    ConnectionEvents,
}

/// An event a plugin subscribes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EventKind {
    /// A saved profile connected or disconnected.
    Connection,
}

/// A command offered to the user. Listing it runs no guest code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandSpec {
    pub id: String,
    pub title: String,
}

/// A declarative colour theme. Needs no Wasm.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeSpec {
    pub id: String,
    pub name: String,
    pub colors: Palette,
}

/// Theme colours as `#rrggbb`, named like the frontend's custom palette.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all(serialize = "camelCase"))]
pub struct Palette {
    pub bg_primary: String,
    pub bg_secondary: String,
    pub bg_tertiary: String,
    pub text_primary: String,
    pub text_secondary: String,
    pub accent: String,
    pub border: String,
}

impl Palette {
    fn colors(&self) -> [&str; 7] {
        [
            &self.bg_primary,
            &self.bg_secondary,
            &self.bg_tertiary,
            &self.text_primary,
            &self.text_secondary,
            &self.accent,
            &self.border,
        ]
    }
}

/// The contents of `plugin.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub abi_version: u32,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub permissions: Vec<Permission>,
    #[serde(default)]
    pub events: Vec<EventKind>,
    #[serde(default)]
    pub commands: Vec<CommandSpec>,
    #[serde(default)]
    pub themes: Vec<ThemeSpec>,
}

/// A directory that could not be accepted, with the reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub location: String,
    pub message: String,
}

/// A validated plugin, holding the exact bytes that were hashed.
#[derive(Debug, Clone)]
pub(crate) struct Package {
    pub manifest: Manifest,
    pub dir: PathBuf,
    pub module: Option<Arc<[u8]>>,
    /// SHA-256 over the manifest and module bytes. Consent is bound to it.
    pub hash: String,
}

/// Lower-case letters, digits and hyphens. Safe as a file name on every OS.
fn valid_id(id: &str) -> bool {
    (2..=64).contains(&id.len())
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn valid_text(text: &str, max: usize) -> bool {
    !text.trim().is_empty() && text.chars().count() <= max && !text.chars().any(char::is_control)
}

fn valid_color(color: &str) -> bool {
    color
        .strip_prefix('#')
        .is_some_and(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn unique<'a>(ids: impl Iterator<Item = &'a str>) -> bool {
    let mut seen = std::collections::HashSet::new();
    ids.into_iter().all(|id| seen.insert(id))
}

pub(crate) fn parse_manifest(text: &str) -> Result<Manifest, String> {
    // Read the ABI first so that a newer manifest is reported as incompatible
    // and not as a list of unknown fields.
    let table: toml::Table = toml::from_str(text).map_err(|e| e.message().to_string())?;
    match table.get("abi_version").and_then(toml::Value::as_integer) {
        Some(found) if found == i64::from(ABI_VERSION) => {}
        Some(found) => {
            return Err(format!(
                "incompatible ABI version {found}; this build supports {ABI_VERSION}"
            ));
        }
        None => return Err("abi_version is missing".into()),
    }
    let manifest: Manifest = toml::from_str(text).map_err(|e| e.message().to_string())?;

    if !valid_id(&manifest.id) {
        return Err(
            "invalid id: use 2 to 64 lower-case letters, digits and hyphens, starting with a letter"
                .into(),
        );
    }
    if !valid_text(&manifest.name, 64) {
        return Err("invalid name".into());
    }
    if manifest.version.len() > 64 || semver::Version::parse(&manifest.version).is_err() {
        return Err("version must be a semantic version such as 1.0.0".into());
    }
    if manifest.description.chars().count() > 512 {
        return Err("description is longer than 512 characters".into());
    }
    if manifest.commands.len() > MAX_ENTRIES || manifest.themes.len() > MAX_ENTRIES {
        return Err(format!("more than {MAX_ENTRIES} commands or themes"));
    }
    if !unique(manifest.commands.iter().map(|c| c.id.as_str()))
        || !manifest
            .commands
            .iter()
            .all(|c| valid_id(&c.id) && valid_text(&c.title, 64))
    {
        return Err("commands need unique valid ids and a title".into());
    }
    if !unique(manifest.themes.iter().map(|t| t.id.as_str()))
        || !manifest.themes.iter().all(|t| {
            valid_id(&t.id)
                && valid_text(&t.name, 64)
                && t.colors.colors().into_iter().all(valid_color)
        })
    {
        return Err("themes need unique valid ids, a name and #rrggbb colours".into());
    }
    if manifest.events.contains(&EventKind::Connection)
        && !manifest.permissions.contains(&Permission::ConnectionEvents)
    {
        return Err("the connection event requires the connection-events permission".into());
    }
    Ok(manifest)
}

/// Reads a regular file of at most `max` bytes. Links are refused so a package
/// cannot point outside its own directory.
fn read_bounded(path: &Path, max: u64) -> Result<Option<Vec<u8>>, String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{name}: {error}")),
    };
    if !metadata.is_file() {
        return Err(format!("{name} must be a regular file, not a link"));
    }
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(max + 1).read_to_end(&mut bytes))
        .map_err(|error| format!("{name}: {error}"))?;
    if bytes.len() as u64 > max {
        return Err(format!("{name} is larger than {max} bytes"));
    }
    Ok(Some(bytes))
}

pub(crate) fn read_package(dir: &Path) -> Result<Package, String> {
    let text = read_bounded(&dir.join(MANIFEST_FILE), MAX_MANIFEST_BYTES)?
        .ok_or_else(|| format!("{MANIFEST_FILE} is missing"))?;
    let manifest = parse_manifest(
        std::str::from_utf8(&text).map_err(|_| format!("{MANIFEST_FILE} is not UTF-8"))?,
    )?;
    let module = read_bounded(&dir.join(MODULE_FILE), MAX_MODULE_BYTES)?;
    if module.is_none() && (!manifest.commands.is_empty() || !manifest.events.is_empty()) {
        return Err(format!("commands and events require {MODULE_FILE}"));
    }

    let mut hasher = Sha256::new();
    for part in [Some(text.as_slice()), module.as_deref()] {
        let part = part.unwrap_or_default();
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part);
    }
    let hash = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();

    Ok(Package {
        manifest,
        dir: dir.to_path_buf(),
        module: module.map(Arc::from),
        hash,
    })
}

/// Reads every plugin directory below `root`. Plugins that share an id are all
/// rejected, so directory order never decides which code runs.
pub(crate) fn discover(root: &Path) -> (Vec<Package>, Vec<Problem>) {
    let mut packages = Vec::new();
    let mut problems = Vec::new();
    let problem = |location: &str, message: String| Problem {
        location: location.to_string(),
        message,
    };

    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return (packages, problems),
        Err(error) => {
            problems.push(problem(".", error.to_string()));
            return (packages, problems);
        }
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    paths.sort();

    for path in paths {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name.starts_with('.') {
            continue;
        }
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.file_type().is_symlink() {
            problems.push(problem(&name, "links are not followed".into()));
        } else if metadata.is_file() {
            if path.extension().is_some_and(|ext| ext == "wasm") {
                problems.push(problem(
                    &name,
                    format!("a loose module is ignored; use a directory with {MANIFEST_FILE}"),
                ));
            }
        } else if packages.len() >= MAX_PLUGINS {
            problems.push(problem(&name, format!("more than {MAX_PLUGINS} plugins")));
        } else {
            match read_package(&path) {
                Ok(package) => packages.push(package),
                Err(message) => problems.push(problem(&name, message)),
            }
        }
    }

    let mut counts: HashMap<String, usize> = HashMap::new();
    for package in &packages {
        *counts.entry(package.manifest.id.clone()).or_default() += 1;
    }
    packages.retain(|package| {
        let duplicate = counts[&package.manifest.id] > 1;
        if duplicate {
            let location = package
                .dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            problems.push(problem(
                &location,
                format!("duplicate plugin id '{}'", package.manifest.id),
            ));
        }
        !duplicate
    });
    (packages, problems)
}
