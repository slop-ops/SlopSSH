//! Local PTY-based terminal session management.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use anyhow::Result;
use portable_pty::{CommandBuilder, ExitStatus, MasterPty, PtySize, native_pty_system};

use crate::terminal::{
    ExitReason, InputSender, LATENCY, TerminalControl, TerminalExit, input_queue,
};

/// Silence after the shell ended that counts as the end of its output, for when a
/// background process keeps the PTY open.
const DRAIN_IDLE: Duration = Duration::from_millis(200);
/// Output still forwarded after the shell ended. The PTY buffer is far smaller.
const DRAIN_LIMIT: usize = 1024 * 1024;
/// How often the shell is checked for its end. On Unix the end of its output
/// prompts a check at once, so this only matters when a background process keeps
/// the PTY open. ConPTY gives no such sign.
const STATUS_INTERVAL: Duration = Duration::from_millis(if cfg!(unix) { 500 } else { 50 });

enum PtyEvent {
    Output(Vec<u8>),
    Exit(TerminalExit),
}

enum StatusRequest {
    Check,
    Stop,
}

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
    input: InputSender,
    master: Box<dyn MasterPty + Send>,
    stop: mpsc::Sender<StatusRequest>,
    cancelled: Arc<AtomicBool>,
    /// Closing it wakes the thread that reads the PTY.
    #[cfg(unix)]
    _reading: std::io::PipeWriter,
    control: Arc<TerminalControl>,
    #[cfg(all(test, windows))]
    child_pid: u32,
}

impl LocalTerminalSession {
    /// Starts the shell. `on_exit` runs at most once, after all output, and not at
    /// all once the session is dropped or `control` is silenced.
    pub fn new(
        profile: &super::profile::ShellProfile,
        cols: u16,
        rows: u16,
        control: Arc<TerminalControl>,
        on_data: impl FnMut(Vec<u8>) + Send + 'static,
        on_exit: impl FnOnce(TerminalExit) + Send + 'static,
    ) -> Result<Self> {
        let (shell, command) = profile.command(default_shell())?;
        Self::spawn(cols, rows, command, control, on_data, on_exit)
            .map_err(|error| anyhow::anyhow!("Could not open {}: {error}", shell.display()))
    }

