//! Real HTTP protocol, SSE framing, injection, and redaction tests.

use std::collections::BTreeMap;
use std::io;
use std::time::Duration;

use agents_hub_loopback::{
    FaultAction, FaultRule, LoopbackServer, Operation, Protocol, RequestLog, RequestScope,
};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::Instant;

const DEADLINE: Duration = Duration::from_secs(3);

struct Response {
    status: u16,
    headers: BTreeMap<String, String>,
    body: String,
}

impl Response {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).expect("JSON response body")
    }

    fn frames(&self) -> Vec<Value> {
        assert_eq!(
            self.headers.get("content-type").map(String::as_str),
            Some("text/event-stream")
        );
        assert!(
            self.body.ends_with("\n\n"),
            "SSE must end with a blank line"
        );
        let mut frames = Vec::new();
        for record in self.body[..self.body.len() - 2].split("\n\n") {
            assert!(
                record.starts_with("data: "),
                "invalid SSE record: {record:?}"
            );
            assert!(!record.contains('\r'), "SSE must use LF");
            let data = &record["data: ".len()..];
            if data != "[DONE]" {
                frames.push(serde_json::from_str(data).expect("SSE JSON frame"));
            }
        }
        frames
    }
}

async fn send(port: u16, method: &str, path: &str, body: Option<Value>) -> io::Result<Response> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    let body = body.map(|body| body.to_string());
    let length = body.as_ref().map_or(0, String::len);
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer host-secret\r\nCookie: session=host-secret\r\nx-api-key: host-secret\r\nProxy-Authorization: host-secret\r\nx-auth-token: host-secret\r\nContent-Type: application/json\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{}",
        body.as_deref().unwrap_or_default()
    );
    stream.write_all(request.as_bytes()).await?;
    let mut bytes = Vec::new();
    tokio::time::timeout(DEADLINE, stream.read_to_end(&mut bytes)).await??;
    parse_response(bytes)
}

fn parse_response(bytes: Vec<u8>) -> io::Result<Response> {
    let text = String::from_utf8(bytes).map_err(|_| io::Error::other("response is not UTF-8"))?;
    let (head, body) = text
        .split_once("\r\n\r\n")
        .ok_or_else(|| io::Error::other("missing HTTP headers"))?;
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|status| status.parse().ok())
        .ok_or_else(|| io::Error::other("missing HTTP status"))?;
    let headers = lines
        .map(|line| {
            let (name, value) = line
                .split_once(':')
                .ok_or_else(|| io::Error::other("invalid HTTP header"))?;
            Ok((name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        })
        .collect::<io::Result<BTreeMap<_, _>>>()?;
    Ok(Response {
        status,
        headers,
        body: body.to_owned(),
    })
}

fn scope(protocol: Protocol, operation: Operation) -> RequestScope {
    RequestScope::new(protocol, operation)
}

fn chat_body(stream: bool) -> Value {
    json!({
        "model": "loopback-model",
        "messages": [{"role": "user", "content": "hello loopback"}],
        "stream": stream
    })
}

fn responses_body(stream: bool) -> Value {
    json!({
        "model": "loopback-model",
        "input": "hello loopback",
        "instructions": "be deterministic",
        "stream": stream
    })
}

fn messages_body(stream: bool) -> Value {
    json!({
        "model": "loopback-model",
        "max_tokens": 32,
        "messages": [{"role": "user", "content": "hello loopback"}],
        "stream": stream
    })
}

fn assert_redacted(requests: &RequestLog) {
    assert!(!requests.get().is_empty());
    for request in requests.get() {
        for name in [
            "authorization",
            "cookie",
            "x-api-key",
            "proxy-authorization",
            "x-auth-token",
        ] {
            assert_eq!(request.headers[name], "[redacted]", "{name} leaked");
        }
    }
    assert!(!format!("{requests:?}").contains("host-secret"));
}

#[tokio::test]
async fn models_returns_deterministic_catalog() {
    let server = LoopbackServer::bind().await.unwrap();
    let response = send(server.port(), "GET", "/v1/models", None)
        .await
        .unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(
        response.json(),
        json!({
            "object": "list",
            "data": [{"id": "loopback-model", "object": "model", "created": 0, "owned_by": "loopback"}]
        })
    );
    assert_eq!(server.requests().get()[0].method, "GET");
    server.shutdown().await;
}

#[tokio::test]
async fn unknown_path_returns_not_found() {
    let server = LoopbackServer::bind().await.unwrap();
    let response = send(server.port(), "GET", "/not-found", None)
        .await
        .unwrap();
    assert_eq!(response.status, 404);
    assert_eq!(server.requests().get()[0].path, "/not-found");
    server.shutdown().await;
}

#[tokio::test]
async fn chat_stream_and_non_stream_payloads_are_valid() {
    let server = LoopbackServer::bind().await.unwrap();
    let streamed = send(
        server.port(),
        "POST",
        "/v1/chat/completions",
        Some(chat_body(true)),
    )
    .await
    .unwrap();
    assert_eq!(streamed.status, 200);
    assert!(streamed.body.ends_with("data: [DONE]\n\n"));
    let frames = streamed.frames();
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0]["object"], "chat.completion.chunk");
    assert_eq!(frames[0]["choices"][0]["delta"]["content"], "loopback");
    assert_eq!(frames[1]["choices"][0]["finish_reason"], "stop");
    assert_eq!(frames[0]["id"], frames[1]["id"]);

    let plain = send(
        server.port(),
        "POST",
        "/v1/chat/completions",
        Some(chat_body(false)),
    )
    .await
    .unwrap();
    assert_eq!(plain.status, 200);
    assert_eq!(plain.json()["object"], "chat.completion");
    assert_eq!(plain.json()["choices"][0]["message"]["content"], "loopback");
    server.shutdown().await;
}

