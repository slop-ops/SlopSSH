//! The transfer queue: registration, per-host concurrency, cancellation, retry
//! and exactly one final state per attempt.

use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};

use super::commit::{self, Staged};
use super::endpoint::{Endpoint, Kind, Local, Meta, Result, missing};
use super::error::{ErrorKind, TransferError};
use super::journal::{Journal, Owner};
use super::progress::{
    ConflictResolution, Stamp, TransferDirection, TransferProgress, TransferRequest, TransferStatus,
};
use super::sftp::{Connector, REQUEST_TIMEOUT, Remote};

/// Transfers that may run at the same time against one host.
pub const DEFAULT_PER_HOST: usize = 2;
/// The most the limit can be raised to.
pub const MAX_PER_HOST: usize = 16;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// Receives every change; compare `seq` to discard late deliveries.
pub type Observer = Arc<dyn Fn(&TransferProgress) + Send + Sync>;

pub struct NewTransfer {
    pub request: TransferRequest,
    /// Transfers with the same key share one concurrency limit.
    pub host: String,
    pub connector: Arc<dyn Connector>,
    pub observer: Observer,
    /// The source is a private temporary file to delete once no longer needed.
    pub temporary_source: bool,
}

struct Job {
    new: NewTransfer,
    progress: TransferProgress,
    cancel: watch::Sender<bool>,
    /// Set once the final rename may run; cancellation is refused from then on.
    committing: bool,
    /// The user accepted a copy of a file that may still be growing.
    snapshot: bool,
    attempt: u32,
}

impl Job {
    fn changed(&mut self) -> (TransferProgress, Observer) {
        self.progress.seq += 1;
        (self.progress.clone(), self.new.observer.clone())
    }

    fn remove_temporary_source(&self) {
        if self.new.temporary_source {
            remove_temporary(&PathBuf::from(&self.new.request.source_path));
        }
    }
}

fn remove_temporary(path: &std::path::Path) {
    if let Err(error) = std::fs::remove_file(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(%error, "Could not remove a temporary upload file");
    }
}

struct Shared {
    /// In submission order. Never held across an await.
    jobs: Mutex<Vec<Job>>,
    slots: Mutex<Slots>,
    journal: Arc<Journal>,
    timeout: Duration,
}

/// The per-host limit. One semaphore per host keeps the queue in order when the
/// limit changes.
struct Slots {
    per_host: usize,
    hosts: HashMap<String, HostSlots>,
}

struct HostSlots {
    free: Arc<Semaphore>,
    /// Permits in use that must not be handed out again after a lower limit.
    surplus: usize,
}