    fn spawn(
        cols: u16,
        rows: u16,
        command: CommandBuilder,
        control: Arc<TerminalControl>,
        on_data: impl FnMut(Vec<u8>) + Send + 'static,
        on_exit: impl FnOnce(TerminalExit) + Send + 'static,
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
        let mut writer = pair.master.take_writer()?;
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

        // A child that stops reading blocks only this thread.
        let (input, mut queued_input) = input_queue();
        std::thread::spawn(move || {
            while let Some(chunk) = queued_input.blocking_recv() {
                let started = Instant::now();
                if writer
                    .write_all(&chunk.data)
                    .and_then(|()| writer.flush())
                    .is_err()
                {
                    break;
                }
                chunk.written(started);
            }
        });

        let cancelled = Arc::new(AtomicBool::new(false));
        let stop_reading = cancelled.clone();
        // Bounded, so a paused terminal holds back the shell through the PTY.
        let (output, events) = mpsc::sync_channel(16);
        let exits = output.clone();
        let (stop, status_requests) = mpsc::channel();
        let output_ended = stop.clone();
        #[cfg(unix)]
        let (woken, reading) = std::io::pipe()?;
        std::thread::spawn(move || {
            let mut buffer = [0; 8192];
            loop {
                if stop_reading.load(Ordering::Acquire) {
                    break;
                }
                #[cfg(unix)]
                {
                    use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
                    use std::os::fd::AsFd;

                    let mut ready = [
                        PollFd::new(poll_fd.as_fd(), PollFlags::POLLIN),
                        PollFd::new(woken.as_fd(), PollFlags::POLLIN),
                    ];
                    match poll(&mut ready, PollTimeout::NONE) {
                        Err(nix::errno::Errno::EINTR) => continue,
                        Err(_) => break,
                        // The session is gone.
                        Ok(_) if ready[1].any() != Some(false) => break,
                        Ok(_) => {}
                    }
                }
                match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) => {
                        tracing::trace!(target: LATENCY, bytes = n, "output receipt");
                        // Fails after the exit report: leftover processes are drained.
                        let _ = output.send(PtyEvent::Output(buffer[..n].to_vec()));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            let _ = output_ended.send(StatusRequest::Check);
        });

        std::thread::spawn(move || {
            let mut output_ended = false;
            let exit = loop {
                match child.try_wait() {
                    Ok(Some(status)) => break exit_report(&status),
                    Err(error) => {
                        tracing::warn!(%error, "Local shell status unavailable");
                        let mut exit = TerminalExit::new(ExitReason::Exited);
                        exit.message = Some("Local shell status unavailable".into());
                        break exit;
                    }
                    Ok(None) => {}
                }
                // The output ends a moment before the shell can be reaped.
                let request = if output_ended {
                    status_requests.recv_timeout(Duration::from_millis(50))
                } else {
                    status_requests.recv_timeout(STATUS_INTERVAL)
                };
                if matches!(request, Ok(StatusRequest::Check)) {
                    output_ended = true;
                } else if !matches!(request, Err(RecvTimeoutError::Timeout)) {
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
            let _ = exits.send(PtyEvent::Exit(exit));
        });

        let gate = control.clone();
        std::thread::spawn(move || deliver(&gate, &events, on_data, on_exit));

        Ok(Self {
            input,
            master: pair.master,
            stop,
            cancelled,
            #[cfg(unix)]
            _reading: reading,
            control,
            #[cfg(all(test, windows))]
            child_pid,
        })
    }

    /// Queues input without waiting for the shell to read it.
    pub fn write(&self, data: &[u8]) -> Result<()> {
        if self.control.is_silenced() {
            anyhow::bail!("Local terminal has exited");
        }
        self.input.push(data.to_vec())?;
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

fn exit_report(status: &ExitStatus) -> TerminalExit {
    match status.signal() {
        Some(signal) => {
            let mut exit = TerminalExit::new(ExitReason::Signal);
            exit.signal = Some(signal.to_owned());
            exit
        }
        None => {
            let mut exit = TerminalExit::new(ExitReason::Exited);
            exit.status = Some(status.exit_code());
            exit
        }
    }
}

/// Forwards output under flow control and reports the exit after the last chunk.
/// Without an exit report the session was dropped, which ends both senders.
fn deliver(
    control: &TerminalControl,
    events: &Receiver<PtyEvent>,
    mut on_data: impl FnMut(Vec<u8>),
    on_exit: impl FnOnce(TerminalExit),
) {
    let mut exit = None;
    let mut drained = 0;
    while !control.is_silenced() {
        let event = if exit.is_none() {
            events.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            events.recv_timeout(DRAIN_IDLE)
        };
        match event {
            Ok(PtyEvent::Output(chunk)) => {
                let received = Instant::now();
                control.wait_resumed();
                if exit.is_some() {
                    drained += chunk.len();
                }
                control.output(chunk, received, &mut on_data);
                if drained > DRAIN_LIMIT {
                    break;
                }
            }
            Ok(PtyEvent::Exit(report)) => exit = Some(report),
            Err(_) => break,
        }
    }
    if let Some(exit) = exit {
        control.exit(|| on_exit(exit));
    }
}

impl Drop for LocalTerminalSession {
    fn drop(&mut self) {
        self.control.silence();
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
        let _ = self.stop.send(StatusRequest::Stop);
    }
}

/// The identity of one launch. It gates that terminal's events from the moment
/// the ID is reserved.
#[derive(Clone, Default)]
pub struct TerminalLaunch(Arc<TerminalControl>);

impl TerminalLaunch {
    pub fn is_cancelled(&self) -> bool {
        self.0.is_silenced()
    }

    pub fn control(&self) -> Arc<TerminalControl> {
        self.0.clone()
    }

    fn cancel(&self) {
        self.0.silence();
    }
}

struct TerminalSlot {
    launch: TerminalLaunch,
    session: Option<LocalTerminalSession>,
    /// A resize that arrived while the shell was still starting.
    pending_size: Option<(u16, u16)>,
}

#[derive(Default)]
pub struct LocalTerminalManager {
    sessions: HashMap<String, TerminalSlot>,
}

impl LocalTerminalManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reserves an ID. The ID of an exited terminal can be used again.
    pub fn reserve(&mut self, session_id: String) -> Result<TerminalLaunch> {
        if let Some(slot) = self.sessions.get(&session_id) {
            if !slot.launch.is_cancelled() {
                anyhow::bail!("Local terminal is already open or starting");
            }
            if let Some(exited) = self.remove(&session_id) {
                // Closing a PTY can block on Windows.
                std::thread::spawn(move || drop(exited));
            }
        }
        let launch = TerminalLaunch::default();
        self.sessions.insert(
            session_id,
            TerminalSlot {
                launch: launch.clone(),
                session: None,
                pending_size: None,
            },
        );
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
        if let Some((cols, rows)) = slot.pending_size.take()
            && let Err(error) = session.resize(cols, rows)
        {
            tracing::warn!(%error, "Could not resize the new local terminal");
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

    pub fn write(&self, session_id: &str, data: &[u8]) -> Result<()> {
        self.sessions
            .get(session_id)
            .and_then(|slot| slot.session.as_ref())
            .ok_or_else(|| anyhow::anyhow!("Local terminal session is not open"))?
            .write(data)
    }

    pub fn resize(&mut self, session_id: &str, cols: u16, rows: u16) -> Result<()> {
        let slot = self
            .sessions
            .get_mut(session_id)
            .ok_or_else(|| anyhow::anyhow!("Local terminal session is not open"))?;
        match &slot.session {
            Some(session) => session.resize(cols, rows),
            None => {
                slot.pending_size = Some((cols, rows));
                Ok(())
            }
        }
    }

    pub fn acknowledge(&self, session_id: &str, bytes: usize) {
        if let Some(slot) = self.sessions.get(session_id) {
            slot.launch.0.acknowledge(bytes);
        }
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
    use crate::terminal::PAUSE_ABOVE;

    fn start(
        command: CommandBuilder,
        on_data: impl FnMut(Vec<u8>) + Send + 'static,
        on_exit: impl FnOnce(TerminalExit) + Send + 'static,
    ) -> LocalTerminalSession {
        LocalTerminalSession::spawn(80, 24, command, Arc::default(), on_data, on_exit).unwrap()
    }

    enum Event {
        Output(Vec<u8>),
        Exit(TerminalExit),
    }

    fn shell(script: &str) -> (LocalTerminalSession, mpsc::Receiver<Event>) {
        let mut command = CommandBuilder::new("/bin/sh");
        command.args(["-c", script]);
        let (events, received) = mpsc::channel();
        let exits = events.clone();
        let terminal = start(
            command,
            move |bytes| {
                let _ = events.send(Event::Output(bytes));
            },
            move |exit| {
                let _ = exits.send(Event::Exit(exit));
            },
        );
        (terminal, received)
    }

    /// Reads until nothing arrives for `quiet`, returning the output and any exit.
    fn read_events(
        events: &mpsc::Receiver<Event>,
        quiet: Duration,
        mut acknowledge: impl FnMut(usize),
    ) -> (Vec<u8>, Option<TerminalExit>) {
        let mut output = Vec::new();
        while let Ok(event) = events.recv_timeout(quiet) {
            match event {
                Event::Output(bytes) => {
                    acknowledge(bytes.len());
                    output.extend(bytes);
                }
                Event::Exit(exit) => return (output, Some(exit)),
            }
        }
        (output, None)
    }

    #[test]
    fn output_pauses_without_acknowledgements_and_resumes_byte_exact() {
        const BYTES: usize = 6 * 1024 * 1024;
        let (terminal, events) = shell(&format!("head -c {BYTES} /dev/zero"));
        let quiet = Duration::from_millis(600);
        let (first, exit) = read_events(&events, quiet, |_| {});
        assert!(exit.is_none(), "exit must wait for the paused output");
        assert!(first.len() > PAUSE_ABOVE);
        assert!(first.len() <= PAUSE_ABOVE + 8192);

        terminal.control.acknowledge(first.len());
        let control = terminal.control.clone();
        let (rest, exit) = read_events(&events, Duration::from_secs(10), |bytes| {
            control.acknowledge(bytes)
        });
        assert_eq!(exit.unwrap().status, Some(0));
        assert_eq!(first.len() + rest.len(), BYTES);
        assert!(first.iter().chain(&rest).all(|&byte| byte == 0));
        assert!(terminal.write(b"late").is_err());
    }

    #[test]
    fn closing_a_paused_terminal_is_prompt_and_silent() {
        let (terminal, events) = shell("cat /dev/zero");
        read_events(&events, Duration::from_millis(600), |_| {});
        assert!(terminal.control.is_paused());
        terminal.write(b"input is still accepted").unwrap();
        terminal.resize(90, 20).unwrap();

        let started = Instant::now();
        drop(terminal);
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(events.recv_timeout(Duration::from_secs(2)).is_err());
    }

    #[test]
    fn exit_follows_output_even_when_a_background_process_keeps_the_pty() {
        let (_terminal, events) = shell("sleep 30 & echo last-words; exit 4");
        let (output, exit) = read_events(&events, Duration::from_secs(5), |_| {});
        assert!(String::from_utf8_lossy(&output).contains("last-words"));
        assert_eq!(exit.unwrap().status, Some(4));
        assert!(events.recv_timeout(Duration::from_millis(500)).is_err());
    }

    #[test]
    fn a_signalled_shell_reports_the_signal() {
        let (_terminal, events) = shell("kill -TERM $$");
        let (_, exit) = read_events(&events, Duration::from_secs(5), |_| {});
        let exit = exit.unwrap();
        assert_eq!(exit.reason, ExitReason::Signal);
        assert!(exit.signal.is_some());
        assert_eq!(exit.status, None);
    }

    #[test]
    fn an_exited_terminal_id_can_be_reused() {
        let mut manager = LocalTerminalManager::new();
        let launch = manager.reserve("tab".into()).unwrap();
        assert!(manager.reserve("tab".into()).is_err());
        launch.control().exit(|| {});
        let next = manager.reserve("tab".into()).unwrap();
        assert!(!next.is_cancelled());
    }

    #[test]
    fn a_resize_during_launch_applies_to_the_new_shell() {
        let mut manager = LocalTerminalManager::new();
        let launch = manager.reserve("tab".into()).unwrap();
        manager.resize("tab", 123, 45).unwrap();
        let mut command = CommandBuilder::new("/bin/sh");
        command.args(["-c", "read go; stty size"]);
        let (send, output) = mpsc::channel();
        let terminal = LocalTerminalSession::spawn(
            80,
            24,
            command,
            launch.control(),
            move |bytes| {
                let _ = send.send(bytes);
            },
            |_| {},
        )
        .unwrap();
        assert!(manager.complete("tab", &launch, terminal).is_ok());
        manager.write("tab", b"\n").unwrap();
        let mut seen = String::new();
        while !seen.contains("45 123") {
            let bytes = output.recv_timeout(Duration::from_secs(3)).unwrap();
            seen.push_str(&String::from_utf8_lossy(&bytes));
        }
    }

    #[test]
    fn local_pty_reports_the_real_exit_status() {
        let mut command = CommandBuilder::new("/bin/sh");
        command.args(["-c", "read value; exit 23"]);
        let (exit, status) = mpsc::channel();
        let terminal = start(
            command,
            |_| {},
            move |report| {
                let _ = exit.send(report);
            },
        );

        terminal.resize(100, 30).unwrap();
        terminal
            .write(
                b"finish
",
            )
            .unwrap();
        let report = status.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(report.reason, ExitReason::Exited);
        assert_eq!(report.status, Some(23));
    }

    #[test]
    fn closing_an_idle_local_pty_does_not_wait_for_output() {
        let mut command = CommandBuilder::new("/bin/sh");
        command.args(["-c", "read value"]);
        let terminal = start(command, |_| {}, |_| {});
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
            let terminal = start(
                command,
                move |bytes| {
                    let _ = send.send(bytes);
                },
                |_| {},
            );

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

    /// ConPTY asks for the cursor position and starts nothing before the answer,
    /// which xterm.js gives in the app.
    fn answer_cursor_query(terminal: &LocalTerminalSession, output: &Receiver<Vec<u8>>) {
        let mut received = Vec::new();
        while !received.windows(4).any(|bytes| bytes == b"\x1b[6n") {
            received.extend(
                output
                    .recv_timeout(Duration::from_secs(10))
                    .expect("ConPTY did not ask for the cursor position"),
            );
        }
        terminal.write(b"\x1b[1;1R").unwrap();
    }

    #[test]
    fn conpty_keeps_input_and_resize_working_after_supervisor_registration() {
        let mut command = CommandBuilder::new("cmd.exe");
        command.args(["/d", "/q", "/c", "set /p value= && exit /b 23"]);
        let (on_data, output) = mpsc::channel();
        let (send, receive) = mpsc::channel();
        let terminal = LocalTerminalSession::spawn(
            80,
            24,
            command,
            Arc::default(),
            move |bytes| {
                let _ = on_data.send(bytes);
            },
            move |report| {
                let _ = send.send(report);
            },
        )
        .unwrap();
        answer_cursor_query(&terminal, &output);
        terminal.resize(100, 30).unwrap();
        terminal.write(b"finish\r\n").unwrap();
        let report = receive.recv_timeout(Duration::from_secs(20)).unwrap();
        assert_eq!(report.status, Some(23));
    }

    #[test]
    fn closing_one_hundred_conpty_shells_reaps_each_child() {
        for _ in 0..100 {
            let mut command = CommandBuilder::new("cmd.exe");
            command.args(["/d", "/q", "/c", "set /p value="]);
            let terminal =
                LocalTerminalSession::spawn(80, 24, command, Arc::default(), |_| {}, |_| {})
                    .unwrap();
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
        let terminal = LocalTerminalSession::spawn(
            80,
            24,
            command,
            Arc::default(),
            move |bytes| {
                let _ = on_data.send(bytes);
            },
            |_| {},
        )
        .unwrap();
        let shell = observe_process(terminal.child_pid);
        answer_cursor_query(&terminal, &output);
        // Only start the descendant after the shell has been added to the job.
        terminal.write(b"start\r\n").unwrap();

        let deadline = std::time::Instant::now() + Duration::from_secs(30);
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
