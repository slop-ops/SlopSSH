use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use slopssh_core::ssh::auth::{AuthChallenge, AuthPrompt, ChallengeKind};
use slopssh_core::ssh::connection::{HostKeyDecision, HostKeyPrompt, HostKeyQuestion};
use tauri::{Emitter, WebviewWindow};
use tokio::sync::{oneshot, watch};
use uuid::Uuid;

/// What the user entered for an authentication challenge.
pub struct AuthAnswer {
    pub answers: Vec<String>,
    /// Keep the answer as the session's saved password.
    pub save: bool,
}

/// The questions connection attempts are waiting on: host keys and credentials.
#[derive(Default)]
pub struct HostKeyPrompts {
    pending: Mutex<HashMap<Uuid, oneshot::Sender<HostKeyDecision>>>,
    pending_auth: Mutex<HashMap<Uuid, oneshot::Sender<Option<AuthAnswer>>>>,
    connecting: Mutex<HashMap<String, watch::Sender<bool>>>,
}

/// Set once the user was asked for the destination's password: `Some` holds it
/// when they asked for it to be saved.
type TypedPassword = Arc<Mutex<Option<Option<String>>>>;

pub struct ConnectionAttempt {
    typed_password: TypedPassword,
    typed_proxy_password: TypedPassword,
    cancelled: watch::Receiver<bool>,
    prompts: Arc<HostKeyPrompts>,
    session_id: String,
}

impl ConnectionAttempt {
    pub fn is_cancelled(&self) -> bool {
        *self.cancelled.borrow()
    }

    /// The proxy password to save after a successful login.
    pub fn proxy_password_to_save(&self) -> Option<String> {
        self.typed_proxy_password.lock().ok()?.clone().flatten()
    }

    pub async fn cancelled(&mut self) {
        let _ = self.cancelled.wait_for(|cancelled| *cancelled).await;
    }

    /// The password to save after a successful login. A typed password replaces
    /// `supplied`, which the server may have rejected.
    pub fn password_to_save(&self, supplied: Option<String>) -> Option<String> {
        match self.typed_password.lock() {
            Ok(typed) => typed.clone().unwrap_or(supplied),
            Err(_) => None,
        }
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
        if let Ok(mut pending) = self.prompts.pending_auth.lock() {
            pending.remove(&self.id);
        }
    }
}

#[derive(Clone, serde::Serialize)]
struct PromptEvent {
    id: Uuid,
    question: HostKeyQuestion,
}

#[derive(Clone, serde::Serialize)]
struct AuthEvent {
    id: Uuid,
    challenge: AuthChallenge,
}

impl HostKeyPrompts {
    pub fn start(
        self: &Arc<Self>,
        window: WebviewWindow,
        session_id: String,
        attempt_id: Uuid,
    ) -> Result<(ConnectionAttempt, HostKeyPrompt, AuthPrompt), String> {
        let attempt = self.register(session_id)?;
        let auth = self.auth_prompt(window.clone(), attempt_id, &attempt);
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
        Ok((attempt, prompt, auth))
    }

    /// Asks in the window that started the attempt. Cancelling the attempt
    /// answers with `None`.
    fn auth_prompt(
        self: &Arc<Self>,
        window: WebviewWindow,
        attempt_id: Uuid,
        attempt: &ConnectionAttempt,
    ) -> AuthPrompt {
        let cancelled = attempt.cancelled.clone();
        let typed_password = attempt.typed_password.clone();
        let typed_proxy_password = attempt.typed_proxy_password.clone();
        let registry = self.clone();
        AuthPrompt(Arc::new(move |challenge| {
            let registry = registry.clone();
            let window = window.clone();
            let mut cancelled = cancelled.clone();
            let typed_password = typed_password.clone();
            let typed_proxy_password = typed_proxy_password.clone();
            Box::pin(async move {
                if *cancelled.borrow() {
                    return None;
                }
                // One-time codes and jump host passwords are never saved.
                let saveable = match challenge.kind {
                    ChallengeKind::Password if challenge.hop.is_none() => Some(typed_password),
                    ChallengeKind::ProxyPassword => Some(typed_proxy_password),
                    _ => None,
                };
                let id = Uuid::new_v4();
                let (sender, receiver) = oneshot::channel();
                registry.pending_auth.lock().ok()?.insert(id, sender);
                let _cleanup = PendingQuestion {
                    prompts: registry,
                    id,
                };
                window
                    .emit_to(
                        window.label(),
                        &format!("ssh-auth-{attempt_id}"),
                        AuthEvent { id, challenge },
                    )
                    .ok()?;
                let answer = tokio::select! {
                    biased;
                    _ = cancelled.wait_for(|value| *value) => None,
                    answer = receiver => answer.ok().flatten(),
                }?;
                if let Some(typed) = saveable {
                    let save = answer.answers.first().filter(|_| answer.save).cloned();
                    *typed.lock().ok()? = Some(save);
                }
                Some(answer.answers)
            })
        }))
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
            typed_password: TypedPassword::default(),
            typed_proxy_password: TypedPassword::default(),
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
        if let Ok(mut pending) = self.pending_auth.lock() {
            for (_, response) in pending.drain() {
                let _ = response.send(None);
            }
        }
    }

    /// Delivers the answer to one challenge; `None` cancels the login.
    pub fn answer(&self, id: Uuid, answer: Option<AuthAnswer>) -> Result<(), String> {
        const EXPIRED: &str = "This sign-in request has expired.";
        self.pending_auth
            .lock()
            .map_err(|e| e.to_string())?
            .remove(&id)
            .ok_or(EXPIRED)?
            .send(answer)
            .map_err(|_| EXPIRED.into())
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
    async fn challenge_answers_reach_their_own_question_once_and_typed_passwords_win() {
        let prompts = Arc::new(HostKeyPrompts::default());
        let attempt = prompts.register("first".into()).unwrap();
        let supplied = || Some("supplied".to_owned());
        assert_eq!(attempt.password_to_save(supplied()), supplied());
        // The user typed another password and did not ask to keep it.
        *attempt.typed_password.lock().unwrap() = Some(None);
        assert_eq!(attempt.password_to_save(supplied()), None);
        *attempt.typed_password.lock().unwrap() = Some(Some("typed".into()));
        assert_eq!(attempt.password_to_save(None).as_deref(), Some("typed"));

        let id = Uuid::new_v4();
        let (response, answered) = oneshot::channel();
        prompts.pending_auth.lock().unwrap().insert(id, response);
        assert!(prompts.answer(Uuid::new_v4(), None).is_err());
        prompts.answer(id, None).unwrap();
        assert!(answered.await.unwrap().is_none());
        assert!(prompts.answer(id, None).is_err());

        let (response, rejected) = oneshot::channel();
        prompts.pending_auth.lock().unwrap().insert(id, response);
        prompts.reject_pending();
        assert!(rejected.await.unwrap().is_none());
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
