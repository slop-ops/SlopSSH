//! Transfer progress types and status definitions.

use serde::{Deserialize, Serialize};

use super::error::ErrorKind;

/// Direction of a file transfer.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum TransferDirection {
    /// Uploading from local to remote.
    Upload,
    /// Downloading from remote to local.
    Download,
}

/// Current status of a file transfer.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum TransferStatus {
    /// Waiting for a free slot on its host.
    Queued,
    /// Copying into the staged file.
    Running,
    /// Cancellation was requested and the staged file is being removed.
    Cancelling,
    /// Cancelled; the destination was not touched.
    Cancelled,
    /// Failed with an error; see the error message.
    Failed,
    /// The staged file replaced the destination.
    Committed,
}

impl TransferStatus {
    /// Whether the transfer can no longer change without a retry.
    pub fn is_final(&self) -> bool {
        matches!(self, Self::Cancelled | Self::Failed | Self::Committed)
    }
}

/// Strategy for handling file name conflicts during transfer.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum ConflictResolution {
    /// Overwrite the existing file.
    Overwrite,
    /// Skip the file without transferring.
    Skip,
    /// Transfer with a renamed filename.
    Rename,
    /// Ask the user what to do: an existing destination fails the transfer.
    Prompt,
}

/// Identity of a file as it was shown to the user or captured at staging.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Stamp {
    pub size: u64,
    /// Milliseconds since the Unix epoch (whole seconds for remote files).
    pub modified_ms: u64,
}

/// Describes a requested file transfer operation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferRequest {
    /// Unique transfer identifier.
    pub id: String,
    /// Associated SSH session identifier.
    pub session_id: String,
    /// Upload or download direction.
    pub direction: TransferDirection,
    /// Source file path.
    pub source_path: String,
    /// Destination file path.
    pub dest_path: String,
    /// Expected file size in bytes.
    pub file_size: u64,
    /// How to handle name conflicts.
    pub conflict_resolution: ConflictResolution,
    /// The destination the user approved overwriting.
    #[serde(default)]
    pub expected: Option<Stamp>,
}

/// Tracks the real-time progress of a file transfer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferProgress {
    /// Transfer identifier.
    pub id: String,
    /// Bytes transferred so far.
    pub bytes_transferred: u64,
    /// Total bytes to transfer.
    pub total_bytes: u64,
    /// Current transfer status.
    pub status: TransferStatus,
    /// Error message if the transfer failed.
    pub error: Option<String>,
    /// Current transfer speed in bytes per second.
    pub speed_bps: f64,
    #[serde(default)]
    pub error_kind: Option<ErrorKind>,
    #[serde(default)]
    pub session_id: String,
    #[serde(default = "default_direction")]
    pub direction: TransferDirection,
    #[serde(default)]
    pub source_path: String,
    /// The destination; updated to the final name once committed.
    #[serde(default)]
    pub dest_path: String,
    /// Increases with every change so that late events can be discarded.
    #[serde(default)]
    pub seq: u64,
}

fn default_direction() -> TransferDirection {
    TransferDirection::Upload
}

impl TransferProgress {
    /// Creates a new progress tracker in `Queued` state.
    pub fn new(id: String, total_bytes: u64) -> Self {
        Self {
            id,
            bytes_transferred: 0,
            total_bytes,
            status: TransferStatus::Queued,
            error: None,
            speed_bps: 0.0,
            error_kind: None,
            session_id: String::new(),
            direction: default_direction(),
            source_path: String::new(),
            dest_path: String::new(),
            seq: 0,
        }
    }

