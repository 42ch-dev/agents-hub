//! Opaque session streaming, cancellation and frame delivery for Native Shell.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use agents_hub::{
    ApprovalDecision, ApprovalHandler, ApprovalRequest, FrameSink, PureReasoning, ReclaimProof,
    Refusal, Refused, Session as DriverSession, StructuredShotTask, TurnFrame, TurnRequest,
};
use async_trait::async_trait;
use nsh_core::element::{Answer, Callback, Instance, JsError, class};
use serde_json::Value;
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot};

use crate::abort::AbortSignal;
use crate::events::{EventMapper, FrameView, MAX_BYTES_PER_TURN};
use crate::views::{
    ApprovalAnswer, ApprovalRequestView, CapabilityView, ModelSelectionView, ModelView,
    ReclaimProofView, SessionProfileView, TurnOutcomeView, TurnRequestView, handle_closed,
    refusal_to_js_error,
};

/// Default wall-clock bound for one approval callback when no turn timeout is set.
pub(crate) const DEFAULT_APPROVAL_TIMEOUT: Duration = Duration::from_secs(300);

/// Strong session references retained by the NSHM hub for `closeAll()` retries.
///
/// Retry invariant: core `close_all()` re-inserts weak refs for sessions whose
/// close failed while still alive; these strong refs keep the wrapped session
/// alive so a retry calls close again.
pub(crate) type SessionTracker = Arc<Mutex<Vec<Arc<dyn DriverSession>>>>;

pub(crate) fn new_session_tracker() -> SessionTracker {
    Arc::new(Mutex::new(Vec::new()))
}

fn approval_unavailable() -> Refused {
    Refused::new(Refusal::Cancelled, "approval callback unavailable")
}

const MAX_APPROVAL_RAW_CHARS: usize = 1024;
const MAX_APPROVAL_DETAIL_CHARS: usize = 160;

fn approval_callback_failed(detail: &str) -> Refused {
    let message = match sanitize_approval_detail(detail) {
        Some(detail) => format!("approval callback failed: {detail}"),
        None => "approval callback failed".to_owned(),
    };
    Refused::new(Refusal::Internal, message)
}

fn is_format_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{feff}'
    )
}

fn approval_key_is_sensitive(key: &str) -> bool {
    let compact: String = key
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    matches!(
        compact.as_str(),
        "token"
            | "accesstoken"
            | "refreshtoken"
            | "idtoken"
            | "secret"
            | "clientsecret"
            | "key"
            | "apikey"
            | "xapikey"
            | "password"
            | "passwd"
            | "auth"
            | "authorization"
            | "credential"
            | "credentials"
            | "cookie"
            | "session"
            | "bearer"
            | "privatekey"
            | "user"
            | "username"
            | "email"
            | "account"
            | "accountid"
            | "path"
            | "file"
            | "home"
    ) || compact.ends_with("token")
        || compact.ends_with("secret")
        || compact.ends_with("password")
        || compact.ends_with("apikey")
}

fn is_boundary_trim_char(ch: char) -> bool {
    matches!(
        ch,
        '"' | '\''
            | '`'
            | '('
            | ')'
            | '['
            | ']'
            | '{'
            | '}'
            | '<'
            | '>'
            | ','
            | ';'
            | ':'
            | '.'
            | '!'
            | '?'
            | '*'
            | '_'
            | '~'
            | '\u{2018}'
            | '\u{2019}'
            | '\u{201c}'
            | '\u{201d}'
    )
}

fn trim_token_boundary_punctuation(token: &str) -> &str {
    token.trim_matches(is_boundary_trim_char)
}

fn token_has_trailing_sensitive_key(token: &str) -> bool {
    let trimmed =
        token.trim_matches(|ch: char| is_boundary_trim_char(ch) && !matches!(ch, ':' | '='));
    let Some(key) = trimmed
        .strip_suffix(':')
        .or_else(|| trimmed.strip_suffix('='))
    else {
        return false;
    };
    let key = key.trim_matches(is_boundary_trim_char);
    !key.is_empty() && approval_key_is_sensitive(key)
}

fn token_is_bare_sensitive_key(token: &str) -> bool {
    let key = trim_token_boundary_punctuation(token);
    !key.is_empty() && approval_key_is_sensitive(key)
}

fn auth_scheme_label(token: &str) -> Option<&'static str> {
    let trimmed = trim_token_boundary_punctuation(token);
    if trimmed.eq_ignore_ascii_case("bearer") {
        Some("Bearer")
    } else if trimmed.eq_ignore_ascii_case("basic") {
        Some("Basic")
    } else {
        None
    }
}

fn is_auth_scheme(token: &str) -> bool {
    auth_scheme_label(token).is_some()
}

fn token_ends_with_auth_scheme(token: &str) -> bool {
    let trimmed = trim_token_boundary_punctuation(token).to_ascii_lowercase();
    [
        "=bearer",
        ":bearer",
        "=basic",
        ":basic",
        "=\"bearer",
        ":\"bearer",
        "='bearer",
        ":'bearer",
        "=`bearer",
        ":`bearer",
        "=\u{201c}bearer",
        ":\u{201c}bearer",
        "=\u{2018}bearer",
        ":\u{2018}bearer",
    ]
    .iter()
    .any(|suffix| trimmed.ends_with(*suffix))
}

fn unclosed_auth_scheme_quote(token: &str) -> Option<char> {
    if let Some(quote) = opens_unclosed_quote(token) {
        return Some(quote);
    }
    if !token_ends_with_auth_scheme(token) {
        return None;
    }
    let trimmed = trim_token_boundary_punctuation(token);
    let lower = trimmed.to_ascii_lowercase();
    let scheme_len = if lower.ends_with("bearer") {
        "bearer".len()
    } else if lower.ends_with("basic") {
        "basic".len()
    } else {
        return None;
    };
    let quote = trimmed[..trimmed.len() - scheme_len].chars().next_back()?;
    matches!(quote, '"' | '\'' | '`' | '\u{201c}' | '\u{2018}').then_some(quote)
}

fn opens_unclosed_quote(token: &str) -> Option<char> {
    let mut chars = token.chars();
    let first = chars.next()?;
    if matches!(first, '"' | '\'' | '`') && !chars.as_str().contains(first) {
        Some(first)
    } else {
        None
    }
}

/// Mirrors the kernel upstream-error sanitizer for approval callback details.
fn token_is_sensitive(token: &str) -> bool {
    let token = trim_token_boundary_punctuation(token);
    let lower = token.to_ascii_lowercase();
    if let Some((_scheme, rest)) = token.split_once("://") {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if authority.contains('@') {
            return true;
        }
        if let Some((_, query)) = rest.split_once('?') {
            for pair in query.split('&') {
                if let Some((key, value)) = pair.split_once('=')
                    && !value.is_empty()
                    && approval_key_is_sensitive(key)
                {
                    return true;
                }
            }
        }
        return false;
    }
    if token.starts_with('/')
        && [
            "/users/",
            "/home/",
            "/root/",
            "/private/",
            "/var/",
            "/etc/",
            "/tmp/",
            "/opt/",
            "/library/",
            "/applications/",
            "/volumes/",
        ]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
    {
        return true;
    }
    if token.starts_with("~/")
        || token.starts_with("~\\")
        || lower.starts_with("c:\\")
        || lower.starts_with("c:/")
        || token.starts_with("\\\\")
        || lower.contains("/users/")
        || lower.contains("/home/")
        || lower.contains("/private/")
        || lower.contains("\\users\\")
    {
        return true;
    }
    if let Some((local, domain)) = token.split_once('@')
        && !local.is_empty()
        && domain.contains('.')
        && !token.contains('/')
    {
        return true;
    }
    for separator in ['=', ':'] {
        if let Some((key, value)) = token.split_once(separator)
            && !value.is_empty()
            && approval_key_is_sensitive(key)
        {
            return true;
        }
    }
    if [
        "sk-",
        "sk_",
        "ghp_",
        "gho_",
        "ghs_",
        "github_pat_",
        "akia",
        "asia",
        "aiza",
        "xoxb-",
        "xoxp-",
        "eyj",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
    {
        return true;
    }
    if lower.contains("sk-") || lower.contains("ghp_") || lower.contains("github_pat_") {
        return true;
    }
    let len = token.len();
    if len >= 32
        && token
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '/' | '=' | '_' | '-'))
    {
        let hexish = token.chars().all(|ch| ch.is_ascii_hexdigit());
        let has_base64_punctuation =
            token.contains('=') || token.contains('+') || token.contains('/');
        let has_digit = token.chars().any(|ch| ch.is_ascii_digit());
        let has_alpha = token.chars().any(|ch| ch.is_ascii_alphabetic());
        if hexish
            || has_base64_punctuation
            || (has_digit && has_alpha && len >= 40 && !token.contains('-'))
        {
            return true;
        }
    }
    false
}

