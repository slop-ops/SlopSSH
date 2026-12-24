//! Importing sessions: a preview is built first, and only the entries the user
//! picked from it are saved. Nothing here runs a command or opens a connection.
//!
//! This module reads OpenSSH client configuration; [`super::portable`] reads
//! SlopSSH's own export files into the same preview.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::folder::SessionFolder;
use super::info::SessionInfo;
use crate::session::AuthType;
use crate::snippets::Snippet;
use crate::ssh::jump_host::JumpHost;

/// Folder that receives the hosts of an SSH config.
pub const SSH_CONFIG_FOLDER: &str = "SSH Config";
const INCLUDE_DEPTH: usize = 5;
const FILE_LIMIT: usize = 100;
const BYTE_LIMIT: u64 = 1024 * 1024;
const JUMP_LIMIT: usize = 8;

/// What an import would add. Built without changing anything.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ImportPreview {
    /// Identifies the input, so that a file changed after the preview is not imported.
    pub digest: String,
    /// Folder paths to create, including empty ones.
    pub folders: Vec<Vec<String>>,
    pub entries: Vec<ImportEntry>,
    pub snippets: Vec<Snippet>,
    /// Problems that concern the whole input.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportEntry {
    /// Identifies the entry within its preview.
    pub key: String,
    pub folder: Vec<String>,
    pub session: SessionInfo,
    /// The jump chain, for display.
    pub jumps: Vec<String>,
    /// Settings that are not imported and never run.
    pub unsupported: Vec<String>,
    pub warnings: Vec<String>,
    /// A session with this name already exists or appears earlier in the input.
    pub duplicate: bool,
    /// The session would not behave as configured, so it starts unselected.
    pub incomplete: bool,
}

/// One entry the user wants, possibly under another name.
#[derive(Debug, Clone, Deserialize)]
pub struct ImportChoice {
    pub key: String,
    pub name: String,
}

impl ImportPreview {
    /// Marks the entries whose name is taken.
    pub(crate) fn mark_duplicates(&mut self, existing: &SessionFolder) {
        let mut names = HashSet::new();
        collect_names(existing, &mut names);
        for entry in &mut self.entries {
            entry.duplicate = !names.insert(entry.session.name.clone());
        }
    }

    /// Adds the chosen entries and every folder to `root`. Nothing is changed when
    /// a choice is invalid. Returns the number of sessions added.
    pub fn apply(
        &self,
        root: &mut SessionFolder,
        choices: &[ImportChoice],
    ) -> Result<usize, String> {
        let mut names = HashSet::new();
        collect_names(root, &mut names);
        let mut chosen = Vec::with_capacity(choices.len());
        let mut keys = HashSet::new();
        for choice in choices {
            let entry = self
                .entries
                .iter()
                .find(|entry| entry.key == choice.key)
                .ok_or_else(|| format!("'{}' is not part of this import", choice.key))?;
            if !keys.insert(&choice.key) {
                return Err(format!("'{}' was chosen twice", choice.key));
            }
            let mut session = entry.session.clone();
            session.name = choice.name.trim().to_owned();
            if session.name.is_empty() {
                return Err("A session name cannot be empty".into());
            }
            if !names.insert(session.name.clone()) {
                return Err(format!(
                    "A session named '{}' already exists. Rename or skip it",
                    session.name
                ));
            }
            session.validate()?;
            session.id = uuid::Uuid::new_v4().to_string();
            chosen.push((&entry.folder, session));
        }

        for path in &self.folders {
            folder_at(root, path);
        }
        let added = chosen.len();
        for (path, mut session) in chosen {
            let folder = folder_at(root, path);
            session.folder_id = (!path.is_empty()).then(|| folder.id.clone());
            folder.items.push(session);
        }
        Ok(added)
    }
}

/// Finds a folder by its names from `root`, creating what is missing.
fn folder_at<'a>(mut folder: &'a mut SessionFolder, path: &[String]) -> &'a mut SessionFolder {
    for name in path {
        let index = match folder.folders.iter().position(|f| &f.name == name) {
            Some(index) => index,
            None => {
                folder.folders.push(SessionFolder::new(name));
                folder.folders.len() - 1
            }
        };
        folder = &mut folder.folders[index];
    }
    folder
}