#[tokio::test]
async fn responses_events_have_stable_ids_and_sequence_numbers() {
    let server = LoopbackServer::bind().await.unwrap();
    let response = send(
        server.port(),
        "POST",
        "/v1/responses",
        Some(responses_body(true)),
    )
    .await
    .unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(
        response
            .frames()
            .iter()
            .map(|frame| frame["type"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "response.created",
            "response.output_text.delta",
            "response.output_text.done",
            "response.completed",
        ]
    );
    let frames = response.frames();
    assert_eq!(frames[0]["response"]["id"], "resp_loopback");
    assert_eq!(frames[3]["response"]["id"], frames[0]["response"]["id"]);
    assert_eq!(
        frames[3]["response"]["output"][0]["content"][0]["text"],
        "loopback"
    );
    for (index, frame) in frames.iter().enumerate() {
        assert_eq!(frame["sequence_number"], index);
    }

    let plain = send(
        server.port(),
        "POST",
        "/v1/responses",
        Some(responses_body(false)),
    )
    .await
    .unwrap();
    assert_eq!(plain.json()["status"], "completed");
    assert_eq!(plain.json()["output"][0]["content"][0]["text"], "loopback");
    server.shutdown().await;
}

#[tokio::test]
async fn anthropic_events_have_message_and_content_block_lifecycle() {
    let server = LoopbackServer::bind().await.unwrap();
    let response = send(
        server.port(),
        "POST",
        "/v1/messages",
        Some(messages_body(true)),
    )
    .await
    .unwrap();
    assert_eq!(response.status, 200);
    let frames = response.frames();
    assert_eq!(
        frames
            .iter()
            .map(|frame| frame["type"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "message_start",
            "content_block_start",
            "content_block_delta",
            "content_block_stop",
            "message_delta",
            "message_stop",
        ]
    );
    assert_eq!(frames[0]["message"]["id"], "msg_loopback");
    assert_eq!(frames[0]["message"]["stop_reason"], Value::Null);
    assert_eq!(frames[2]["delta"]["text"], "loopback");
    assert_eq!(frames[3]["index"], 0);
    assert_eq!(frames[4]["delta"]["stop_reason"], "end_turn");

    let plain = send(
        server.port(),
        "POST",
        "/v1/messages",
        Some(messages_body(false)),
    )
    .await
    .unwrap();
    assert_eq!(plain.json()["content"][0]["text"], "loopback");
    assert_eq!(plain.json()["stop_reason"], "end_turn");
    server.shutdown().await;
}

#[tokio::test]
async fn request_capture_is_redacted_ordered_and_bounded() {
    let server = LoopbackServer::bind().await.unwrap();
    let requests = [
        send(
            server.port(),
            "POST",
            "/v1/chat/completions",
            Some(chat_body(true)),
        )
        .await
        .unwrap(),
        send(
            server.port(),
            "POST",
            "/v1/responses",
            Some(responses_body(true)),
        )
        .await
        .unwrap(),
        send(
            server.port(),
            "POST",
            "/v1/messages",
            Some(messages_body(true)),
        )
        .await
        .unwrap(),
    ];
    assert!(requests.iter().all(|response| response.status == 200));
    let log = server.requests();
    assert_eq!(
        log.get()
            .iter()
            .map(|request| request.path.as_str())
            .collect::<Vec<_>>(),
        ["/v1/chat/completions", "/v1/responses", "/v1/messages",]
    );
    assert_eq!(
        log.get()[0].body.as_ref().unwrap()["messages"][0]["content"],
        "hello loopback"
    );
    assert_redacted(&log);
    server.shutdown().await;
}

#[tokio::test]
async fn oversized_body_is_rejected_without_capture() {
    let server = LoopbackServer::bind().await.unwrap();
    let mut stream = TcpStream::connect(("127.0.0.1", server.port()))
        .await
        .unwrap();
    stream
        .write_all(b"POST /v1/chat/completions HTTP/1.1\r\nHost: localhost\r\nContent-Length: 1048577\r\n\r\n")
        .await
        .unwrap();
    let mut response = Vec::new();
    tokio::time::timeout(DEADLINE, stream.read_to_end(&mut response))
        .await
        .unwrap()
        .unwrap();
    assert!(server.requests().get().is_empty());
    server.shutdown().await;
}

#[tokio::test]
async fn http_status_injection_covers_required_error_codes() {
    let server = LoopbackServer::bind().await.unwrap();
    for status in [401, 429, 500] {
        server.fault().push(FaultRule {
            scope: scope(Protocol::OpenAi, Operation::ChatCompletions),
            action: FaultAction::HttpStatus(status),
        });
        let response = send(
            server.port(),
            "POST",
            "/v1/chat/completions",
            Some(chat_body(true)),
        )
        .await
        .unwrap();
        assert_eq!(response.status, status);
        assert_eq!(response.json()["error"]["message"], "injected HTTP error");
        server.fault().clear();
    }
    server.shutdown().await;
}

#[tokio::test]
async fn prompt_and_ordinal_scopes_select_only_the_intended_request() {
    let server = LoopbackServer::bind().await.unwrap();
    server.fault().push(FaultRule {
        scope: scope(Protocol::OpenAi, Operation::Responses).with_prompt("fault-only"),
        action: FaultAction::HttpStatus(429),
    });
    let normal = send(
        server.port(),
        "POST",
        "/v1/responses",
        Some(responses_body(true)),
    )
    .await
    .unwrap();
    assert_eq!(normal.status, 200);
    let mut selected = responses_body(true);
    selected["input"] = json!("fault-only prompt");
    let failed = send(server.port(), "POST", "/v1/responses", Some(selected))
        .await
        .unwrap();
    assert_eq!(failed.status, 429);

    server.fault().clear();
    server.fault().push(FaultRule {
        scope: scope(Protocol::Anthropic, Operation::Messages).with_ordinal(2),
        action: FaultAction::HttpStatus(500),
    });
    assert_eq!(
        send(
            server.port(),
            "POST",
            "/v1/messages",
            Some(messages_body(true))
        )
        .await
        .unwrap()
        .status,
        200
    );
    assert_eq!(
        send(
            server.port(),
            "POST",
            "/v1/messages",
            Some(messages_body(true))
        )
        .await
        .unwrap()
        .status,
        500
    );
    server.shutdown().await;
}

#[tokio::test]
async fn malformed_and_truncated_sse_are_injected_verbatim() {
    let server = LoopbackServer::bind().await.unwrap();
    let malformed = "event: message_start\ndata: {not-json}\n\n";
    server.fault().push(FaultRule {
        scope: scope(Protocol::Anthropic, Operation::Messages),
        action: FaultAction::MalformedSse(malformed),
    });
    let response = send(
        server.port(),
        "POST",
        "/v1/messages",
        Some(messages_body(true)),
    )
    .await
    .unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(response.body, malformed);
    server.shutdown().await;
}

#[tokio::test]
async fn disconnect_after_chunks_cancels_the_sse_mid_stream() {
    let server = LoopbackServer::bind().await.unwrap();
    server.fault().push(FaultRule {
        scope: scope(Protocol::OpenAi, Operation::ChatCompletions),
        action: FaultAction::DisconnectAfterChunks(1),
    });
    let response = send(
        server.port(),
        "POST",
        "/v1/chat/completions",
        Some(chat_body(true)),
    )
    .await
    .unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(response.body.matches("data: ").count(), 1);
    assert!(!response.body.contains("[DONE]"));
    assert_eq!(response.frames().len(), 1);
    server.shutdown().await;
}

#[tokio::test]
async fn first_byte_and_chunk_delays_are_observable() {
    let server = LoopbackServer::bind().await.unwrap();
    let delay = Duration::from_millis(60);
    server.fault().push(FaultRule {
        scope: scope(Protocol::OpenAi, Operation::ChatCompletions),
        action: FaultAction::FirstByteDelay(delay),
    });
    let start = Instant::now();
    let response = send(
        server.port(),
        "POST",
        "/v1/chat/completions",
        Some(chat_body(true)),
    )
    .await
    .unwrap();
    assert!(start.elapsed() >= delay, "first-byte delay was not applied");
    assert_eq!(response.status, 200);

    server.fault().clear();
    server.fault().push(FaultRule {
        scope: scope(Protocol::OpenAi, Operation::ChatCompletions),
        action: FaultAction::ChunkDelay(delay),
    });
    let start = Instant::now();
    let response = send(
        server.port(),
        "POST",
        "/v1/chat/completions",
        Some(chat_body(true)),
    )
    .await
    .unwrap();
    assert!(start.elapsed() >= delay, "chunk delay was not applied");
    assert!(response.body.ends_with("[DONE]\n\n"));
    server.shutdown().await;
}

#[tokio::test]
async fn clear_releases_never_respond_handlers() {
    let server = LoopbackServer::bind().await.unwrap();
    server.fault().push(FaultRule {
        scope: scope(Protocol::OpenAi, Operation::Responses),
        action: FaultAction::NeverRespond,
    });
    let port = server.port();
    let request = tokio::spawn(async move {
        send(port, "POST", "/v1/responses", Some(responses_body(true))).await
    });
    server.wait_for_requests(1).await;
    assert!(!request.is_finished());
    server.fault().clear();
    let response = tokio::time::timeout(DEADLINE, request)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(response.status, 200);
    server.shutdown().await;
}

#[tokio::test]
async fn shutdown_releases_never_respond_handlers() {
    let server = LoopbackServer::bind().await.unwrap();
    server.fault().push(FaultRule {
        scope: scope(Protocol::Anthropic, Operation::Messages),
        action: FaultAction::NeverRespond,
    });
    let port = server.port();
    let request =
        tokio::spawn(
            async move { send(port, "POST", "/v1/messages", Some(messages_body(true))).await },
        );
    server.wait_for_requests(1).await;
    assert!(!request.is_finished());
    tokio::time::timeout(DEADLINE, server.shutdown())
        .await
        .unwrap();
    let result = tokio::time::timeout(DEADLINE, request)
        .await
        .unwrap()
        .unwrap();
    assert!(
        result.is_err(),
        "blocked client was not released by shutdown"
    );
}

#[tokio::test]
async fn shutdown_aborts_an_active_delayed_stream() {
    let server = LoopbackServer::bind().await.unwrap();
    server.fault().push(FaultRule {
        scope: scope(Protocol::OpenAi, Operation::ChatCompletions),
        action: FaultAction::FirstByteDelay(Duration::from_secs(30)),
    });
    let port = server.port();
    let request = tokio::spawn(async move {
        send(port, "POST", "/v1/chat/completions", Some(chat_body(true))).await
    });
    server.wait_for_requests(1).await;
    tokio::time::timeout(DEADLINE, server.shutdown())
        .await
        .unwrap();
    let result = tokio::time::timeout(DEADLINE, request)
        .await
        .unwrap()
        .unwrap();
    assert!(result.is_err(), "active stream survived shutdown");
}

#[tokio::test]
async fn missing_json_body_returns_a_bounded_bad_request() {
    let server = LoopbackServer::bind().await.unwrap();
    let response = send(server.port(), "POST", "/v1/chat/completions", None)
        .await
        .unwrap();
    assert_eq!(response.status, 400);
    assert_eq!(response.json()["error"]["message"], "JSON body required");
    server.shutdown().await;
}
