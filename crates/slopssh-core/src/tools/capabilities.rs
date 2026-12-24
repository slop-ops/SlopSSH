//! Detects what a connection offers so panels can explain what is missing.

use std::future::Future;

use russh::ChannelMsg;
use serde::Serialize;
use tokio::time::{Duration, timeout};

use super::remote_exec::{ExecEnd, ExecLimits};
use super::{ToolError, run_tool, sh_command};
use crate::ssh::connection::{ClientHandler, SshError};

const MARKER: &str = "SLOPSSH-PROBE-1";

const PROBE: &str = r#"echo SLOPSSH-PROBE-1
for c in ps ss netstat lsof df du find grep cut tail head stat lscpu uptime; do
  command -v "$c" >/dev/null 2>&1 && echo "has $c"
done
[ -r /proc/stat ] && echo "has procfs"
[ "$(printf 'x\n' | grep -b x 2>/dev/null)" = "0:x" ] && echo "has grep-offsets"
echo "system $(uname -s 2>/dev/null)"
echo "user $(id -un 2>/dev/null)"
echo "host $(uname -n 2>/dev/null)""#;

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub exec: bool,
    pub sftp: bool,
    pub utilities: Vec<String>,
    pub system: String,
    pub user: String,
    pub host: String,
}

fn parse_probe(output: &str) -> Capabilities {
    let mut lines = output.lines().skip_while(|line| *line != MARKER);
    let mut found = Capabilities {
        exec: lines.next().is_some(),
        ..Default::default()
    };
    for line in lines {
        match line.split_once(' ') {
            Some(("has", name)) => found.utilities.push(name.to_string()),
            Some(("system", name)) => found.system = name.to_string(),
            Some(("user", name)) => found.user = name.to_string(),
            Some(("host", name)) => found.host = name.to_string(),
            _ => {}
        }
    }
    found
}

async fn sftp_available(handle: &russh::client::Handle<ClientHandler>) -> Result<bool, ToolError> {
    let mut channel = handle
        .channel_open_session()
        .await
        .map_err(|e| SshError::ChannelError(e.to_string()))?;
    channel
        .request_subsystem(true, "sftp")
        .await
        .map_err(|e| SshError::ChannelError(e.to_string()))?;
    let available = timeout(Duration::from_secs(10), async {
        loop {
            match channel.wait().await {
                Some(ChannelMsg::Success) => return true,
                Some(ChannelMsg::Failure | ChannelMsg::Close) | None => return false,
                Some(_) => {}
            }
        }
    })
    .await
    .unwrap_or(false);
    let _ = channel.close().await;
    Ok(available)
}

/// Probes the exec and SFTP routes of one connection.
pub async fn detect(
    handle: &russh::client::Handle<ClientHandler>,
    cancel: impl Future<Output = ()>,
) -> Result<Capabilities, ToolError> {
    let command = sh_command(PROBE, &[]);
    let exec = run_tool(handle, &command, ExecLimits::timeout_secs(15), cancel).await;
    let mut capabilities = match exec {
        Ok(result) => {
            let found = parse_probe(&result.stdout_string());
            // A slow server must not be reported as refusing commands.
            if !found.exec && result.end == ExecEnd::TimedOut {
                return Err(ToolError::TimedOut);
            }
            found
        }
        Err(ToolError::ExecRefused) => Capabilities::default(),
        Err(error) => return Err(error),
    };
    capabilities.sftp = sftp_available(handle).await?;
    Ok(capabilities)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_utilities_after_login_noise() {
        let parsed = parse_probe(
            "Welcome!\nSLOPSSH-PROBE-1\nhas ps\nhas find\nsystem Linux\nuser ann\nhost web 1\n",
        );
        assert!(parsed.exec);
        assert_eq!(parsed.utilities, ["ps", "find"]);
        assert_eq!(parsed.system, "Linux");
        assert_eq!(parsed.host, "web 1");
    }

    #[test]
    fn an_sftp_only_banner_means_no_exec() {
        let parsed = parse_probe("This service allows sftp connections only.\n");
        assert!(!parsed.exec);
        assert!(parsed.utilities.is_empty());
    }
}
