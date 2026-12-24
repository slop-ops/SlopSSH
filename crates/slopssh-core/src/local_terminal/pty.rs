//! Local PTY-based terminal session management.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use anyhow::Result;
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};

#[cfg(windows)]
fn default_shell() -> PathBuf {
    use std::env;

    let system_root = env::var_os("SystemRoot").map(PathBuf::from);
    let pwsh = env::var_os("PATH").and_then(|paths| {
        env::split_paths(&paths)
            .filter(|directory| directory.is_absolute())
            .map(|directory| directory.join("pwsh.exe"))
            .find(|path| path.is_file())
    });
    let powershell = system_root
        .as_ref()
        .map(|root| root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"))
        .filter(|path| path.is_absolute() && path.is_file());
    let comspec = env::var_os("ComSpec")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute() && path.is_file());
    pwsh.or(powershell).or(comspec).unwrap_or_else(|| {
        system_root.map_or_else(
            || PathBuf::from("cmd.exe"),
            |root| root.join(r"System32\cmd.exe"),
        )
    })
}

#[cfg(unix)]
fn default_shell() -> PathBuf {
    use std::os::unix::fs::PermissionsExt;

    std::env::var_os("SHELL")
        .map(PathBuf::from)
        .filter(|path| {
            path.is_absolute()
                && path.metadata().is_ok_and(|metadata| {
                    metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
                })
        })
        .unwrap_or_else(|| PathBuf::from("/bin/sh"))
}

pub struct LocalTerminalSession {
    writer: Box<dyn Write + Send>,
    master: Box<dyn MasterPty + Send>,
    stop: mpsc::Sender<()>,
    cancelled: Arc<AtomicBool>,
    #[cfg(all(test, windows))]
    child_pid: u32,
}

impl LocalTerminalSession {
    pub fn new(
        profile: &super::profile::ShellProfile,
        cols: u16,
        rows: u16,
        on_data: impl Fn(Vec<u8>) + Send + 'static,
        on_exit: impl FnOnce(Option<u32>) + Send + 'static,
    ) -> Result<Self> {
        let (shell, command) = profile.command(default_shell())?;
        Self::spawn(cols, rows, command, on_data, on_exit)
            .map_err(|error| anyhow::anyhow!("Could not open {}: {error}", shell.display()))
    }

    fn spawn(
        cols: u16,
        rows: u16,
        command: CommandBuilder,
        on_data: impl Fn(Vec<u8>) + Send + 'static,
        on_exit: impl FnOnce(Option<u32>) + Send + 'static,
    ) -> Result<Self> {
        let pair = native_pty_system().openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        #[cfg(unix)]
        let poll_fd = {
            use std::os::fd::BorrowedFd;

            let fd = pair
                .master
                .as_raw_fd()
                .ok_or_else(|| anyhow::anyhow!("Local PTY has no readable descriptor"))?;
            // The master owns this descriptor until the duplicate has been created.
            unsafe { BorrowedFd::borrow_raw(fd) }.try_clone_to_owned()?
        };
        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;
        let mut child = pair.slave.spawn_command(command)?;
        #[cfg(all(test, windows))]
        let child_pid = child
            .process_id()
            .expect("ConPTY child must have a process ID");
        #[cfg(windows)]
        let job = match super::windows_job::own_shell_processes(child.as_ref()) {
            Ok(job) => Some(job),
            Err(error) => {
                tracing::warn!(%error, "Could not attach the local shell to a Windows job");
                None
            }
        };
        drop(pair.slave);

        let cancelled = Arc::new(AtomicBool::new(false));
        let ignore_output = cancelled.clone();
        let (output_done, output_finished) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buffer = [0; 8192];
            loop {
                #[cfg(unix)]
                {
                    use nix::poll::{PollFd, PollFlags, poll};
                    use std::os::fd::AsFd;

                    if ignore_output.load(Ordering::Acquire) {
                        break;
                    }
                    let mut events = [PollFd::new(poll_fd.as_fd(), PollFlags::POLLIN)];
                    match poll(&mut events, 75u16) {
                        Ok(0) | Err(nix::errno::Errno::EINTR) => continue,
                        Ok(_) => {}
                        Err(_) => break,
                    }
                }
                match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) if !ignore_output.load(Ordering::Acquire) => {
                        on_data(buffer[..n].to_vec())
                    }
                    Ok(_) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            let _ = output_done.send(());
        });

        let (stop, stop_requested) = mpsc::channel();
        let ignore_exit = cancelled.clone();
        std::thread::spawn(move || {
            let exit = loop {
                match child.try_wait() {
                    Ok(Some(status)) => break Some(status.exit_code()),
                    Err(error) => {
                        tracing::warn!(%error, "Local shell status unavailable");
                        break None;
                    }
                    Ok(None) => {}
                }
                if !matches!(
                    stop_requested.recv_timeout(Duration::from_millis(50)),
                    Err(RecvTimeoutError::Timeout)
                ) {
                    // Close the job before waiting so descendants cannot hold the PTY open.
                    #[cfg(windows)]
                    drop(job);
                    if child.kill().is_ok() {
                        let _ = child.wait();
                    }
                    return;
                }
            };
            #[cfg(windows)]
            drop(job);
            // The Windows reader continues draining while ClosePseudoConsole releases the pipe.
            // Unix can also reach EOF immediately when the shell exits.
            let _ = output_finished.recv_timeout(Duration::from_millis(200));
            if !ignore_exit.load(Ordering::Acquire) {
                on_exit(exit);
            }
        });

        Ok(Self {
            writer,
            master: pair.master,
            stop,
            cancelled,
            #[cfg(all(test, windows))]
            child_pid,
        })
    }

    pub fn write(&mut self, data: &[u8]) -> Result<()> {
        self.writer.write_all(data)?;
        self.writer.flush()?;
        Ok(())
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        Ok(())
    }
}

