//! Fixed read-only dashboard commands and the guarded process signal.

use std::future::Future;

use serde::{Deserialize, Serialize};

use super::remote_exec::{ExecEnd, ExecLimits};
use super::{ToolError, run_tool, sh_command};
use crate::ssh::connection::ClientHandler;

/// Appends `/proc/<pid>/stat` records, which carry each process start time.
macro_rules! with_start_times {
    ($script:literal) => {
        concat!(
            $script,
            "\nstatus=$?\necho __SLOPSSH_STAT__\ncat /proc/[0-9]*/stat 2>/dev/null\nexit $status"
        )
    };
}

const PROCESSES: &str = with_start_times!(
    "LC_ALL=C ps -ww -eo pid,ppid,user:32,pcpu,pmem,vsz,rss,tty,stat,time,args 2>/dev/null \
     || LC_ALL=C ps -o pid,ppid,user,vsz,rss,tty,stat,time,args 2>/dev/null \
     || LC_ALL=C ps"
);
const PORTS: &str = with_start_times!(
    "LC_ALL=C ss -tunap 2>/dev/null || LC_ALL=C netstat -tunap 2>/dev/null || LC_ALL=C lsof -i -P -n"
);
const PARTITIONS: &str = "LC_ALL=C df -kP";
const LOAD: &str = "grep '^cpu ' /proc/stat; grep -E '^(MemTotal|MemAvailable|MemFree|Buffers|Cached|SwapTotal|SwapFree):' /proc/meminfo; cat /proc/net/dev /proc/diskstats 2>/dev/null";
const SYSINFO: &str = r#"section() { echo "=== $1 ==="; }
missing() { echo "(not available: $1)"; }
section OS; cat /etc/os-release 2>/dev/null || uname -s
section KERNEL; uname -r
section UPTIME; uptime 2>/dev/null || missing uptime
section CPU; if command -v lscpu >/dev/null 2>&1; then lscpu | head -n 20; else grep -m 1 'model name' /proc/cpuinfo || missing lscpu; fi
section MEMORY; free -h 2>/dev/null || grep -E '^(MemTotal|MemAvailable):' /proc/meminfo 2>/dev/null || missing free
section DISK; df -h 2>/dev/null || missing df
section NETWORK; ip -br addr 2>/dev/null || hostname -I 2>/dev/null || missing ip"#;

// $1 pid, $2 signal, $3 expected start time or empty.
const SIGNAL: &str = r#"if [ -n "$3" ]; then
  stat=$(cat "/proc/$1/stat" 2>/dev/null) || exit 3
  expected=$3 pid=$1 number=$2
  set -- ${stat##*) }
  [ "${20}" = "$expected" ] || exit 4
  kill -"$number" "$pid"
else
  kill -"$2" "$1"
fi"#;

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SnapshotKind {
    Processes,
    Ports,
    Partitions,
    Load,
    Sysinfo,
}

impl SnapshotKind {
    fn script(self) -> &'static str {
        match self {
            Self::Processes => PROCESSES,
            Self::Ports => PORTS,
            Self::Partitions => PARTITIONS,
            Self::Load => LOAD,
            Self::Sysinfo => SYSINFO,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
    pub truncated: bool,
    pub timed_out: bool,
}

pub async fn take(
    handle: &russh::client::Handle<ClientHandler>,
    kind: SnapshotKind,
    cancel: impl Future<Output = ()>,
) -> Result<Snapshot, ToolError> {
    let command = sh_command(kind.script(), &[]);
    let result = run_tool(handle, &command, ExecLimits::timeout_secs(15), cancel).await?;
    Ok(Snapshot {
        stdout: result.stdout_string(),
        stderr: result.stderr_string(),
        exit_code: result.exit_code,
        truncated: result.end == ExecEnd::OutputLimit,
        timed_out: result.end == ExecEnd::TimedOut,
    })
}

fn signal_command(pid: u32, signal: u8, start_time: Option<&str>) -> Result<String, ToolError> {
    let start_time = start_time.unwrap_or("");
    if pid == 0
        || pid > i32::MAX as u32
        || !matches!(signal, 1 | 2 | 9 | 15)
        || !start_time.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(ToolError::Invalid("Invalid process ID or signal".into()));
    }
    Ok(sh_command(
        SIGNAL,
        &[&pid.to_string(), &signal.to_string(), start_time],
    ))
}

fn signal_outcome(exit_code: i32, stderr: &str) -> Result<(), ToolError> {
    match exit_code {
        0 => Ok(()),
        3 => Err(ToolError::Failed("The process has already exited".into())),
        4 => Err(ToolError::Failed(
            "The process ID now belongs to a different process. Refresh and try again".into(),
        )),
        _ if stderr.contains("not permitted") => Err(ToolError::PermissionDenied),
        _ => Err(ToolError::Failed(
            "The remote system refused to signal the process".into(),
        )),
    }
}

/// Signals a process, first checking that its start time still matches.
pub async fn signal_process(
    handle: &russh::client::Handle<ClientHandler>,
    pid: u32,
    signal: u8,
    start_time: Option<&str>,
) -> Result<(), ToolError> {
    let command = signal_command(pid, signal, start_time)?;
    let limits = ExecLimits::timeout_secs(10);
    let result = run_tool(handle, &command, limits, std::future::pending()).await?;
    if result.end == ExecEnd::TimedOut {
        return Err(ToolError::TimedOut);
    }
    signal_outcome(result.exit_code, &result.stderr_string())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    fn run(command: &str) -> i32 {
        std::process::Command::new("sh")
            .args(["-c", command])
            .status()
            .unwrap()
            .code()
            .unwrap_or(-1)
    }

    fn start_time(pid: u32) -> String {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
        let rest = &stat[stat.rfind(')').unwrap() + 2..];
        rest.split(' ').nth(19).unwrap().to_string()
    }

    #[test]
    fn a_reused_pid_is_not_signalled() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let pid = child.id();
        let stale = signal_command(pid, 9, Some("1")).unwrap();
        assert_eq!(run(&stale), 4);
        assert!(child.try_wait().unwrap().is_none());
        let current = signal_command(pid, 9, Some(&start_time(pid))).unwrap();
        assert_eq!(run(&current), 0);
        assert!(!child.wait().unwrap().success());
    }

    #[test]
    fn invalid_signal_requests_are_rejected() {
        assert!(signal_command(0, 15, None).is_err());
        assert!(signal_command(1, 3, None).is_err());
        assert!(signal_command(1, 15, Some("1; id")).is_err());
    }
}
