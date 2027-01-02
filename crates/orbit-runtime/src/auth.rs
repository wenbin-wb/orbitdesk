use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use hmac::{Hmac, KeyInit as _, Mac as _};
use orbit_domain::SecretString;
use orbit_transport::{
    KeyboardInteractivePrompt, KeyboardInteractiveResponder, MAX_KEYBOARD_INTERACTIVE_ANSWER_BYTES,
    MAX_KEYBOARD_INTERACTIVE_TOTAL_ANSWER_BYTES, TransportError,
};
use sha1::Sha1;
use tokio::sync::{mpsc as tokio_mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroize as _;

pub(crate) const INTERACTIVE_AUTH_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(180);
const INTERACTIVE_PROMPT_TIMEOUT: Duration = Duration::from_secs(120);
const TOTP_PERIOD_SECONDS: u64 = 30;
const TOTP_DIGITS: u32 = 6;

#[derive(Clone, PartialEq, Eq)]
pub struct TerminalAuthPromptField {
    pub prompt: String,
    pub echo: bool,
}

impl fmt::Debug for TerminalAuthPromptField {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TerminalAuthPromptField")
            .field("prompt", &"[REDACTED]")
            .field("echo", &self.echo)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct TerminalAuthPrompt {
    pub id: u64,
    pub prompts: Vec<TerminalAuthPromptField>,
}

impl fmt::Debug for TerminalAuthPrompt {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TerminalAuthPrompt")
            .field("id", &self.id)
            .field("prompt_count", &self.prompts.len())
            .finish()
    }
}

#[derive(Debug)]
struct ProtectedAnswers(Vec<String>);

impl ProtectedAnswers {
    fn take(&mut self) -> Vec<String> {
        std::mem::take(&mut self.0)
    }
}

impl Drop for ProtectedAnswers {
    fn drop(&mut self) {
        for answer in &mut self.0 {
            answer.zeroize();
        }
    }
}

enum PromptReply {
    Answered(Vec<SecretString>),
    Cancelled,
}

type PendingPrompts = Arc<StdMutex<HashMap<u64, oneshot::Sender<PromptReply>>>>;

pub(crate) struct InteractiveAuthResponder {
    prompt_tx: tokio_mpsc::UnboundedSender<TerminalAuthPrompt>,
    pending: PendingPrompts,
    next_id: AtomicU64,
    cancel: CancellationToken,
    timeout: Duration,
}

pub(crate) struct TerminalAuthHandle {
    prompt_rx: StdMutex<tokio_mpsc::UnboundedReceiver<TerminalAuthPrompt>>,
    pending: PendingPrompts,
    cancel: CancellationToken,
}

#[derive(Clone)]
pub(crate) enum AuthPromptPolicy {
    Automatic,
    Interactive(Arc<InteractiveAuthResponder>),
}

impl AuthPromptPolicy {
    pub(crate) fn is_interactive(&self) -> bool {
        matches!(self, Self::Interactive(_))
    }

    pub(crate) fn responder(
        &self,
        fallback_password: SecretString,
        totp_secret: SecretString,
    ) -> Arc<dyn KeyboardInteractiveResponder> {
        match self {
            Self::Automatic => Arc::new(AutoKeyboardInteractiveResponder::new(
                fallback_password,
                totp_secret,
            )),
            Self::Interactive(responder) => Arc::new(InteractiveCredentialResponder {
                broker: Arc::clone(responder),
                totp_secret,
            }),
        }
    }
}

pub(crate) fn interactive_auth_channel() -> (AuthPromptPolicy, TerminalAuthHandle) {
    interactive_auth_channel_with_timeout(INTERACTIVE_PROMPT_TIMEOUT)
}

fn interactive_auth_channel_with_timeout(
    timeout: Duration,
) -> (AuthPromptPolicy, TerminalAuthHandle) {
    let (prompt_tx, prompt_rx) = tokio_mpsc::unbounded_channel();
    let pending = Arc::new(StdMutex::new(HashMap::new()));
    let cancel = CancellationToken::new();
    let responder = Arc::new(InteractiveAuthResponder {
        prompt_tx,
        pending: Arc::clone(&pending),
        next_id: AtomicU64::new(1),
        cancel: cancel.clone(),
        timeout,
    });
    let handle = TerminalAuthHandle {
        prompt_rx: StdMutex::new(prompt_rx),
        pending,
        cancel,
    };
    (AuthPromptPolicy::Interactive(responder), handle)
}

impl TerminalAuthHandle {
    pub(crate) fn try_recv(&self) -> Option<TerminalAuthPrompt> {
        self.prompt_rx
            .lock()
            .ok()
            .and_then(|mut receiver| receiver.try_recv().ok())
    }

    pub(crate) fn drain(&self) -> Vec<TerminalAuthPrompt> {
        std::iter::from_fn(|| self.try_recv()).collect()
    }

    pub(crate) fn respond<I, S>(&self, id: u64, answers: I) -> bool
    where
        I: IntoIterator<Item = S>,
        S: Into<SecretString>,
    {
        let reply = PromptReply::Answered(
            answers
                .into_iter()
                .map(Into::into)
                .collect::<Vec<SecretString>>(),
        );
        send_reply(&self.pending, id, reply)
    }

    pub(crate) fn cancel_prompt(&self, id: u64) -> bool {
        send_reply(&self.pending, id, PromptReply::Cancelled)
    }

    pub(crate) fn cancellation_token(&self) -> CancellationToken {
        self.cancel.clone()
    }
}

fn send_reply(pending: &PendingPrompts, id: u64, reply: PromptReply) -> bool {
    let Some(sender) = pending
        .lock()
        .ok()
        .and_then(|mut pending| pending.remove(&id))
    else {
        return false;
    };
    sender.send(reply).is_ok()
}

fn remove_pending(pending: &PendingPrompts, id: u64) {
    if let Ok(mut pending) = pending.lock() {
        pending.remove(&id);
    }
}

#[async_trait]
impl KeyboardInteractiveResponder for InteractiveAuthResponder {
    async fn respond(
        &self,
        prompts: &[KeyboardInteractivePrompt],
    ) -> Result<Vec<String>, TransportError> {
        if self.cancel.is_cancelled() {
            return Err(TransportError::Cancelled);
        }
        if prompts.is_empty() {
            return Ok(Vec::new());
        }

        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (reply_tx, reply_rx) = oneshot::channel();
        {
            let mut pending = self
                .pending
                .lock()
                .map_err(|_| TransportError::KeyboardInteractiveResponderFailed)?;
            if pending.insert(id, reply_tx).is_some() {
                return Err(TransportError::KeyboardInteractiveResponderFailed);
            }
        }
        let request = TerminalAuthPrompt {
            id,
            prompts: prompts
                .iter()
                .map(|prompt| TerminalAuthPromptField {
                    prompt: prompt.prompt.clone(),
                    echo: prompt.echo,
                })
                .collect(),
        };
        if self.prompt_tx.send(request).is_err() {
            remove_pending(&self.pending, id);
            return Err(TransportError::KeyboardInteractiveResponderFailed);
        }

        let reply = tokio::select! {
            _ = self.cancel.cancelled() => {
                remove_pending(&self.pending, id);
                return Err(TransportError::Cancelled);
            }
            result = tokio::time::timeout(self.timeout, reply_rx) => match result {
                Ok(Ok(reply)) => reply,
                Ok(Err(_)) => {
                    remove_pending(&self.pending, id);
                    return Err(TransportError::KeyboardInteractiveResponderFailed);
                }
                Err(_) => {
                    remove_pending(&self.pending, id);
                    return Err(TransportError::HandshakeTimeout);
                }
            }
        };
        match reply {
            PromptReply::Cancelled => Err(TransportError::Cancelled),
            PromptReply::Answered(secrets) => {
                if secrets.len() != prompts.len() {
                    return Err(TransportError::KeyboardInteractiveInvalidResponse);
                }
                let mut protected = ProtectedAnswers(
                    secrets
                        .iter()
                        .map(|secret| secret.expose().to_owned())
                        .collect(),
                );
                let mut total_bytes = 0usize;
                for answer in &protected.0 {
                    if answer.len() > MAX_KEYBOARD_INTERACTIVE_ANSWER_BYTES {
                        return Err(TransportError::KeyboardInteractiveInvalidResponse);
                    }
                    total_bytes = total_bytes.saturating_add(answer.len());
                    if total_bytes > MAX_KEYBOARD_INTERACTIVE_TOTAL_ANSWER_BYTES {
                        return Err(TransportError::KeyboardInteractiveLimitExceeded);
                    }
                }
                Ok(protected.take())
            }
        }
    }
}

pub(crate) struct AutoKeyboardInteractiveResponder {
    fallback_password: SecretString,
    totp_secret: SecretString,
}

impl AutoKeyboardInteractiveResponder {
    fn new(fallback_password: SecretString, totp_secret: SecretString) -> Self {
        Self {
            fallback_password,
            totp_secret,
        }
    }
}

impl fmt::Debug for AutoKeyboardInteractiveResponder {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AutoKeyboardInteractiveResponder")
            .field("fallback_password", &"[REDACTED]")
            .field("totp_secret", &"[REDACTED]")
            .finish()
    }
}

