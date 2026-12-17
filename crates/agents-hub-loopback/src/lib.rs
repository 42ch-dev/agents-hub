//! Deterministic, credential-free OpenAI and Anthropic loopback fixture.
//!
//! This crate is for protocol tests and conformance fixtures only. It must not
//! become a dependency of production core, native, ACP, or NSHM builds.

use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use std::pin::pin;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};

const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 1024 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// One captured request, with credential-bearing headers redacted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedRequest {
    pub method: String,
    pub path: String,
    pub headers: BTreeMap<String, String>,
    pub body: Option<Value>,
}

/// Cloned snapshot of all captured requests.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RequestLog(pub Vec<CapturedRequest>);

impl RequestLog {
    /// Returns captured requests in arrival order.
    #[must_use]
    pub fn get(&self) -> &[CapturedRequest] {
        &self.0
    }

    /// Returns whether any captured request targeted `path`.
    #[must_use]
    pub fn has_path(&self, path: &str) -> bool {
        self.0.iter().any(|request| request.path == path)
    }
}

/// Protocol family addressed by a fault rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Protocol {
    OpenAi,
    Anthropic,
}

/// API operation addressed by a fault rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Operation {
    ChatCompletions,
    Responses,
    Models,
    Messages,
}

/// Selects requests by protocol, operation, optional prompt substring, and
/// one-based request ordinal within that protocol/operation pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestScope {
    pub protocol: Protocol,
    pub operation: Operation,
    pub prompt_contains: Option<String>,
    pub request_ordinal: Option<usize>,
}

impl RequestScope {
    #[must_use]
    pub fn new(protocol: Protocol, operation: Operation) -> Self {
        Self {
            protocol,
            operation,
            prompt_contains: None,
            request_ordinal: None,
        }
    }

    #[must_use]
    pub fn with_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.prompt_contains = Some(prompt.into());
        self
    }

    #[must_use]
    pub fn with_ordinal(mut self, ordinal: usize) -> Self {
        self.request_ordinal = Some(ordinal);
        self
    }

    fn matches(
        &self,
        protocol: Protocol,
        operation: Operation,
        body: &Option<Value>,
        ordinal: usize,
    ) -> bool {
        self.protocol == protocol
            && self.operation == operation
            && self
                .request_ordinal
                .is_none_or(|expected| expected == ordinal)
            && self
                .prompt_contains
                .as_ref()
                .is_none_or(|prompt| request_text(body).contains(prompt))
    }
}

/// A deterministic response fault. Matching actions compose: status wins,
/// delays take the longest value, and the first disconnect limit is used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FaultAction {
    HttpStatus(u16),
    FirstByteDelay(Duration),
    ChunkDelay(Duration),
    MalformedSse(&'static str),
    DisconnectAfterChunks(usize),
    NeverRespond,
}

/// One scoped fault rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FaultRule {
    pub scope: RequestScope,
    pub action: FaultAction,
}

/// Cloneable handle for installing and clearing deterministic fault rules.
#[derive(Clone)]
pub struct FaultHandle {
    inner: Arc<FaultState>,
}

impl FaultHandle {
    /// Adds a rule. Rules are evaluated in insertion order.
    pub fn push(&self, rule: FaultRule) {
        self.inner
            .rules
            .lock()
            .expect("loopback fault lock poisoned")
            .push(rule);
    }

    /// Removes all rules and releases handlers blocked by `NeverRespond`.
    pub fn clear(&self) {
        self.inner
            .rules
            .lock()
            .expect("loopback fault lock poisoned")
            .clear();
        self.inner.changed.notify_waiters();
    }
}

#[derive(Default)]
struct FaultState {
    rules: Mutex<Vec<FaultRule>>,
    changed: Notify,
}

#[derive(Default)]
struct Injection {
    status: Option<u16>,
    first_byte_delay: Duration,
    chunk_delay: Duration,
    malformed_sse: Option<&'static str>,
    disconnect_after: Option<usize>,
    never_respond: bool,
}

struct State {
    requests: RequestLog,
    ordinals: BTreeMap<(Protocol, Operation), usize>,
}

#[derive(Clone)]
struct Shared {
    state: Arc<Mutex<State>>,
    faults: Arc<FaultState>,
    request_received: Arc<Notify>,
}

