//! Tracks running tool requests so the webview can cancel them by id.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, PoisonError};

use tokio::sync::oneshot;

/// Cancellations that arrive before their request has registered.
const EARLY_LIMIT: usize = 128;

#[derive(Default)]
pub struct ToolRequests {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    active: HashMap<String, oneshot::Sender<()>>,
    early: VecDeque<String>,
}

/// One registered request. Dropping it removes the registration.
pub struct ToolRequest<'a> {
    owner: &'a ToolRequests,
    id: String,
    receiver: Option<oneshot::Receiver<()>>,
}

impl ToolRequests {
    pub fn begin(&self, id: &str) -> ToolRequest<'_> {
        let (sender, receiver) = oneshot::channel();
        let mut inner = self.lock();
        if let Some(index) = inner.early.iter().position(|early| early == id) {
            inner.early.remove(index);
            let _ = sender.send(());
        } else {
            inner.active.insert(id.to_string(), sender);
        }
        ToolRequest {
            owner: self,
            id: id.to_string(),
            receiver: Some(receiver),
        }
    }

    pub fn cancel(&self, id: &str) {
        let mut inner = self.lock();
        if let Some(sender) = inner.active.remove(id) {
            let _ = sender.send(());
        } else {
            if inner.early.len() >= EARLY_LIMIT {
                inner.early.pop_front();
            }
            inner.early.push_back(id.to_string());
        }
    }

    pub fn active_count(&self) -> usize {
        self.lock().active.len()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl ToolRequest<'_> {
    /// Resolves once the request is cancelled. Call at most once; a second
    /// call resolves immediately.
    pub fn cancelled(&mut self) -> impl Future<Output = ()> + Send + 'static {
        let receiver = self.receiver.take();
        async move {
            if let Some(receiver) = receiver {
                let _ = receiver.await;
            }
        }
    }
}

impl Drop for ToolRequest<'_> {
    fn drop(&mut self) {
        self.owner.lock().active.remove(&self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    async fn resolves(future: impl Future<Output = ()>) -> bool {
        tokio::time::timeout(Duration::from_millis(20), future)
            .await
            .is_ok()
    }

    #[tokio::test]
    async fn cancel_reaches_only_the_named_request() {
        let requests = ToolRequests::default();
        let mut first = requests.begin("a");
        let mut second = requests.begin("b");
        requests.cancel("a");
        assert!(resolves(first.cancelled()).await);
        assert!(!resolves(second.cancelled()).await);
    }

    #[tokio::test]
    async fn cancel_before_registration_still_applies() {
        let requests = ToolRequests::default();
        requests.cancel("late");
        assert!(resolves(requests.begin("late").cancelled()).await);
    }

    #[test]
    fn finished_requests_are_forgotten() {
        let requests = ToolRequests::default();
        drop(requests.begin("a"));
        assert_eq!(requests.active_count(), 0);
    }
}
