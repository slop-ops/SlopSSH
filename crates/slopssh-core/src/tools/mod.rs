//! Remote command execution and the typed tools built on it.
//!
//! The first supported target is Linux with OpenSSH. Every remote value is
//! passed to a fixed script as a quoted positional argument.

pub mod capabilities;
pub mod files;
pub mod logs;
pub mod remote_exec;
pub mod requests;
pub mod snapshot;

use std::future::Future;

use crate::ssh::connection::{ClientHandler, SshError};
use remote_exec::{CommandResult, ExecEnd, ExecLimits, RemoteExecutor};

/// The authenticated connection that tools open their channels on.
pub type ToolHandle = russh::client::Handle<ClientHandler>;

/// Errors reported to tool panels.
#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error("Request cancelled")]
    Cancelled,
    #[error("The remote command timed out")]
    TimedOut,
    #[error("This account is not allowed to run commands")]
    ExecRefused,
    #[error("Permission denied")]
    PermissionDenied,
    #[error("No such file or directory")]
    NotFound,
    #[error("Not a regular file")]
    NotAFile,
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Failed(String),
    #[error(transparent)]
    Ssh(#[from] SshError),
}

impl ToolError {
    /// Stable identifier used by the webview to pick an explanation.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Cancelled => "cancelled",
            Self::TimedOut => "timeout",
            Self::ExecRefused => "exec_refused",
            Self::PermissionDenied => "permission_denied",
            Self::NotFound => "not_found",
            Self::NotAFile => "not_a_file",
            Self::Invalid(_) => "invalid",
            Self::Failed(_) | Self::Ssh(_) => "failed",
        }
    }
}

/// Quotes one value as a single shell word.
pub fn quote(value: &str) -> String {
    if value.is_empty() {
        "''".to_string()
    } else {
        crate::utils::shell_escape(value)
    }
}

/// Validates a remote path and keeps a leading dash from reading as an option.
pub fn path_arg(path: &str) -> Result<String, ToolError> {
    if path.is_empty() || path.contains('\0') {
        return Err(ToolError::Invalid("Invalid remote path".into()));
    }
    Ok(if path.starts_with('-') {
        format!("./{path}")
    } else {
        path.to_string()
    })
}

/// Builds a command that runs `script` in `sh` whatever the login shell is.
/// Arguments are available to the script as `$1`, `$2` and so on.
pub fn sh_command(script: &str, args: &[&str]) -> String {
    let mut command = format!("exec sh -c {} sh", quote(script));
    for arg in args {
        command.push(' ');
        command.push_str(&quote(arg));
    }
    command
}

/// Runs a tool command, turning cancellation and refusal into errors.
pub(crate) async fn run_tool(
    handle: &russh::client::Handle<ClientHandler>,
    command: &str,
    limits: ExecLimits,
    cancel: impl Future<Output = ()>,
) -> Result<CommandResult, ToolError> {
    let result = RemoteExecutor::run(handle, command, limits, cancel).await?;
    match result.end {
        ExecEnd::Cancelled => Err(ToolError::Cancelled),
        ExecEnd::Refused => Err(ToolError::ExecRefused),
        _ => Ok(result),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs a built command in a real local shell.
    #[cfg(unix)]
    fn local_shell(command: &str) -> Vec<u8> {
        std::process::Command::new("sh")
            .args(["-c", command])
            .output()
            .unwrap()
            .stdout
    }

    #[cfg(unix)]
    #[test]
    fn hostile_arguments_arrive_unchanged() {
        for value in [
            "",
            "-rf",
            "a b",
            "new\nline",
            "quo'te",
            "$(echo no)",
            "`id`",
            "*",
            "ünïcode",
            "back\\slash",
            "semi;colon",
        ] {
            let command = sh_command("printf '%s' \"$1\"", &[value]);
            assert_eq!(local_shell(&command), value.as_bytes(), "{value:?}");
        }
    }

    #[test]
    fn paths_are_validated() {
        assert!(path_arg("").is_err());
        assert!(path_arg("a\0b").is_err());
        assert_eq!(path_arg("-v").unwrap(), "./-v");
        assert_eq!(path_arg("/var/log/x").unwrap(), "/var/log/x");
    }
}
