//! Deterministic, credential-free OpenAI chat-completions loopback fixture.

use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinSet;
use tokio::time::{Duration, timeout};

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

struct State {
    requests: RequestLog,
}

#[derive(Clone)]
struct Shared {
    state: Arc<Mutex<State>>,
}

/// Loopback-only streaming fixture for OpenAI chat-completions clients.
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
            })),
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

    /// Stops accepting, cancels active handlers, and joins all server tasks.
    pub async fn shutdown(mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        while self.tasks.join_next().await.is_some() {}
    }
}

async fn handle_connection(mut stream: TcpStream, shared: Shared) -> io::Result<()> {
    timeout(REQUEST_TIMEOUT, async {
        let request = read_request(&mut stream).await?;
        let CapturedRequest {
            method,
            path,
            headers,
            body,
        } = request;
        shared
            .state
            .lock()
            .expect("loopback request lock poisoned")
            .requests
            .0
            .push(CapturedRequest {
                method: method.clone(),
                path: path.clone(),
                headers: headers.clone(),
                body: body.clone(),
            });

        let response = if method == "POST" && path == "/v1/chat/completions" {
            chat_completion(body)
        } else if method == "GET" && path == "/v1/models" {
            models_response()
        } else {
            error_response(404, "not found")
        };
        stream.write_all(&response).await?;
        stream.shutdown().await
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "request deadline elapsed"))?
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
        let value = redact_header(&name, value);
        headers.insert(name, value);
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

fn chat_completion(body: Option<Value>) -> Vec<u8> {
    let Some(body) = body else {
        return error_response(400, "JSON body required");
    };
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("loopback-model");
    let chunks = [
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
    ];
    let mut response = String::from(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\nContent-Length: ",
    );
    let mut payload = String::new();
    for chunk in chunks {
        payload.push_str("data: ");
        payload.push_str(&chunk.to_string());
        payload.push_str("\n\n");
    }
    payload.push_str("data: [DONE]\n\n");
    response.push_str(&payload.len().to_string());
    response.push_str("\r\n\r\n");
    response.push_str(&payload);
    response.into_bytes()
}

fn models_response() -> Vec<u8> {
    let payload = json!({
        "object": "list",
        "data": [{"id": "loopback-model", "object": "model", "created": 0, "owned_by": "loopback"}]
    })
    .to_string();
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        payload.len(),
        payload
    )
    .into_bytes()
}

fn error_response(status: u16, message: &str) -> Vec<u8> {
    let reason = match status {
        400 => "Bad Request",
        404 => "Not Found",
        _ => "Error",
    };
    let payload = json!({"error": {"message": message, "type": "invalid_request_error"}}).to_string();
    format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        payload.len(),
        payload
    )
    .into_bytes()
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
    haystack.windows(needle.len()).position(|part| part == needle)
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
        assert_eq!(requests.get()[0].body, Some(json!({
            "model": "loopback-model",
            "messages": [{"role": "user", "content": "probe"}],
            "stream": true
        })));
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
        stream.read_to_end(&mut response).await.expect("read models response");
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
        stream.read_to_end(&mut response).await.expect("read unknown response");
        assert!(String::from_utf8(response).expect("UTF-8 response").starts_with("HTTP/1.1 404"));
        assert_eq!(server.requests().get().len(), 2);
        server.shutdown().await;
    }
}
