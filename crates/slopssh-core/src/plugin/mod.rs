//! Preview plugin runtime, compiled only with the `plugins` cargo feature.
//!
//! A plugin is a directory holding a `plugin.toml` manifest and, when it runs
//! code, a `plugin.wasm` module. Nothing is granted by default. The guest ABI,
//! permissions and limits are documented in `docs/plugins.md`.

mod grants;
mod manifest;
mod sandbox;
mod service;

pub use manifest::{
    ABI_VERSION, CommandSpec, EventKind, MANIFEST_FILE, MODULE_FILE, Manifest, Palette, Permission,
    Problem, ThemeSpec,
};
pub use sandbox::Limits;
pub use service::{
    CommandInfo, ConnectionState, Listing, Notification, PluginError, PluginService, PluginStatus,
    PluginSummary, ServiceConfig, profile_label, safe_mode_requested, validate_package,
};

#[cfg(test)]
mod tests;
