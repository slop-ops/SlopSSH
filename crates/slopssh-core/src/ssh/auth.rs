//! SSH authentication: methods, interactive challenges and the exchange itself.
//!
//! Nothing here retries on its own. Every further attempt needs an answer from
//! the user, and the number of attempts is bounded, so a wrong credential never
//! turns into a lockout loop.

use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use russh::client::{AuthResult, Handle, KeyboardInteractiveAuthResponse};
use russh::keys::{PrivateKey, PrivateKeyWithHashAlg, decode_secret_key};
use russh::{MethodKind, MethodSet};

use super::connection::{
    ClientHandler, ConnectionPhase, ConnectionProgress, SshError, abandoned, report,
};

/// Supported SSH authentication methods.
#[derive(Clone)]
pub enum AuthMethod {
    /// Authenticate with a plaintext password.
    Password { password: String },
    /// Ask for the password through the [`AuthPrompt`].
    AskPassword,
    /// Authenticate with a public key file and optional passphrase. A missing or
    /// wrong passphrase is asked for through the [`AuthPrompt`].
    PublicKey {
        key_path: PathBuf,
        passphrase: Option<String>,
    },
    /// Answer the server's challenges through the [`AuthPrompt`].
    KeyboardInteractive,
    /// No authentication (for testing or permissive servers).
    None,
}

impl std::fmt::Debug for AuthMethod {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Password { .. } => formatter.write_str("Password"),
            Self::AskPassword => formatter.write_str("AskPassword"),
            Self::PublicKey { key_path, .. } => {
                write!(formatter, "PublicKey({})", key_path.display())
            }
            Self::KeyboardInteractive => formatter.write_str("KeyboardInteractive"),
            Self::None => formatter.write_str("None"),
        }
    }
}

/// What the user is being asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChallengeKind {
    Password,
    Passphrase,
    KeyboardInteractive,
    /// The password of the proxy; `host`, `port` and `username` are the proxy's.
    ProxyPassword,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct AuthField {
    /// Server text for keyboard-interactive challenges; treat as untrusted.
    pub text: String,
    /// Whether the answer may be shown while typing.
    pub echo: bool,
}

/// A question about one hop of one connection attempt.
#[derive(Debug, Clone, serde::Serialize)]
pub struct AuthChallenge {
    pub host: String,
    pub port: u16,
    pub hop: Option<usize>,
    pub username: String,
    pub kind: ChallengeKind,
    /// Server-supplied, sanitized, untrusted.
    pub name: String,
    /// Server-supplied, sanitized, untrusted.
    pub instructions: String,
    pub prompts: Vec<AuthField>,
    /// The previous answer was not accepted.
    pub retry: bool,
    pub key_path: Option<String>,
}

/// One answer per prompt, or `None` when the user cancelled.
pub type AuthResponse = Pin<Box<dyn Future<Output = Option<Vec<String>>> + Send>>;

#[derive(Clone)]
pub struct AuthPrompt(pub Arc<dyn Fn(AuthChallenge) -> AuthResponse + Send + Sync>);

impl std::fmt::Debug for AuthPrompt {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("AuthPrompt")
    }
}

const PASSWORD_TRIES: usize = 3;
const PASSPHRASE_TRIES: usize = 3;
const CHALLENGE_TRIES: usize = 3;
const CHALLENGE_ROUNDS: usize = 10;
const PROMPTS_PER_ROUND: usize = 16;
/// Authentication methods one server may chain through partial success.
const FACTORS: usize = 4;
const MAX_KEY_FILE: u64 = 64 * 1024;

/// Server text shown to the user: bounded, and without control characters or
/// invisible direction overrides.
pub fn sanitize(text: &str, limit: usize) -> String {
    text.chars()
        .map(|c| if c == '\t' { ' ' } else { c })
        .filter(|&c| {
            c == '\n'
                || !(c.is_control()
                    || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}'))
        })
        .take(limit)
        .collect()
}