struct InteractiveCredentialResponder {
    broker: Arc<InteractiveAuthResponder>,
    totp_secret: SecretString,
}

impl fmt::Debug for InteractiveCredentialResponder {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("InteractiveCredentialResponder")
            .field("totp_secret", &"[REDACTED]")
            .finish()
    }
}

#[async_trait]
impl KeyboardInteractiveResponder for AutoKeyboardInteractiveResponder {
    async fn respond(
        &self,
        prompts: &[KeyboardInteractivePrompt],
    ) -> Result<Vec<String>, TransportError> {
        automatic_answers(
            prompts,
            &self.fallback_password,
            &self.totp_secret,
            current_unix_seconds,
        )
    }
}

#[async_trait]
impl KeyboardInteractiveResponder for InteractiveCredentialResponder {
    async fn respond(
        &self,
        prompts: &[KeyboardInteractivePrompt],
    ) -> Result<Vec<String>, TransportError> {
        if let Ok(answers) = automatic_answers(
            prompts,
            &SecretString::default(),
            &self.totp_secret,
            current_unix_seconds,
        ) {
            return Ok(answers);
        }
        KeyboardInteractiveResponder::respond(self.broker.as_ref(), prompts).await
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyboardInteractivePromptKind {
    Password,
    Totp,
    Unknown,
}

fn classify_keyboard_interactive_prompt(
    prompt: &KeyboardInteractivePrompt,
) -> KeyboardInteractivePromptKind {
    if prompt.echo {
        return KeyboardInteractivePromptKind::Unknown;
    }
    let lower = prompt.prompt.trim().to_lowercase();
    if lower.is_empty() {
        return KeyboardInteractivePromptKind::Unknown;
    }
    let tokens = lower
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
        .collect::<Vec<_>>();
    if tokens.contains(&"hotp") {
        return KeyboardInteractivePromptKind::Unknown;
    }
    let otp_phrase = [
        "one-time",
        "one time",
        "auth code",
        "authentication code",
        "verification code",
        "verify code",
        "security code",
        "authenticator code",
        "authenticator app",
        "google authenticator",
        "login code",
        "access code",
        "dynamic code",
        "challenge code",
        "token code",
        "验证码",
        "动态码",
        "动态口令",
        "一次性",
        "一次性密码",
        "身份验证器",
        "安全码",
        "校验码",
        "登录码",
        "认证码",
        "双重认证",
        "两步验证",
        "二次验证",
        "令牌",
    ]
    .iter()
    .any(|marker| lower.contains(marker));
    let otp_token = tokens.iter().any(|token| {
        matches!(
            *token,
            "otp"
                | "totp"
                | "mfa"
                | "2fa"
                | "duo"
                | "code"
                | "verification"
                | "authenticator"
                | "token"
        )
    });
    if otp_phrase || otp_token {
        return KeyboardInteractivePromptKind::Totp;
    }
    let password_prompt = tokens
        .iter()
        .any(|token| matches!(*token, "password" | "passwd" | "passphrase" | "passcode"))
        || lower.contains("密码")
        || lower.contains("口令");
    if password_prompt {
        KeyboardInteractivePromptKind::Password
    } else {
        KeyboardInteractivePromptKind::Unknown
    }
}

fn automatic_answers(
    prompts: &[KeyboardInteractivePrompt],
    fallback_password: &SecretString,
    totp_secret: &SecretString,
    unix_seconds: impl FnOnce() -> Option<u64>,
) -> Result<Vec<String>, TransportError> {
    if prompts.is_empty() {
        return Ok(Vec::new());
    }
    let kinds = prompts
        .iter()
        .map(classify_keyboard_interactive_prompt)
        .collect::<Vec<_>>();
    if kinds.contains(&KeyboardInteractivePromptKind::Unknown) {
        return Err(TransportError::KeyboardInteractiveResponderFailed);
    }
    let totp_code = if kinds.contains(&KeyboardInteractivePromptKind::Totp) {
        let timestamp = unix_seconds().ok_or(TransportError::KeyboardInteractiveResponderFailed)?;
        Some(
            totp_code_at(totp_secret.expose(), timestamp)
                .ok_or(TransportError::KeyboardInteractiveResponderFailed)?,
        )
    } else {
        None
    };
    let mut answers = Vec::with_capacity(prompts.len());
    let mut total_bytes = 0usize;
    for kind in kinds {
        let answer = match kind {
            KeyboardInteractivePromptKind::Password if !fallback_password.is_empty() => {
                fallback_password.expose().to_owned()
            }
            KeyboardInteractivePromptKind::Totp => {
                totp_code.as_deref().unwrap_or_default().to_owned()
            }
            KeyboardInteractivePromptKind::Password | KeyboardInteractivePromptKind::Unknown => {
                return Err(TransportError::KeyboardInteractiveResponderFailed);
            }
        };
        if answer.is_empty() || answer.len() > MAX_KEYBOARD_INTERACTIVE_ANSWER_BYTES {
            return Err(TransportError::KeyboardInteractiveResponderFailed);
        }
        total_bytes = total_bytes.saturating_add(answer.len());
        if total_bytes > MAX_KEYBOARD_INTERACTIVE_TOTAL_ANSWER_BYTES {
            return Err(TransportError::KeyboardInteractiveResponderFailed);
        }
        answers.push(answer);
    }
    Ok(answers)
}

fn current_unix_seconds() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_secs())
}