/// Returns a bounded, secret-free approval failure summary, or `None` when no
/// safe detail remains.
fn sanitize_approval_detail(raw: &str) -> Option<String> {
    let mut cleaned = String::with_capacity(raw.len().min(MAX_APPROVAL_RAW_CHARS));
    for ch in raw.chars().take(MAX_APPROVAL_RAW_CHARS) {
        if ch.is_control() || is_format_char(ch) {
            cleaned.push(' ');
        } else {
            cleaned.push(ch);
        }
    }
    let mut parts = Vec::new();
    let mut tokens = cleaned.split_whitespace().peekable();
    let mut redact_next = false;
    let mut redact_quote = None;
    let mut redacted_only = true;
    while let Some(token) = tokens.next() {
        if let Some(quote) = redact_quote {
            parts.push("[redacted]".to_owned());
            if token.contains(quote) {
                redact_quote = None;
            }
            continue;
        }
        if redact_next {
            if let Some(label) = auth_scheme_label(token) {
                parts.push(label.to_owned());
                if let Some(quote) = unclosed_auth_scheme_quote(token) {
                    redact_next = false;
                    redact_quote = Some(quote);
                }
                continue;
            }
            parts.push("[redacted]".to_owned());
            redact_next = false;
            redact_quote = opens_unclosed_quote(token);
            continue;
        }
        if let Some(label) = auth_scheme_label(token) {
            parts.push(label.to_owned());
            if let Some(quote) = unclosed_auth_scheme_quote(token) {
                redact_quote = Some(quote);
            } else {
                redact_next = true;
            }
            continue;
        }
        let trailing_separator = token_has_trailing_sensitive_key(token);
        let standalone_separator = !trailing_separator
            && token_is_bare_sensitive_key(token)
            && matches!(tokens.peek().copied(), Some(":") | Some("="));
        if trailing_separator || standalone_separator {
            parts.push("[redacted]".to_owned());
            if standalone_separator && let Some(separator) = tokens.next() {
                parts.push(separator.to_owned());
            }
            if matches!(tokens.peek().copied(), Some(next) if is_auth_scheme(next))
                && let Some(next) = tokens.next()
                && let Some(label) = auth_scheme_label(next)
            {
                parts.push(label.to_owned());
                if let Some(quote) = unclosed_auth_scheme_quote(next) {
                    redact_quote = Some(quote);
                    continue;
                }
            }
            redact_next = true;
            continue;
        }
        if token_is_sensitive(token) {
            parts.push("[redacted]".to_owned());
            if token_ends_with_auth_scheme(token) {
                if let Some(quote) = unclosed_auth_scheme_quote(token) {
                    redact_quote = Some(quote);
                } else {
                    redact_next = true;
                }
            }
        } else {
            if token_is_bare_sensitive_key(token) {
                redact_next = true;
            }
            redacted_only = false;
            parts.push(token.to_owned());
        }
    }
    if redacted_only {
        return None;
    }
    let joined = parts.join(" ");
    let bounded: String = joined.chars().take(MAX_APPROVAL_DETAIL_CHARS).collect();
    let trimmed = bounded.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

struct ApprovalJob {
    request: ApprovalRequestView,
    reply: oneshot::Sender<Result<ApprovalDecision, Refused>>,
}

/// Send-safe bridge from the kernel approval handler to the engine-thread callback pump.
pub(crate) struct ApprovalBridge {
    active: Mutex<Option<(u64, mpsc::UnboundedSender<ApprovalJob>)>>,
    next_id: AtomicU64,
    timeout: Duration,
}

impl ApprovalBridge {
    pub(crate) fn new(timeout: Duration) -> Self {
        Self {
            active: Mutex::new(None),
            next_id: AtomicU64::new(0),
            timeout,
        }
    }

    fn activate(&self, sender: mpsc::UnboundedSender<ApprovalJob>) -> ApprovalActivation<'_> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        *self.active.lock().expect("approval bridge poisoned") = Some((id, sender));
        ApprovalActivation { bridge: self, id }
    }
}

struct ApprovalActivation<'a> {
    bridge: &'a ApprovalBridge,
    id: u64,
}

impl Drop for ApprovalActivation<'_> {
    fn drop(&mut self) {
        let mut active = self.bridge.active.lock().expect("approval bridge poisoned");
        if active.as_ref().is_some_and(|(id, _)| *id == self.id) {
            *active = None;
        }
    }
}

#[async_trait]
impl ApprovalHandler for ApprovalBridge {
    async fn approve(&self, request: ApprovalRequest) -> Result<ApprovalDecision, Refused> {
        let sender = self
            .active
            .lock()
            .expect("approval bridge poisoned")
            .as_ref()
            .map(|(_, sender)| sender.clone());
        let Some(sender) = sender else {
            return Err(approval_unavailable());
        };
        let (reply, receiver) = oneshot::channel();
        if sender
            .send(ApprovalJob {
                request: ApprovalRequestView::from(request),
                reply,
            })
            .is_err()
        {
            return Err(approval_unavailable());
        }
        match tokio::time::timeout(self.timeout, receiver).await {
            Ok(Ok(decision)) => decision,
            Ok(Err(_)) => Err(approval_unavailable()),
            Err(_) => Err(Refused::new(
                Refusal::Timeout,
                "approval callback timed out",
            )),
        }
    }
}

struct PendingApproval {
    answer: Answer<Result<ApprovalAnswer, String>>,
    reply: oneshot::Sender<Result<ApprovalDecision, Refused>>,
}

enum PendingOutcome {
    Answered(
        Result<ApprovalAnswer, String>,
        oneshot::Sender<Result<ApprovalDecision, Refused>>,
    ),
    Abandoned,
}

async fn next_approval(pending: &mut Vec<PendingApproval>) -> PendingOutcome {
    std::future::poll_fn(|cx| {
        for index in 0..pending.len() {
            if let Poll::Ready(result) = Pin::new(&mut pending[index].answer).poll(cx) {
                let done = pending.swap_remove(index);
                return Poll::Ready(PendingOutcome::Answered(result, done.reply));
            }
            if Pin::new(&mut pending[index].reply)
                .poll_closed(cx)
                .is_ready()
            {
                pending.swap_remove(index);
                return Poll::Ready(PendingOutcome::Abandoned);
            }
        }
        Poll::Pending
    })
    .await
}

struct CancelState {
    handle: tokio::task::JoinHandle<Result<(), Refused>>,
}