/// Replaces a leading `~` with the home directory.
pub fn expand_home(path: &Path) -> PathBuf {
    match (path.strip_prefix("~"), dirs::home_dir()) {
        (Ok(rest), Some(home)) => home.join(rest),
        _ => path.to_path_buf(),
    }
}

/// The authentication of one hop.
pub(crate) struct Authenticator<'a> {
    pub host: &'a str,
    pub port: u16,
    pub hop: Option<usize>,
    pub username: &'a str,
    pub prompt: Option<&'a AuthPrompt>,
    pub progress: Option<&'a ConnectionProgress>,
    /// How long the server may take to answer one request.
    pub reply_timeout: Duration,
    /// How long the user may take to answer one challenge.
    pub answer_timeout: Duration,
    /// Set once the connection is established; dropped when it is abandoned.
    pub abandoned: tokio::sync::watch::Receiver<bool>,
}

type Session = Handle<ClientHandler>;

/// What a server's answer to one authentication method calls for.
#[derive(Debug, PartialEq)]
enum Next {
    Done,
    /// The method was accepted and a challenge is required as well.
    Challenge,
    /// The method was accepted and a password is required as well.
    Password,
    Rejected(MethodSet),
    Unsupported(MethodSet),
}

fn next_step(result: &AuthResult) -> Next {
    match result {
        AuthResult::Success => Next::Done,
        AuthResult::Failure {
            remaining_methods: remaining,
            partial_success: false,
        } => Next::Rejected(remaining.clone()),
        AuthResult::Failure {
            remaining_methods: remaining,
            ..
        } => {
            if remaining.contains(&MethodKind::KeyboardInteractive) {
                Next::Challenge
            } else if remaining.contains(&MethodKind::Password) {
                Next::Password
            } else {
                Next::Unsupported(remaining.clone())
            }
        }
    }
}