/// Loopback-only streaming fixture for OpenAI and Anthropic clients.
pub struct LoopbackServer {
    base_url: String,
    port: u16,
    shared: Shared,
    tasks: JoinSet<()>,
    shutdown: Option<oneshot::Sender<()>>,
}

impl LoopbackServer {
    /// Binds an ephemeral TCP port on `127.0.0.1` and starts accepting requests.
    pub async fn bind() -> io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = listener.local_addr()?;
        let shared = Shared {
            state: Arc::new(Mutex::new(State {
                requests: RequestLog::default(),
                ordinals: BTreeMap::new(),
            })),
            faults: Arc::new(FaultState::default()),
            request_received: Arc::new(Notify::new()),
        };
        let accept_state = shared.clone();
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let mut tasks = JoinSet::new();
        tasks.spawn(async move {
            // The accept task owns the handler registry and joins it on shutdown.
            let mut handlers = JoinSet::new();
            let mut shutdown_rx = shutdown_rx;
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    accepted = listener.accept() => {
                        match accepted {
                            Ok((stream, _)) => {
                                let state = accept_state.clone();
                                handlers.spawn(async move {
                                    if let Err(error) = handle_connection(stream, state).await {
                                        eprintln!("loopback request failed: {error}");
                                    }
                                });
                            }
                            Err(error) => {
                                eprintln!("loopback accept failed: {error}");
                                break;
                            }
                        }
                    }
                    Some(result) = handlers.join_next(), if !handlers.is_empty() => {
                        if let Err(error) = result {
                            eprintln!("loopback handler join failed: {error}");
                        }
                    }
                }
            }
            handlers.shutdown().await;
        });
        Ok(Self {
            base_url: format!("http://{address}/v1"),
            port: address.port(),
            shared,
            tasks,
            shutdown: Some(shutdown_tx),
        })
    }

    /// Returns the OpenAI-compatible `/v1` base URL.
    #[must_use]
    pub fn base_url(&self) -> String {
        self.base_url.clone()
    }

    /// Returns the bound loopback port.
    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Returns a cloned, redacted request snapshot.
    #[must_use]
    pub fn requests(&self) -> RequestLog {
        self.shared
            .state
            .lock()
            .expect("loopback request lock poisoned")
            .requests
            .clone()
    }

    /// Waits until at least `count` requests have been captured.
    pub async fn wait_for_requests(&self, count: usize) {
        loop {
            let received = self.shared.request_received.notified();
            if self.requests().get().len() >= count {
                return;
            }
            received.await;
        }
    }

    /// Returns a cloneable handle for deterministic fault injection.
    #[must_use]
    pub fn fault(&self) -> FaultHandle {
        FaultHandle {
            inner: Arc::clone(&self.shared.faults),
        }
    }

    /// Stops accepting, cancels active handlers, and joins all server tasks.
    pub async fn shutdown(mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        while self.tasks.join_next().await.is_some() {}
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Endpoint {
    Models,
    Generation,
}

async fn handle_connection(mut stream: TcpStream, shared: Shared) -> io::Result<()> {
    let CapturedRequest {
        method,
        path,
        headers,
        body,
    } = timeout(REQUEST_TIMEOUT, read_request(&mut stream))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "request deadline elapsed"))??;
    shared
        .state
        .lock()
        .expect("loopback request lock poisoned")
        .requests
        .0
        .push(CapturedRequest {
            method: method.clone(),
            path: path.clone(),
            headers,
            body: body.clone(),
        });
    shared.request_received.notify_one();
    {
        let operation = match (method.as_str(), path.as_str()) {
            ("GET", "/v1/models") => Some((Operation::Models, Endpoint::Models)),
            ("POST", "/v1/chat/completions") => {
                Some((Operation::ChatCompletions, Endpoint::Generation))
            }
            ("POST", "/v1/responses") => Some((Operation::Responses, Endpoint::Generation)),
            ("POST", "/v1/messages") => Some((Operation::Messages, Endpoint::Generation)),
            _ => None,
        };
        let Some((operation, endpoint)) = operation else {
            write_json(&mut stream, 404, error_body("not found")).await?;
            return stream.shutdown().await;
        };
        let (protocol, ordinal) = {
            let mut state = shared.state.lock().expect("loopback request lock poisoned");
            let protocol = match operation {
                Operation::Messages => Protocol::Anthropic,
                _ => Protocol::OpenAi,
            };
            let ordinal = {
                let ordinal = state.ordinals.entry((protocol, operation)).or_default();
                *ordinal += 1;
                *ordinal
            };
            (protocol, ordinal)
        };
        let injection = shared.injection(protocol, operation, &body, ordinal);
        respond(
            &mut stream,
            &shared,
            protocol,
            operation,
            endpoint,
            body,
            injection,
            ordinal,
        )
        .await
    }
}

