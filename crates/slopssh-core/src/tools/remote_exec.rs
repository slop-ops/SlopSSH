//! Execute commands on a remote SSH server with bounded output, a deadline and
//! cancellation.

use std::future::Future;

use russh::{ChannelMsg, Sig};
use tokio::time::{Duration, sleep};

use crate::ssh::connection::{ClientHandler, SshError};

/// Bounds applied to one remote command.
#[derive(Debug, Clone, Copy)]
pub struct ExecLimits {
    pub timeout: Duration,
    pub max_stdout: usize,
    pub max_stderr: usize,
    /// Stop once this many separator bytes have been received.
    pub max_records: Option<(u8, usize)>,
}

impl Default for ExecLimits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            max_stdout: 2 * 1024 * 1024,
            max_stderr: 16 * 1024,
            max_records: None,
        }
    }
}

impl ExecLimits {
    pub fn timeout_secs(seconds: u64) -> Self {
        Self {
            timeout: Duration::from_secs(seconds),
            ..Self::default()
        }
    }
}

/// Why a command stopped being read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ExecEnd {
    #[default]
    Exited,
    TimedOut,
    Cancelled,
    /// The output bound was reached and the channel was closed.
    OutputLimit,
    /// The server rejected the exec request.
    Refused,
}

/// Executes commands on a remote host over an SSH channel.
pub struct RemoteExecutor;

impl RemoteExecutor {
    /// Runs a command and fails if it does not finish in time.
    pub async fn execute(
        handle: &russh::client::Handle<ClientHandler>,
        command: &str,
        timeout_secs: u64,
    ) -> Result<CommandResult, SshError> {
        let limits = ExecLimits::timeout_secs(timeout_secs);
        let result = Self::run(handle, command, limits, std::future::pending()).await?;
        if result.end == ExecEnd::TimedOut {
            return Err(SshError::Timeout);
        }
        Ok(result)
    }

    /// Runs a command without stdin. Partial output is returned when the
    /// deadline, the output bound or `cancel` ends the command early.
    pub async fn run(
        handle: &russh::client::Handle<ClientHandler>,
        command: &str,
        limits: ExecLimits,
        cancel: impl Future<Output = ()>,
    ) -> Result<CommandResult, SshError> {
        let deadline = sleep(limits.timeout);
        tokio::pin!(deadline, cancel);

        // Opening is not raced against `cancel`: an abandoned open request
        // would leave a channel on the server that nobody closes.
        let mut channel = tokio::select! {
            opened = handle.channel_open_session() => {
                opened.map_err(|e| SshError::ChannelError(e.to_string()))?
            }
            _ = &mut deadline => return Err(SshError::Timeout),
        };

        let mut output = Collector::new(&limits);
        let mut exit_code = -1;
        let already_cancelled = tokio::select! {
            biased;
            _ = &mut cancel => true,
            _ = std::future::ready(()) => false,
        };

        let end = if already_cancelled {
            ExecEnd::Cancelled
        } else {
            channel
                .exec(true, command)
                .await
                .map_err(|e| SshError::ChannelError(format!("Exec failed: {e}")))?;
            // No input is ever sent. EOF also makes a forced SFTP command exit.
            let _ = channel.eof().await;

            loop {
                tokio::select! {
                    biased;
                    _ = &mut cancel => break ExecEnd::Cancelled,
                    _ = &mut deadline => break ExecEnd::TimedOut,
                    message = channel.wait() => match message {
                        Some(ChannelMsg::Data { data }) => {
                            if !output.stdout(&data) {
                                break ExecEnd::OutputLimit;
                            }
                        }
                        Some(ChannelMsg::ExtendedData { data, .. }) => output.stderr(&data),
                        Some(ChannelMsg::ExitStatus { exit_status }) => {
                            exit_code = exit_status as i32;
                        }
                        Some(ChannelMsg::Failure) => break ExecEnd::Refused,
                        // The exit status may follow EOF, so wait for close.
                        Some(ChannelMsg::Close) | None => break ExecEnd::Exited,
                        Some(_) => {}
                    },
                }
            }
        };

        if matches!(
            end,
            ExecEnd::Cancelled | ExecEnd::TimedOut | ExecEnd::OutputLimit
        ) {
            // Closing alone leaves a silent command running on the server.
            let _ = channel.signal(Sig::TERM).await;
        }
        let _ = channel.close().await;

        Ok(CommandResult {
            stdout: output.stdout,
            stderr: output.stderr,
            exit_code,
            end,
        })
    }
}

struct Collector {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    limits: ExecLimits,
    records: usize,
}

impl Collector {
    fn new(limits: &ExecLimits) -> Self {
        Self {
            stdout: Vec::new(),
            stderr: Vec::new(),
            limits: *limits,
            records: 0,
        }
    }