fn collect_names(folder: &SessionFolder, names: &mut HashSet<String>) {
    names.extend(folder.items.iter().map(|item| item.name.clone()));
    for sub in &folder.folders {
        collect_names(sub, names);
    }
}

/// A condition a directive is subject to.
#[derive(Debug, Clone)]
enum Condition {
    Host(Vec<String>),
    /// Never evaluated.
    Match,
}

impl Condition {
    fn matches(&self, alias: &str) -> bool {
        let Self::Host(patterns) = self else {
            return false;
        };
        let mut matched = false;
        for pattern in patterns {
            match pattern.strip_prefix('!') {
                Some(negated) if glob(negated, alias) => return false,
                Some(_) => {}
                None => matched |= glob(pattern, alias),
            }
        }
        matched
    }
}

#[derive(Debug)]
struct Directive {
    conditions: Vec<Condition>,
    key: String,
    /// The keyword as written, for display.
    name: String,
    values: Vec<String>,
}

#[derive(Default)]
struct Loader {
    directives: Vec<Directive>,
    aliases: Vec<String>,
    patterns: Vec<String>,
    matches: Vec<String>,
    warnings: Vec<String>,
    hash: Sha256,
    files: usize,
    bytes: u64,
}

impl Loader {
    fn read(&mut self, path: &Path) -> Result<String, String> {
        let shown = path.display();
        let metadata =
            std::fs::metadata(path).map_err(|error| format!("Cannot read {shown}: {error}"))?;
        if !metadata.is_file() {
            return Err(format!("{shown} is not a file"));
        }
        self.files += 1;
        self.bytes += metadata.len();
        if self.files > FILE_LIMIT || self.bytes > BYTE_LIMIT {
            return Err(format!(
                "Stopped at {shown}: the configuration is too large"
            ));
        }
        let content = std::fs::read_to_string(path)
            .map_err(|error| format!("Cannot read {shown}: {error}"))?;
        self.hash.update(content.as_bytes());
        Ok(content)
    }

    fn parse(&mut self, content: &str, file: &str, base: &Path, outer: &[Condition], depth: usize) {
        let mut conditions = outer.to_vec();
        for (index, line) in content.lines().enumerate() {
            let at = format!("{file} line {}", index + 1);
            let Some((name, values)) = split_line(line) else {
                continue;
            };
            let key = name.to_ascii_lowercase();
            match key.as_str() {
                "host" => {
                    for pattern in &values {
                        if pattern.contains(['*', '?']) || pattern.starts_with('!') {
                            if !self.patterns.contains(pattern) {
                                self.patterns.push(pattern.clone());
                            }
                        } else if !self.aliases.contains(pattern) {
                            self.aliases.push(pattern.clone());
                        }
                    }
                    conditions = outer.to_vec();
                    conditions.push(Condition::Host(values));
                }
                "match" => {
                    self.matches
                        .push(format!("Match {} ({at})", values.join(" ")));
                    conditions = outer.to_vec();
                    conditions.push(Condition::Match);
                }
                "include" => {
                    for value in &values {
                        self.include(value, &at, base, &conditions, depth);
                    }
                }
                _ => self.directives.push(Directive {
                    conditions: conditions.clone(),
                    key,
                    name: name.to_owned(),
                    values,
                }),
            }
        }
    }

    fn include(
        &mut self,
        value: &str,
        at: &str,
        base: &Path,
        conditions: &[Condition],
        depth: usize,
    ) {
        if depth >= INCLUDE_DEPTH {
            self.warnings.push(format!(
                "Include {value} ({at}) is nested too deeply and was skipped"
            ));
            return;
        }
        if value.contains(['%', '$']) {
            self.warnings.push(format!(
                "Include {value} ({at}) uses tokens or variables and was skipped"
            ));
            return;
        }
        let mut path = crate::ssh::auth::expand_home(Path::new(value));
        if path.is_relative() {
            path = base.join(path);
        }
        for file in expand_wildcards(&path) {
            match self.read(&file) {
                Ok(content) => self.parse(
                    &content,
                    &file.display().to_string(),
                    base,
                    conditions,
                    depth + 1,
                ),
                Err(warning) => self.warnings.push(warning),
            }
        }
    }

