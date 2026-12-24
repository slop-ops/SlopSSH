//! State shared by SSH and local terminals: exit reports, output flow control,
//! bounded input queues and opt-in latency tracing.
//!
//! Latency events are off by default. Enable them with
//! `RUST_LOG=info,slopssh::latency=trace`. They carry sizes and durations only.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use tokio::sync::{Notify, mpsc};

/// Tracing target of the latency events.
pub const LATENCY: &str = "slopssh::latency";
/// Output stops once more than this many emitted bytes are unacknowledged. All
/// of it is still shown after Ctrl+C, so it is about a frame's worth.
pub const PAUSE_ABOVE: usize = 256 * 1024;
/// Paused output resumes once fewer than this many bytes are unacknowledged.
pub const RESUME_BELOW: usize = 128 * 1024;
/// Input bytes that may wait for the shell. A single larger write is accepted
/// into an empty queue so that a big paste still goes through.
pub const INPUT_LIMIT: usize = 1024 * 1024;
const INPUT_MESSAGES: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitReason {
    /// The shell ended.
    Exited,
    /// The shell was killed by a signal.
    Signal,
    /// The SSH connection died.
    TransportLost,
    /// The channel was closed without a status.
    Closed,
}

/// Why a terminal ended, reported once after all of its output.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TerminalExit {
    pub reason: ExitReason,
    pub status: Option<u32>,
    pub signal: Option<String>,
    pub message: Option<String>,
}

impl TerminalExit {
    pub fn new(reason: ExitReason) -> Self {
        Self {
            reason,
            status: None,
            signal: None,
            message: None,
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // The guarded values stay consistent even if an emit callback panicked.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct Flow {
    unacknowledged: usize,
    paused: bool,
}

/// Gates the events of one terminal and applies acknowledgement flow control.
#[derive(Default)]
pub struct TerminalControl {
    /// Held while an event is delivered, so silencing is ordered against delivery.
    delivery: Mutex<()>,
    silenced: AtomicBool,
    flow: Mutex<Flow>,
    resumed: Notify,
    resumed_blocking: Condvar,
}

impl TerminalControl {
    /// True once no further event will be delivered.
    pub fn is_silenced(&self) -> bool {
        self.silenced.load(Ordering::Acquire)
    }

    /// Stops all events. No callback runs after this returns. Never call it from a callback.
    pub fn silence(&self) {
        self.silenced.store(true, Ordering::Release);
        drop(lock(&self.delivery));
        // Wake a producer that is waiting for acknowledgements.
        let _flow = lock(&self.flow);
        self.resumed.notify_one();
        self.resumed_blocking.notify_all();
    }

    /// Delivers one chunk of output and counts it as unacknowledged.
    pub fn output(&self, data: Vec<u8>, received: Instant, emit: impl FnOnce(Vec<u8>)) {
        let _delivery = lock(&self.delivery);
        if self.is_silenced() {
            return;
        }
        let bytes = data.len();
        {
            let mut flow = lock(&self.flow);
            flow.unacknowledged = flow.unacknowledged.saturating_add(bytes);
            flow.paused |= flow.unacknowledged > PAUSE_ABOVE;
        }
        emit(data);
        tracing::trace!(target: LATENCY, bytes, held_us = received.elapsed().as_micros() as u64, "emit");
    }

    /// Delivers the exit report once, then silences the terminal.
    pub fn exit(&self, emit: impl FnOnce()) {
        let _delivery = lock(&self.delivery);
        if !self.silenced.swap(true, Ordering::AcqRel) {
            emit();
        }
    }

    /// Records bytes the frontend has finished rendering.
    pub fn acknowledge(&self, bytes: usize) {
        let mut flow = lock(&self.flow);
        flow.unacknowledged = flow.unacknowledged.saturating_sub(bytes);
        if flow.paused && flow.unacknowledged < RESUME_BELOW {
            flow.paused = false;
            self.resumed.notify_one();
            self.resumed_blocking.notify_all();
        }
    }

    pub fn is_paused(&self) -> bool {
        !self.is_silenced() && lock(&self.flow).paused
    }

    /// Waits until output may be delivered again. Only one task may wait.
    pub async fn resumed(&self) {
        while self.is_paused() {
            self.resumed.notified().await;
        }
    }

    /// Blocking form of [`Self::resumed`] for PTY threads.
    pub fn wait_resumed(&self) {
        let flow = lock(&self.flow);
        drop(
            self.resumed_blocking
                .wait_while(flow, |flow| flow.paused && !self.is_silenced())
                .unwrap_or_else(PoisonError::into_inner),
        );
    }
}

#[derive(Debug, thiserror::Error)]
pub enum InputError {
    #[error("Terminal input queue is full. Wait for the shell to accept the earlier input")]
    Full,
    #[error("Terminal channel is closed")]
    Closed,
}

/// Input waiting to be written to a shell.
pub(crate) struct Input {
    pub data: Vec<u8>,
    queued_at: Instant,
    queued: Arc<AtomicUsize>,
}

impl Input {
    /// Records the write. The queue budget is released when the value is dropped.
    pub fn written(self, started: Instant) {
        tracing::trace!(
            target: LATENCY,
            bytes = self.data.len(),
            queued_us = started.duration_since(self.queued_at).as_micros() as u64,
            write_us = started.elapsed().as_micros() as u64,
            "channel write"
        );
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        self.queued.fetch_sub(self.data.len(), Ordering::AcqRel);
    }
}

pub(crate) struct InputSender {
    sender: mpsc::Sender<Input>,
    queued: Arc<AtomicUsize>,
}

impl InputSender {
    /// Queues input without blocking, preserving the order of calls.
    pub fn push(&self, data: Vec<u8>) -> Result<(), InputError> {
        if data.is_empty() {
            return Ok(());
        }
        let bytes = data.len();
        let before = self.queued.fetch_add(bytes, Ordering::AcqRel);
        let input = Input {
            data,
            queued_at: Instant::now(),
            queued: self.queued.clone(),
        };
        if before > 0 && before + bytes > INPUT_LIMIT {
            return Err(InputError::Full);
        }
        self.sender.try_send(input).map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => InputError::Full,
            mpsc::error::TrySendError::Closed(_) => InputError::Closed,
        })?;
        tracing::trace!(target: LATENCY, bytes, queued_bytes = before + bytes, "input enqueue");
        Ok(())
    }
}

