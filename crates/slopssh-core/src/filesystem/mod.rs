//! File system abstraction for local and remote operations.

pub mod archive;
pub mod local;
pub mod remote;
pub mod types;

pub use types::{DirEntry, FileAttributes, FileSystem, FileSystemError, FileType};