async fn take_finished_cancel(slot: &mut Option<CancelState>) -> Option<Result<(), Refused>> {
    if !slot
        .as_ref()
        .is_some_and(|state| state.handle.is_finished())
    {
        return None;
    }
    slot.take().expect("finished cancel").handle.await.ok()
}

struct BackgroundTask<T>(tokio::task::JoinHandle<T>);

impl<T> BackgroundTask<T> {
    fn spawn<F>(future: F) -> Self
    where
        F: Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        Self(nsh_core::element::background(future))
    }
}

impl<T> Drop for BackgroundTask<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl<T> Future for BackgroundTask<T> {
    type Output = Result<T, tokio::task::JoinError>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.get_mut().0).poll(cx)
    }
}

fn join_refusal<T>(
    joined: Result<Result<T, Refused>, tokio::task::JoinError>,
) -> Result<T, Refused> {
    joined.unwrap_or_else(|_| Err(Refused::from(Refusal::Internal)))
}

async fn cancel_on_abort(
    session: &Arc<dyn DriverSession>,
    turn_started: bool,
    previous_dispatched: bool,
    observed_clear: bool,
) -> Refused {
    let cancel_error = match tokio::time::timeout(Duration::from_secs(5), session.cancel()).await {
        Ok(Err(error)) => Some(error),
        _ => None,
    };
    let dispatched = turn_started
        && if previous_dispatched {
            observed_clear && session.prompt_dispatched()
        } else {
            cancel_error
                .as_ref()
                .is_some_and(|error| error.prompt_dispatched)
                || session.prompt_dispatched()
        };
    Refused::from(Refusal::Cancelled).with_prompt_dispatched(dispatched)
}

pub(crate) async fn close_session(
    session: Arc<dyn DriverSession>,
) -> Result<ReclaimProof, Refused> {
    let close = BackgroundTask::spawn(async move { session.close().await });
    join_refusal(close.await)
}

pub(crate) async fn stream_turn(
    session: Arc<dyn DriverSession>,
    request: TurnRequest,
    on_frame: Option<&Callback<FrameView, ()>>,
    on_approval: Option<&Callback<ApprovalRequestView, ApprovalAnswer>>,
    approval: Option<&ApprovalBridge>,
    turn_timeout: Option<Duration>,
    signal: Option<AbortSignal>,
) -> Result<TurnOutcomeView, JsError> {
    if signal.as_ref().is_some_and(AbortSignal::aborted) {
        return Err(refusal_to_js_error(
            cancel_on_abort(&session, false, false, false).await,
        ));
    }
    let previous_dispatched = session.prompt_dispatched();
    let cancel_session = Arc::clone(&session);
    let observe_session = Arc::clone(&session);
    let turn_started = Arc::new(AtomicBool::new(false));
    let observed_clear = Arc::new(AtomicBool::new(false));
    let turn_started_notify = Arc::new(tokio::sync::Notify::new());
    let task_turn_started = Arc::clone(&turn_started);
    let task_observed_clear = Arc::clone(&observed_clear);
    let task_turn_started_notify = Arc::clone(&turn_started_notify);
    let (sender, mut receiver) = mpsc::unbounded_channel();
    let task = BackgroundTask::spawn(async move {
        let mut sink = JsFrameSink {
            sender,
            mapper: Mutex::new(EventMapper::default()),
            budget: Mutex::new(FrameBudget::default()),
        };
        let turn = async move { session.turn(request, &mut sink).await };
        tokio::pin!(turn);
        std::future::poll_fn(|cx| {
            let poll = turn.as_mut().poll(cx);
            if !task_turn_started.swap(true, Ordering::SeqCst) {
                task_turn_started_notify.notify_one();
            }
            if !task_observed_clear.load(Ordering::SeqCst) && !observe_session.prompt_dispatched() {
                task_observed_clear.store(true, Ordering::SeqCst);
            }
            poll
        })
        .await
    });
    let (approval_rx, _activation) = match (approval, on_approval) {
        (Some(bridge), Some(_)) => {
            let (sender, receiver) = mpsc::unbounded_channel();
            let activation = bridge.activate(sender);
            (Some(receiver), Some(activation))
        }
        _ => (None, None),
    };
    pump_frames(
        task,
        &mut receiver,
        on_frame,
        on_approval,
        approval_rx,
        cancel_session,
        turn_started,
        turn_started_notify,
        previous_dispatched,
        observed_clear,
        turn_timeout,
        signal,
    )
    .await
    .map(TurnOutcomeView::from)
    .map_err(refusal_to_js_error)
}