impl Authenticator<'_> {
    pub(crate) async fn run(
        &self,
        session: &mut Session,
        method: &AuthMethod,
    ) -> Result<(), SshError> {
        report(self.progress, ConnectionPhase::Authenticating);
        let mut result = match method {
            AuthMethod::None => self.reply(session.authenticate_none(self.username)).await?,
            AuthMethod::Password { password } => {
                self.password(session, Some(password.clone())).await?
            }
            AuthMethod::AskPassword => self.password(session, None).await?,
            AuthMethod::PublicKey {
                key_path,
                passphrase,
            } => {
                self.public_key(session, key_path, passphrase.clone())
                    .await?
            }
            AuthMethod::KeyboardInteractive => self.keyboard_interactive(session).await?,
        };

        // A server may require several methods in turn.
        for _ in 0..FACTORS {
            result = match next_step(&result) {
                Next::Done => return Ok(()),
                Next::Challenge => self.keyboard_interactive(session).await?,
                Next::Password => self.ask_password(session, None).await?,
                Next::Rejected(remaining) => return Err(self.rejected(&remaining)),
                Next::Unsupported(remaining) => {
                    return Err(self.failed(format!(
                        "The server also requires {}, which SlopSSH cannot provide",
                        method_names(&remaining)
                    )));
                }
            };
        }
        Err(self.failed("The server asked for too many authentication steps".into()))
    }

    fn who(&self) -> String {
        let at = format!("{}@{}:{}", self.username, self.host, self.port);
        match self.hop {
            Some(hop) => format!("{at} (jump host {hop})"),
            None => at,
        }
    }

    fn failed(&self, reason: String) -> SshError {
        SshError::AuthFailed(format!("{reason} for {}", self.who()))
    }

    fn rejected(&self, remaining: &MethodSet) -> SshError {
        let accepts = if remaining.is_empty() {
            String::new()
        } else {
            format!(". The server accepts {}", method_names(remaining))
        };
        SshError::AuthFailed(format!(
            "The server rejected authentication for {}{accepts}",
            self.who()
        ))
    }

    /// Waits for one server reply.
    async fn reply<T, E: std::fmt::Display>(
        &self,
        request: impl Future<Output = Result<T, E>>,
    ) -> Result<T, SshError> {
        self.reply_within(self.reply_timeout, request).await
    }

    async fn reply_within<T, E: std::fmt::Display>(
        &self,
        limit: Duration,
        request: impl Future<Output = Result<T, E>>,
    ) -> Result<T, SshError> {
        tokio::time::timeout(limit, request)
            .await
            .map_err(|_| {
                SshError::TimedOut(format!("waiting for authentication of {}", self.who()))
            })?
            .map_err(|error| self.failed(format!("The connection failed ({error})")))
    }

    /// Asks the user. Their thinking time does not count against network timeouts.
    async fn ask(
        &self,
        kind: ChallengeKind,
        name: String,
        instructions: String,
        prompts: Vec<AuthField>,
        retry: bool,
        key_path: Option<&Path>,
    ) -> Result<Vec<String>, SshError> {
        let Some(prompt) = self.prompt else {
            return Err(self.failed("An interactive answer is required".into()));
        };
        let expected = prompts.len();
        let challenge = AuthChallenge {
            host: self.host.to_owned(),
            port: self.port,
            hop: self.hop,
            username: self.username.to_owned(),
            kind,
            name,
            instructions,
            prompts,
            retry,
            key_path: key_path.map(|path| path.display().to_string()),
        };
        report(self.progress, ConnectionPhase::AwaitingInput);
        let answers = tokio::select! {
            answers = tokio::time::timeout(self.answer_timeout, (prompt.0)(challenge)) => answers
                .map_err(|_| SshError::TimedOut(format!("waiting for your answer for {}", self.who())))?,
            () = abandoned(self.abandoned.clone()) => None,
        };
        report(self.progress, ConnectionPhase::Authenticating);
        match answers {
            None => Err(SshError::AuthCancelled(self.who())),
            Some(answers) if answers.len() == expected => Ok(answers),
            Some(_) => Err(self.failed("The wrong number of answers was given".into())),
        }
    }

    async fn password(
        &self,
        session: &mut Session,
        known: Option<String>,
    ) -> Result<AuthResult, SshError> {
        // Do not ask for a password that the server would never take.
        if known.is_none() {
            let probe = self.reply(session.authenticate_none(self.username)).await?;
            match &probe {
                AuthResult::Success => return Ok(probe),
                AuthResult::Failure {
                    remaining_methods, ..
                } if !remaining_methods.is_empty()
                    && !remaining_methods.contains(&MethodKind::Password) =>
                {
                    return if remaining_methods.contains(&MethodKind::KeyboardInteractive) {
                        self.keyboard_interactive(session).await
                    } else {
                        Ok(probe)
                    };
                }
                AuthResult::Failure { .. } => {}
            }
        }
        self.ask_password(session, known).await
    }

    async fn ask_password(
        &self,
        session: &mut Session,
        mut known: Option<String>,
    ) -> Result<AuthResult, SshError> {
        let mut tried = 0;
        loop {
            let password = match known.take() {
                Some(password) => password,
                None => {
                    let field = AuthField {
                        text: String::new(),
                        echo: false,
                    };
                    self.ask(
                        ChallengeKind::Password,
                        String::new(),
                        String::new(),
                        vec![field],
                        tried > 0,
                        None,
                    )
                    .await?
                    .pop()
                    .unwrap_or_default()
                }
            };
            let result = self
                .reply(session.authenticate_password(self.username, password))
                .await?;
            tried += 1;
            let AuthResult::Failure {
                remaining_methods,
                partial_success: false,
            } = &result
            else {
                return Ok(result);
            };
            if !remaining_methods.contains(&MethodKind::Password) {
                // The server never takes passwords, only challenges.
                return if tried == 1 && remaining_methods.contains(&MethodKind::KeyboardInteractive)
                {
                    self.keyboard_interactive(session).await
                } else {
                    Ok(result)
                };
            }
            if tried == PASSWORD_TRIES || self.prompt.is_none() || session.is_closed() {
                return Ok(result);
            }
        }
    }

    async fn public_key(
        &self,
        session: &mut Session,
        path: &Path,
        passphrase: Option<String>,
    ) -> Result<AuthResult, SshError> {
        let key = self.load_key(&expand_home(path), passphrase).await?;
        let hash = self
            .reply(session.best_supported_rsa_hash())
            .await?
            .flatten();
        let result = self
            .reply(session.authenticate_publickey(
                self.username,
                PrivateKeyWithHashAlg::new(Arc::new(key), hash),
            ))
            .await?;
        if matches!(
            result,
            AuthResult::Failure {
                partial_success: false,
                ..
            }
        ) {
            return Err(self.failed(format!("The server rejected the key {}", path.display())));
        }
        Ok(result)
    }

    /// Reads a private key, asking for its passphrase when it needs one.
    async fn load_key(&self, path: &Path, saved: Option<String>) -> Result<PrivateKey, SshError> {
        let shown = path.display();
        let unreadable =
            |reason: String| SshError::AuthFailed(format!("Cannot load key {shown}: {reason}"));
        let size = tokio::fs::metadata(path)
            .await
            .map_err(|error| unreadable(error.to_string()))?
            .len();
        if size > MAX_KEY_FILE {
            return Err(unreadable("the file is too large to be a key".into()));
        }
        let content: Arc<str> = tokio::fs::read_to_string(path)
            .await
            .map_err(|error| unreadable(error.to_string()))?
            .into();

        match decode(content.clone(), None).await {
            Ok(key) => return Ok(key),
            Err(russh::keys::Error::KeyIsEncrypted) => {}
            // Encrypted PKCS#8 and PuTTY keys fail in other ways without a passphrase.
            Err(_) if content.contains("ENCRYPTED") || content.contains("Encryption: aes") => {}
            Err(error) => return Err(unreadable(error.to_string())),
        }

        let mut tried = 0;
        let mut known = saved;
        loop {
            let passphrase = match known.take() {
                Some(passphrase) => passphrase,
                None if tried < PASSPHRASE_TRIES && self.prompt.is_some() => {
                    let field = AuthField {
                        text: String::new(),
                        echo: false,
                    };
                    self.ask(
                        ChallengeKind::Passphrase,
                        String::new(),
                        String::new(),
                        vec![field],
                        tried > 0,
                        Some(path),
                    )
                    .await?
                    .pop()
                    .unwrap_or_default()
                }
                None => return Err(SshError::WrongPassphrase(shown.to_string())),
            };
            tried += 1;
            if let Ok(key) = decode(content.clone(), Some(passphrase)).await {
                return Ok(key);
            }
        }
    }

    async fn keyboard_interactive(&self, session: &mut Session) -> Result<AuthResult, SshError> {
        // A push approval on another device can take a while to come back.
        let answer_limit = self.reply_timeout.max(Duration::from_secs(60));
        let mut tried = 0;
        loop {
            let mut response = self
                .reply(session.authenticate_keyboard_interactive_start(self.username, None))
                .await?;
            let mut rounds = 0;
            let mut answered = false;
            let remaining = loop {
                match response {
                    KeyboardInteractiveAuthResponse::Success => return Ok(AuthResult::Success),
                    KeyboardInteractiveAuthResponse::Failure {
                        remaining_methods,
                        partial_success,
                    } => {
                        if partial_success {
                            return Ok(AuthResult::Failure {
                                remaining_methods,
                                partial_success,
                            });
                        }
                        break remaining_methods;
                    }
                    KeyboardInteractiveAuthResponse::InfoRequest {
                        name,
                        instructions,
                        prompts,
                    } => {
                        rounds += 1;
                        if rounds > CHALLENGE_ROUNDS || prompts.len() > PROMPTS_PER_ROUND {
                            return Err(self.failed("The server sent too many challenges".into()));
                        }
                        let name = sanitize(&name, 200);
                        let instructions = sanitize(&instructions, 2000);
                        // Servers often finish with an empty round.
                        let answers =
                            if prompts.is_empty() && name.is_empty() && instructions.is_empty() {
                                Vec::new()
                            } else {
                                answered |= !prompts.is_empty();
                                let fields = prompts
                                    .into_iter()
                                    .map(|prompt| AuthField {
                                        text: sanitize(&prompt.prompt, 500),
                                        echo: prompt.echo,
                                    })
                                    .collect();
                                self.ask(
                                    ChallengeKind::KeyboardInteractive,
                                    name,
                                    instructions,
                                    fields,
                                    tried > 0 && rounds == 1,
                                    None,
                                )
                                .await?
                            };
                        response = self
                            .reply_within(
                                answer_limit,
                                session.authenticate_keyboard_interactive_respond(answers),
                            )
                            .await?;
                    }
                }
            };
            tried += 1;
            // Without an answer from the user, another try would change nothing.
            if !answered || tried == CHALLENGE_TRIES || session.is_closed() {
                return Ok(AuthResult::Failure {
                    remaining_methods: remaining,
                    partial_success: false,
                });
            }
        }
    }
}

