//! SSH shell channels. One task per shell forwards output, input and resizes
//! independently, so a blocked write never stops reads.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use russh::client::{Handle, Msg};
use russh::{Channel, ChannelMsg, ChannelOpenFailure, ChannelReadHalf, ChannelWriteHalf, Sig};
use tokio::sync::{mpsc, watch};

use super::connection::{ClientHandler, SshError};
use crate::terminal::{ExitReason, Input, LATENCY, TerminalControl, TerminalExit, input_queue};

/// Output kept while the frontend is behind. Once this is full the channel is no
/// longer read, so its SSH window closes and only this shell waits. All of it is
/// still shown after Ctrl+C, so it is small.
const BACKLOG_LIMIT: usize = 64 * 1024;
/// The most output delivered at once. russh joins packets that arrive together.
const MAX_PIECE: usize = 32 * 1024;

#[cfg(unix)]
pub(crate) type X11 = Option<Arc<super::x11::X11Display>>;
#[cfg(not(unix))]
pub(crate) type X11 = ();

/// Opens a session channel, reporting a refusal as [`SshError::ChannelLimit`].
pub async fn open_session_channel(
    handle: &Handle<ClientHandler>,
) -> Result<Channel<Msg>, SshError> {
    let mut attempts = 0;
    loop {
        match handle.channel_open_session().await {
            Ok(channel) => return Ok(channel),
            Err(russh::Error::ChannelOpenFailure(
                ChannelOpenFailure::ConnectFailed
                | ChannelOpenFailure::ResourceShortage
                | ChannelOpenFailure::AdministrativelyProhibited,
            )) => {
                // Servers release closed sessions asynchronously, so retry briefly.
                if attempts == 3 {
                    return Err(SshError::ChannelLimit);
                }
                attempts += 1;
                tokio::time::sleep(Duration::from_millis(150 * attempts)).await;
            }
            Err(error) => return Err(SshError::ChannelError(error.to_string())),
        }
    }
}

/// The registry's side of a shell: everything here returns without waiting.
pub(crate) struct ShellHandle {
    pub input: crate::terminal::InputSender,
    pub resize: watch::Sender<(u16, u16)>,
    /// Ends the channel. Silence `control` first to also suppress the exit report.
    pub end: watch::Sender<bool>,
    pub control: Arc<TerminalControl>,
}

/// The channel task's side of a shell. Input and resizes queue while it opens.
pub(crate) struct ShellIo {
    input: mpsc::Receiver<Input>,
    resize: watch::Receiver<(u16, u16)>,
    end: watch::Receiver<bool>,
    pub control: Arc<TerminalControl>,
}

pub(crate) fn shell_queue(cols: u16, rows: u16) -> (ShellHandle, ShellIo) {
    let (input, input_receiver) = input_queue();
    let (resize, resize_receiver) = watch::channel((cols, rows));
    let (end, end_receiver) = watch::channel(false);
    let control = Arc::new(TerminalControl::default());
    (
        ShellHandle {
            input,
            resize,
            end,
            control: control.clone(),
        },
        ShellIo {
            input: input_receiver,
            resize: resize_receiver,
            end: end_receiver,
            control,
        },
    )
}

/// Fails harmlessly when the server closed first or the connection is gone.
async fn close_channel(channel: &Channel<Msg>) {
    let _ = channel.eof().await;
    let _ = channel.close().await;
}

async fn request_shell(
    channel: &Channel<Msg>,
    size: (u16, u16),
    x11: &X11,
) -> Result<(), SshError> {
    channel
        .request_pty(
            false,
            "xterm-256color",
            size.0.into(),
            size.1.into(),
            0,
            0,
            &[],
        )
        .await
        .map_err(|e| SshError::ChannelError(format!("PTY request failed: {e}")))?;

    #[cfg(unix)]
    if let Some(display) = x11 {
        // Before the request, so that no channel it causes can arrive first.
        display.mark_requested();
        channel
            .request_x11(
                false,
                false,
                display.auth_protocol(),
                display.request_cookie(),
                display.screen_number,
            )
            .await
            .map_err(|e| SshError::ChannelError(format!("X11 request failed: {e}")))?;
    }
    #[cfg(not(unix))]
    let () = *x11;

    channel
        .request_shell(true)
        .await
        .map_err(|e| SshError::ChannelError(format!("Shell request failed: {e}")))
}