#[allow(clippy::too_many_arguments)]
async fn pump_frames<T>(
    mut task: BackgroundTask<Result<T, Refused>>,
    receiver: &mut mpsc::UnboundedReceiver<FrameView>,
    on_frame: Option<&Callback<FrameView, ()>>,
    on_approval: Option<&Callback<ApprovalRequestView, ApprovalAnswer>>,
    mut approval_rx: Option<mpsc::UnboundedReceiver<ApprovalJob>>,
    session: Arc<dyn DriverSession>,
    turn_started: Arc<AtomicBool>,
    turn_started_notify: Arc<tokio::sync::Notify>,
    previous_dispatched: bool,
    observed_clear: Arc<AtomicBool>,
    turn_timeout: Option<Duration>,
    signal: Option<AbortSignal>,
) -> Result<T, Refused> {
    let mut pending: Vec<PendingApproval> = Vec::new();
    let mut deadline =
        turn_timeout.and_then(|timeout| tokio::time::Instant::now().checked_add(timeout));
    let mut paused_at: Option<tokio::time::Instant> = None;
    let result = loop {
        if turn_started.load(Ordering::SeqCst)
            && !observed_clear.load(Ordering::SeqCst)
            && !session.prompt_dispatched()
        {
            observed_clear.store(true, Ordering::SeqCst);
        }
        tokio::select! {
            biased;
            joined = &mut task => {
                let result = join_refusal(joined);
                receiver.close();
                while let Ok(frame) = receiver.try_recv() {
                    if let Some(on_frame) = on_frame {
                        on_frame.post(frame);
                    }
                }
                break result;
            }
            _ = async {
                match signal.as_ref() {
                    Some(signal) => signal.wait().await,
                    None => std::future::pending::<()>().await,
                }
                while !turn_started.load(Ordering::SeqCst) {
                    turn_started_notify.notified().await;
                }
            }, if signal.is_some() => {
                let cancel_error =
                    match tokio::time::timeout(Duration::from_secs(5), session.cancel()).await {
                        Ok(Err(error)) => Some(error),
                        _ => None,
                    };
                if previous_dispatched && !observed_clear.load(Ordering::SeqCst) {
                    // Ambiguous reused-session abort: accept settlement evidence from the turn task.
                    let settled = tokio::time::timeout(Duration::from_millis(500), async {
                        loop {
                            tokio::select! {
                                biased;
                                joined = &mut task => break Some(join_refusal(joined)),
                                frame = receiver.recv() => {
                                    if frame.is_none() {
                                        break Some(join_refusal((&mut task).await));
                                    }
                                }
                                job = async {
                                    approval_rx
                                        .as_mut()
                                        .expect("approval channel")
                                        .recv()
                                        .await
                                }, if approval_rx.is_some() => match job {
                                    Some(job) => {
                                        let _ = job.reply.send(Err(approval_unavailable()));
                                    }
                                    None => approval_rx = None,
                                },
                            }
                        }
                    })
                    .await;
                    let dispatched = match settled {
                        Ok(Some(Err(error))) => error.prompt_dispatched,
                        Ok(Some(Ok(_))) => session.prompt_dispatched(),
                        _ => match cancel_error.as_ref() {
                            // INVALID_INPUT also signals a duplicate cancel on an active turn.
                            Some(error) if error.code == Refusal::InvalidInput => {
                                session.prompt_dispatched()
                            }
                            Some(error) => error.prompt_dispatched,
                            None => session.prompt_dispatched(),
                        },
                    };
                    break Err(Refused::from(Refusal::Cancelled).with_prompt_dispatched(dispatched));
                }
                let dispatched = if previous_dispatched {
                    session.prompt_dispatched()
                } else {
                    cancel_error
                        .as_ref()
                        .is_some_and(|error| error.prompt_dispatched)
                        || session.prompt_dispatched()
                };
                break Err(Refused::from(Refusal::Cancelled).with_prompt_dispatched(dispatched));
            }
            frame = receiver.recv() => match frame {
                Some(frame) => {
                    if let Some(on_frame) = on_frame {
                        on_frame.post(frame);
                    }
                }
                None => break join_refusal((&mut task).await),
            },
            job = async {
                approval_rx
                    .as_mut()
                    .expect("approval channel")
                    .recv()
                    .await
            }, if approval_rx.is_some() => match job {
                Some(job) => match on_approval {
                    Some(callback) => {
                        if pending.is_empty() && paused_at.is_none() {
                            paused_at = Some(tokio::time::Instant::now());
                        }
                        let answer = callback.call_async(job.request);
                        pending.push(PendingApproval {
                            answer,
                            reply: job.reply,
                        });
                    }
                    None => {
                        let _ = job.reply.send(Err(approval_unavailable()));
                    }
                },
                None => approval_rx = None,
            },
            _ = tokio::time::sleep(Duration::from_millis(10)),
                if previous_dispatched && !observed_clear.load(Ordering::SeqCst) => {
                if turn_started.load(Ordering::SeqCst) && !session.prompt_dispatched() {
                    observed_clear.store(true, Ordering::SeqCst);
                }
            }
            done = next_approval(&mut pending), if !pending.is_empty() => {
                if let PendingOutcome::Answered(result, reply) = done {
                    let decision = match result {
                        Ok(answer) => Ok(ApprovalDecision::from(answer.0)),
                        Err(detail) => Err(approval_callback_failed(&detail)),
                    };
                    let _ = reply.send(decision);
                }
                if pending.is_empty()
                    && let (Some(deadline), Some(paused)) = (deadline.as_mut(), paused_at.take())
                {
                    *deadline += paused.elapsed();
                }
            }
            _ = tokio::time::sleep_until(
                deadline.unwrap_or_else(tokio::time::Instant::now)
            ), if deadline.is_some() && pending.is_empty() => {
                match tokio::time::timeout(Duration::from_secs(5), session.cancel()).await {
                    Ok(Err(error)) if error.code != Refusal::Timeout => {
                        let dispatched = error.prompt_dispatched || session.prompt_dispatched();
                        break Err(error.with_prompt_dispatched(dispatched));
                    }
                    _ => {
                        break Err(Refused::from(Refusal::Timeout)
                            .with_prompt_dispatched(session.prompt_dispatched()));
                    }
                }
            }
        }
    };
    task.0.abort();
    receiver.close();
    while receiver.try_recv().is_ok() {}
    for pending in pending.drain(..) {
        let _ = pending.reply.send(Err(approval_unavailable()));
    }
    if let Some(rx) = approval_rx.as_mut() {
        rx.close();
        while let Ok(job) = rx.try_recv() {
            let _ = job.reply.send(Err(approval_unavailable()));
        }
    }
    result
}

/// Opaque live session with streaming and cancellation.
#[class]
pub struct Session {
    pub(crate) session: Arc<dyn DriverSession>,
    profile: SessionProfileView,
    cancel: Arc<AsyncMutex<Option<CancelState>>>,
    approval: Option<Arc<ApprovalBridge>>,
    turn_gate: Arc<AsyncMutex<()>>,
    turn_timeout: Option<Duration>,
    tracker: Option<SessionTracker>,
}

impl Session {
    #[cfg(test)]
    pub(crate) fn new(
        session: Box<dyn DriverSession>,
        profile: SessionProfileView,
        approval: Option<Arc<ApprovalBridge>>,
        turn_timeout: Option<Duration>,
    ) -> Self {
        Self::from_shared(Arc::from(session), profile, approval, turn_timeout, None)
    }

    pub(crate) fn tracked(
        session: Arc<dyn DriverSession>,
        profile: SessionProfileView,
        approval: Option<Arc<ApprovalBridge>>,
        turn_timeout: Option<Duration>,
        tracker: SessionTracker,
    ) -> Self {
        tracker
            .lock()
            .expect("session tracker poisoned")
            .push(Arc::clone(&session));
        Self::from_shared(session, profile, approval, turn_timeout, Some(tracker))
    }

    fn from_shared(
        session: Arc<dyn DriverSession>,
        profile: SessionProfileView,
        approval: Option<Arc<ApprovalBridge>>,
        turn_timeout: Option<Duration>,
        tracker: Option<SessionTracker>,
    ) -> Self {
        Self {
            session,
            profile,
            cancel: Arc::new(AsyncMutex::new(None)),
            approval,
            turn_gate: Arc::new(AsyncMutex::new(())),
            turn_timeout,
            tracker,
        }
    }

    /// Converts one turn request and enforces the pre-turn seal check.
    ///
    /// # Errors
    /// Returns a deterministic refusal or an invalid request error.
    pub(crate) async fn prepare_turn(
        session: &Arc<dyn DriverSession>,
        profile: SessionProfileView,
        request: TurnRequestView,
    ) -> Result<(TurnRequest, Option<AbortSignal>), JsError> {
        let signal = request.signal;
        if request
            .profile
            .is_some_and(|requested| requested != profile)
        {
            return Err(refusal_to_js_error(Refused::from(Refusal::InvalidInput)));
        }
        let invalid = || refusal_to_js_error(Refused::from(Refusal::InvalidInput));
        let request = match profile {
            SessionProfileView::Agentic => {
                if request.consent.is_some()
                    || request.output_schema.is_some()
                    || request.instructions.is_some()
                {
                    return Err(invalid());
                }
                if request.attachments.is_empty() {
                    TurnRequest::Agentic {
                        prompt: request.prompt,
                    }
                } else {
                    if request.attachments.iter().any(|block| !block.is_valid()) {
                        return Err(invalid());
                    }
                    let mut content = Vec::with_capacity(request.attachments.len() + 1);
                    if !request.prompt.is_empty() {
                        content.push(agents_hub::ContentBlock::Text {
                            text: request.prompt,
                        });
                    }
                    content.extend(
                        request
                            .attachments
                            .into_iter()
                            .map(agents_hub::ContentBlock::from),
                    );
                    TurnRequest::Multimodal { content }
                }
            }
            SessionProfileView::PureReasoning => {
                if !request.attachments.is_empty() {
                    return Err(invalid());
                }
                let consent = request
                    .consent
                    .ok_or_else(|| refusal_to_js_error(Refused::from(Refusal::ConsentMissing)))?;
                TurnRequest::PureReasoning(
                    PureReasoning::new(
                        agents_hub::Destination::new(
                            consent.provider,
                            consent.model_id,
                            consent.api,
                            consent.base_url,
                        ),
                        request.prompt,
                        request.output_schema.unwrap_or(Value::Null),
                    )
                    .map_err(refusal_to_js_error)?
                    .with_instructions(request.instructions),
                )
            }
            SessionProfileView::StructuredShot => {
                if request.consent.is_some() || !request.attachments.is_empty() {
                    return Err(invalid());
                }
                let output_schema = request.output_schema.ok_or_else(invalid)?;
                TurnRequest::StructuredShot(
                    StructuredShotTask::new(request.prompt, output_schema)
                        .with_instructions(request.instructions),
                )
            }
        };
        if let TurnRequest::PureReasoning(pure) = &request
            && !session.pure_reasoning_support().is_supported()
        {
            if signal.as_ref().is_some_and(AbortSignal::aborted) {
                return Err(refusal_to_js_error(
                    cancel_on_abort(session, false, false, false).await,
                ));
            }
            let driver = Arc::clone(session);
            let mut attestation = BackgroundTask::spawn(async move { driver.attest().await });
            let attestation = tokio::select! {
                biased;
                joined = &mut attestation => {
                    join_refusal(joined).map_err(refusal_to_js_error)?
                }
                () = async {
                    match signal.as_ref() {
                        Some(signal) => signal.wait().await,
                        None => std::future::pending::<()>().await,
                    }
                }, if signal.is_some() => {
                    return Err(refusal_to_js_error(
                        cancel_on_abort(session, false, false, false).await,
                    ));
                }
            };
            if signal.as_ref().is_some_and(AbortSignal::aborted) {
                return Err(refusal_to_js_error(
                    cancel_on_abort(session, false, false, false).await,
                ));
            }
            attestation
                .check_prelude(&pure.destination)
                .map_err(refusal_to_js_error)?;
        }
        Ok((request, signal))
    }
}

