//! Plugin lifecycle. One dedicated thread owns all plugin state and runs every
//! guest, so guests never block the UI or async threads and need no locks.

use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::sync::oneshot;
use wasmtime::Module;

use super::grants::{Grant, GrantStore};
use super::manifest::{
    CommandSpec, EventKind, Manifest, Package, Permission, Problem, ThemeSpec, discover,
    read_package,
};
use super::sandbox::{Limits, Sandbox};

const QUEUE: usize = 64;
const GENERIC_PROFILE: &str = "SSH session";

/// Where plugins live and how they are constrained.
pub struct ServiceConfig {
    pub plugins_dir: PathBuf,
    pub grants_file: PathBuf,
    /// Lists and revokes, but runs no guest.
    pub safe_mode: bool,
    pub limits: Limits,
}

/// A notification posted by a guest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notification {
    pub plugin_id: String,
    pub plugin_name: String,
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginStatus {
    NeedsConsent,
    Enabled,
    Disabled,
    /// Disabled by a trap.
    Faulted,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginSummary {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub permissions: Vec<Permission>,
    pub commands: Vec<CommandSpec>,
    pub themes: Vec<ThemeSpec>,
    /// Hash the user consents to.
    pub content_hash: String,
    pub status: PluginStatus,
    pub fault: Option<String>,
    /// Consent exists for an older version or different content.
    pub changed: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    pub safe_mode: bool,
    pub directory: String,
    pub plugins: Vec<PluginSummary>,
    pub problems: Vec<Problem>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandInfo {
    pub plugin_id: String,
    pub plugin_name: String,
    pub command_id: String,
    pub title: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    Connected,
    Disconnected,
}

#[derive(Debug, thiserror::Error)]
pub enum PluginError {
    #[error("Plugin not found")]
    NotFound,
    #[error("Plugin safe mode is on; no plugin can be enabled or run")]
    SafeMode,
    #[error("The plugin needs your consent before it can run")]
    NeedsConsent,
    #[error("The plugin changed since it was shown; review it again")]
    Changed,
    #[error("{0}")]
    Rejected(String),
    #[error("The plugin {0} and was disabled")]
    Fault(String),
    #[error("The plugin reported error {0}")]
    Guest(i32),
    #[error("The plugin runtime is busy")]
    Busy,
    #[error("The plugin runtime is not available")]
    Unavailable,
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// True for `--plugin-safe-mode` or a non-empty `SLOPSSH_PLUGIN_SAFE_MODE`
/// other than `0`.
pub fn safe_mode_requested(
    args: impl IntoIterator<Item = OsString>,
    variable: Option<OsString>,
) -> bool {
    variable.is_some_and(|value| !value.is_empty() && value != "0")
        || args.into_iter().any(|arg| arg == "--plugin-safe-mode")
}

/// The only description of a connection a guest receives. A profile name that
/// could carry a host, address or user name is replaced by a generic marker.
pub fn profile_label(name: &str, host: &str, username: &str) -> String {
    let name = name.trim();
    let lower = name.to_lowercase();
    let host = host.trim().to_lowercase();
    let username = username.trim().to_lowercase();
    let revealing = name.is_empty()
        || name.chars().count() > 64
        || name.contains(['@', '.', ':'])
        || name.chars().any(char::is_control)
        || (!host.is_empty() && lower.contains(&host))
        || (!username.is_empty()
            && lower
                .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
                .any(|word| word == username));
    if revealing {
        GENERIC_PROFILE.to_string()
    } else {
        name.to_string()
    }
}

/// Everything a guest learns about a connection.
pub(crate) fn connection_event(state: ConnectionState, profile: &str) -> String {
    serde_json::json!({
        "type": "connection",
        "state": match state {
            ConnectionState::Connected => "connected",
            ConnectionState::Disconnected => "disconnected",
        },
        "profile": profile,
    })
    .to_string()
}

/// Runs the same checks the app applies before activation. Used by
/// `scripts/build-plugins.sh`.
pub fn validate_package(dir: &Path) -> Result<Manifest, String> {
    let package = read_package(dir)?;
    if let Some(module) = &package.module {
        Sandbox::new(Limits::default())?.compile(module, &package.manifest)?;
    }
    Ok(package.manifest)
}

type Job = Box<dyn FnOnce(&mut Host) + Send>;
type Notify = Box<dyn Fn(Notification) + Send>;

/// Handle to the plugin thread. Dropping it stops the thread after queued work.
pub struct PluginService {
    jobs: mpsc::SyncSender<Job>,
}

impl PluginService {
    pub fn start(
        config: ServiceConfig,
        notify: impl Fn(Notification) + Send + 'static,
    ) -> std::io::Result<Self> {
        let (jobs, queue) = mpsc::sync_channel::<Job>(QUEUE);
        std::thread::Builder::new()
            .name("slopssh-plugins".into())
            .spawn(move || {
                let mut host = Host::new(config, Box::new(notify));
                while let Ok(job) = queue.recv() {
                    job(&mut host);
                }
            })?;
        Ok(Self { jobs })
    }

    async fn ask<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Host) -> Result<T, PluginError> + Send + 'static,
    ) -> Result<T, PluginError> {
        let (reply, answer) = oneshot::channel();
        self.jobs
            .try_send(Box::new(move |host| {
                let _ = reply.send(work(host));
            }))
            .map_err(|error| match error {
                mpsc::TrySendError::Full(_) => PluginError::Busy,
                mpsc::TrySendError::Disconnected(_) => PluginError::Unavailable,
            })?;
        answer.await.map_err(|_| PluginError::Unavailable)?
    }

    /// Rescans the plugin directory.
    pub async fn list(&self) -> Result<Listing, PluginError> {
        self.ask(|host| {
            host.rescan();
            Ok(host.listing())
        })
        .await
    }

    /// Records consent for the content the user saw and enables the plugin.
    pub async fn grant(&self, id: String, content_hash: String) -> Result<(), PluginError> {
        self.ask(move |host| host.grant(&id, &content_hash)).await
    }

    /// Enables or disables a plugin that already has consent.
    pub async fn set_enabled(&self, id: String, enabled: bool) -> Result<(), PluginError> {
        self.ask(move |host| host.set_enabled(&id, enabled)).await
    }

    /// Withdraws consent.
    pub async fn revoke(&self, id: String) -> Result<(), PluginError> {
        self.ask(move |host| Ok(host.grants.set(&id, None)?)).await
    }

    /// Withdraws consent and deletes the plugin directory.
    pub async fn uninstall(&self, id: String) -> Result<(), PluginError> {
        self.ask(move |host| host.uninstall(&id)).await
    }

    /// Commands of enabled plugins. Runs no guest code.
    pub async fn commands(&self) -> Result<Vec<CommandInfo>, PluginError> {
        self.ask(|host| Ok(host.commands())).await
    }

    pub async fn run_command(&self, id: String, command_id: String) -> Result<(), PluginError> {
        self.ask(move |host| host.run_command(&id, &command_id))
            .await
    }

    /// Queues a connection event and returns at once. The event is dropped when
    /// the plugin thread is saturated.
    pub fn connection_changed(
        &self,
        state: ConnectionState,
        profile_name: &str,
        host_name: &str,
        username: &str,
    ) {
        let profile = profile_label(profile_name, host_name, username);
        let job: Job = Box::new(move |host| host.connection(state, &profile));
        if self.jobs.try_send(job).is_err() {
            tracing::warn!("Plugin runtime is busy; a connection event was dropped");
        }
    }
}

struct Host {
    config: ServiceConfig,
    grants: GrantStore,
    packages: Vec<Package>,
    problems: Vec<Problem>,
    sandbox: Option<Sandbox>,
    /// Compiled modules by content hash.
    modules: HashMap<String, Module>,
    /// Recent notification times by plugin id.
    sent: HashMap<String, VecDeque<Instant>>,
    notify: Notify,
}

impl Host {
    fn new(config: ServiceConfig, notify: Notify) -> Self {
        let grants = GrantStore::load(config.grants_file.clone());
        let mut host = Self {
            config,
            grants,
            packages: Vec::new(),
            problems: Vec::new(),
            sandbox: None,
            modules: HashMap::new(),
            sent: HashMap::new(),
            notify,
        };
        host.rescan();
        host
    }

    fn rescan(&mut self) {
        let (packages, problems) = discover(&self.config.plugins_dir);
        self.modules
            .retain(|hash, _| packages.iter().any(|p| &p.hash == hash));
        self.packages = packages;
        self.problems = problems;
    }

    fn package(&self, id: &str) -> Result<&Package, PluginError> {
        self.packages
            .iter()
            .find(|p| p.manifest.id == id)
            .ok_or(PluginError::NotFound)
    }

    fn status(&self, package: &Package) -> PluginStatus {
        match self.grants.matching(package) {
            None => PluginStatus::NeedsConsent,
            Some(grant) if grant.fault.is_some() => PluginStatus::Faulted,
            Some(grant) if grant.enabled => PluginStatus::Enabled,
            Some(_) => PluginStatus::Disabled,
        }
    }

    fn listing(&self) -> Listing {
        let plugins = self
            .packages
            .iter()
            .map(|package| {
                let manifest = package.manifest.clone();
                let status = self.status(package);
                PluginSummary {
                    status,
                    fault: self.grants.matching(package).and_then(|g| g.fault.clone()),
                    changed: status == PluginStatus::NeedsConsent
                        && self.grants.get(&manifest.id).is_some(),
                    content_hash: package.hash.clone(),
                    id: manifest.id,
                    name: manifest.name,
                    version: manifest.version,
                    description: manifest.description,
                    permissions: manifest.permissions,
                    commands: manifest.commands,
                    themes: manifest.themes,
                }
            })
            .collect();
        let mut problems = self.problems.clone();
        if let Some(warning) = &self.grants.warning {
            problems.push(Problem {
                location: "consent".into(),
                message: warning.clone(),
            });
        }
        Listing {
            safe_mode: self.config.safe_mode,
            directory: self.config.plugins_dir.display().to_string(),
            plugins,
            problems,
        }
    }

    fn sandbox(&mut self) -> Result<&Sandbox, PluginError> {
        if self.sandbox.is_none() {
            self.sandbox = Some(Sandbox::new(self.config.limits).map_err(PluginError::Rejected)?);
        }
        self.sandbox.as_ref().ok_or(PluginError::Unavailable)
    }

    fn module(&mut self, package: &Package) -> Result<Option<Module>, PluginError> {
        let Some(bytes) = &package.module else {
            return Ok(None);
        };
        if let Some(module) = self.modules.get(&package.hash) {
            return Ok(Some(module.clone()));
        }
        let module = self
            .sandbox()?
            .compile(bytes, &package.manifest)
            .map_err(PluginError::Rejected)?;
        self.modules.insert(package.hash.clone(), module.clone());
        Ok(Some(module))
    }

    fn grant(&mut self, id: &str, content_hash: &str) -> Result<(), PluginError> {
        if self.config.safe_mode {
            return Err(PluginError::SafeMode);
        }
        self.rescan();
        let package = self.package(id)?.clone();
        if package.hash != content_hash {
            return Err(PluginError::Changed);
        }
        self.module(&package)?;
        let previous = self.grants.get(id).cloned();
        let saved = self.grants.set(
            id,
            Some(Grant {
                version: package.manifest.version,
                hash: package.hash,
                permissions: package.manifest.permissions,
                enabled: true,
                fault: None,
            }),
        );
        if let Err(error) = saved {
            // Consent that cannot be stored is not consent.
            let _ = self.grants.set(id, previous);
            return Err(error.into());
        }
        Ok(())
    }

    fn set_enabled(&mut self, id: &str, enabled: bool) -> Result<(), PluginError> {
        if enabled && self.config.safe_mode {
            return Err(PluginError::SafeMode);
        }
        let package = self.package(id)?;
        let Some(grant) = self.grants.matching(package) else {
            return if enabled {
                Err(PluginError::NeedsConsent)
            } else {
                Ok(())
            };
        };
        let mut grant = grant.clone();
        grant.enabled = enabled;
        if enabled {
            grant.fault = None;
        }
        Ok(self.grants.set(id, Some(grant))?)
    }

    fn uninstall(&mut self, id: &str) -> Result<(), PluginError> {
        self.rescan();
        let dir = self.package(id)?.dir.clone();
        self.grants.set(id, None)?;
        // Discovery refused links, so this removes only the plugin's directory.
        std::fs::remove_dir_all(dir)?;
        self.sent.remove(id);
        self.rescan();
        Ok(())
    }

    /// Enabled packages with the permissions granted to them.
    fn active(&self) -> impl Iterator<Item = (&Package, &Grant)> {
        let safe_mode = self.config.safe_mode;
        self.packages
            .iter()
            .filter(move |_| !safe_mode)
            .filter_map(|package| {
                self.grants
                    .matching(package)
                    .filter(|g| g.enabled && g.fault.is_none())
                    .map(|grant| (package, grant))
            })
    }

    fn commands(&self) -> Vec<CommandInfo> {
        self.active()
            .flat_map(|(package, _)| {
                package.manifest.commands.iter().map(|command| CommandInfo {
                    plugin_id: package.manifest.id.clone(),
                    plugin_name: package.manifest.name.clone(),
                    command_id: command.id.clone(),
                    title: command.title.clone(),
                })
            })
            .collect()
    }

    fn run_command(&mut self, id: &str, command_id: &str) -> Result<(), PluginError> {
        if self.config.safe_mode {
            return Err(PluginError::SafeMode);
        }
        let package = self.package(id)?;
        if !package.manifest.commands.iter().any(|c| c.id == command_id) {
            return Err(PluginError::NotFound);
        }
        if !self.active().any(|(p, _)| p.manifest.id == id) {
            return Err(PluginError::NeedsConsent);
        }
        match self.invoke(id, "run_command", command_id.as_bytes())? {
            0 => Ok(()),
            status => Err(PluginError::Guest(status)),
        }
    }

    fn connection(&mut self, state: ConnectionState, profile: &str) {
        let event = connection_event(state, profile);
        let subscribers: Vec<String> = self
            .active()
            .filter(|(package, grant)| {
                package.manifest.events.contains(&EventKind::Connection)
                    && grant.permissions.contains(&Permission::ConnectionEvents)
            })
            .map(|(package, _)| package.manifest.id.clone())
            .collect();
        for id in subscribers {
            if let Err(error) = self.invoke(&id, "on_event", event.as_bytes()) {
                tracing::warn!(plugin_id = %id, %error, "Plugin event failed");
            }
        }
    }

    /// Runs one export of an active plugin. A trap disables that plugin only.
    fn invoke(&mut self, id: &str, export: &str, input: &[u8]) -> Result<i32, PluginError> {
        let package = self.package(id)?.clone();
        let grant = self
            .grants
            .matching(&package)
            .filter(|g| g.enabled && g.fault.is_none())
            .cloned()
            .ok_or(PluginError::NeedsConsent)?;

        let now = Instant::now();
        let per_minute = self.config.limits.notifications_per_minute;
        let recent = self.sent.entry(id.to_string()).or_default();
        while recent
            .front()
            .is_some_and(|at| now.duration_since(*at) >= Duration::from_secs(60))
        {
            recent.pop_front();
        }
        let budget = per_minute.saturating_sub(recent.len());

        let outcome = self.module(&package).and_then(|module| {
            let module = module.ok_or(PluginError::NotFound)?;
            self.sandbox()?
                .call(&module, export, input, &grant.permissions, budget)
                .map_err(PluginError::Fault)
        });
        match outcome {
            Ok(outcome) => {
                for note in outcome.notes {
                    self.sent.entry(id.to_string()).or_default().push_back(now);
                    (self.notify)(Notification {
                        plugin_id: id.to_string(),
                        plugin_name: package.manifest.name.clone(),
                        title: note.title,
                        body: note.body,
                    });
                }
                Ok(outcome.status)
            }
            Err(error) => {
                let mut grant = grant;
                grant.enabled = false;
                grant.fault = Some(error.to_string());
                if let Err(save) = self.grants.set(id, Some(grant)) {
                    tracing::warn!(plugin_id = %id, error = %save, "Could not store the plugin fault");
                }
                tracing::warn!(plugin_id = %id, %error, "Plugin disabled");
                Err(error)
            }
        }
    }
}
