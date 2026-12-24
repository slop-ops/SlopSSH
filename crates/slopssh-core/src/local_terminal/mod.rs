//! Local terminal sessions using the system PTY.

pub mod profile;
pub mod pty;

pub use pty::LocalTerminalManager;

#[cfg(windows)]
mod windows_job;