fn totp_code_at(secret: &str, unix_seconds: u64) -> Option<String> {
    let mut normalized = orbit_domain::normalize_totp_secret(secret).ok()?;
    if normalized.is_empty() {
        return None;
    }
    let decoded = decode_base32(&normalized);
    normalized.zeroize();
    let mut key = decoded?;
    let counter = unix_seconds / TOTP_PERIOD_SECONDS;
    let mut mac = Hmac::<Sha1>::new_from_slice(&key).ok()?;
    mac.update(&counter.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = usize::from(digest[19] & 0x0f);
    let binary = (u32::from(digest[offset] & 0x7f) << 24)
        | (u32::from(digest[offset + 1]) << 16)
        | (u32::from(digest[offset + 2]) << 8)
        | u32::from(digest[offset + 3]);
    key.zeroize();
    Some(format!(
        "{:0width$}",
        binary % 10_u32.pow(TOTP_DIGITS),
        width = TOTP_DIGITS as usize
    ))
}

fn decode_base32(value: &str) -> Option<Vec<u8>> {
    let mut output = Vec::with_capacity(value.len().saturating_mul(5) / 8);
    let mut buffer = 0_u32;
    let mut bits = 0_u8;
    for byte in value.bytes() {
        let digit = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'2'..=b'7' => byte - b'2' + 26,
            b'=' => break,
            _ => return None,
        };
        buffer = (buffer << 5) | u32::from(digit);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            output.push(((buffer >> bits) & 0xff) as u8);
            buffer &= (1_u32 << bits).saturating_sub(1);
        }
    }
    if bits > 0 && buffer != 0 {
        return None;
    }
    (!output.is_empty()).then_some(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt(text: &str, echo: bool) -> KeyboardInteractivePrompt {
        KeyboardInteractivePrompt {
            prompt: text.to_owned(),
            echo,
        }
    }

    #[test]
    fn automatic_responder_only_answers_password_like_hidden_prompts() {
        let responder =
            AutoKeyboardInteractiveResponder::new("saved-password".into(), SecretString::default());
        for text in [
            "Password:",
            "Enter passphrase for key:",
            "Passcode:",
            "请输入登录密码：",
        ] {
            let answers = futures::executor::block_on(responder.respond(&[prompt(text, false)]))
                .expect("password prompt");
            assert_eq!(answers, vec!["saved-password".to_owned()]);
        }
    }

    #[test]
    fn automatic_responder_rejects_otp_echo_unknown_and_missing_fallback_without_leaking() {
        let responder =
            AutoKeyboardInteractiveResponder::new("saved-password".into(), SecretString::default());
        for prompts in [
            vec![prompt("OTP:", false)],
            vec![prompt("HOTP:", false)],
            vec![prompt("One-time password:", false)],
            vec![prompt("Verification code:", false)],
            vec![prompt("Passcode (verification):", false)],
            vec![prompt("PIN:", false)],
            vec![prompt("请输入验证码：", false)],
            vec![prompt("动态口令：", false)],
            vec![prompt("Password:", true)],
            vec![prompt("Username:", false)],
            vec![prompt("Password:", false), prompt("OTP:", false)],
        ] {
            let error = futures::executor::block_on(responder.respond(&prompts))
                .expect_err("unsafe prompt must not be answered");
            assert_eq!(error, TransportError::KeyboardInteractiveResponderFailed);
            let diagnostic = format!("{error} {error:?} {responder:?}");
            assert!(!diagnostic.contains("saved-password"));
            for prompt in prompts {
                assert!(!diagnostic.contains(&prompt.prompt));
            }
        }

        let empty =
            AutoKeyboardInteractiveResponder::new(SecretString::default(), SecretString::default());
        assert_eq!(
            futures::executor::block_on(empty.respond(&[prompt("Password:", false)])),
            Err(TransportError::KeyboardInteractiveResponderFailed)
        );
        assert_eq!(
            futures::executor::block_on(responder.respond(&[])),
            Ok(Vec::new())
        );
    }

    #[test]
    fn totp_matches_rfc_6238_sha1_vectors_and_rejects_invalid_secrets() {
        const SECRET: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        for (unix_seconds, expected) in [
            (59, "287082"),
            (1_111_111_109, "081804"),
            (1_111_111_111, "050471"),
            (1_234_567_890, "005924"),
            (2_000_000_000, "279037"),
            (20_000_000_000, "353130"),
        ] {
            assert_eq!(
                totp_code_at(SECRET, unix_seconds).as_deref(),
                Some(expected)
            );
        }
        for invalid in ["", "not-base32!", "JBSWY3DP", "JBSWY3DPEHPK3PXP="] {
            assert!(totp_code_at(invalid, 59).is_none());
        }
    }

    #[test]
    fn automatic_responder_combines_fallback_password_and_totp_atomically() {
        let password: SecretString = "saved-password".into();
        let secret: SecretString = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ".into();
        let answers = automatic_answers(
            &[
                prompt("Password:", false),
                prompt("Verification code:", false),
            ],
            &password,
            &secret,
            || Some(59),
        )
        .expect("combined credentials");
        assert_eq!(answers, vec!["saved-password", "287082"]);

        let responder = AutoKeyboardInteractiveResponder::new(password.clone(), secret.clone());
        let diagnostic = format!("{responder:?}");
        assert!(!diagnostic.contains("saved-password"));
        assert!(!diagnostic.contains(secret.expose()));

        let otp_only = automatic_answers(
            &[prompt("One-time password:", false)],
            &SecretString::default(),
            &secret,
            || Some(59),
        )
        .expect("OTP-only MFA");
        assert_eq!(otp_only, vec!["287082"]);
        assert_eq!(
            automatic_answers(
                &[prompt("Password:", false), prompt("OTP:", false)],
                &password,
                &SecretString::default(),
                || Some(59),
            ),
            Err(TransportError::KeyboardInteractiveResponderFailed)
        );
        assert_eq!(
            automatic_answers(&[prompt("HOTP code:", false)], &password, &secret, || Some(
                59
            ),),
            Err(TransportError::KeyboardInteractiveResponderFailed)
        );
    }

    #[tokio::test]
    async fn interactive_responder_prompts_for_mixed_credentials_and_auto_fills_only_totp() {
        let (policy, handle) = interactive_auth_channel_with_timeout(Duration::from_secs(5));
        let responder = policy.responder(
            "saved-password".into(),
            "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ".into(),
        );

        let mixed = tokio::spawn({
            let responder = Arc::clone(&responder);
            async move {
                responder
                    .respond(&[prompt("Password:", false), prompt("OTP:", false)])
                    .await
            }
        });
        let request = loop {
            if let Some(request) = handle.try_recv() {
                break request;
            }
            tokio::task::yield_now().await;
        };
        assert_eq!(request.prompts.len(), 2);
        assert!(handle.respond(request.id, ["manual-password", "287082"]));
        assert_eq!(
            mixed.await.expect("join").expect("manual mixed answers"),
            vec!["manual-password", "287082"]
        );

        let otp_only = responder
            .respond(&[prompt("Verification code:", false)])
            .await
            .expect("TOTP-only prompt");
        assert_eq!(otp_only.len(), 1);
        assert_eq!(otp_only[0].len(), 6);
        assert!(otp_only[0].bytes().all(|byte| byte.is_ascii_digit()));
        assert!(handle.try_recv().is_none());

        let task = tokio::spawn({
            let responder = Arc::clone(&responder);
            async move { responder.respond(&[prompt("PIN:", false)]).await }
        });
        let request = loop {
            if let Some(request) = handle.try_recv() {
                break request;
            }
            tokio::task::yield_now().await;
        };
        assert_eq!(request.prompts[0].prompt, "PIN:");
        assert!(handle.cancel_prompt(request.id));
        assert_eq!(
            task.await.expect("join").expect_err("cancelled"),
            TransportError::Cancelled
        );
    }

    #[tokio::test]
    async fn interactive_responder_supports_multiple_prompt_fields_and_redacts_debug() {
        let (policy, handle) = interactive_auth_channel_with_timeout(Duration::from_secs(5));
        let AuthPromptPolicy::Interactive(responder) = &policy else {
            panic!("interactive policy");
        };
        let responder_arc = Arc::clone(responder);
        let responder: Arc<dyn KeyboardInteractiveResponder> = responder_arc;
        let task = tokio::spawn({
            let responder = Arc::clone(&responder);
            async move {
                responder
                    .respond(&[
                        prompt("Password:", false),
                        prompt("OTP code:", true),
                        prompt("UNIX PIN:", false),
                    ])
                    .await
            }
        });
        let request = loop {
            if let Some(request) = handle.try_recv() {
                break request;
            }
            tokio::task::yield_now().await;
        };
        assert_eq!(request.prompts.len(), 3);
        assert_eq!(request.prompts[0].prompt, "Password:");
        assert!(!request.prompts[0].echo);
        assert_eq!(request.prompts[1].prompt, "OTP code:");
        assert!(request.prompts[1].echo);
        let auth = orbit_transport::SshAuth::keyboard_interactive("mfa", Arc::clone(&responder));
        let debug = format!("{request:?} {auth:?}");
        assert!(!debug.contains("Password:"));
        assert!(!debug.contains("UNIX PIN:"));
        assert!(handle.respond(request.id, vec!["pw-secret", "otp-secret", "pin-secret"]));
        let answers = task.await.expect("join").expect("answers");
        assert_eq!(answers, vec!["pw-secret", "otp-secret", "pin-secret"]);
        assert!(!handle.respond(request.id, ["late-secret"]));
    }

    #[tokio::test]
    async fn interactive_responder_times_out_and_honors_cancellation() {
        let (policy, handle) = interactive_auth_channel_with_timeout(Duration::from_millis(20));
        let AuthPromptPolicy::Interactive(responder) = policy else {
            panic!("interactive policy");
        };
        let responder: Arc<dyn KeyboardInteractiveResponder> = responder;
        let error = responder
            .respond(&[prompt("Password:", false)])
            .await
            .expect_err("unanswered prompt times out");
        assert_eq!(error, TransportError::HandshakeTimeout);
        assert!(!handle.respond(1, ["late-secret"]));

        let (policy, handle) = interactive_auth_channel_with_timeout(Duration::from_secs(5));
        let AuthPromptPolicy::Interactive(responder) = policy else {
            panic!("interactive policy");
        };
        let responder: Arc<dyn KeyboardInteractiveResponder> = responder;
        let task =
            tokio::spawn(async move { responder.respond(&[prompt("Password:", false)]).await });
        tokio::task::yield_now().await;
        handle.cancellation_token().cancel();
        assert_eq!(
            task.await.expect("join").expect_err("cancelled"),
            TransportError::Cancelled
        );
    }
}
