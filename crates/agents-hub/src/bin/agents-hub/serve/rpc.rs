//! NDJSON JSON-RPC 2.0 framing, sanitized error mapping and serialized stdout writes.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents_hub::{ApprovalDecision, ApprovalRequest, Refused};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncWriteExt, Stdout};
use tokio::sync::{Mutex as AsyncMutex, oneshot};

use crate::redact::Redactor;

/// JSON-RPC parse error code.
pub const PARSE_ERROR: i64 = -32700;
/// JSON-RPC invalid request code.
pub const INVALID_REQUEST: i64 = -32600;
/// JSON-RPC method not found code.
pub const METHOD_NOT_FOUND: i64 = -32601;
/// JSON-RPC invalid params code.
pub const INVALID_PARAMS: i64 = -32602;
/// JSON-RPC internal error code.
pub const INTERNAL_ERROR: i64 = -32603;
/// Sanitized kernel refusal code.
pub const REFUSAL_ERROR: i64 = -32000;

/// One sanitized JSON-RPC error.
#[derive(Debug)]
pub enum RpcError {
    /// The line was not valid JSON.
    Parse,
    /// The message was not a valid JSON-RPC 2.0 request.
    InvalidRequest,
    /// No handler owns the method name.
    MethodNotFound,
    /// Params were missing or malformed; the message is a fixed description.
    InvalidParams(&'static str),
    /// Internal failure that carries no raw detail.
    Internal,
    /// Kernel refusal rendered with stable diagnostic fields only.
    Refusal(Refused),
}

impl From<Refused> for RpcError {
    fn from(error: Refused) -> Self {
        Self::Refusal(error)
    }
}

impl RpcError {
    /// Builds the JSON-RPC `error` object.
    pub fn value(&self) -> Value {
        match self {
            Self::Parse => json!({"code": PARSE_ERROR, "message": "parse error"}),
            Self::InvalidRequest => json!({"code": INVALID_REQUEST, "message": "invalid request"}),
            Self::MethodNotFound => {
                json!({"code": METHOD_NOT_FOUND, "message": "method not found"})
            }
            Self::InvalidParams(message) => json!({"code": INVALID_PARAMS, "message": message}),
            Self::Internal => json!({"code": INTERNAL_ERROR, "message": "internal error"}),
            Self::Refusal(error) => json!({
                "code": REFUSAL_ERROR,
                // Fixed code text keeps host paths, raw stderr and peer text off stdio.
                "message": error.code.to_string(),
                "data": refusal_data(error),
            }),
        }
    }
}

/// Builds the sanitized refusal data object shared by errors and shutdown notices.
pub fn refusal_data(error: &Refused) -> Value {
    let mut data = Map::new();
    data.insert(
        "refusal".to_owned(),
        Value::String(error.code.as_str().to_owned()),
    );
    if let Some(stage) = error.stage() {
        data.insert("stage".to_owned(), Value::String(stage.as_str().to_owned()));
    }
    if let Some(exit_code) = error.exit_code() {
        data.insert("exitCode".to_owned(), Value::from(exit_code));
    }
    if let Some(protocol_code) = error.protocol_code() {
        data.insert("protocolCode".to_owned(), Value::from(protocol_code));
    }
    data.insert(
        "promptDispatched".to_owned(),
        Value::Bool(error.prompt_dispatched),
    );
    Value::Object(data)
}

/// Serialized, flush-per-message stdout writer.
#[derive(Clone)]
pub struct Out {
    inner: Arc<AsyncMutex<Stdout>>,
    closed: Arc<AtomicBool>,
    redactor: Arc<Redactor>,
}

impl Out {
    /// Creates a writer over stdout.
    pub fn new() -> Self {
        Self {
            inner: Arc::new(AsyncMutex::new(tokio::io::stdout())),
            closed: Arc::new(AtomicBool::new(false)),
            redactor: Redactor::shared(),
        }
    }

    /// Stops normal traffic before shutdown closes sessions.
    pub fn suppress(&self) {
        self.closed.store(true, Ordering::Release);
    }

    /// Writes one JSON-RPC response line.
    pub async fn send_response(&self, id: Value, result: Result<Value, RpcError>) -> bool {
        let message = match result {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err(error) => json!({"jsonrpc": "2.0", "id": id, "error": error.value()}),
        };
        self.write(message, false).await.is_ok()
    }

    /// Writes one JSON-RPC notification line.
    pub async fn send_notification(&self, method: &str, params: Value) -> Result<(), RpcError> {
        let message = json!({"jsonrpc": "2.0", "method": method, "params": params});
        self.write(message, false).await
    }

    /// Writes one server-to-client JSON-RPC request line; false when suppressed.
    pub async fn send_request(&self, id: &str, method: &str, params: Value) -> bool {
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.write(message, false).await.is_ok()
    }

    /// Writes the final shutdown notification even after normal traffic is suppressed.
    pub async fn send_final_notification(
        &self,
        method: &str,
        params: Value,
    ) -> Result<(), RpcError> {
        let message = json!({"jsonrpc": "2.0", "method": method, "params": params});
        self.write(message, true).await
    }

