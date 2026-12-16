//! Deterministic Codex app-server fixture using the SDK's wire types.

#![cfg(feature = "fixture")]

use std::process::{Child, Command, Stdio};
use std::sync::Arc;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use codex_codes::protocol::methods;
use codex_codes::{
    AgentMessageDeltaNotification, AskForApproval, CommandExecutionRequestApprovalParams,
    CommandExecutionRequestApprovalResponse, CommandExecutionStatus, ItemCompletedNotification,
    ItemStartedNotification, JsonRpcMessage, JsonRpcNotification, JsonRpcRequest, JsonRpcResponse,
    ReasoningSummaryTextDeltaNotification, RequestId, Thread, ThreadItemPayload, ThreadStartParams,
    ThreadStartResponse, ThreadTokenUsage, ThreadTokenUsageUpdatedNotification,
    TokenUsageBreakdown, Turn, TurnCompletedNotification, TurnInterruptParams,
    TurnInterruptResponse, TurnStartParams, TurnStartResponse, TurnStartedNotification, TurnStatus,
};

fn main() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    runtime.block_on(run());
}

async fn run() {
    let plan = std::env::var("FIXTURE_PLAN").unwrap_or_else(|_| "echo 1 1".to_owned());
    let plan_file = std::env::var("FIXTURE_PLAN_FILE").ok();
    let pid_file = std::env::var("FIXTURE_PID_FILE").ok();
    if let Some(path) = &pid_file {
        std::fs::write(path, format!("{}\n", std::process::id())).expect("write fixture pid");
    }
    let (input_tx, mut input_rx) = mpsc::unbounded_channel::<String>();
    let (output_tx, mut output_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let writer = Arc::new(tokio::sync::Mutex::new(output_tx));
    let input = tokio::spawn(async move {
        let mut reader = tokio::io::BufReader::new(tokio::io::stdin());
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line).await {
                Ok(0) => break,
                Ok(_) => {
                    if input_tx.send(line.trim_end().to_owned()).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    let output = tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(bytes) = output_rx.recv().await {
            if stdout.write_all(&bytes).await.is_err() {
                break;
            }
            if stdout.flush().await.is_err() {
                break;
            }
        }
    });
    let mut thread_id = String::new();
    let mut active: Option<(String, String, mpsc::UnboundedSender<serde_json::Value>)> = None;
    let children = Arc::new(tokio::sync::Mutex::new(Vec::<Child>::new()));
    while let Some(line) = input_rx.recv().await {
        let message: JsonRpcMessage = serde_json::from_str(&line).expect("fixture JSON-RPC");
        let request = match message {
            JsonRpcMessage::Request(request) => request,
            JsonRpcMessage::Response(response) => {
                if let Some((_, _, replies)) = &active {
                    let _ = replies.send(response.result);
                }
                continue;
            }
            _ => continue,
        };
        match request.method.as_str() {
            methods::INITIALIZE => {
                respond(
                    &mut writer,
                    &request.id,
                    &serde_json::json!({
                        "codexHome": "/fixture",
                        "platformFamily": "unix",
                        "platformOs": "macos",
                        "userAgent": "codex-fixture"
                    }),
                );
                notify(&mut writer, methods::INITIALIZED, &serde_json::json!({}));
            }
            methods::THREAD_START => {
                let params: ThreadStartParams =
                    serde_json::from_value(request.params.unwrap_or_default())
                        .expect("thread/start params");
                thread_id = format!("thread-{}", std::process::id());
                let thread = Thread {
                    id: thread_id.clone(),
                    cli_version: "fixture".to_owned(),
                    cwd: serde_json::json!(params.cwd.unwrap_or_default()),
                    model_provider: "fixture".to_owned(),
                    model: Some("fixture-model".to_owned()),
                    ..Default::default()
                };
                let response = ThreadStartResponse {
                    approval_policy: AskForApproval::OnRequest,
                    cwd: codex_codes::AbsolutePathBuf(thread.cwd.to_string()),
                    model: "fixture-model".to_owned(),
                    model_provider: "fixture".to_owned(),
                    sandbox: serde_json::json!({"type": "read-only"}),
                    thread,
                    approvals_reviewer: serde_json::Value::Null,
                    disabled_plugin_ids: Vec::new(),
                    instruction_sources: None,
                    reasoning_effort: None,
                    service_tier: None,
                };
                respond(&writer, &request.id, &response).await;
            }
            methods::TURN_START => {
                let _params: TurnStartParams =
                    serde_json::from_value(request.params.unwrap_or_default())
                        .expect("turn/start params");
                let turn_id = format!("turn-{}", std::process::id());
                if let Some(path) = &plan_file {
                    std::fs::write(path, "started").expect("write turn readiness");
                }
                let turn = Turn {
                    id: turn_id.clone(),
                    status: TurnStatus::InProgress,
                    items: Vec::new(),
                    error: None,
                    client_turn_id: None,
                    completed_at: None,
                    duration_ms: None,
                    items_view: None,
                    root_turn_id: None,
                    started_at: None,
                };
                let response = TurnStartResponse { turn: turn.clone() };
                respond(&mut writer, &request.id, &response);
                notify(
                    &mut writer,
                    methods::TURN_STARTED,
                    &TurnStartedNotification {
                        thread_id: thread_id.clone(),
                        turn,
                    },
                )
                .await;
            }
            methods::TURN_INTERRUPT => {
                let params: TurnInterruptParams =
                    serde_json::from_value(request.params.unwrap_or_default())
                        .expect("turn/interrupt params");
                if plan == "hang-ignore-cancel" {
                    respond(&writer, &request.id, &TurnInterruptResponse::default()).await;
                    if let Some((_, _, replies)) = active.take() {
                        let _ = replies.send(serde_json::Value::Null);
                    }
                } else {
                    if let Some((_, _, replies)) = active.take() {
                        let _ = replies.send(serde_json::Value::Null);
                    }
                    complete(
                        &mut writer,
                        &params.thread_id,
                        &params.turn_id,
                        TurnStatus::Interrupted,
                    );
                }
            }
            _ => error_response(&writer, &request.id, -32601, "method not supported").await,
        }
    }
    input.abort();
    output.abort();
}

async fn run_plan(
    plan: &str,
    writer: &Arc<tokio::sync::Mutex<mpsc::UnboundedSender<Vec<u8>>>>,
    thread_id: &str,
    turn_id: &str,
    pid_file: Option<&str>,
    plan_file: Option<&str>,
    replies: &mut mpsc::UnboundedReceiver<serde_json::Value>,
    children: &Arc<tokio::sync::Mutex<Vec<Child>>>,
) {
    let mut parts = plan.split_whitespace();
    let name = parts.next().unwrap_or("echo");
    match name {
        "echo" => {
            let frames = parts
                .next()
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(1);
            let bytes = parts
                .next()
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(1);
            emit_items(writer, thread_id, turn_id).await;
            for index in 0..frames {
                if index % 2 == 0 {
                    notify(
                        writer,
                        methods::AGENT_MESSAGE_DELTA,
                        &AgentMessageDeltaNotification {
                            delta: "x".repeat(bytes),
                            item_id: format!("item-{index}"),
                            thread_id: thread_id.to_owned(),
                            turn_id: turn_id.to_owned(),
                        },
                    );
                } else {
                    notify(
                        writer,
                        methods::REASONING_DELTA,
                        &ReasoningSummaryTextDeltaNotification {
                            delta: "r".repeat(bytes),
                            item_id: format!("item-{index}"),
                            summary_index: 0,
                            thread_id: thread_id.to_owned(),
                            turn_id: turn_id.to_owned(),
                        },
                    );
                }
            }
            notify(
                writer,
                methods::THREAD_TOKEN_USAGE_UPDATED,
                &ThreadTokenUsageUpdatedNotification {
                    thread_id: thread_id.to_owned(),
                    turn_id: turn_id.to_owned(),
                    token_usage: ThreadTokenUsage {
                        last: TokenUsageBreakdown {
                            input_tokens: 2,
                            output_tokens: frames as i64,
                            ..Default::default()
                        },
                        total: TokenUsageBreakdown {
                            input_tokens: 2,
                            output_tokens: frames as i64,
                            ..Default::default()
                        },
                        model_context_window: None,
                    },
                },
            );
            complete(writer, thread_id, turn_id, TurnStatus::Completed);
        }
        "permission" => {
            let item_id = "command-item".to_owned();
            let payload = ThreadItemPayload::CommandExecution {
                aggregated_output: None,
                command: "fixture-command".to_owned(),
                command_actions: Vec::new(),
                cwd: serde_json::json!("/fixture"),
                duration_ms: None,
                exit_code: None,
                id: item_id.clone(),
                plugin_id: None,
                process_id: None,
                script_path: None,
                source: None,
                status: CommandExecutionStatus::InProgress,
            };
            notify(
                writer,
                methods::ITEM_STARTED,
                &ItemStartedNotification {
                    item: payload.clone().into(),
                    thread_id: thread_id.to_owned(),
                    turn_id: turn_id.to_owned(),
                    started_at_ms: 0,
                },
            );
            let request = JsonRpcRequest {
                id: RequestId::String("approval-1".to_owned()),
                method: methods::CMD_EXEC_APPROVAL.to_owned(),
                params: Some(
                    serde_json::to_value(CommandExecutionRequestApprovalParams {
                        command: Some("fixture-command".to_owned()),
                        item_id: item_id.clone(),
                        thread_id: thread_id.to_owned(),
                        turn_id: turn_id.to_owned(),
                        ..Default::default()
                    })
                    .expect("approval params"),
                ),
            };
            let response = match read(writer, request, replies).await {
                Some(value) => {
                    serde_json::from_value::<CommandExecutionRequestApprovalResponse>(value)
                        .expect("approval response")
                }
                None => CommandExecutionRequestApprovalResponse::decline(),
            };
            let accepted =
                response.decision == codex_codes::CommandExecutionApprovalDecision::Accept;
            let mut completed_payload = payload;
            if let ThreadItemPayload::CommandExecution {
                status,
                exit_code,
                aggregated_output,
                ..
            } = &mut completed_payload
            {
                *status = if accepted {
                    CommandExecutionStatus::Completed
                } else {
                    CommandExecutionStatus::Declined
                };
                *exit_code = Some(if accepted { 0 } else { 1 });
                *aggregated_output =
                    Some(if accepted { "approved" } else { "declined" }.to_owned());
            }
            notify(
                writer,
                methods::ITEM_COMPLETED,
                &ItemCompletedNotification {
                    item: completed_payload.into(),
                    thread_id: thread_id.to_owned(),
                    turn_id: turn_id.to_owned(),
                    completed_at_ms: 1,
                    content_token_count: None,
                },
            );
            complete(writer, thread_id, turn_id, TurnStatus::Completed);
        }
        "hang" | "hang-ignore-cancel" => {
            let _ = replies.recv().await;
            if plan == "hang" {
                complete(writer, thread_id, turn_id, TurnStatus::Interrupted).await;
            }
        }
        "child" => {
            let seconds = parts.next().unwrap_or("30");
            let child = Command::new("/bin/sleep")
                .arg(seconds)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("fixture child");
            if let Some(path) = pid_file {
                let _ = std::fs::write(path, format!("{}\n{}\n", std::process::id(), child.id()));
            }
            children.lock().await.push(child);
            complete(writer, thread_id, turn_id, TurnStatus::Completed).await;
            if let Some(path) = plan_file {
                let _ = std::fs::write(path, "survivor-ready");
            }
            std::future::pending::<()>().await;
        }
        "ignore-term" => std::future::pending::<()>().await,
        "protocol-error" => {
            send_bytes(writer, b"{not-json}\n".to_vec()).await;
            std::future::pending::<()>().await;
        }
        _ => panic!("unknown FIXTURE_PLAN: {plan}"),
    }
}

async fn read(
    writer: &Arc<tokio::sync::Mutex<mpsc::UnboundedSender<Vec<u8>>>>,
    request: JsonRpcRequest,
    replies: &mut mpsc::UnboundedReceiver<serde_json::Value>,
) -> Option<serde_json::Value> {
    let mut bytes = serde_json::to_vec(&request).expect("serialize approval request");
    bytes.push(b'\n');
    send_bytes(writer, bytes).await;
    replies.recv().await
}

fn emit_items<W: Write>(writer: &mut W, thread_id: &str, turn_id: &str) {
    let payload = ThreadItemPayload::CommandExecution {
        aggregated_output: Some("done".to_owned()),
        command: "fixture-command".to_owned(),
        command_actions: Vec::new(),
        cwd: serde_json::json!("/fixture"),
        duration_ms: None,
        exit_code: Some(0),
        id: "command-item".to_owned(),
        plugin_id: None,
        process_id: None,
        script_path: None,
        source: None,
        status: CommandExecutionStatus::Completed,
    };
    notify(
        writer,
        methods::ITEM_STARTED,
        &ItemStartedNotification {
            item: payload.clone().into(),
            thread_id: thread_id.to_owned(),
            turn_id: turn_id.to_owned(),
            started_at_ms: 0,
        },
    );
    notify(
        writer,
        methods::ITEM_COMPLETED,
        &ItemCompletedNotification {
            item: payload.into(),
            thread_id: thread_id.to_owned(),
            turn_id: turn_id.to_owned(),
            completed_at_ms: 1,
            content_token_count: None,
        },
    );
}

fn respond<W: Write>(writer: &mut W, id: &RequestId, result: &impl serde::Serialize) {
    serde_json::to_writer(
        &mut *writer,
        &JsonRpcResponse {
            id: id.clone(),
            result: serde_json::to_value(result).expect("serialize response"),
        },
    )
    .expect("write response");
    writer.write_all(b"\n").expect("write newline");
    writer.flush().expect("flush response");
}

fn notify<W: Write>(writer: &mut W, method: &str, params: &impl serde::Serialize) {
    serde_json::to_writer(
        &mut *writer,
        &JsonRpcNotification {
            method: method.to_owned(),
            params: Some(serde_json::to_value(params).expect("serialize notification")),
        },
    )
    .expect("write notification");
    writer.write_all(b"\n").expect("write newline");
    writer.flush().expect("flush notification");
}

fn complete<W: Write>(writer: &mut W, thread_id: &str, turn_id: &str, status: TurnStatus) {
    notify(
        writer,
        methods::TURN_COMPLETED,
        &TurnCompletedNotification {
            thread_id: thread_id.to_owned(),
            turn: Turn {
                id: turn_id.to_owned(),
                status,
                items: Vec::new(),
                error: None,
                client_turn_id: None,
                completed_at: None,
                duration_ms: None,
                items_view: None,
                root_turn_id: None,
                started_at: None,
            },
        },
    );
}

fn error_response<W: Write>(writer: &mut W, id: &RequestId, code: i64, message: &str) {
    serde_json::to_writer(
        &mut *writer,
        &codex_codes::JsonRpcError {
            id: id.clone(),
            error: codex_codes::JsonRpcErrorData {
                code,
                message: message.to_owned(),
                data: None,
            },
        },
    )
    .expect("write error");
    writer.write_all(b"\n").expect("write newline");
    writer.flush().expect("flush error");
}