    /// The directives that apply to a host, in order.
    fn applying<'a>(&'a self, alias: &'a str) -> impl Iterator<Item = &'a Directive> {
        self.directives.iter().filter(move |directive| {
            directive
                .conditions
                .iter()
                .all(|condition| condition.matches(alias))
        })
    }

    /// OpenSSH uses the first value it finds for a keyword.
    fn first<'a>(&'a self, alias: &'a str, key: &str) -> Option<&'a str> {
        self.applying(alias)
            .find(|directive| directive.key == key)
            .and_then(|directive| directive.values.first())
            .map(String::as_str)
    }
}

/// Splits a line into its keyword and arguments, honouring quotes and comments.
fn split_line(line: &str) -> Option<(&str, Vec<String>)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let end = line.find(|c: char| c.is_whitespace() || c == '=')?;
    let (name, rest) = line.split_at(end);
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('=').unwrap_or(rest).trim_start();

    let mut values = Vec::new();
    let mut value = String::new();
    let mut quoted = false;
    let mut started = false;
    for character in rest.chars() {
        match character {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            '#' if !quoted && !started => break,
            c if c.is_whitespace() && !quoted => {
                if started {
                    values.push(std::mem::take(&mut value));
                    started = false;
                }
            }
            c => {
                value.push(c);
                started = true;
            }
        }
    }
    if started {
        values.push(value);
    }
    (!values.is_empty()).then_some((name, values))
}

/// Shell-style matching with `*` and `?`, as OpenSSH patterns use.
fn glob(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0, 0);
    let mut star = None;
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some((p, t));
            p += 1;
        } else if let Some((star_p, star_t)) = star {
            p = star_p + 1;
            t = star_t + 1;
            star = Some((star_p, star_t + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

/// Expands wildcards in the file name of an include. A missing file is ignored,
/// as OpenSSH does.
fn expand_wildcards(path: &Path) -> Vec<PathBuf> {
    let name = path.file_name().and_then(|name| name.to_str());
    let Some(pattern) = name.filter(|name| name.contains(['*', '?'])) else {
        return path
            .exists()
            .then(|| path.to_path_buf())
            .into_iter()
            .collect();
    };
    let Some(entries) = path
        .parent()
        .and_then(|parent| std::fs::read_dir(parent).ok())
    else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| {
            entry.file_name().to_str().is_some_and(|name| {
                (!name.starts_with('.') || pattern.starts_with('.')) && glob(pattern, name)
            })
        })
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .take(FILE_LIMIT + 1)
        .collect();
    files.sort();
    files
}

/// Expands `~` and the tokens OpenSSH allows in `IdentityFile`.
fn expand_identity(
    value: &str,
    alias: &str,
    host: &str,
    port: u16,
    user: &str,
) -> Result<PathBuf, String> {
    let home = dirs::home_dir().ok_or("Cannot find the home directory")?;
    let mut expanded = String::new();
    let mut characters = value.chars();
    while let Some(character) = characters.next() {
        if character != '%' {
            expanded.push(character);
            continue;
        }
        match characters.next() {
            Some('%') => expanded.push('%'),
            Some('d') => expanded.push_str(&home.to_string_lossy()),
            Some('h') => expanded.push_str(host),
            Some('n') => expanded.push_str(alias),
            Some('p') => expanded.push_str(&port.to_string()),
            Some('r') => expanded.push_str(user),
            Some('u') => expanded.push_str(&local_user()),
            other => {
                return Err(format!(
                    "IdentityFile {value} uses the unsupported token %{}",
                    other.unwrap_or(' ')
                ));
            }
        }
    }
    if expanded.contains("${") {
        return Err(format!("IdentityFile {value} uses an environment variable"));
    }
    let path = crate::ssh::auth::expand_home(Path::new(&expanded));
    Ok(if path.is_relative() {
        home.join(".ssh").join(path)
    } else {
        path
    })
}

fn local_user() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_default()
}

/// The connection settings of one alias.
struct Resolved {
    host: String,
    port: u16,
    user: String,
    identity: Option<PathBuf>,
    warnings: Vec<String>,
}

fn resolve(config: &Loader, alias: &str) -> Resolved {
    let mut warnings = Vec::new();
    let host = config
        .first(alias, "hostname")
        .map_or_else(|| alias.to_owned(), |name| name.replace("%h", alias));
    let port = match config.first(alias, "port") {
        Some(value) => value.parse().unwrap_or_else(|_| {
            warnings.push(format!("Port {value} is not a number; using 22"));
            22
        }),
        None => 22,
    };
    let user = match config.first(alias, "user") {
        Some(user) => user.to_owned(),
        None => {
            let user = local_user();
            warnings.push(format!("No User is set; using your local name '{user}'"));
            user
        }
    };
    let identity = match config.first(alias, "identityfile") {
        Some("none") | None => None,
        Some(value) => match expand_identity(value, alias, &host, port, &user) {
            Ok(path) => {
                if !path.is_file() {
                    warnings.push(format!("The key file {} was not found", path.display()));
                }
                Some(path)
            }
            Err(warning) => {
                warnings.push(warning);
                None
            }
        },
    };
    Resolved {
        host,
        port,
        user,
        identity,
        warnings,
    }
}

/// Splits `[user@]host[:port]`, optionally written as an `ssh://` URI.
fn parse_destination(value: &str) -> Option<(Option<&str>, &str, Option<u16>)> {
    let value = value.strip_prefix("ssh://").unwrap_or(value);
    let value = value.strip_suffix('/').unwrap_or(value);
    let (user, rest) = match value.rsplit_once('@') {
        Some((user, rest)) => (Some(user), rest),
        None => (None, value),
    };
    let (host, port) = if let Some(rest) = rest.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        match after.strip_prefix(':') {
            Some(port) => (host, Some(port)),
            None if after.is_empty() => (host, None),
            None => return None,
        }
    } else {
        match rest.split_once(':') {
            // More than one colon is a bare IPv6 address.
            Some((host, port)) if !port.contains(':') => (host, Some(port)),
            _ => (rest, None),
        }
    };
    let port = match port {
        Some(port) => Some(port.parse().ok().filter(|port| *port != 0)?),
        None => None,
    };
    (!host.is_empty()).then_some((user, host, port))
}