/// Key derivation is slow on purpose, so it runs off the async workers.
async fn decode(
    content: Arc<str>,
    passphrase: Option<String>,
) -> Result<PrivateKey, russh::keys::Error> {
    tokio::task::spawn_blocking(move || decode_secret_key(&content, passphrase.as_deref()))
        .await
        .unwrap_or(Err(russh::keys::Error::CouldNotReadKey))
}

fn method_names(methods: &MethodSet) -> String {
    let names: Vec<&str> = methods.iter().map(<&str>::from).collect();
    names.join(" or ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_password_auth() {
        let auth = AuthMethod::Password {
            password: "secret".to_string(),
        };
        match auth {
            AuthMethod::Password { password } => assert_eq!(password, "secret"),
            _ => panic!("Expected Password variant"),
        }
    }

    #[test]
    fn test_publickey_auth() {
        let auth = AuthMethod::PublicKey {
            key_path: PathBuf::from("/home/user/.ssh/id_rsa"),
            passphrase: Some("mypass".to_string()),
        };
        match auth {
            AuthMethod::PublicKey {
                key_path,
                passphrase,
            } => {
                assert_eq!(key_path, PathBuf::from("/home/user/.ssh/id_rsa"));
                assert_eq!(passphrase, Some("mypass".to_string()));
            }
            _ => panic!("Expected PublicKey variant"),
        }
    }

    #[test]
    fn test_none_auth() {
        let auth = AuthMethod::None;
        assert!(matches!(auth, AuthMethod::None));
    }

    #[test]
    fn debug_output_never_shows_secrets() {
        let password = AuthMethod::Password {
            password: "hunter2".into(),
        };
        let key = AuthMethod::PublicKey {
            key_path: PathBuf::from("/k"),
            passphrase: Some("hunter2".into()),
        };
        assert!(!format!("{password:?} {key:?}").contains("hunter2"));
    }

    #[test]
    fn partial_success_continues_with_the_next_factor() {
        let failure = |methods: &[MethodKind], partial_success| AuthResult::Failure {
            remaining_methods: MethodSet::from(methods),
            partial_success,
        };
        use MethodKind::{KeyboardInteractive, Password, PublicKey};
        assert_eq!(next_step(&AuthResult::Success), Next::Done);
        assert_eq!(
            next_step(&failure(&[KeyboardInteractive], true)),
            Next::Challenge
        );
        assert_eq!(next_step(&failure(&[Password], true)), Next::Password);
        assert!(matches!(
            next_step(&failure(&[PublicKey], true)),
            Next::Unsupported(_)
        ));
        // Without partial success a challenge on offer is not a second factor.
        assert!(matches!(
            next_step(&failure(&[KeyboardInteractive], false)),
            Next::Rejected(_)
        ));
    }

    #[test]
    fn server_text_is_bounded_plain_text() {
        let hostile = "Code\x1b[31m\u{202e}:\r\n\tnext\u{0007}";
        assert_eq!(sanitize(hostile, 100), "Code[31m:\n next");
        assert_eq!(sanitize("abcdef", 3), "abc");
    }
}