    /// Returns the completion percentage (0–100).
    pub fn percent(&self) -> f64 {
        if self.total_bytes == 0 {
            return 100.0;
        }
        (self.bytes_transferred as f64 / self.total_bytes as f64) * 100.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_transfer_progress_new() {
        let p = TransferProgress::new("t1".to_string(), 1024);
        assert_eq!(p.id, "t1");
        assert_eq!(p.bytes_transferred, 0);
        assert_eq!(p.total_bytes, 1024);
        assert_eq!(p.status, TransferStatus::Queued);
        assert!(p.error.is_none());
        assert_eq!(p.speed_bps, 0.0);
    }

    #[test]
    fn test_percent_zero_total() {
        let p = TransferProgress::new("t1".to_string(), 0);
        assert_eq!(p.percent(), 100.0);
    }

    #[test]
    fn test_percent_half() {
        let mut p = TransferProgress::new("t1".to_string(), 1000);
        p.bytes_transferred = 500;
        assert_eq!(p.percent(), 50.0);
    }

    #[test]
    fn test_percent_full() {
        let mut p = TransferProgress::new("t1".to_string(), 1000);
        p.bytes_transferred = 1000;
        assert_eq!(p.percent(), 100.0);
    }

    #[test]
    fn test_percent_partial() {
        let mut p = TransferProgress::new("t1".to_string(), 200);
        p.bytes_transferred = 1;
        let pct = p.percent();
        assert!(pct > 0.0 && pct < 1.0);
    }

    #[test]
    fn test_transfer_status_equality() {
        assert_eq!(TransferStatus::Queued, TransferStatus::Queued);
        assert_ne!(TransferStatus::Queued, TransferStatus::Running);
        assert_ne!(TransferStatus::Failed, TransferStatus::Cancelled);
    }

    #[test]
    fn test_transfer_direction_equality() {
        assert_eq!(TransferDirection::Upload, TransferDirection::Upload);
        assert_eq!(TransferDirection::Download, TransferDirection::Download);
        assert_ne!(TransferDirection::Upload, TransferDirection::Download);
    }

    #[test]
    fn test_conflict_resolution_variants() {
        assert_eq!(ConflictResolution::Overwrite, ConflictResolution::Overwrite);
        assert_eq!(ConflictResolution::Skip, ConflictResolution::Skip);
        assert_eq!(ConflictResolution::Rename, ConflictResolution::Rename);
        assert_eq!(ConflictResolution::Prompt, ConflictResolution::Prompt);
        assert_ne!(ConflictResolution::Overwrite, ConflictResolution::Skip);
    }

    #[test]
    fn test_transfer_progress_serialize_deserialize() {
        let mut p = TransferProgress::new("t1".to_string(), 1024);
        p.bytes_transferred = 512;
        p.status = TransferStatus::Running;
        p.speed_bps = 1234.5;
        let json = serde_json::to_string(&p).unwrap();
        let parsed: TransferProgress = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.id, "t1");
        assert_eq!(parsed.bytes_transferred, 512);
        assert_eq!(parsed.total_bytes, 1024);
        assert_eq!(parsed.status, TransferStatus::Running);
        assert_eq!(parsed.speed_bps, 1234.5);
    }

    #[test]
    fn test_transfer_status_serialize_deserialize() {
        for status in [
            TransferStatus::Queued,
            TransferStatus::Running,
            TransferStatus::Committed,
            TransferStatus::Failed,
            TransferStatus::Cancelled,
        ] {
            let json = serde_json::to_string(&status).unwrap();
            let parsed: TransferStatus = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed, status);
        }
    }

    #[test]
    fn test_transfer_direction_serialize_deserialize() {
        let json = serde_json::to_string(&TransferDirection::Upload).unwrap();
        assert!(json.contains("Upload"));
        let json = serde_json::to_string(&TransferDirection::Download).unwrap();
        assert!(json.contains("Download"));
    }

    #[test]
    fn test_transfer_progress_with_error() {
        let mut p = TransferProgress::new("t1".to_string(), 100);
        p.status = TransferStatus::Failed;
        p.error = Some("connection reset".to_string());
        assert_eq!(p.error.as_deref(), Some("connection reset"));
        assert_eq!(p.status, TransferStatus::Failed);
    }

    #[test]
    fn test_transfer_request_fields() {
        let req = TransferRequest {
            id: "r1".to_string(),
            session_id: "s1".to_string(),
            direction: TransferDirection::Download,
            source_path: "/remote/file.txt".to_string(),
            dest_path: "/local/file.txt".to_string(),
            file_size: 4096,
            conflict_resolution: ConflictResolution::Overwrite,
            expected: None,
        };
        assert_eq!(req.id, "r1");
        assert_eq!(req.session_id, "s1");
        assert_eq!(req.direction, TransferDirection::Download);
        assert_eq!(req.file_size, 4096);
    }
}