/// Maps a `ProxyJump` value to a chain of jump hosts. Like OpenSSH, only the
/// first hop's own `ProxyJump` is followed.
fn jump_chain(
    config: &Loader,
    value: &str,
    seen: &mut Vec<String>,
    warnings: &mut Vec<String>,
) -> Result<Vec<JumpHost>, String> {
    let mut chain = Vec::new();
    for (index, destination) in value.split(',').enumerate() {
        let (user, alias, port) = parse_destination(destination.trim())
            .ok_or_else(|| format!("ProxyJump {destination} cannot be read"))?;
        if index == 0
            && let Some(nested) = config.first(alias, "proxyjump")
            && nested != "none"
        {
            if seen.iter().any(|name| name == alias) || seen.len() >= JUMP_LIMIT {
                return Err(format!("ProxyJump {value} loops or is too long"));
            }
            seen.push(alias.to_owned());
            chain.extend(jump_chain(config, nested, seen, warnings)?);
        }
        let resolved = resolve(config, alias);
        let user = user.map_or(resolved.user, str::to_owned);
        warnings.extend(
            resolved
                .warnings
                .into_iter()
                .filter(|warning| !warning.starts_with("No User"))
                .map(|warning| format!("Jump host {alias}: {warning}")),
        );
        chain.push(JumpHost {
            host: resolved.host,
            port: port.unwrap_or(resolved.port),
            username: user,
            auth_type: if resolved.identity.is_some() {
                AuthType::PublicKey
            } else {
                AuthType::Password
            },
            password_key: None,
            private_key_path: resolved.identity,
        });
    }
    if chain.len() > JUMP_LIMIT {
        return Err(format!("ProxyJump {value} is too long"));
    }
    Ok(chain)
}