impl Shared {
    fn injection(
        &self,
        protocol: Protocol,
        operation: Operation,
        body: &Option<Value>,
        ordinal: usize,
    ) -> Injection {
        let mut injection = Injection::default();
        for rule in self
            .faults
            .rules
            .lock()
            .expect("loopback fault lock poisoned")
            .iter()
            .filter(|rule| rule.scope.matches(protocol, operation, body, ordinal))
        {
            match &rule.action {
                FaultAction::HttpStatus(status) => {
                    injection.status.get_or_insert(*status);
                }
                FaultAction::FirstByteDelay(delay) => {
                    injection.first_byte_delay = injection.first_byte_delay.max(*delay);
                }
                FaultAction::ChunkDelay(delay) => {
                    injection.chunk_delay = injection.chunk_delay.max(*delay);
                }
                FaultAction::MalformedSse(payload) => injection.malformed_sse = Some(payload),
                FaultAction::DisconnectAfterChunks(count) => {
                    injection.disconnect_after = Some(
                        injection
                            .disconnect_after
                            .map_or(*count, |old: usize| old.min(*count)),
                    );
                }
                FaultAction::NeverRespond => injection.never_respond = true,
            }
        }
        injection
    }

    async fn wait_while_never_respond(
        &self,
        protocol: Protocol,
        operation: Operation,
        body: &Option<Value>,
        ordinal: usize,
    ) {
        loop {
            let changed = self.faults.changed.notified();
            // Register before checking so clear cannot race between the check
            // and awaiting the notification.
            let mut changed = pin!(changed);
            changed.as_mut().enable();
            if !self
                .faults
                .rules
                .lock()
                .expect("loopback fault lock poisoned")
                .iter()
                .any(|rule| {
                    rule.action == FaultAction::NeverRespond
                        && rule.scope.matches(protocol, operation, body, ordinal)
                })
            {
                return;
            }
            changed.await;
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn respond(
    stream: &mut TcpStream,
    shared: &Shared,
    protocol: Protocol,
    operation: Operation,
    endpoint: Endpoint,
    body: Option<Value>,
    injection: Injection,
    ordinal: usize,
) -> io::Result<()> {
    if let Some(status) = injection.status {
        write_json(stream, status, error_body("injected HTTP error")).await?;
        return stream.shutdown().await;
    }
    if injection.never_respond {
        shared
            .wait_while_never_respond(protocol, operation, &body, ordinal)
            .await;
    }
    if !injection.first_byte_delay.is_zero() {
        sleep(injection.first_byte_delay).await;
    }
    if let Some(payload) = injection.malformed_sse {
        write_headers(stream, 200, "text/event-stream").await?;
        if !injection.chunk_delay.is_zero() {
            sleep(injection.chunk_delay).await;
        }
        stream.write_all(payload.as_bytes()).await?;
        return stream.shutdown().await;
    }
    let result = match endpoint {
        Endpoint::Models => write_json(stream, 200, models_body()).await,
        Endpoint::Generation => {
            if body.is_none() {
                write_json(stream, 400, error_body("JSON body required")).await?;
                return stream.shutdown().await;
            }
            let streaming = body
                .as_ref()
                .and_then(|value| value.get("stream"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            match generation_body(protocol, operation, body, streaming)? {
                GenerationBody::Json(payload) => write_json(stream, 200, payload).await,
                GenerationBody::Sse(frames) => {
                    write_headers(stream, 200, "text/event-stream").await?;
                    for (index, frame) in frames.iter().enumerate() {
                        if index > 0 && !injection.chunk_delay.is_zero() {
                            sleep(injection.chunk_delay).await;
                        }
                        stream.write_all(frame.as_bytes()).await?;
                        stream.flush().await?;
                        if injection.disconnect_after == Some(index + 1) {
                            return stream.shutdown().await;
                        }
                    }
                    Ok(())
                }
            }
        }
    };
    result?;
    stream.shutdown().await
}

async fn read_request(stream: &mut TcpStream) -> io::Result<CapturedRequest> {
    let mut bytes = Vec::with_capacity(1024);
    let mut buffer = [0_u8; 1024];
    let header_end = loop {
        if let Some(position) = find_bytes(&bytes, b"\r\n\r\n") {
            break position + 4;
        }
        if bytes.len() >= MAX_HEADER_BYTES {
            return Err(invalid_data("request headers exceed limit"));
        }
        let read = stream.read(&mut buffer).await?;
        if read == 0 {
            return Err(invalid_data("incomplete request headers"));
        }
        bytes.extend_from_slice(&buffer[..read]);
    };
    let head = std::str::from_utf8(&bytes[..header_end])
        .map_err(|_| invalid_data("request headers are not UTF-8"))?;
    let mut lines = head.split("\r\n");
    let request_line = lines
        .next()
        .ok_or_else(|| invalid_data("missing request line"))?;
    let mut request_parts = request_line.split_whitespace();
    let method = request_parts.next().unwrap_or_default().to_owned();
    let path = request_parts.next().unwrap_or_default().to_owned();
    if method.is_empty() || path.is_empty() {
        return Err(invalid_data("malformed request line"));
    }
    let mut headers = BTreeMap::new();
    let mut content_length = 0;
    for line in lines.filter(|line| !line.is_empty()) {
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| invalid_data("malformed request header"))?;
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim().to_owned();
        if name == "content-length" {
            content_length = value
                .parse::<usize>()
                .map_err(|_| invalid_data("invalid content length"))?;
        }
        headers.insert(name.clone(), redact_header(&name, value));
    }
    if content_length > MAX_BODY_BYTES {
        return Err(invalid_data("request body exceeds limit"));
    }
    while bytes.len() - header_end < content_length {
        let read = stream.read(&mut buffer).await?;
        if read == 0 {
            return Err(invalid_data("incomplete request body"));
        }
        bytes.extend_from_slice(&buffer[..read]);
    }
    let body = if content_length == 0 {
        None
    } else {
        Some(
            serde_json::from_slice(&bytes[header_end..header_end + content_length])
                .map_err(|_| invalid_data("request body is not JSON"))?,
        )
    };
    Ok(CapturedRequest {
        method,
        path,
        headers,
        body,
    })
}

enum GenerationBody {
    Json(Value),
    Sse(Vec<String>),
}

fn generation_body(
    protocol: Protocol,
    operation: Operation,
    body: Option<Value>,
    streaming: bool,
) -> io::Result<GenerationBody> {
    let Some(body) = body else {
        return Err(invalid_data("JSON body required"));
    };
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("loopback-model");
    if streaming {
        let frames = match (protocol, operation) {
            (Protocol::OpenAi, Operation::ChatCompletions) => chat_frames(model),
            (Protocol::OpenAi, Operation::Responses) => responses_frames(model),
            (Protocol::Anthropic, Operation::Messages) => messages_frames(model),
            _ => return Err(invalid_data("unsupported generation operation")),
        };
        Ok(GenerationBody::Sse(frames))
    } else {
        let payload = match (protocol, operation) {
            (Protocol::OpenAi, Operation::ChatCompletions) => chat_json(model),
            (Protocol::OpenAi, Operation::Responses) => responses_json(model),
            (Protocol::Anthropic, Operation::Messages) => messages_json(model),
            _ => return Err(invalid_data("unsupported generation operation")),
        };
        Ok(GenerationBody::Json(payload))
    }
}

fn chat_frames(model: &str) -> Vec<String> {
    [
        json!({
            "id": "chatcmpl-loopback",
            "object": "chat.completion.chunk",
            "created": 0,
            "model": model,
            "choices": [{"index": 0, "delta": {"role": "assistant", "content": "loopback"}, "finish_reason": null}]
        }),
        json!({
            "id": "chatcmpl-loopback",
            "object": "chat.completion.chunk",
            "created": 0,
            "model": model,
            "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]
        }),
    ]
    .into_iter()
    .map(|chunk| sse(&chunk.to_string()))
    .chain(std::iter::once("data: [DONE]\n\n".to_owned()))
    .collect()
}

fn chat_json(model: &str) -> Value {
    json!({
        "id": "chatcmpl-loopback",
        "object": "chat.completion",
        "created": 0,
        "model": model,
        "choices": [{"index": 0, "message": {"role": "assistant", "content": "loopback"}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 0, "completion_tokens": 0, "total_tokens": 0}
    })
}

fn responses_frames(model: &str) -> Vec<String> {
    [
        json!({
            "type": "response.created",
            "response": {"id": "resp_loopback", "object": "response", "status": "in_progress", "model": model, "output": []},
            "sequence_number": 0
        }),
        json!({
            "type": "response.output_text.delta",
            "item_id": "msg_loopback",
            "output_index": 0,
            "content_index": 0,
            "delta": "loopback",
            "sequence_number": 1
        }),
        json!({
            "type": "response.output_text.done",
            "item_id": "msg_loopback",
            "output_index": 0,
            "content_index": 0,
            "text": "loopback",
            "sequence_number": 2
        }),
        json!({
            "type": "response.completed",
            "response": response_json(model, "completed"),
            "sequence_number": 3
        }),
    ]
    .into_iter()
    .map(|event| sse(&event.to_string()))
    .collect()
}

fn response_json(model: &str, status: &str) -> Value {
    json!({
        "id": "resp_loopback",
        "object": "response",
        "status": status,
        "model": model,
        "output": [{
            "id": "msg_loopback",
            "type": "message",
            "role": "assistant",
            "status": "completed",
            "content": [{"type": "output_text", "text": "loopback", "annotations": []}]
        }],
        "usage": {"input_tokens": 0, "output_tokens": 0, "total_tokens": 0}
    })
}

fn responses_json(model: &str) -> Value {
    response_json(model, "completed")
}

fn messages_frames(model: &str) -> Vec<String> {
    [
        json!({
            "type": "message_start",
            "message": message_json(model, None)
        }),
        json!({
            "type": "content_block_start",
            "index": 0,
            "content_block": {"type": "text", "text": ""}
        }),
        json!({
            "type": "content_block_delta",
            "index": 0,
            "delta": {"type": "text_delta", "text": "loopback"}
        }),
        json!({"type": "content_block_stop", "index": 0}),
        json!({
            "type": "message_delta",
            "delta": {"stop_reason": "end_turn", "stop_sequence": null},
            "usage": {"output_tokens": 1}
        }),
        json!({"type": "message_stop"}),
    ]
    .into_iter()
    .map(|event| sse(&event.to_string()))
    .collect()
}

fn message_json(model: &str, stop_reason: Option<&str>) -> Value {
    json!({
        "id": "msg_loopback",
        "type": "message",
        "role": "assistant",
        "model": model,
        "content": [{"type": "text", "text": "loopback"}],
        "stop_reason": stop_reason,
        "stop_sequence": null,
        "usage": {"input_tokens": 0, "output_tokens": 1}
    })
}

fn messages_json(model: &str) -> Value {
    message_json(model, Some("end_turn"))
}

fn models_body() -> Value {
    json!({
        "object": "list",
        "data": [{"id": "loopback-model", "object": "model", "created": 0, "owned_by": "loopback"}]
    })
}

fn sse(data: &str) -> String {
    format!("data: {data}\n\n")
}

fn request_text(body: &Option<Value>) -> String {
    let Some(body) = body else {
        return String::new();
    };
    let mut text = Vec::new();
    for key in ["messages", "input", "instructions"] {
        if let Some(value) = body.get(key) {
            collect_text(value, &mut text);
        }
    }
    text.join("\n")
}

fn collect_text(value: &Value, text: &mut Vec<String>) {
    match value {
        Value::String(value) => text.push(value.clone()),
        Value::Array(values) => {
            for value in values {
                collect_text(value, text);
            }
        }
        Value::Object(values) => {
            for (key, value) in values {
                if matches!(key.as_str(), "content" | "text" | "input") {
                    collect_text(value, text);
                }
            }
        }
        _ => {}
    }
}

async fn write_json(stream: &mut TcpStream, status: u16, payload: Value) -> io::Result<()> {
    let payload = payload.to_string();
    let headers = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n",
        status_reason(status),
        payload.len()
    );
    stream.write_all(headers.as_bytes()).await?;
    stream.flush().await?;
    stream.write_all(payload.as_bytes()).await
}

async fn write_headers(stream: &mut TcpStream, status: u16, content_type: &str) -> io::Result<()> {
    let headers = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: {content_type}\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n",
        status_reason(status)
    );
    stream.write_all(headers.as_bytes()).await?;
    stream.flush().await
}

fn status_reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

fn error_body(message: &str) -> Value {
    json!({"error": {"message": message, "type": "invalid_request_error"}})
}

fn redact_header(name: &str, value: String) -> String {
    let lower = name.to_ascii_lowercase();
    if lower == "authorization"
        || lower == "proxy-authorization"
        || lower == "cookie"
        || lower == "set-cookie"
        || lower.contains("api-key")
        || lower.contains("apikey")
        || lower.ends_with("-token")
        || lower.ends_with("_token")
    {
        "[redacted]".to_owned()
    } else {
        value
    }
}

fn invalid_data(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|part| part == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn chat_completion_streams_deterministic_chunks_and_redacts_capture() {
        let server = LoopbackServer::bind().await.expect("bind loopback server");
        assert!(server.base_url().starts_with("http://127.0.0.1:"));
        let mut stream = TcpStream::connect(("127.0.0.1", server.port()))
            .await
            .expect("connect to loopback server");
        let body = json!({
            "model": "loopback-model",
            "messages": [{"role": "user", "content": "probe"}],
            "stream": true
        })
        .to_string();
        let request = format!(
            "POST /v1/chat/completions HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer secret-placeholder\r\nx-api-key: secret-placeholder\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream
            .write_all(request.as_bytes())
            .await
            .expect("write loopback request");
        let mut response = Vec::new();
        timeout(Duration::from_secs(2), stream.read_to_end(&mut response))
            .await
            .expect("response deadline")
            .expect("read loopback response");
        let response = String::from_utf8(response).expect("response is UTF-8");
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"));
        assert_eq!(response.matches("data: ").count(), 3);
        assert!(response.contains("\"content\":\"loopback\""));
        assert!(response.ends_with("data: [DONE]\n\n"));
        let requests = server.requests();
        assert_eq!(requests.get().len(), 1);
        assert_eq!(requests.get()[0].method, "POST");
        assert_eq!(requests.get()[0].path, "/v1/chat/completions");
        assert_eq!(requests.get()[0].headers["authorization"], "[redacted]");
        assert_eq!(requests.get()[0].headers["x-api-key"], "[redacted]");
        assert_eq!(
            requests.get()[0].body,
            Some(json!({
                "model": "loopback-model",
                "messages": [{"role": "user", "content": "probe"}],
                "stream": true
            }))
        );
        assert!(!response.contains("secret-placeholder"));
        server.shutdown().await;
    }

    #[tokio::test]
    async fn shutdown_stops_accepting_and_releases_the_listener() {
        let server = LoopbackServer::bind().await.expect("bind loopback server");
        let port = server.port();
        server.shutdown().await;
        let connect = TcpStream::connect(("127.0.0.1", port)).await;
        assert!(connect.is_err(), "loopback listener survived shutdown");
    }

    #[tokio::test]
    async fn models_endpoint_and_unknown_path_are_bounded() {
        let server = LoopbackServer::bind().await.expect("bind loopback server");
        let mut stream = TcpStream::connect(("127.0.0.1", server.port()))
            .await
            .expect("connect to loopback server");
        stream
            .write_all(b"GET /v1/models HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await
            .expect("write models request");
        let mut response = Vec::new();
        stream
            .read_to_end(&mut response)
            .await
            .expect("read models response");
        let response = String::from_utf8(response).expect("response is UTF-8");
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(response.contains("\"id\":\"loopback-model\""));

        let mut stream = TcpStream::connect(("127.0.0.1", server.port()))
            .await
            .expect("connect to loopback server");
        stream
            .write_all(b"GET /not-found HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await
            .expect("write unknown request");
        let mut response = Vec::new();
        stream
            .read_to_end(&mut response)
            .await
            .expect("read unknown response");
        assert!(
            String::from_utf8(response)
                .expect("UTF-8 response")
                .starts_with("HTTP/1.1 404")
        );
        assert_eq!(server.requests().get().len(), 2);
        server.shutdown().await;
    }
}