    async fn write(&self, mut message: Value, final_message: bool) -> Result<(), RpcError> {
        // Every stdio payload (frames, approval requests, refusals) crosses this single redaction point.
        self.redactor.rpc_message(&mut message);
        let mut text = serde_json::to_string(&message).map_err(|_| RpcError::Internal)?;
        text.push('\n');
        let mut stdout = self.inner.lock().await;
        if !final_message && self.closed.load(Ordering::Acquire) {
            return Ok(());
        }
        stdout
            .write_all(text.as_bytes())
            .await
            .map_err(|_| RpcError::Internal)?;
        stdout.flush().await.map_err(|_| RpcError::Internal)
    }
}

/// Resolution of one server-to-client approval request.
pub enum ApprovalReply {
    /// The client returned a syntactically valid decision.
    Decision(ApprovalDecision),
    /// The client response had no valid decision value.
    Malformed,
    /// The client returned a JSON-RPC error.
    Error,
    /// Timeout, shutdown or stdin EOF closed the waiter.
    Closed,
}

struct PendingApproval {
    session_id: String,
    sender: oneshot::Sender<ApprovalReply>,
}

/// Bidirectional approval broker shared by every interactive session.
pub struct ApprovalChannel {
    out: Out,
    pending: Mutex<HashMap<String, PendingApproval>>,
    next_id: AtomicU64,
}

impl ApprovalChannel {
    /// Creates an approval broker over the shared stdout writer.
    pub fn new(out: Out) -> Self {
        Self {
            out,
            pending: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(0),
        }
    }

    /// Sends one `session/approval_request` and waits for the client decision.
    ///
    /// Every failure path fails closed: timeout, EOF or malformed response
    /// yields a deny or cancel decision and never allow.
    pub async fn request(
        &self,
        session_id: &str,
        request: ApprovalRequest,
        timeout: Duration,
    ) -> ApprovalDecision {
        let Ok(request_value) = serde_json::to_value(&request) else {
            return ApprovalDecision::Cancel;
        };
        let id = format!(
            "approval-{}",
            self.next_id.fetch_add(1, Ordering::Relaxed) + 1
        );
        let (sender, receiver) = oneshot::channel();
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                id.clone(),
                PendingApproval {
                    session_id: session_id.to_owned(),
                    sender,
                },
            );
        let params = json!({"sessionId": session_id, "request": request_value});
        if !self
            .out
            .send_request(&id, "session/approval_request", params)
            .await
        {
            self.remove(&id);
            return ApprovalDecision::Cancel;
        }
        let reply = match tokio::time::timeout(timeout, receiver).await {
            Ok(Ok(reply)) => reply,
            _ => ApprovalReply::Closed,
        };
        self.remove(&id);
        match reply {
            ApprovalReply::Decision(decision) => decision,
            ApprovalReply::Malformed => ApprovalDecision::DenyOnce,
            ApprovalReply::Error | ApprovalReply::Closed => ApprovalDecision::Cancel,
        }
    }

    /// Routes one client response message to its waiting approval handler.
    ///
    /// The server-to-client `session/approval_request` payload keeps the kernel
    /// `ApprovalRequest` shape, whose `options[].decision` values are plain
    /// strings such as `"allow_once"`. The client response `result` accepts
    /// either that kernel decision string (`"allow_once"`, `"deny_once"`, ...)
    /// or the NSHM tagged shape (`{"kind":"allow_once"}`,
    /// `{"kind":"user_input","text":"..."}`). Anything else fails closed.
    pub fn route_response(&self, id: &str, message: &Value) {
        let Some(pending) = self.remove(id) else {
            return;
        };
        let reply = if message.get("error").is_some() {
            ApprovalReply::Error
        } else if let Some(result) = message.get("result") {
            match parse_approval_decision(result) {
                Some(decision) => ApprovalReply::Decision(decision),
                None => ApprovalReply::Malformed,
            }
        } else {
            ApprovalReply::Malformed
        };
        let _ = pending.sender.send(reply);
    }

    /// Fails every pending approval for one session closed on request.
    pub fn fail_session(&self, session_id: &str) {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let ids: Vec<String> = pending
            .iter()
            .filter(|(_, entry)| entry.session_id == session_id)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            if let Some(entry) = pending.remove(&id) {
                let _ = entry.sender.send(ApprovalReply::Closed);
            }
        }
    }

    /// Fails every pending approval on hub close or shutdown.
    pub fn fail_all(&self) {
        let pending = {
            let mut guard = self
                .pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            std::mem::take(&mut *guard)
        };
        for (_, entry) in pending {
            let _ = entry.sender.send(ApprovalReply::Closed);
        }
    }

    fn remove(&self, id: &str) -> Option<PendingApproval> {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(id)
    }
}