pub(crate) fn input_queue() -> (InputSender, mpsc::Receiver<Input>) {
    let (sender, receiver) = mpsc::channel(INPUT_MESSAGES);
    let queued = Arc::default();
    (InputSender { sender, queued }, receiver)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_pauses_above_the_high_mark_and_resumes_below_the_low_mark() {
        let control = TerminalControl::default();
        let deliver = |bytes| control.output(vec![0; bytes], Instant::now(), |_| {});
        deliver(PAUSE_ABOVE);
        assert!(!control.is_paused());
        deliver(1);
        assert!(control.is_paused());
        control.acknowledge(PAUSE_ABOVE + 1 - RESUME_BELOW);
        assert!(control.is_paused(), "resume requires dropping below");
        control.acknowledge(1);
        assert!(!control.is_paused());
        control.acknowledge(usize::MAX);
        deliver(PAUSE_ABOVE + 1);
        assert!(control.is_paused(), "excess acknowledgements add no credit");
    }

    #[test]
    fn silenced_terminals_deliver_nothing_and_report_exit_once() {
        let control = TerminalControl::default();
        let mut exits = 0;
        control.exit(|| exits += 1);
        control.exit(|| exits += 1);
        control.output(vec![1], Instant::now(), |_| panic!("output after exit"));
        assert_eq!(exits, 1);

        let closed = TerminalControl::default();
        closed.silence();
        closed.exit(|| panic!("exit after close"));
    }

    #[test]
    fn input_queue_is_bounded_and_keeps_order() {
        let (sender, mut receiver) = input_queue();
        // One oversized write is allowed into an empty queue.
        sender.push(vec![1; INPUT_LIMIT + 1]).unwrap();
        assert!(matches!(sender.push(vec![2]), Err(InputError::Full)));
        assert_eq!(receiver.try_recv().unwrap().data.len(), INPUT_LIMIT + 1);
        sender.push(vec![3]).unwrap();
        sender.push(vec![4]).unwrap();
        assert_eq!(receiver.try_recv().unwrap().data, [3]);
        assert_eq!(receiver.try_recv().unwrap().data, [4]);

        for _ in 0..INPUT_MESSAGES {
            sender.push(vec![5]).unwrap();
        }
        assert!(matches!(sender.push(vec![5]), Err(InputError::Full)));
        drop(receiver);
        assert!(matches!(sender.push(vec![6]), Err(InputError::Closed)));
    }
}