#[class]
impl Session {
    /// Streams one turn, posting sanitized frames before resolving the outcome.
    ///
    /// # Errors
    /// Returns a deterministic refusal or `HANDLE_CLOSED` after disposal.
    pub async fn turn(
        this: Instance<Self>,
        request: TurnRequestView,
        #[args(on_frame)] on_frame: Option<Callback<FrameView, ()>>,
        #[args(request)] on_approval: Option<Callback<ApprovalRequestView, ApprovalAnswer>>,
    ) -> Result<TurnOutcomeView, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let (session, profile, approval, turn_gate, turn_timeout) = this.with(|value| {
            (
                value.session.clone(),
                value.profile,
                value.approval.clone(),
                value.turn_gate.clone(),
                value.turn_timeout,
            )
        });
        let gate_signal = request.signal.clone();
        let _turn = tokio::select! {
            biased;
            gate = turn_gate.lock() => gate,
            () = async {
                match gate_signal.as_ref() {
                    Some(signal) => signal.wait().await,
                    None => std::future::pending::<()>().await,
                }
            }, if gate_signal.is_some() => {
                return Err(refusal_to_js_error(
                    Refused::from(Refusal::Cancelled).with_prompt_dispatched(false),
                ));
            }
        };
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let (request, signal) = Self::prepare_turn(&session, profile, request).await?;
        stream_turn(
            session,
            request,
            on_frame.as_ref(),
            on_approval.as_ref(),
            approval.as_deref(),
            turn_timeout,
            signal,
        )
        .await
    }

    /// Returns the opaque session identifier without host details.
    ///
    /// # Errors
    /// Returns `HANDLE_CLOSED` after the session is disposed.
    pub fn id(this: Instance<Self>) -> Result<String, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        Ok(this.with(|value| value.session.id().as_str().to_owned()))
    }

    /// Returns the native resume token when the driver exposes one.
    ///
    /// # Errors
    /// Returns `HANDLE_CLOSED` after the session is disposed.
    pub fn resume_token(this: Instance<Self>) -> Result<Option<String>, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        Ok(this.with(|value| value.session.resume_token()))
    }

    /// Delivers a mid-turn steering prompt to the active turn.
    ///
    /// # Errors
    /// Returns the driver's deterministic refusal or `HANDLE_CLOSED` after disposal.
    pub async fn steer(this: Instance<Self>, prompt: String) -> Result<(), JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let session = this.with(|value| value.session.clone());
        join_refusal(BackgroundTask::spawn(async move { session.steer(prompt).await }).await)
            .map_err(refusal_to_js_error)
    }

    /// Returns the measured narrowed capabilities of the open session.
    ///
    /// # Errors
    /// Returns `HANDLE_CLOSED` after the session is disposed.
    pub fn capabilities(this: Instance<Self>) -> Result<CapabilityView, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        Ok(this.with(|value| value.session.capabilities()).into())
    }

    /// Returns models advertised by the open session.
    ///
    /// # Errors
    /// Returns the driver's deterministic refusal or `HANDLE_CLOSED` after disposal.
    pub async fn advertised_models(this: Instance<Self>) -> Result<Vec<ModelView>, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let session = this.with(|value| value.session.clone());
        let models = join_refusal(
            BackgroundTask::spawn(async move { session.advertised_models().await }).await,
        )
        .map_err(refusal_to_js_error)?;
        Ok(models.into_iter().map(ModelView::from).collect())
    }

    /// Returns the model currently selected by the open session, when reported.
    ///
    /// # Errors
    /// Returns the driver's deterministic refusal or `HANDLE_CLOSED` after disposal.
    pub async fn current_model(this: Instance<Self>) -> Result<Option<ModelView>, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let session = this.with(|value| value.session.clone());
        let model =
            join_refusal(BackgroundTask::spawn(async move { session.current_model().await }).await)
                .map_err(refusal_to_js_error)?;
        Ok(model.map(ModelView::from))
    }

    /// Switches the model of the open session in place.
    ///
    /// # Errors
    /// Returns the driver's deterministic refusal or `HANDLE_CLOSED` after disposal.
    pub async fn set_model(
        this: Instance<Self>,
        selection: ModelSelectionView,
    ) -> Result<(), JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let (session, turn_gate) =
            this.with(|value| (value.session.clone(), value.turn_gate.clone()));
        let selection: agents_hub::ModelSelection = selection.into();
        let _gate = turn_gate.lock().await;
        if this.is_disposed() {
            return Err(handle_closed());
        }
        join_refusal(BackgroundTask::spawn(async move { session.set_model(selection).await }).await)
            .map_err(refusal_to_js_error)
    }

    /// Requests cancellation and waits for the active turn to settle.
    ///
    /// # Errors
    /// Returns the driver's deterministic cancellation refusal, or `TIMEOUT` when
    /// the five-second cancellation deadline elapses.
    pub async fn cancel(this: Instance<Self>) -> Result<(), JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let session = this.with(|value| value.session.clone());
        let cancel = this.with(|value| value.cancel.clone());
        let mut slot = cancel.lock().await;
        if slot
            .as_ref()
            .is_some_and(|state| !state.handle.is_finished())
        {
            return Err(refusal_to_js_error(Refused::from(Refusal::InvalidInput)));
        }
        if let Some(Err(error)) = take_finished_cancel(&mut slot).await {
            return Err(refusal_to_js_error(error));
        }
        let driver = session.clone();
        let operation = nsh_core::element::background(async move { driver.cancel().await });
        *slot = Some(CancelState { handle: operation });
        match tokio::time::timeout(
            Duration::from_secs(5),
            &mut slot.as_mut().expect("cancel operation").handle,
        )
        .await
        {
            Ok(Ok(result)) => {
                *slot = None;
                result.map_err(refusal_to_js_error)
            }
            Ok(Err(_)) => {
                *slot = None;
                Err(refusal_to_js_error(Refused::from(Refusal::Internal)))
            }
            Err(_) => match take_finished_cancel(&mut slot).await {
                Some(Err(error)) => Err(refusal_to_js_error(error)),
                Some(Ok(())) | None => Err(refusal_to_js_error(Refused::from(Refusal::Timeout))),
            },
        }
    }

    /// Reclaims the session and returns the driver's real proof.
    ///
    /// # Errors
    /// Returns a deterministic refusal when reclaim cannot be proven.
    pub async fn close(this: Instance<Self>) -> Result<ReclaimProofView, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let (session, cancel, tracker) = this.with(|value| {
            (
                value.session.clone(),
                value.cancel.clone(),
                value.tracker.clone(),
            )
        });
        let tracked = tracker.as_ref().map(|_| session.clone());
        let pending = cancel.lock().await.take();
        let mut close = BackgroundTask::spawn(async move { session.close().await });
        let mut proof = None;
        let mut cancel_error = None;
        if let Some(mut state) = pending {
            let mut consumed = false;
            if state.handle.is_finished() {
                cancel_error = match (&mut state.handle).await {
                    Ok(result) => result.err(),
                    Err(_) => Some(Refused::from(Refusal::Internal)),
                };
                consumed = true;
            } else {
                let _ = tokio::time::timeout(Duration::from_secs(5), async {
                    tokio::select! {
                        biased;
                        result = &mut close => {
                            proof = Some(join_refusal(result));
                        }
                        result = &mut state.handle => {
                            cancel_error = match result {
                                Ok(result) => result.err(),
                                Err(_) => Some(Refused::from(Refusal::Internal)),
                            };
                            consumed = true;
                        }
                    }
                })
                .await;
            }
            if state.handle.is_finished() && !consumed {
                cancel_error = match (&mut state.handle).await {
                    Ok(result) => result.err(),
                    Err(_) => Some(Refused::from(Refusal::Internal)),
                };
            }
        }
        let proof = match proof {
            Some(proof) => proof,
            None => join_refusal((&mut close).await),
        };
        match proof {
            Ok(proof) => {
                if let (Some(tracker), Some(tracked)) = (tracker, tracked) {
                    tracker
                        .lock()
                        .expect("session tracker poisoned")
                        .retain(|entry| !Arc::ptr_eq(entry, &tracked));
                }
                this.dispose();
                match cancel_error {
                    Some(error) => Err(refusal_to_js_error(error)),
                    None => Ok(ReclaimProofView::from(proof)),
                }
            }
            Err(close_error) => match cancel_error {
                Some(cancel_error) => Err(crate::merge_close_error(
                    close_error,
                    &refusal_to_js_error(cancel_error),
                    "cancel error",
                )),
                None => Err(refusal_to_js_error(close_error)),
            },
        }
    }
}