/// Parses a client approval decision from the kernel string form or the NSHM tagged form.
fn parse_approval_decision(value: &Value) -> Option<ApprovalDecision> {
    if let Value::Object(obj) = value
        && let Some(kind) = obj.get("kind").and_then(Value::as_str)
    {
        return match kind {
            "allow_once" => Some(ApprovalDecision::AllowOnce),
            "allow_always" => Some(ApprovalDecision::AllowAlways),
            "deny_once" => Some(ApprovalDecision::DenyOnce),
            "deny_always" => Some(ApprovalDecision::DenyAlways),
            "cancel" => Some(ApprovalDecision::Cancel),
            "user_input" => {
                obj.get("text")
                    .and_then(Value::as_str)
                    .map(|text| ApprovalDecision::UserInput {
                        text: text.to_owned(),
                    })
            }
            _ => None,
        };
    }
    serde_json::from_value(value.clone()).ok()
}

/// Returns the params object or an invalid-params error.
pub fn params_object(params: &Value) -> Result<&Map<String, Value>, RpcError> {
    params
        .as_object()
        .ok_or(RpcError::InvalidParams("params must be an object"))
}

/// Reads a required, non-blank string parameter.
pub fn required_str<'a>(obj: &'a Map<String, Value>, key: &str) -> Result<&'a str, RpcError> {
    match obj.get(key).and_then(Value::as_str) {
        Some(value) if !value.trim().is_empty() => Ok(value),
        _ => Err(RpcError::InvalidParams(match key {
            "runtime" => "missing runtime",
            "session" => "missing session",
            "entry" => "missing entry",
            "id" => "missing id",
            "program" => "missing program",
            "profile" => "missing profile",
            "prompt" => "missing prompt",
            "model" => "missing model",
            _ => "missing required string parameter",
        })),
    }
}

/// Reads an optional string parameter; absent or null yields `None`.
pub fn optional_str<'a>(
    obj: &'a Map<String, Value>,
    key: &str,
) -> Result<Option<&'a str>, RpcError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.as_str())),
        Some(_) => Err(RpcError::InvalidParams("parameter must be a string")),
    }
}

/// Reads an optional boolean parameter.
pub fn optional_bool(obj: &Map<String, Value>, key: &str) -> Result<Option<bool>, RpcError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(RpcError::InvalidParams("parameter must be a boolean")),
    }
}

/// Reads an optional non-negative integer parameter.
pub fn optional_u64(obj: &Map<String, Value>, key: &str) -> Result<Option<u64>, RpcError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value.as_u64().map(Some).ok_or(RpcError::InvalidParams(
            "parameter must be a non-negative integer",
        )),
    }
}

/// Reads an optional string-array parameter; absent or null yields an empty list.
pub fn optional_string_vec(obj: &Map<String, Value>, key: &str) -> Result<Vec<String>, RpcError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(values)) => values
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .ok_or(RpcError::InvalidParams("parameter must be a string array"))
            })
            .collect(),
        Some(_) => Err(RpcError::InvalidParams("parameter must be a string array")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn fail_session_removes_pending_approvals_and_closes_waiters() {
        let channel = ApprovalChannel::new(Out::new());
        let (sender, mut receiver) = oneshot::channel();
        let (other_sender, mut other_receiver) = oneshot::channel();
        {
            let mut pending = channel.pending.lock().expect("pending lock");
            pending.insert(
                "approval-1".to_owned(),
                PendingApproval {
                    session_id: "sess-1".to_owned(),
                    sender,
                },
            );
            pending.insert(
                "approval-2".to_owned(),
                PendingApproval {
                    session_id: "sess-2".to_owned(),
                    sender: other_sender,
                },
            );
        }
        channel.fail_session("sess-1");
        assert!(matches!(receiver.try_recv(), Ok(ApprovalReply::Closed)));
        {
            let pending = channel.pending.lock().expect("pending lock");
            assert!(!pending.contains_key("approval-1"));
            assert!(pending.contains_key("approval-2"));
        }
        assert!(other_receiver.try_recv().is_err());
    }

    #[test]
    fn parses_kernel_and_nshm_approval_decisions() {
        for (value, expected) in [
            (json!("allow_once"), ApprovalDecision::AllowOnce),
            (json!("deny_once"), ApprovalDecision::DenyOnce),
            (json!({"kind": "allow_once"}), ApprovalDecision::AllowOnce),
            (
                json!({"kind": "allow_always"}),
                ApprovalDecision::AllowAlways,
            ),
            (json!({"kind": "deny_once"}), ApprovalDecision::DenyOnce),
            (json!({"kind": "deny_always"}), ApprovalDecision::DenyAlways),
            (json!({"kind": "cancel"}), ApprovalDecision::Cancel),
            (
                json!({"kind": "user_input", "text": "hello"}),
                ApprovalDecision::UserInput {
                    text: "hello".to_owned(),
                },
            ),
        ] {
            assert_eq!(parse_approval_decision(&value), Some(expected), "{value}");
        }
        for malformed in [
            json!("allow_sometimes"),
            json!({"kind": "allow_sometimes"}),
            json!({"kind": "user_input"}),
            json!({"kind": "user_input", "text": 7}),
            json!({"kind": 7}),
            json!(12345),
            json!(null),
        ] {
            assert_eq!(parse_approval_decision(&malformed), None, "{malformed}");
        }
    }
}