/// Opens the channel for a queued shell. A shell closed meanwhile leaves no channel.
pub(crate) async fn open_channel(
    handle: &Handle<ClientHandler>,
    x11: &X11,
    io: &mut ShellIo,
) -> Result<Channel<Msg>, SshError> {
    let cancelled = || SshError::ChannelError("Terminal was closed while opening".into());
    // Not raced against `end`: dropping a half-open request would strand the channel.
    let channel = open_session_channel(handle).await?;
    if *io.end.borrow() {
        close_channel(&channel).await;
        return Err(cancelled());
    }
    let size = *io.resize.borrow_and_update();
    let requested = request_shell(&channel, size, x11).await;
    let requested = requested.and_then(|()| {
        if *io.end.borrow() {
            Err(cancelled())
        } else {
            Ok(())
        }
    });
    match requested {
        Ok(()) => Ok(channel),
        Err(error) => {
            close_channel(&channel).await;
            Err(error)
        }
    }
}

/// Runs an open shell until it ends, then reports the exit unless it was silenced.
pub(crate) async fn run_shell(
    handle: Arc<Handle<ClientHandler>>,
    channel: Channel<Msg>,
    mut io: ShellIo,
    mut on_output: impl FnMut(Vec<u8>),
    on_exit: impl FnOnce(TerminalExit),
) {
    let (mut read, write) = channel.split();
    let control = io.control.clone();
    let exit = tokio::select! {
        // Input goes first so that a flood of output cannot starve it.
        biased;
        _ = io.end.wait_for(|end| *end) => TerminalExit::new(ExitReason::Closed),
        () = forward_input(&write, &mut io.input) => TerminalExit::new(ExitReason::Closed),
        () = forward_resize(&write, &mut io.resize) => TerminalExit::new(ExitReason::Closed),
        exit = forward_output(&mut read, &handle, &control, &mut on_output) => exit,
    };
    // Dropping the receiver releases a connection that waits on this channel.
    drop(read);
    // Writes fail from here on.
    drop(io);
    control.exit(|| on_exit(exit));
    if !handle.is_closed() {
        // Fails harmlessly when the server closed first.
        let _ = write.eof().await;
        let _ = write.close().await;
    }
}

async fn forward_input(write: &ChannelWriteHalf<Msg>, input: &mut mpsc::Receiver<Input>) {
    while let Some(chunk) = input.recv().await {
        let started = Instant::now();
        if write.data(chunk.data.as_slice()).await.is_err() {
            break;
        }
        chunk.written(started);
    }
    // The output side decides how the shell ended.
    std::future::pending().await
}

async fn forward_resize(write: &ChannelWriteHalf<Msg>, resize: &mut watch::Receiver<(u16, u16)>) {
    // Only the latest size is kept, so bursts are coalesced.
    while resize.changed().await.is_ok() {
        let (cols, rows) = *resize.borrow_and_update();
        if write
            .window_change(cols.into(), rows.into(), 0, 0)
            .await
            .is_err()
        {
            break;
        }
    }
    std::future::pending().await
}

fn signal_name(signal: Sig) -> String {
    match signal {
        Sig::Custom(name) => name,
        known => format!("{known:?}"),
    }
}

async fn forward_output(
    read: &mut ChannelReadHalf,
    handle: &Handle<ClientHandler>,
    control: &TerminalControl,
    on_output: &mut impl FnMut(Vec<u8>),
) -> TerminalExit {
    let mut backlog = VecDeque::new();
    let mut buffered = 0;
    let mut exit = TerminalExit::new(ExitReason::Closed);
    let mut open = true;
    loop {
        while !control.is_paused()
            && let Some((data, received)) = backlog.pop_front()
        {
            let data: Vec<u8> = data;
            buffered -= data.len();
            control.output(data, received, &mut *on_output);
        }
        if !open && backlog.is_empty() {
            return exit;
        }
        tokio::select! {
            message = read.wait(), if open && buffered < BACKLOG_LIMIT => match message {
                Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                    tracing::trace!(target: LATENCY, bytes = data.len(), "output receipt");
                    buffered += data.len();
                    let received = Instant::now();
                    // Pausing takes effect between pieces, so none may be large.
                    backlog.extend(data.chunks(MAX_PIECE).map(|piece| (piece.to_vec(), received)));
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => {
                    exit.reason = ExitReason::Exited;
                    exit.status = Some(exit_status);
                }
                Some(ChannelMsg::ExitSignal { signal_name: signal, error_message, .. }) => {
                    exit.reason = ExitReason::Signal;
                    exit.signal = Some(signal_name(signal));
                    exit.message = Some(error_message).filter(|message| !message.is_empty());
                }
                Some(ChannelMsg::Failure) => {
                    exit.message = Some("The server refused to start a shell".into());
                    open = false;
                }
                Some(ChannelMsg::Close) | None => {
                    open = false;
                    // russh closes the connection's queue before dropping its channels.
                    if exit.reason == ExitReason::Closed && handle.is_closed() {
                        exit.reason = ExitReason::TransportLost;
                    }
                }
                // Exit status may still follow EOF.
                Some(_) => {}
            },
            () = control.resumed(), if !backlog.is_empty() => {}
        }
    }
}