#[derive(Default)]
pub(crate) struct FrameBudget {
    bytes: usize,
}

pub(crate) struct JsFrameSink {
    pub(crate) sender: mpsc::UnboundedSender<FrameView>,
    pub(crate) mapper: Mutex<EventMapper>,
    pub(crate) budget: Mutex<FrameBudget>,
}

impl FrameSink for JsFrameSink {
    fn push(&mut self, frame: TurnFrame) -> Result<(), Refused> {
        let mut mapper = self.mapper.lock().expect("event mapper poisoned");
        let frame = mapper.map(frame);
        let bytes = frame.budget_bytes();
        let mut budget = self.budget.lock().expect("frame budget poisoned");
        let total_bytes = budget.bytes.saturating_add(bytes);
        if total_bytes > MAX_BYTES_PER_TURN {
            return Err(Refused::new(
                Refusal::ProtocolError,
                format!("turn frame budget of {MAX_BYTES_PER_TURN} bytes exceeded"),
            ));
        }
        budget.bytes = total_bytes;
        drop(budget);
        self.sender
            .send(frame)
            .map_err(|_| Refusal::Cancelled.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{FRAME_OVERHEAD_BYTES, USAGE_FRAME_BYTES};
    use crate::views::{Cleanup as CleanupView, ReclaimClass, TreeExit as TreeExitView};
    use agents_hub::{
        AbortObservation, Cleanup, LeaderExit, ReclaimProof, ReclaimReason, TreeExit,
    };
    use agents_hub::{
        Attestation, Capabilities, CapabilitySupport, PureReasoningSupport, SessionHandle,
        TurnOutcome,
    };
    use async_trait::async_trait;
    use serde_json::json;
    use tokio::sync::Notify;

    struct GatedDriver {
        cancel_entered: Arc<Notify>,
        close_entered: Arc<Notify>,
        release_cancel: Arc<Notify>,
        release_close: Arc<Notify>,
        pure_reasoning_support: PureReasoningSupport,
    }

    #[async_trait]
    impl DriverSession for GatedDriver {
        fn id(&self) -> SessionHandle {
            SessionHandle::mint()
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities::default()
        }

        fn pure_reasoning_support(&self) -> PureReasoningSupport {
            self.pure_reasoning_support
        }

        async fn attest(&self) -> Result<Attestation, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn turn(
            &self,
            _request: TurnRequest,
            _sink: &mut dyn FrameSink,
        ) -> Result<TurnOutcome, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn cancel(&self) -> Result<(), Refused> {
            self.cancel_entered.notify_one();
            self.release_cancel.notified().await;
            Ok(())
        }

        async fn close(&self) -> Result<ReclaimProof, Refused> {
            self.close_entered.notify_one();
            self.release_close.notified().await;
            Ok(ReclaimProof::new(
                None,
                ReclaimReason::Shutdown,
                LeaderExit::Gone,
                TreeExit::Gone,
                AbortObservation::NotRequested,
                Cleanup::Done {
                    escalated_to_kill: false,
                },
            ))
        }
    }

    struct ZombieDriver;

    #[async_trait]
    impl DriverSession for ZombieDriver {
        fn id(&self) -> SessionHandle {
            SessionHandle::mint()
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities::default()
        }

        async fn attest(&self) -> Result<Attestation, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn turn(
            &self,
            _request: TurnRequest,
            _sink: &mut dyn FrameSink,
        ) -> Result<TurnOutcome, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn cancel(&self) -> Result<(), Refused> {
            Ok(())
        }

        async fn close(&self) -> Result<ReclaimProof, Refused> {
            Ok(ReclaimProof::new(
                Some(4242),
                ReclaimReason::Shutdown,
                LeaderExit::Gone,
                TreeExit::ZombiesOnly,
                AbortObservation::NotRequested,
                Cleanup::Done {
                    escalated_to_kill: false,
                },
            ))
        }
    }

    #[test]
    fn usage_frame_is_mapped_and_charged_against_turn_budget() {
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let mut sink = JsFrameSink {
            sender,
            mapper: Mutex::new(EventMapper::default()),
            budget: Mutex::new(FrameBudget::default()),
        };
        sink.push(TurnFrame::Usage {
            usage: agents_hub::Usage::new(7, 9).into(),
        })
        .expect("usage frame within budget");
        let frame = receiver.try_recv().expect("forwarded usage frame");
        assert!(matches!(
            frame,
            FrameView::Usage { seq: 1, usage }
                if usage.input_tokens == 7 && usage.output_tokens == 9
        ));
        assert_eq!(
            sink.budget.lock().expect("budget").bytes,
            USAGE_FRAME_BYTES + FRAME_OVERHEAD_BYTES
        );
    }

    #[test]
    fn sink_refuses_empty_delta_flood_before_unbounded_queue_growth() {
        let (sender, _receiver) = mpsc::unbounded_channel();
        let mut sink = JsFrameSink {
            sender,
            mapper: Mutex::new(EventMapper::default()),
            budget: Mutex::new(FrameBudget::default()),
        };
        let limit = MAX_BYTES_PER_TURN / FRAME_OVERHEAD_BYTES;
        for _ in 0..limit {
            sink.push(TurnFrame::Text {
                delta: String::new(),
            })
            .expect("empty delta within budget");
        }
        let error = sink
            .push(TurnFrame::Text {
                delta: String::new(),
            })
            .expect_err("empty-delta flood must exceed turn frame budget");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert_eq!(
            error.message,
            format!("turn frame budget of {MAX_BYTES_PER_TURN} bytes exceeded")
        );
    }

    #[tokio::test]
    async fn pump_frames_awaits_task_when_channel_closes_first() {
        let (sender, mut receiver) = mpsc::unbounded_channel::<FrameView>();
        sender
            .send(FrameView::Plan {
                seq: 1,
                text: "first".to_owned(),
            })
            .expect("queued frame");
        drop(sender);
        let task = BackgroundTask::spawn(async {
            tokio::task::yield_now().await;
            Ok::<_, Refused>(7_u32)
        });
        let outcome = pump_frames(
            task,
            &mut receiver,
            None,
            None,
            None,
            Arc::new(ZombieDriver),
            Arc::new(AtomicBool::new(false)),
            Arc::new(tokio::sync::Notify::new()),
            false,
            Arc::new(AtomicBool::new(false)),
            None,
            None,
        )
        .await;
        assert_eq!(outcome.expect("turn outcome"), 7);
    }

    struct TurnHangDriver {
        cancelled: Arc<std::sync::atomic::AtomicBool>,
        cancel_error: Option<(Refusal, &'static str, bool)>,
    }

    #[async_trait]
    impl DriverSession for TurnHangDriver {
        fn id(&self) -> SessionHandle {
            SessionHandle::mint()
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities::default()
        }

        async fn attest(&self) -> Result<Attestation, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn turn(
            &self,
            _request: TurnRequest,
            _sink: &mut dyn FrameSink,
        ) -> Result<TurnOutcome, Refused> {
            std::future::pending().await
        }

        async fn cancel(&self) -> Result<(), Refused> {
            self.cancelled.store(true, Ordering::SeqCst);
            match self.cancel_error {
                Some((code, message, dispatched)) => {
                    Err(Refused::new(code, message).with_prompt_dispatched(dispatched))
                }
                None => Ok(()),
            }
        }

        async fn close(&self) -> Result<ReclaimProof, Refused> {
            Err(Refusal::Unsupported.into())
        }
    }

    #[tokio::test]
    async fn turn_timeout_preserves_non_timeout_cancel_refusal() {
        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let error = stream_turn(
            Arc::new(TurnHangDriver {
                cancelled,
                cancel_error: Some((Refusal::Internal, "cancel refused", true)),
            }),
            TurnRequest::Agentic {
                prompt: "hang".to_owned(),
            },
            None,
            None,
            None,
            Some(Duration::from_millis(20)),
            None,
        )
        .await
        .expect_err("refused cancel must surface instead of TIMEOUT");
        assert_eq!(error.code(), Some("INTERNAL"));
        assert_eq!(error.message(), "cancel refused");
        let JsError::Fields(fields) = &error else {
            panic!("cancel refusal must attach fields");
        };
        assert_eq!(
            fields
                .field("promptDispatched")
                .and_then(serde_json::Value::as_bool),
            Some(true)
        );
    }

    #[tokio::test]
    async fn turn_timeout_cancels_and_refuses_interactive_turn() {
        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let driver = Arc::new(TurnHangDriver {
            cancelled: Arc::clone(&cancelled),
            cancel_error: None,
        }) as Arc<dyn DriverSession>;
        let error = stream_turn(
            driver,
            TurnRequest::Agentic {
                prompt: "hang".to_owned(),
            },
            None,
            None,
            None,
            Some(Duration::from_millis(20)),
            None,
        )
        .await
        .expect_err("bounded interactive turn must time out");
        assert_eq!(error.code(), Some("TIMEOUT"));
        assert!(cancelled.load(Ordering::SeqCst));
    }

    #[test]
    fn approval_failure_details_are_sanitized_and_bounded() {
        assert_eq!(
            approval_callback_failed("approval callback threw").message,
            "approval callback failed: approval callback threw"
        );
        let redacted = approval_callback_failed(
            "policy failed: Bearer sk-live-secret-123456 token=ghp_secret12345 password=hunter2 \u{202e}",
        );
        assert!(redacted.message.starts_with("approval callback failed:"));
        for secret in ["sk-live-secret-123456", "ghp_secret12345", "hunter2"] {
            assert!(
                !redacted.message.contains(secret),
                "sanitized message leaked a secret"
            );
        }
        assert!(!redacted.message.contains('\u{202e}'));
        assert_eq!(
            approval_callback_failed("Bearer sk-live-secret-123456").message,
            "approval callback failed"
        );
        let long = approval_callback_failed(&"word ".repeat(100));
        assert!(long.message.len() <= "approval callback failed: ".len() + 160);
    }

    #[tokio::test]
    async fn close_projects_zombies_only_as_reclaimed_without_survivors() {
        let instance = Instance::new(Session::new(
            Box::new(ZombieDriver),
            SessionProfileView::Agentic,
            None,
            None,
        ));
        let proof = Session::close(instance.clone())
            .await
            .expect("zombies_only close");
        assert_eq!(proof.tree_exit, TreeExitView::ZombiesOnly);
        assert_eq!(proof.class, ReclaimClass::Reclaimed);
        assert_eq!(proof.survivors, 0);
        assert_eq!(proof.cleanup, CleanupView::Done);
        assert!(instance.is_disposed());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancel_after_close_releases_lock_does_not_panic_past_dispose() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let cancel_entered = Arc::new(Notify::new());
                let close_entered = Arc::new(Notify::new());
                let release_cancel = Arc::new(Notify::new());
                let release_close = Arc::new(Notify::new());
                let instance = Instance::new(Session::new(
                    Box::new(GatedDriver {
                        cancel_entered: cancel_entered.clone(),
                        close_entered: close_entered.clone(),
                        release_cancel: release_cancel.clone(),
                        release_close: release_close.clone(),
                        pure_reasoning_support: PureReasoningSupport::all(
                            CapabilitySupport::ProtocolUnsupported,
                        ),
                    }),
                    SessionProfileView::Agentic,
                    None,
                    None,
                ));
                let close_instance = instance.clone();
                let close =
                    tokio::task::spawn_local(async move { Session::close(close_instance).await });
                close_entered.notified().await;
                let cancel_instance = instance.clone();
                let cancel =
                    tokio::task::spawn_local(async move { Session::cancel(cancel_instance).await });
                cancel_entered.notified().await;
                release_close.notify_one();
                let proof = close.await.expect("close task").expect("close proof");
                assert_eq!(proof.tree_exit, TreeExitView::Gone);
                release_cancel.notify_one();
                cancel
                    .await
                    .expect("cancel task")
                    .expect("cancel after dispose");
            })
            .await;
    }

    fn gated_driver(support: CapabilitySupport) -> Arc<dyn DriverSession> {
        Arc::new(GatedDriver {
            cancel_entered: Arc::new(Notify::new()),
            close_entered: Arc::new(Notify::new()),
            release_cancel: Arc::new(Notify::new()),
            release_close: Arc::new(Notify::new()),
            pure_reasoning_support: PureReasoningSupport::all(support),
        }) as Arc<dyn DriverSession>
    }

    fn pure_request() -> TurnRequestView {
        TurnRequestView {
            profile: Some(SessionProfileView::PureReasoning),
            consent: Some(crate::views::DestinationView {
                provider: "test".to_owned(),
                model_id: "test-model".to_owned(),
                api: "test".to_owned(),
                base_url: "https://test.invalid".to_owned(),
            }),
            prompt: "{}".to_owned(),
            output_schema: None,
            instructions: None,
            attachments: Vec::new(),
            signal: None,
        }
    }

    fn structured_request(prompt: &str, schema: serde_json::Value) -> TurnRequestView {
        TurnRequestView {
            profile: Some(SessionProfileView::StructuredShot),
            consent: None,
            prompt: prompt.to_owned(),
            output_schema: Some(schema),
            instructions: None,
            attachments: Vec::new(),
            signal: None,
        }
    }

    #[tokio::test]
    async fn prepare_structured_shot_preserves_payload_canaries() {
        let prompt = "\\ /Users/private/file api_key".to_owned();
        let output_schema = json!({"data": "x".repeat(70 * 1024)});
        let driver = gated_driver(CapabilitySupport::ProtocolUnsupported);
        let (prepared, _signal) = Session::prepare_turn(
            &driver,
            SessionProfileView::StructuredShot,
            structured_request(&prompt, output_schema.clone()),
        )
        .await
        .expect("structured shot request prepares");
        let TurnRequest::StructuredShot(task) = prepared else {
            panic!("expected StructuredShot request");
        };
        assert_eq!(task.prompt, prompt);
        assert_eq!(task.output_schema, output_schema);
    }

    #[tokio::test]
    async fn prepare_turn_uses_pure_reasoning_support_for_prelude_gate() {
        let supported = gated_driver(CapabilitySupport::Supported);
        let (prepared, _signal) = Session::prepare_turn(
            &supported,
            SessionProfileView::PureReasoning,
            pure_request(),
        )
        .await
        .expect("supported PureReasoning session skips prelude attestation");
        assert!(matches!(prepared, TurnRequest::PureReasoning(_)));

        let unsupported = gated_driver(CapabilitySupport::ProtocolUnsupported);
        let error = Session::prepare_turn(
            &unsupported,
            SessionProfileView::PureReasoning,
            pure_request(),
        )
        .await
        .expect_err("unsupported PureReasoning session must attest");
        assert_eq!(error.code(), Some("UNSUPPORTED"));
    }

    #[tokio::test]
    async fn prepare_turn_forwards_pure_and_structured_shot_instructions() {
        let driver = gated_driver(CapabilitySupport::Supported);
        let mut pure = pure_request();
        pure.instructions = Some("caller @ instruction".to_owned());
        let (prepared, _signal) =
            Session::prepare_turn(&driver, SessionProfileView::PureReasoning, pure)
                .await
                .expect("pure request with instructions prepares");
        let TurnRequest::PureReasoning(pure) = prepared else {
            panic!("expected PureReasoning request");
        };
        assert_eq!(pure.instructions.as_deref(), Some("caller @ instruction"));

        let mut structured = structured_request(r#"{"task":true}"#, json!({"type": "object"}));
        structured.instructions = Some("structured @ instruction".to_owned());
        let (prepared, _signal) =
            Session::prepare_turn(&driver, SessionProfileView::StructuredShot, structured)
                .await
                .expect("structured-shot request with instructions prepares");
        let TurnRequest::StructuredShot(task) = prepared else {
            panic!("expected StructuredShot request");
        };
        assert_eq!(
            task.instructions.as_deref(),
            Some("structured @ instruction")
        );

        let agentic = TurnRequestView {
            profile: Some(SessionProfileView::Agentic),
            instructions: Some("nope".to_owned()),
            ..TurnRequestView::new("hello".to_owned())
        };
        let error = Session::prepare_turn(&driver, SessionProfileView::Agentic, agentic)
            .await
            .expect_err("instructions are rejected for agentic turns");
        assert_eq!(error.code(), Some("INVALID_INPUT"));
    }

    struct AttestGateDriver {
        entered: Arc<Notify>,
        release: Arc<Notify>,
        attest_calls: Arc<std::sync::atomic::AtomicUsize>,
        cancel_calls: Arc<std::sync::atomic::AtomicUsize>,
    }

    #[async_trait]
    impl DriverSession for AttestGateDriver {
        fn id(&self) -> SessionHandle {
            SessionHandle::mint()
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities::default()
        }

        fn pure_reasoning_support(&self) -> PureReasoningSupport {
            PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported)
        }

        async fn attest(&self) -> Result<Attestation, Refused> {
            self.attest_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.entered.notify_one();
            self.release.notified().await;
            Err(Refusal::Unsupported.into())
        }

        async fn turn(
            &self,
            _request: TurnRequest,
            _sink: &mut dyn FrameSink,
        ) -> Result<TurnOutcome, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn cancel(&self) -> Result<(), Refused> {
            self.cancel_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }

        async fn close(&self) -> Result<ReclaimProof, Refused> {
            Err(Refusal::Unsupported.into())
        }
    }

    fn abort_cancelled(error: &JsError) -> bool {
        if error.code() != Some("CANCELLED") {
            return false;
        }
        let JsError::Fields(fields) = error else {
            return false;
        };
        fields
            .field("promptDispatched")
            .and_then(serde_json::Value::as_bool)
            == Some(false)
    }

    #[tokio::test]
    async fn prepare_turn_aborted_signal_cancels_before_attestation() {
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let attest_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let cancel_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let driver: Arc<dyn DriverSession> = Arc::new(AttestGateDriver {
            entered,
            release,
            attest_calls: Arc::clone(&attest_calls),
            cancel_calls: Arc::clone(&cancel_calls),
        });
        let signal = AbortSignal::default();
        signal.abort();
        let mut request = pure_request();
        request.signal = Some(signal);
        let error = Session::prepare_turn(&driver, SessionProfileView::PureReasoning, request)
            .await
            .expect_err("already-aborted request must cancel before attestation");
        assert!(abort_cancelled(&error), "unexpected: {error:?}");
        assert_eq!(attest_calls.load(Ordering::SeqCst), 0);
        assert_eq!(cancel_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn prepare_turn_abort_during_attestation_cancels() {
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let attest_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let cancel_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let driver: Arc<dyn DriverSession> = Arc::new(AttestGateDriver {
            entered: Arc::clone(&entered),
            release,
            attest_calls: Arc::clone(&attest_calls),
            cancel_calls: Arc::clone(&cancel_calls),
        });
        let signal = AbortSignal::default();
        let aborter = tokio::spawn({
            let signal = signal.clone();
            async move {
                entered.notified().await;
                signal.abort();
            }
        });
        let mut request = pure_request();
        request.signal = Some(signal.clone());
        let error = tokio::time::timeout(
            Duration::from_secs(2),
            Session::prepare_turn(&driver, SessionProfileView::PureReasoning, request),
        )
        .await
        .expect("abort during attestation must not hang")
        .expect_err("aborted attestation must cancel");
        aborter.await.expect("aborter");
        assert!(signal.aborted());
        assert!(abort_cancelled(&error), "unexpected: {error:?}");
        assert_eq!(attest_calls.load(Ordering::SeqCst), 1);
        assert_eq!(cancel_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn prepare_turn_rejects_attachments_on_non_agentic_profiles() {
        let driver = gated_driver(CapabilitySupport::Supported);
        let attachment = || crate::views::ContentBlockView::Text {
            text: "x".to_owned(),
        };
        let mut pure = pure_request();
        pure.attachments = vec![attachment()];
        let error = Session::prepare_turn(&driver, SessionProfileView::PureReasoning, pure)
            .await
            .expect_err("pure-reasoning turns reject attachments");
        assert_eq!(error.code(), Some("INVALID_INPUT"));
        let mut structured = structured_request(r#"{"task":true}"#, json!({"type": "object"}));
        structured.attachments = vec![attachment()];
        let error = Session::prepare_turn(&driver, SessionProfileView::StructuredShot, structured)
            .await
            .expect_err("structured-shot turns reject attachments");
        assert_eq!(error.code(), Some("INVALID_INPUT"));
    }
}