impl Drop for LocalTerminalSession {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        #[cfg(unix)]
        if let Some(group) = self
            .master
            .process_group_leader()
            .filter(|group| *group > 0)
        {
            use nix::{
                sys::signal::{Signal, killpg},
                unistd::Pid,
            };
            let _ = killpg(Pid::from_raw(group), Signal::SIGHUP);
        }
        let _ = self.stop.send(());
    }
}

#[derive(Clone, Default)]
pub struct TerminalLaunch(Arc<AtomicBool>);

impl TerminalLaunch {
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
}

struct TerminalSlot {
    launch: TerminalLaunch,
    session: Option<LocalTerminalSession>,
}

#[derive(Default)]
pub struct LocalTerminalManager {
    sessions: HashMap<String, TerminalSlot>,
}

impl LocalTerminalManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reserve(&mut self, session_id: String) -> Result<TerminalLaunch> {
        use std::collections::hash_map::Entry;
        let Entry::Vacant(slot) = self.sessions.entry(session_id) else {
            anyhow::bail!("Local terminal is already open or starting");
        };
        let launch = TerminalLaunch::default();
        slot.insert(TerminalSlot {
            launch: launch.clone(),
            session: None,
        });
        Ok(launch)
    }

    pub fn complete(
        &mut self,
        session_id: &str,
        launch: &TerminalLaunch,
        session: LocalTerminalSession,
    ) -> std::result::Result<(), LocalTerminalSession> {
        let Some(slot) = self.sessions.get_mut(session_id) else {
            return Err(session);
        };
        if !Arc::ptr_eq(&slot.launch.0, &launch.0) || slot.session.is_some() {
            return Err(session);
        }
        slot.session = Some(session);
        Ok(())
    }

    pub fn abort(&mut self, session_id: &str, launch: &TerminalLaunch) {
        if self
            .sessions
            .get(session_id)
            .is_some_and(|slot| Arc::ptr_eq(&slot.launch.0, &launch.0) && slot.session.is_none())
        {
            self.remove(session_id);
        }
    }

    pub fn write(&mut self, session_id: &str, data: &[u8]) -> Result<()> {
        self.sessions
            .get_mut(session_id)
            .and_then(|slot| slot.session.as_mut())
            .ok_or_else(|| anyhow::anyhow!("Local terminal session is not open"))?
            .write(data)
    }

    pub fn resize(&self, session_id: &str, cols: u16, rows: u16) -> Result<()> {
        self.sessions
            .get(session_id)
            .and_then(|slot| slot.session.as_ref())
            .ok_or_else(|| anyhow::anyhow!("Local terminal session is not open"))?
            .resize(cols, rows)
    }

    pub fn remove(&mut self, session_id: &str) -> Option<LocalTerminalSession> {
        let slot = self.sessions.remove(session_id)?;
        slot.launch.cancel();
        slot.session
    }

    pub fn take_all(&mut self) -> Vec<LocalTerminalSession> {
        self.sessions
            .drain()
            .filter_map(|(_, slot)| {
                slot.launch.cancel();
                slot.session
            })
            .collect()
    }
}

#[cfg(test)]
mod registry_tests {
    use super::*;