fn entry(config: &Loader, alias: &str) -> ImportEntry {
    let resolved = resolve(config, alias);
    let mut warnings = resolved.warnings;
    let mut unsupported = config.matches.clone();
    let mut incomplete = false;
    let mut jumps = Vec::new();
    // Whichever of ProxyJump and ProxyCommand comes first wins.
    let mut proxied = false;
    for directive in config.applying(alias) {
        let value = directive.values.join(" ");
        match directive.key.as_str() {
            "hostname" | "port" | "user" | "identityfile" => {}
            "proxyjump" if !proxied => {
                proxied = true;
                if value != "none" {
                    let mut seen = vec![alias.to_owned()];
                    match jump_chain(config, &value, &mut seen, &mut warnings) {
                        Ok(chain) => jumps = chain,
                        Err(warning) => {
                            warnings.push(warning);
                            incomplete = true;
                        }
                    }
                }
            }
            "proxycommand" if !proxied => {
                proxied = true;
                if value != "none" {
                    unsupported.push(format!("{} {value}", directive.name));
                    warnings.push(
                        "ProxyCommand is never run; this session would connect directly".into(),
                    );
                    incomplete = true;
                }
            }
            "proxyjump" | "proxycommand" => {}
            _ => {
                let line = format!("{} {value}", directive.name);
                if !unsupported.contains(&line) {
                    unsupported.push(line);
                }
            }
        }
    }
    let auth_type = if resolved.identity.is_some() {
        AuthType::PublicKey
    } else {
        warnings.push(
            "No IdentityFile: a password will be asked for (ssh-agent and default keys are not used)"
                .into(),
        );
        AuthType::Password
    };
    let session = SessionInfo {
        name: alias.to_owned(),
        host: resolved.host,
        port: resolved.port,
        username: resolved.user,
        auth_type,
        private_key_path: resolved.identity,
        jump_hosts: jumps
            .iter()
            .filter_map(|jump| serde_json::to_string(jump).ok())
            .collect(),
        ..Default::default()
    };
    if let Err(problem) = session.validate() {
        warnings.push(problem);
        incomplete = true;
    }
    ImportEntry {
        key: alias.to_owned(),
        folder: vec![SSH_CONFIG_FOLDER.to_owned()],
        session,
        jumps: jumps
            .iter()
            .map(|jump| format!("{}@{}:{}", jump.username, jump.host, jump.port))
            .collect(),
        unsupported,
        warnings,
        duplicate: false,
        incomplete,
    }
}

/// Parser that turns OpenSSH configuration into an [`ImportPreview`].
pub struct SshConfigImporter;

impl SshConfigImporter {
    /// `~/.ssh/config`.
    pub fn default_path() -> Result<PathBuf, String> {
        let home = dirs::home_dir().ok_or("Cannot find the home directory")?;
        Ok(home.join(".ssh").join("config"))
    }

    /// Reads a configuration file and what it includes. Relative includes are
    /// resolved against the file's directory, which is `~/.ssh` for the default.
    pub fn preview(path: &Path, existing: &SessionFolder) -> Result<ImportPreview, String> {
        let mut config = Loader::default();
        let content = config.read(path)?;
        let base = path.parent().unwrap_or(Path::new("."));
        config.parse(&content, &path.display().to_string(), base, &[], 0);

        let mut preview = ImportPreview {
            entries: config
                .aliases
                .iter()
                .map(|alias| entry(&config, alias))
                .collect(),
            warnings: std::mem::take(&mut config.warnings),
            ..Default::default()
        };
        if !config.patterns.is_empty() {
            preview.warnings.push(format!(
                "Patterns supply defaults and are not sessions of their own: {}",
                config.patterns.join(", ")
            ));
        }
        preview.digest = format!("{:x?}", config.hash.finalize().as_slice());
        preview.mark_duplicates(existing);
        Ok(preview)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Directory(PathBuf);

    impl Directory {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("slopssh-import-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn write(&self, name: &str, content: &str) -> PathBuf {
            let path = self.0.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, content).unwrap();
            path
        }
    }

    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn preview(config: &str) -> ImportPreview {
        let directory = Directory::new();
        let path = directory.write("config", config);
        SshConfigImporter::preview(&path, &SessionFolder::new("Root")).unwrap()
    }

