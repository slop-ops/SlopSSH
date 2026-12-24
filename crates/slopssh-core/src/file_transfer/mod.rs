//! File transfers that never damage an existing file: every write is staged
//! beside its destination and committed with a single rename.

pub mod benchmark;
pub mod commit;
pub mod editor;
pub mod endpoint;
pub mod engine;
pub mod error;
pub mod journal;
pub mod paths;
pub mod progress;
pub mod sftp;
pub mod text;