/// A place in a host's queue, given back when dropped.
struct Slot<'a> {
    shared: &'a Shared,
    host: String,
    permit: Option<OwnedSemaphorePermit>,
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        let mut slots = lock(&self.shared.slots);
        if let Some(host) = slots.hosts.get_mut(&self.host)
            && host.surplus > 0
            && let Some(permit) = self.permit.take()
        {
            host.surplus -= 1;
            permit.forget();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

impl Shared {
    /// Applies a change to the current attempt of a job and reports it.
    fn update(&self, id: &str, attempt: u32, change: impl FnOnce(&mut TransferProgress)) {
        let report = {
            let mut jobs = lock(&self.jobs);
            jobs.iter_mut()
                .find(|job| job.progress.id == id && job.attempt == attempt)
                .filter(|job| !job.progress.status.is_final())
                .map(|job| {
                    change(&mut job.progress);
                    job.changed()
                })
        };
        if let Some((progress, observer)) = report {
            observer(&progress);
        }
    }

    fn begin_commit(&self, id: &str, attempt: u32) -> bool {
        let mut jobs = lock(&self.jobs);
        match jobs
            .iter_mut()
            .find(|job| job.progress.id == id && job.attempt == attempt)
        {
            Some(job) if !*job.cancel.borrow() => {
                job.committing = true;
                true
            }
            _ => false,
        }
    }

    /// Records the outcome of an attempt. Later calls for it are ignored.
    fn finish(&self, id: &str, attempt: u32, outcome: Result<String>) {
        let report = {
            let mut jobs = lock(&self.jobs);
            let Some(job) = jobs
                .iter_mut()
                .find(|job| job.progress.id == id && job.attempt == attempt)
                .filter(|job| !job.progress.status.is_final())
            else {
                return;
            };
            let cancel_requested = *job.cancel.borrow() && !job.committing;
            job.progress.speed_bps = 0.0;
            match outcome {
                Ok(path) => {
                    job.progress.status = TransferStatus::Committed;
                    job.progress.dest_path = path;
                    job.progress.bytes_transferred = job.progress.total_bytes;
                    job.remove_temporary_source();
                }
                Err(error) if cancel_requested || error.kind == ErrorKind::Cancelled => {
                    job.progress.status = TransferStatus::Cancelled;
                }
                Err(error) => {
                    job.progress.status = if error.kind == ErrorKind::Skipped {
                        TransferStatus::Cancelled
                    } else {
                        TransferStatus::Failed
                    };
                    job.progress.error_kind = Some(error.kind);
                    job.progress.error = Some(error.message);
                }
            }
            job.changed()
        };
        let (progress, observer) = report;
        tracing::info!(transfer_id = %progress.id, status = ?progress.status, "Transfer finished");
        observer(&progress);
    }
}

/// Runs `work` unless cancellation is requested first.
async fn cancellable<T>(
    cancel: &mut watch::Receiver<bool>,
    work: impl Future<Output = Result<T>>,
) -> Result<T> {
    tokio::select! {
        biased;
        () = async { let _ = cancel.wait_for(|cancel| *cancel).await; } => {
            Err(TransferError::cancelled())
        }
        result = work => result,
    }
}

async fn copy(
    source: &dyn Endpoint,
    path: &str,
    meta: Meta,
    staged: &mut Staged<'_>,
    snapshot: bool,
    progress: impl Fn(u64, f64) + Send + Sync,
) -> Result<()> {
    let mut reader = source.open_read(path, meta.size).await?;
    let started = Instant::now();
    let mut reported = Instant::now();
    // A snapshot ends at the size seen at open, however much is appended.
    while !(snapshot && staged.written() >= meta.size)
        && let Some(mut chunk) = reader.next().await?
    {
        if snapshot {
            let room = meta.size - staged.written();
            chunk.truncate(usize::try_from(room).unwrap_or(usize::MAX));
        }
        staged.write(chunk).await?;
        if reported.elapsed() >= PROGRESS_INTERVAL {
            reported = Instant::now();
            let speed = staged.written() as f64 / started.elapsed().as_secs_f64().max(0.001);
            progress(staged.written(), speed);
        }
    }
    drop(reader);
    let after = source.stat(path).await?;
    let problem = if snapshot {
        let complete = staged.written() == meta.size;
        (!complete || after.is_none_or(|after| after.size < meta.size)).then_some("shrank")
    } else {
        // Pseudo files report a size of zero; anything else must match exactly.
        let unchanged = after.is_some_and(|after| after.stamp() == meta.stamp())
            && (meta.size == 0 || staged.written() == meta.size);
        (!unchanged).then_some("changed")
    };
    if let Some(problem) = problem {
        return Err(TransferError::new(
            ErrorKind::SourceChanged,
            format!("{path} {problem} while it was being copied"),
        ));
    }
    staged.seal().await?;
    progress(staged.written(), 0.0);
    Ok(())
}

async fn run(shared: &Shared, id: &str, attempt: u32) -> Result<String> {
    let (request, host, connector, mut cancel, snapshot) = {
        let jobs = lock(&shared.jobs);
        let job = jobs
            .iter()
            .find(|job| job.progress.id == id && job.attempt == attempt)
            .ok_or_else(TransferError::cancelled)?;
        (
            job.new.request.clone(),
            job.new.host.clone(),
            job.new.connector.clone(),
            job.cancel.subscribe(),
            job.snapshot,
        )
    };
    let free = {
        let mut slots = lock(&shared.slots);
        let per_host = slots.per_host;
        slots
            .hosts
            .entry(host.clone())
            .or_insert_with(|| HostSlots {
                free: Arc::new(Semaphore::new(per_host)),
                surplus: 0,
            })
            .free
            .clone()
    };
    let permit = cancellable(&mut cancel, async {
        free.acquire_owned()
            .await
            .map_err(|error| TransferError::other(error.to_string()))
    })
    .await?;
    let _slot = Slot {
        shared,
        host: host.clone(),
        permit: Some(permit),
    };
    shared.update(id, attempt, |progress| {
        if progress.status == TransferStatus::Queued {
            progress.status = TransferStatus::Running;
        }
    });

    let remote = cancellable(
        &mut cancel,
        Remote::connect(connector.as_ref(), shared.timeout),
    )
    .await?;
    let (source, destination): (&dyn Endpoint, &dyn Endpoint) = match request.direction {
        TransferDirection::Upload => (&Local, &remote),
        TransferDirection::Download => (&remote, &Local),
    };
    let path = request.source_path.as_str();
    let meta = cancellable(&mut cancel, source.stat(path))
        .await?
        .ok_or_else(|| missing(path))?;
    if meta.kind != Kind::File {
        return Err(TransferError::new(
            ErrorKind::Unsupported,
            format!("{path} is not a regular file; folders cannot be transferred"),
        ));
    }
    shared.update(id, attempt, |progress| progress.total_bytes = meta.size);
    let plan = cancellable(
        &mut cancel,
        commit::plan(
            destination,
            &request.dest_path,
            &request.conflict_resolution,
            request.expected,
        ),
    )
    .await?;
    if *cancel.borrow() {
        return Err(TransferError::cancelled());
    }

    let owner = Owner {
        session_id: request.session_id.clone(),
        host,
    };
    // Not cancellable: an abandoned create request could leave an untracked file.
    let mut staged = commit::stage(destination, &shared.journal, &owner, plan).await?;
    let copied = cancellable(
        &mut cancel,
        copy(source, path, meta, &mut staged, snapshot, |bytes, speed| {
            shared.update(id, attempt, |progress| {
                progress.bytes_transferred = bytes;
                progress.total_bytes = progress.total_bytes.max(bytes);
                progress.speed_bps = speed;
            });
        }),
    )
    .await;
    match copied {
        Ok(()) if shared.begin_commit(id, attempt) => staged.commit().await,
        Ok(()) => {
            staged.discard().await;
            Err(TransferError::cancelled())
        }
        Err(error) => {
            staged.discard().await;
            Err(error)
        }
    }
}

fn start(shared: Arc<Shared>, id: String, attempt: u32) {
    let task = tokio::spawn({
        let (shared, id) = (shared.clone(), id.clone());
        async move { run(&shared, &id, attempt).await }
    });
    // The supervisor reports a final state even if the task panics.
    tokio::spawn(async move {
        let outcome = task.await.unwrap_or_else(|error| {
            Err(TransferError::other(format!(
                "Transfer task failed: {error}"
            )))
        });
        shared.finish(&id, attempt, outcome);
    });
}

fn initial_progress(request: &TransferRequest) -> TransferProgress {
    let mut progress = TransferProgress::new(request.id.clone(), request.file_size);
    progress.session_id = request.session_id.clone();
    progress.direction = request.direction.clone();
    progress.source_path = request.source_path.clone();
    progress.dest_path = request.dest_path.clone();
    progress
}

/// Manages concurrent file transfers with progress tracking and cancellation.
pub struct TransferEngine {
    shared: Arc<Shared>,
}

impl TransferEngine {
    /// Creates a new engine with no active transfers.
    pub fn new() -> Self {
        let journal = Arc::new(Journal::new(Journal::default_location()));
        Self::with_options(journal, DEFAULT_PER_HOST, REQUEST_TIMEOUT)
    }

    pub fn with_options(journal: Arc<Journal>, per_host: usize, timeout: Duration) -> Self {
        Self {
            shared: Arc::new(Shared {
                jobs: Mutex::default(),
                slots: Mutex::new(Slots {
                    per_host: per_host.clamp(1, MAX_PER_HOST),
                    hosts: HashMap::new(),
                }),
                journal,
                timeout,
            }),
        }
    }

    /// Changes how many transfers may run at once against one host. Running
    /// transfers carry on; the new limit decides what starts next.
    pub fn set_per_host(&self, per_host: usize) {
        let per_host = per_host.clamp(1, MAX_PER_HOST);
        let mut slots = lock(&self.shared.slots);
        let previous = std::mem::replace(&mut slots.per_host, per_host);
        for host in slots.hosts.values_mut() {
            if per_host > previous {
                let added = per_host - previous;
                let repaid = added.min(host.surplus);
                host.surplus -= repaid;
                host.free.add_permits(added - repaid);
            } else {
                let removed = previous - per_host;
                host.surplus += removed - host.free.forget_permits(removed);
            }
        }
    }

    /// Staged files of all transfers and editor saves.
    pub fn journal(&self) -> Arc<Journal> {
        self.shared.journal.clone()
    }

    pub fn timeout(&self) -> Duration {
        self.shared.timeout
    }

    /// Registers a transfer as queued, then starts it.
    pub async fn enqueue(&self, new: NewTransfer) -> Result<()> {
        let progress = initial_progress(&new.request);
        let id = progress.id.clone();
        let report = {
            let mut jobs = lock(&self.shared.jobs);
            if jobs.iter().any(|job| job.progress.id == id) {
                return Err(TransferError::other(format!(
                    "Transfer {id} already exists"
                )));
            }
            jobs.push(Job {
                new,
                progress,
                cancel: watch::channel(false).0,
                committing: false,
                snapshot: false,
                attempt: 0,
            });
            jobs.last_mut().map(Job::changed)
        };
        if let Some((progress, observer)) = report {
            observer(&progress);
        }
        start(self.shared.clone(), id, 0);
        Ok(())
    }

    /// Runs a failed or cancelled transfer again, optionally with a new answer
    /// to the overwrite question.
    pub async fn retry(
        &self,
        transfer_id: &str,
        choice: Option<(ConflictResolution, Option<Stamp>)>,
    ) -> Result<()> {
        self.restart(transfer_id, |job| {
            if let Some((policy, expected)) = choice {
                job.new.request.conflict_resolution = policy;
                job.new.request.expected = expected;
            }
            job.snapshot = false;
            Ok(())
        })
    }

    /// Runs a download that failed because its source changed again, copying
    /// only the bytes present when the file is opened. A file that shrinks
    /// below that size still fails.
    pub async fn retry_snapshot(&self, transfer_id: &str) -> Result<()> {
        self.restart(transfer_id, |job| {
            if job.progress.direction != TransferDirection::Download
                || job.progress.error_kind != Some(ErrorKind::SourceChanged)
            {
                return Err(TransferError::other(
                    "Only a download whose source changed can be taken as a snapshot",
                ));
            }
            job.snapshot = true;
            Ok(())
        })
    }

    fn restart(
        &self,
        transfer_id: &str,
        prepare: impl FnOnce(&mut Job) -> Result<()>,
    ) -> Result<()> {
        let (report, attempt) = {
            let mut jobs = lock(&self.shared.jobs);
            let job = jobs
                .iter_mut()
                .find(|job| job.progress.id == transfer_id)
                .filter(|job| {
                    matches!(
                        job.progress.status,
                        TransferStatus::Failed | TransferStatus::Cancelled
                    )
                })
                .ok_or_else(|| {
                    TransferError::other("Only failed or cancelled transfers can be retried")
                })?;
            prepare(job)?;
            let seq = job.progress.seq;
            job.progress = initial_progress(&job.new.request);
            job.progress.seq = seq;
            job.cancel = watch::channel(false).0;
            job.committing = false;
            job.attempt += 1;
            (job.changed(), job.attempt)
        };
        report.1(&report.0);
        start(self.shared.clone(), transfer_id.to_string(), attempt);
        Ok(())
    }

    /// Returns the progress of a specific transfer, if it exists.
    pub async fn get_progress(&self, transfer_id: &str) -> Option<TransferProgress> {
        lock(&self.shared.jobs)
            .iter()
            .find(|job| job.progress.id == transfer_id)
            .map(|job| job.progress.clone())
    }

    /// Returns progress snapshots for all transfers in submission order.
    pub async fn list_progress(&self) -> Vec<TransferProgress> {
        lock(&self.shared.jobs)
            .iter()
            .map(|job| job.progress.clone())
            .collect()
    }

    /// Requests cancellation. Returns `false` if the transfer is finished or
    /// already committing.
    pub async fn cancel(&self, transfer_id: &str) -> bool {
        let report = {
            let mut jobs = lock(&self.shared.jobs);
            jobs.iter_mut()
                .find(|job| job.progress.id == transfer_id)
                .filter(|job| {
                    !job.committing
                        && matches!(
                            job.progress.status,
                            TransferStatus::Queued | TransferStatus::Running
                        )
                })
                .map(|job| {
                    job.progress.status = TransferStatus::Cancelling;
                    job.cancel.send_replace(true);
                    job.changed()
                })
        };
        let cancelled = report.is_some();
        if let Some((progress, observer)) = report {
            observer(&progress);
        }
        cancelled
    }

    /// Removes a transfer from tracking entirely, cancelling it if necessary.
    pub async fn remove(&self, transfer_id: &str) {
        self.cancel(transfer_id).await;
        self.drop_jobs(|job| job.progress.id == transfer_id);
    }

    /// Removes all committed, failed, and cancelled transfers from tracking.
    pub async fn clear_completed(&self) {
        self.drop_jobs(|job| job.progress.status.is_final());
    }

    fn drop_jobs(&self, unwanted: impl Fn(&Job) -> bool) {
        let removed: Vec<Job> = lock(&self.shared.jobs)
            .extract_if(.., |job| unwanted(job))
            .collect();
        removed.iter().for_each(Job::remove_temporary_source);
    }
}

impl Default for TransferEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_transfer::sftp::SftpStream;

    struct Offline;

    #[async_trait::async_trait]
    impl Connector for Offline {
        async fn open(&self) -> Result<Box<dyn SftpStream>> {
            Err(TransferError::other("offline"))
        }
    }

    /// Places a job in the registry without starting it.
    fn insert(engine: &TransferEngine, progress: TransferProgress) {
        lock(&engine.shared.jobs).push(Job {
            new: NewTransfer {
                request: TransferRequest {
                    id: progress.id.clone(),
                    session_id: "s".into(),
                    direction: TransferDirection::Upload,
                    source_path: "/nowhere".into(),
                    dest_path: "/nowhere".into(),
                    file_size: progress.total_bytes,
                    conflict_resolution: ConflictResolution::Prompt,
                    expected: None,
                },
                host: "h".into(),
                connector: Arc::new(Offline),
                observer: Arc::new(|_| {}),
                temporary_source: false,
            },
            progress,
            cancel: watch::channel(false).0,
            committing: false,
            snapshot: false,
            attempt: 0,
        });
    }

    #[tokio::test]
    async fn test_engine_new() {
        let engine = TransferEngine::new();
        assert!(engine.list_progress().await.is_empty());
    }

    #[tokio::test]
    async fn test_engine_default() {
        let engine = TransferEngine::default();
        assert!(engine.list_progress().await.is_empty());
    }

    #[tokio::test]
    async fn test_get_progress_nonexistent() {
        let engine = TransferEngine::new();
        assert!(engine.get_progress("does-not-exist").await.is_none());
    }

    #[tokio::test]
    async fn test_list_progress_empty() {
        let engine = TransferEngine::new();
        let list = engine.list_progress().await;
        assert!(list.is_empty());
    }

    #[tokio::test]
    async fn test_cancel_nonexistent() {
        let engine = TransferEngine::new();
        assert!(!engine.cancel("does-not-exist").await);
    }

    #[tokio::test]
    async fn test_remove_nonexistent() {
        let engine = TransferEngine::new();
        engine.remove("does-not-exist").await;
        assert!(engine.list_progress().await.is_empty());
    }

    #[tokio::test]
    async fn test_clear_completed_empty() {
        let engine = TransferEngine::new();
        engine.clear_completed().await;
        assert!(engine.list_progress().await.is_empty());
    }

    #[tokio::test]
    async fn test_cancel_queued_transfer() {
        let engine = TransferEngine::new();
        let progress = TransferProgress::new("t1".to_string(), 100);
        insert(&engine, progress);

        assert!(engine.cancel("t1").await);
        let p = engine.get_progress("t1").await.unwrap();
        assert_eq!(p.status, TransferStatus::Cancelling);
    }

    #[tokio::test]
    async fn test_cancel_in_progress_transfer() {
        let engine = TransferEngine::new();
        let mut progress = TransferProgress::new("t2".to_string(), 100);
        progress.status = TransferStatus::Running;
        insert(&engine, progress);

        assert!(engine.cancel("t2").await);
        let p = engine.get_progress("t2").await.unwrap();
        assert_eq!(p.status, TransferStatus::Cancelling);
    }

    #[tokio::test]
    async fn test_cancel_completed_transfer_fails() {
        let engine = TransferEngine::new();
        let mut progress = TransferProgress::new("t3".to_string(), 100);
        progress.status = TransferStatus::Committed;
        insert(&engine, progress);

        assert!(!engine.cancel("t3").await);
    }

    #[tokio::test]
    async fn test_cancel_failed_transfer_fails() {
        let engine = TransferEngine::new();
        let mut progress = TransferProgress::new("t4".to_string(), 100);
        progress.status = TransferStatus::Failed;
        insert(&engine, progress);

        assert!(!engine.cancel("t4").await);
    }

    #[tokio::test]
    async fn test_remove_existing() {
        let engine = TransferEngine::new();
        let progress = TransferProgress::new("t5".to_string(), 100);
        insert(&engine, progress);
        assert!(engine.get_progress("t5").await.is_some());

        engine.remove("t5").await;
        assert!(engine.get_progress("t5").await.is_none());
    }

    #[tokio::test]
    async fn test_clear_completed_removes_finished() {
        let engine = TransferEngine::new();

        let mut completed = TransferProgress::new("c1".to_string(), 100);
        completed.status = TransferStatus::Committed;
        let mut failed = TransferProgress::new("f1".to_string(), 100);
        failed.status = TransferStatus::Failed;
        let mut cancelled = TransferProgress::new("x1".to_string(), 100);
        cancelled.status = TransferStatus::Cancelled;
        let queued = TransferProgress::new("q1".to_string(), 100);
        let mut in_progress = TransferProgress::new("p1".to_string(), 100);
        in_progress.status = TransferStatus::Running;

        insert(&engine, completed);
        insert(&engine, failed);
        insert(&engine, cancelled);
        insert(&engine, queued);
        insert(&engine, in_progress);

        engine.clear_completed().await;

        let list = engine.list_progress().await;
        assert_eq!(list.len(), 2);
        let ids: Vec<&str> = list.iter().map(|p| p.id.as_str()).collect();
        assert!(ids.contains(&"q1"));
        assert!(ids.contains(&"p1"));
    }

    #[tokio::test]
    async fn test_list_progress_multiple() {
        let engine = TransferEngine::new();

        let p1 = TransferProgress::new("a".to_string(), 100);
        let p2 = TransferProgress::new("b".to_string(), 200);

        insert(&engine, p1);
        insert(&engine, p2);

        let list = engine.list_progress().await;
        assert_eq!(list.len(), 2);
    }

    #[tokio::test]
    async fn test_get_progress_existing() {
        let engine = TransferEngine::new();
        let mut progress = TransferProgress::new("t6".to_string(), 500);
        progress.bytes_transferred = 250;
        progress.status = TransferStatus::Running;

        insert(&engine, progress.clone());

        let fetched = engine.get_progress("t6").await.unwrap();
        assert_eq!(fetched.id, "t6");
        assert_eq!(fetched.bytes_transferred, 250);
        assert_eq!(fetched.status, TransferStatus::Running);
    }

    #[tokio::test]
    async fn test_cancel_already_cancelled_fails() {
        let engine = TransferEngine::new();
        let mut progress = TransferProgress::new("t7".to_string(), 100);
        progress.status = TransferStatus::Cancelled;
        insert(&engine, progress);

        assert!(!engine.cancel("t7").await);
    }
}