    fn find<'a>(preview: &'a ImportPreview, name: &str) -> &'a ImportEntry {
        preview.entries.iter().find(|e| e.key == name).unwrap()
    }

    fn jumps(entry: &ImportEntry) -> Vec<JumpHost> {
        entry
            .session
            .jump_hosts
            .iter()
            .map(|jump| serde_json::from_str(jump).unwrap())
            .collect()
    }

    #[test]
    fn test_parse_basic_config() {
        let preview = preview(
            "Host myserver\n    HostName 192.168.1.100\n    Port 2222\n    User admin\n    \
             IdentityFile ~/.ssh/id_ed25519\n\nHost github\n    HostName=github.com\n    User git\n    \
             IdentityFile \"~/.ssh/github key\"\n",
        );
        assert_eq!(preview.entries.len(), 2);
        let server = &preview.entries[0].session;
        assert_eq!(server.name, "myserver");
        assert_eq!(server.host, "192.168.1.100");
        assert_eq!(server.port, 2222);
        assert_eq!(server.username, "admin");
        assert_eq!(server.auth_type, AuthType::PublicKey);
        let home = dirs::home_dir().unwrap();
        assert_eq!(
            server.private_key_path.as_deref(),
            Some(home.join(".ssh/id_ed25519").as_path())
        );
        let github = &preview.entries[1].session;
        assert_eq!((github.host.as_str(), github.port), ("github.com", 22));
        assert_eq!(
            github.private_key_path.as_deref(),
            Some(home.join(".ssh/github key").as_path())
        );
    }

    #[test]
    fn test_parse_wildcard_host_excluded() {
        let preview = preview(
            "Host real-server other.internal !skip\n    HostName 10.0.0.1\n\n\
             Host *.internal\n    Port 2200\n\nHost *\n    User fallback\n    ServerAliveInterval 60\n",
        );
        let names: Vec<_> = preview.entries.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(names, ["real-server", "other.internal"]);
        // Patterns supply defaults; the first value wins.
        let other = &find(&preview, "other.internal").session;
        assert_eq!((other.port, other.username.as_str()), (2200, "fallback"));
        assert_eq!(find(&preview, "real-server").session.port, 22);
        assert!(preview.warnings[0].contains("*.internal"));
        assert!(
            find(&preview, "real-server")
                .unsupported
                .contains(&"ServerAliveInterval 60".to_string())
        );
    }

    #[test]
    fn test_import_to_folder() {
        let preview = preview(
            "Host server1\n HostName 10.0.0.1\n User root\n\nHost server2\n HostName 10.0.0.2\n \
             Port 2222\n User u\n IdentityFile /keys/%r@%h-%p\n",
        );
        let mut root = SessionFolder::new("Root");
        let choices: Vec<_> = preview
            .entries
            .iter()
            .map(|e| ImportChoice {
                key: e.key.clone(),
                name: e.session.name.clone(),
            })
            .collect();
        assert_eq!(preview.apply(&mut root, &choices).unwrap(), 2);
        let folder = &root.folders[0];
        assert_eq!(folder.name, SSH_CONFIG_FOLDER);
        assert_eq!(folder.items[0].host, "10.0.0.1");
        assert_eq!(folder.items[1].port, 2222);
        assert_eq!(folder.items[1].auth_type, AuthType::PublicKey);
        // Windows puts a drive in front of it.
        let key = folder.items[1].private_key_path.as_deref().unwrap();
        assert!(key.ends_with("keys/u@10.0.0.2-2222"), "{}", key.display());
        assert_eq!(
            folder.items[0].folder_id.as_deref(),
            Some(folder.id.as_str())
        );
    }

    #[test]
    fn includes_are_relative_bounded_and_conditional() {
        let directory = Directory::new();
        directory.write("parts/a.conf", "Host from-a\n HostName a\n");
        directory.write("parts/b.conf", "Host from-b\n HostName b\n");
        directory.write("defaults", "Port 2201\n");
        directory.write("loop", "Include loop\nHost looped\n");
        let path = directory.write(
            "config",
            "Include parts/*.conf missing\nHost cond\n Include defaults\n User u\n\
             Host other\n User u\nInclude loop\n",
        );
        let preview = SshConfigImporter::preview(&path, &SessionFolder::new("Root")).unwrap();
        let names: Vec<_> = preview.entries.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(names, ["from-a", "from-b", "cond", "other", "looped"]);
        assert_eq!(find(&preview, "cond").session.port, 2201);
        assert_eq!(find(&preview, "other").session.port, 22);
        assert!(
            preview
                .warnings
                .iter()
                .any(|w| w.contains("nested too deeply"))
        );
    }

    #[test]
    fn proxy_jump_maps_to_jump_hosts_through_aliases() {
        let preview = preview(
            "Host target\n User t\n ProxyJump second,admin@third:2203\n\
             Host second\n HostName 10.0.0.2\n User s\n ProxyJump first\n IdentityFile /k\n\
             Host first\n HostName 10.0.0.1\n Port 2201\n User f\n\
             Host loop\n User u\n ProxyJump loop\n\
             Host direct\n User u\n ProxyJump none\n",
        );
        let chain = jumps(find(&preview, "target"));
        let seen: Vec<_> = chain
            .iter()
            .map(|j| (j.username.as_str(), j.host.as_str(), j.port))
            .collect();
        assert_eq!(
            seen,
            [
                ("f", "10.0.0.1", 2201),
                ("s", "10.0.0.2", 22),
                ("admin", "third", 2203)
            ]
        );
        assert_eq!(chain[1].auth_type, AuthType::PublicKey);
        assert_eq!(find(&preview, "target").jumps[0], "f@10.0.0.1:2201");
        let looped = find(&preview, "loop");
        assert!(looped.incomplete && looped.session.jump_hosts.is_empty());
        assert!(find(&preview, "direct").session.jump_hosts.is_empty());
    }

    #[test]
    fn commands_and_match_blocks_are_listed_and_never_imported() {
        let directory = Directory::new();
        let marker = directory.0.join("ran");
        let path = directory.write(
            "config",
            &format!(
                "Host a\n User u\n ProxyCommand touch {0}\n ProxyJump elsewhere\n \
                 LocalCommand touch {0}\n RemoteCommand reboot\n ForwardX11 yes\n\
                 Match exec \"touch {0}\"\n User hijack\n",
                marker.display()
            ),
        );
        let preview = SshConfigImporter::preview(&path, &SessionFolder::new("Root")).unwrap();
        let entry = find(&preview, "a");
        assert!(entry.incomplete && entry.session.jump_hosts.is_empty());
        assert_eq!(entry.session.username, "u");
        assert_eq!(entry.session.remote_command, None);
        assert!(!entry.session.x11_forwarding);
        for listed in [
            "ProxyCommand",
            "LocalCommand",
            "RemoteCommand reboot",
            "Match exec",
            "ForwardX11",
        ] {
            assert!(
                entry
                    .unsupported
                    .iter()
                    .any(|line| line.starts_with(listed)),
                "{listed} is missing from {:?}",
                entry.unsupported
            );
        }
        assert!(!marker.exists());
    }

    #[test]
    fn duplicate_names_are_skipped_or_renamed_and_nothing_changes_on_error() {
        let directory = Directory::new();
        let path = directory.write("config", "Host web db\n User u\n");
        let mut root = SessionFolder::new("Root");
        root.items.push(SessionInfo {
            name: "web".into(),
            ..Default::default()
        });
        let preview = SshConfigImporter::preview(&path, &root).unwrap();
        assert!(find(&preview, "web").duplicate);
        assert!(!find(&preview, "db").duplicate);

        let choice = |key: &str, name: &str| ImportChoice {
            key: key.into(),
            name: name.into(),
        };
        for bad in [
            vec![choice("db", "db"), choice("web", "web")],
            vec![choice("db", "same"), choice("web", "same")],
            vec![choice("db", "  ")],
            vec![choice("nope", "x")],
        ] {
            assert!(preview.apply(&mut root, &bad).is_err(), "{bad:?}");
            assert!(root.folders.is_empty());
        }
        assert_eq!(
            preview
                .apply(&mut root, &[choice("web", "web (2)")])
                .unwrap(),
            1
        );
        assert_eq!(root.folders[0].items[0].name, "web (2)");
        assert_eq!(root.items.len(), 1);
    }

    #[test]
    fn a_missing_file_is_an_error_and_an_edit_changes_the_digest() {
        let directory = Directory::new();
        let empty = SessionFolder::new("Root");
        assert!(SshConfigImporter::preview(&directory.0.join("no"), &empty).is_err());
        let path = directory.write("config", "Host a\n");
        let first = SshConfigImporter::preview(&path, &empty).unwrap().digest;
        directory.write("config", "Host a\n Port 2\n");
        assert_ne!(
            first,
            SshConfigImporter::preview(&path, &empty).unwrap().digest
        );
    }
}