    /// Appends output and returns `false` once a bound is reached.
    fn stdout(&mut self, data: &[u8]) -> bool {
        let room = self.limits.max_stdout.saturating_sub(self.stdout.len());
        let mut take = data.len().min(room);
        let mut full = data.len() > room;
        if let Some((separator, maximum)) = self.limits.max_records {
            for (index, byte) in data[..take].iter().enumerate() {
                if *byte == separator {
                    self.records += 1;
                    if self.records >= maximum {
                        take = index + 1;
                        full = true;
                        break;
                    }
                }
            }
        }
        self.stdout.extend_from_slice(&data[..take]);
        !full
    }

    fn stderr(&mut self, data: &[u8]) {
        let room = self.limits.max_stderr.saturating_sub(self.stderr.len());
        self.stderr.extend_from_slice(&data[..data.len().min(room)]);
    }
}

/// The result of a remote command execution.
#[derive(Debug, Clone, Default)]
pub struct CommandResult {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// Process exit code, or -1 if not received.
    pub exit_code: i32,
    pub end: ExecEnd,
}

impl CommandResult {
    /// Returns the output as a UTF-8 string, replacing invalid bytes.
    pub fn stdout_string(&self) -> String {
        String::from_utf8_lossy(&self.stdout).to_string()
    }

    pub fn stderr_string(&self) -> String {
        String::from_utf8_lossy(&self.stderr).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_command_result_stdout_string_ascii() {
        let result = CommandResult {
            stdout: b"hello world".to_vec(),
            exit_code: 0,
            ..Default::default()
        };
        assert_eq!(result.stdout_string(), "hello world");
    }

    #[test]
    fn test_command_result_stdout_string_empty() {
        let result = CommandResult {
            stdout: Vec::new(),
            exit_code: 0,
            ..Default::default()
        };
        assert_eq!(result.stdout_string(), "");
    }

    #[test]
    fn test_command_result_stdout_string_utf8() {
        let result = CommandResult {
            stdout: "héllo wörld".as_bytes().to_vec(),
            exit_code: 0,
            ..Default::default()
        };
        assert_eq!(result.stdout_string(), "héllo wörld");
    }

    #[test]
    fn test_command_result_stdout_string_invalid_utf8() {
        let result = CommandResult {
            stdout: vec![0xff, 0xfe, 0x00],
            exit_code: 1,
            ..Default::default()
        };
        let s = result.stdout_string();
        assert!(!s.is_empty());
    }

    #[test]
    fn test_command_result_exit_code_zero() {
        let result = CommandResult {
            stdout: Vec::new(),
            exit_code: 0,
            ..Default::default()
        };
        assert_eq!(result.exit_code, 0);
    }

    #[test]
    fn test_command_result_exit_code_nonzero() {
        let result = CommandResult {
            stdout: b"error".to_vec(),
            exit_code: 127,
            ..Default::default()
        };
        assert_eq!(result.exit_code, 127);
    }

    #[test]
    fn test_command_result_debug_format() {
        let result = CommandResult {
            stdout: b"test".to_vec(),
            exit_code: 0,
            ..Default::default()
        };
        let debug = format!("{:?}", result);
        assert!(debug.contains("stdout"));
        assert!(debug.contains("exit_code"));
    }

    #[test]
    fn test_command_result_clone() {
        let result = CommandResult {
            stdout: b"data".to_vec(),
            exit_code: 42,
            ..Default::default()
        };
        let cloned = result.clone();
        assert_eq!(cloned.stdout, result.stdout);
        assert_eq!(cloned.exit_code, result.exit_code);
    }

    #[test]
    fn test_command_result_multiline_stdout() {
        let result = CommandResult {
            stdout: b"line1\nline2\nline3".to_vec(),
            exit_code: 0,
            ..Default::default()
        };
        assert_eq!(result.stdout_string(), "line1\nline2\nline3");
    }

    #[test]
    fn test_command_result_large_stdout() {
        let data: Vec<u8> = (0..10000).map(|i| (i % 256) as u8).collect();
        let result = CommandResult {
            stdout: data.clone(),
            exit_code: 0,
            ..Default::default()
        };
        assert_eq!(result.stdout.len(), 10000);
    }

    #[test]
    fn output_stops_at_the_stdout_bound() {
        let limits = ExecLimits {
            max_stdout: 8,
            ..ExecLimits::default()
        };
        let mut output = Collector::new(&limits);
        assert!(output.stdout(b"12345"));
        assert!(!output.stdout(b"6789abc"));
        assert_eq!(output.stdout, b"12345678");
    }

    #[test]
    fn output_stops_after_the_requested_record_count() {
        let limits = ExecLimits {
            max_records: Some((0, 2)),
            ..ExecLimits::default()
        };
        let mut output = Collector::new(&limits);
        assert!(output.stdout(b"a\0b"));
        assert!(!output.stdout(b"\0c\0d\0"));
        assert_eq!(output.stdout, b"a\0b\0");
    }

    #[test]
    fn stderr_is_bounded_without_stopping_the_command() {
        let limits = ExecLimits {
            max_stderr: 4,
            ..ExecLimits::default()
        };
        let mut output = Collector::new(&limits);
        output.stderr(b"abcdefgh");
        output.stderr(b"more");
        assert_eq!(output.stderr, b"abcd");
        assert!(output.stdout(b"still collecting"));
    }
}