    #[test]
    fn closing_a_pending_launch_allows_a_retry_and_ignores_stale_cleanup() {
        let mut manager = LocalTerminalManager::new();
        let old = manager.reserve("tab".into()).unwrap();
        assert!(manager.reserve("tab".into()).is_err());
        assert!(manager.remove("tab").is_none());
        assert!(old.is_cancelled());

        let retry = manager.reserve("tab".into()).unwrap();
        manager.abort("tab", &old);
        assert!(manager.reserve("tab".into()).is_err());
        assert!(!retry.is_cancelled());
        assert!(manager.take_all().is_empty());
        assert!(retry.is_cancelled());
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn local_pty_reports_the_real_exit_status() {
        let mut command = CommandBuilder::new("/bin/sh");
        command.args(["-c", "read value; exit 23"]);
        let (exit, status) = mpsc::channel();
        let mut terminal = LocalTerminalSession::spawn(
            80,
            24,
            command,
            |_| {},
            move |code| {
                let _ = exit.send(code);
            },
        )
        .unwrap();

        terminal.resize(100, 30).unwrap();
        terminal
            .write(
                b"finish
",
            )
            .unwrap();
        assert_eq!(
            status.recv_timeout(Duration::from_secs(3)).unwrap(),
            Some(23)
        );
    }

    #[test]
    fn closing_an_idle_local_pty_does_not_wait_for_output() {
        let mut command = CommandBuilder::new("/bin/sh");
        command.args(["-c", "read value"]);
        let terminal = LocalTerminalSession::spawn(80, 24, command, |_| {}, |_| {}).unwrap();
        let (closed, confirmation) = mpsc::channel();
        std::thread::spawn(move || {
            drop(terminal);
            let _ = closed.send(());
        });
        confirmation.recv_timeout(Duration::from_secs(3)).unwrap();
    }
    #[test]
    fn closing_one_hundred_local_shells_reaps_each_child() {
        use nix::{sys::signal::kill, unistd::Pid};

        let mut pids = Vec::new();
        for _ in 0..100 {
            let mut command = CommandBuilder::new("/bin/sh");
            command.args(["-c", r#"printf '%s\n' "$$"; read value"#]);
            let (send, receive) = mpsc::channel();
            let terminal = LocalTerminalSession::spawn(
                80,
                24,
                command,
                move |bytes| {
                    let _ = send.send(bytes);
                },
                |_| {},
            )
            .unwrap();

            let mut output = Vec::new();
            while !output.contains(&b'\n') {
                output.extend(receive.recv_timeout(Duration::from_secs(2)).unwrap());
            }
            let pid = String::from_utf8(output)
                .unwrap()
                .trim()
                .parse::<i32>()
                .unwrap();
            assert!(pid > 0);
            pids.push(Pid::from_raw(pid));
            drop(terminal);
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while pids.iter().any(|&pid| kill(pid, None).is_ok()) {
            assert!(
                std::time::Instant::now() < deadline,
                "a local shell was not reaped"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };

    fn observe_process(pid: u32) -> OwnedHandle {
        // Keep a handle while waiting so the result cannot be confused by PID reuse.
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        assert!(!handle.is_null(), "could not observe shell {pid}");
        unsafe { OwnedHandle::from_raw_handle(handle) }
    }

    fn assert_reaped(handle: &OwnedHandle) {
        assert_eq!(
            unsafe { WaitForSingleObject(handle.as_raw_handle(), 5_000) },
            WAIT_OBJECT_0,
            "a process was still alive after closing its terminal",
        );
    }

    #[test]
    fn conpty_keeps_input_and_resize_working_after_supervisor_registration() {
        let mut command = CommandBuilder::new("cmd.exe");
        command.args(["/d", "/q", "/c", "set /p value= && exit /b 23"]);
        let (send, receive) = mpsc::channel();
        let mut terminal = LocalTerminalSession::spawn(
            80,
            24,
            command,
            |_| {},
            move |code| {
                let _ = send.send(code);
            },
        )
        .unwrap();
        terminal.resize(100, 30).unwrap();
        terminal.write(b"finish\r\n").unwrap();
        assert_eq!(
            receive.recv_timeout(Duration::from_secs(8)).unwrap(),
            Some(23)
        );
    }

    #[test]
    fn closing_one_hundred_conpty_shells_reaps_each_child() {
        for _ in 0..100 {
            let mut command = CommandBuilder::new("cmd.exe");
            command.args(["/d", "/q", "/c", "set /p value="]);
            let terminal = LocalTerminalSession::spawn(80, 24, command, |_| {}, |_| {}).unwrap();
            let handle = observe_process(terminal.child_pid);
            drop(terminal);
            assert_reaped(&handle);
        }
    }

    #[test]
    fn closing_conpty_reaps_a_shells_descendant_process() {
        let mut command = CommandBuilder::new("powershell.exe");
        command.args([
            "-NoLogo", "-NoProfile", "-Command",
            r#"$null = [Console]::ReadLine(); $start = [Diagnostics.ProcessStartInfo]::new("$env:SystemRoot\System32\ping.exe", "-n 120 127.0.0.1"); $start.UseShellExecute = $false; $start.CreateNoWindow = $true; $child = [Diagnostics.Process]::Start($start); [Console]::WriteLine("SLOP_CHILD_PID=" + $child.Id); $child.WaitForExit()"#,
        ]);
        let (on_data, output) = mpsc::channel();
        let mut terminal = LocalTerminalSession::spawn(
            80,
            24,
            command,
            move |bytes| {
                let _ = on_data.send(bytes);
            },
            |_| {},
        )
        .unwrap();
        let shell = observe_process(terminal.child_pid);
        // Only start the descendant after the shell has been added to the job.
        terminal.write(b"start\r\n").unwrap();

        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        let mut received = Vec::new();
        let descendant = loop {
            received.extend(
                output
                    .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                    .unwrap(),
            );
            let text = String::from_utf8_lossy(&received);
            if let Some((_, response)) = text.split_once("SLOP_CHILD_PID=")
                && let Some((pid, _)) = response.split_once('\r')
            {
                break observe_process(pid.trim().parse().unwrap());
            }
        };
        drop(terminal);
        assert_reaped(&shell);
        assert_reaped(&descendant);
    }
}
