use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use slopssh_core::ssh::connection::{HostKeyDecision, HostKeyPrompt, HostKeyQuestion};
use tauri::{Emitter, WebviewWindow};
use tokio::sync::{oneshot, watch};
use uuid::Uuid;

#[derive(Default)]
pub struct HostKeyPrompts {
    pending: Mutex<HashMap<Uuid, oneshot::Sender<HostKeyDecision>>>,
    connecting: Mutex<HashMap<String, watch::Sender<bool>>>,
}

pub struct ConnectionAttempt {
    cancelled: watch::Receiver<bool>,
    prompts: Arc<HostKeyPrompts>,
    session_id: String,
}

impl ConnectionAttempt {
    pub fn is_cancelled(&self) -> bool {
        *self.cancelled.borrow()
    }

    pub async fn cancelled(&mut self) {
        let _ = self.cancelled.wait_for(|cancelled| *cancelled).await;
    }
}

impl Drop for ConnectionAttempt {
    fn drop(&mut self) {
        if let Ok(mut connecting) = self.prompts.connecting.lock() {
            connecting.remove(&self.session_id);
        }
    }
}

struct PendingQuestion {
    prompts: Arc<HostKeyPrompts>,
    id: Uuid,
}

impl Drop for PendingQuestion {
    fn drop(&mut self) {
        if let Ok(mut pending) = self.prompts.pending.lock() {
            pending.remove(&self.id);
        }
    }
}

#[derive(Clone, serde::Serialize)]
struct PromptEvent {
    id: Uuid,
    question: HostKeyQuestion,
}

impl HostKeyPrompts {
    pub fn start(
        self: &Arc<Self>,
        window: WebviewWindow,
        session_id: String,
        attempt_id: Uuid,
    ) -> Result<(ConnectionAttempt, HostKeyPrompt), String> {
        let attempt = self.register(session_id)?;
        let cancelled = attempt.cancelled.clone();
        let registry = self.clone();
        let prompt = HostKeyPrompt(Arc::new(move |question| {
            let registry = registry.clone();
            let window = window.clone();
            let mut cancelled = cancelled.clone();
            Box::pin(async move {
                if *cancelled.borrow() {
                    return HostKeyDecision::Reject;
                }
                let id = Uuid::new_v4();
                let (sender, receiver) = oneshot::channel();
                if let Ok(mut pending) = registry.pending.lock() {
                    pending.insert(id, sender);
                } else {
                    return HostKeyDecision::Reject;
                }
                let _cleanup = PendingQuestion {
                    prompts: registry,
                    id,
                };
                if window
                    .emit_to(
                        window.label(),
                        &format!("ssh-host-key-{attempt_id}"),
                        PromptEvent { id, question },
                    )
                    .is_err()
                {
                    return HostKeyDecision::Reject;
                }
                tokio::select! {
                    biased;
                    _ = cancelled.wait_for(|value| *value) => HostKeyDecision::Reject,
                    decision = receiver => decision.unwrap_or(HostKeyDecision::Reject),
                }
            })
        }));
        Ok((attempt, prompt))
    }

    fn register(self: &Arc<Self>, session_id: String) -> Result<ConnectionAttempt, String> {
        use std::collections::hash_map::Entry;

        let (control, cancelled) = watch::channel(false);
        let mut connecting = self.connecting.lock().map_err(|error| error.to_string())?;
        let Entry::Vacant(slot) = connecting.entry(session_id.clone()) else {
            return Err("A connection to this session is already pending.".into());
        };
        slot.insert(control);
        Ok(ConnectionAttempt {
            cancelled,
            prompts: self.clone(),
            session_id,
        })
    }

    pub fn reject_pending(&self) {
        if let Ok(connecting) = self.connecting.lock() {
            for control in connecting.values() {
                let _ = control.send(true);
            }
        }
        if let Ok(mut pending) = self.pending.lock() {
            for (_, response) in pending.drain() {
                let _ = response.send(HostKeyDecision::Reject);
            }
        }
    }

    pub fn cancel_session(&self, session_id: &str) {
        if let Ok(connecting) = self.connecting.lock()
            && let Some(control) = connecting.get(session_id)
        {
            let _ = control.send(true);
        }
    }

    pub fn decide(&self, id: Uuid, decision: HostKeyDecision) -> Result<(), String> {
        self.pending
            .lock()
            .map_err(|e| e.to_string())?
            .remove(&id)
            .ok_or("This host key request has expired.")?
            .send(decision)
            .map_err(|_| "This host key request has expired.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancelling_a_session_leaves_other_attempts_active() {
        let prompts = Arc::new(HostKeyPrompts::default());
        let mut first = prompts.register("first".into()).unwrap();
        let other = prompts.register("other".into()).unwrap();
        assert!(prompts.register("first".into()).is_err());

        prompts.cancel_session("first");
        first.cancelled().await;
        assert!(first.is_cancelled());
        assert!(!other.is_cancelled());

        drop(first);
        let retry = prompts.register("first".into()).unwrap();
        assert!(!retry.is_cancelled());
        prompts.reject_pending();
        assert!(retry.is_cancelled());
        assert!(other.is_cancelled());
    }

    #[tokio::test]
    async fn concurrent_questions_are_independent_and_consumed_once() {
        let prompts = HostKeyPrompts::default();
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let (first_response, first_decision) = oneshot::channel();
        let (second_response, mut second_decision) = oneshot::channel();
        {
            let mut pending = prompts.pending.lock().unwrap();
            pending.insert(first, first_response);
            pending.insert(second, second_response);
        }

        prompts.decide(first, HostKeyDecision::TrustOnce).unwrap();
        assert!(matches!(
            first_decision.await.unwrap(),
            HostKeyDecision::TrustOnce
        ));
        assert!(prompts.decide(first, HostKeyDecision::Remember).is_err());
        assert!(matches!(
            second_decision.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        prompts.reject_pending();
        assert!(matches!(
            second_decision.await.unwrap(),
            HostKeyDecision::Reject
        ));
    }
}
