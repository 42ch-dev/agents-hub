//! Deterministic Codex app-server fixture using the SDK's wire types.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::sync::{Notify, mpsc};

use codex_codes::protocol::methods;
use codex_codes::{
    AgentMessageDeltaNotification, ApplyPatchApprovalParams, ApplyPatchApprovalResponse,
    AskForApproval, CodexErrorInfo, CommandExecutionOutputDeltaNotification,
    CommandExecutionRequestApprovalParams, CommandExecutionRequestApprovalResponse,
    CommandExecutionStatus, ExecCommandApprovalParams, ExecCommandApprovalResponse,
    FileChangeOutputDeltaNotification, FileChangeRequestApprovalParams,
    FileChangeRequestApprovalResponse, ItemCompletedNotification, ItemStartedNotification,
    JsonRpcMessage, JsonRpcNotification, JsonRpcRequest, JsonRpcResponse,
    ReasoningSummaryTextDeltaNotification, RequestId, Thread, ThreadItemPayload,
    ThreadResumeParams, ThreadResumeResponse, ThreadStartParams, ThreadStartResponse,
    ThreadTokenUsage, ThreadTokenUsageUpdatedNotification, TokenUsageBreakdown,
    ToolRequestUserInputParams, ToolRequestUserInputQuestion, ToolRequestUserInputResponse, Turn,
    TurnCompletedNotification, TurnDiffUpdatedNotification, TurnError, TurnInterruptParams,
    TurnInterruptResponse, TurnPlanStep, TurnPlanStepStatus, TurnPlanUpdatedNotification,
    TurnStartParams, TurnStartResponse, TurnStartedNotification, TurnStatus, TurnSteerParams,
    TurnSteerResponse,
};

const SENTINEL_EMAIL: &str = "sentinel-email-value";
const SENTINEL_USER: &str = "sentinel-user-id-7f3a";
const SENTINEL_ACCOUNT: &str = "sentinel-account-id-91c2";
const SENTINEL_TOKEN: &str = "sentinel-codex-token";
const SENTINEL_PATH: &str = "/Users/sentinel-private/.codex/auth.json";

fn main() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    runtime.block_on(run());
}

async fn run() {
    let fixture_home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.join("fixture-plan").exists());
    if let Some(home) = &fixture_home {
        std::fs::write(home.join("fixture-home"), home.to_string_lossy().as_bytes())
            .expect("write fixture home witness");
    }
    let home_path = |name: &str| {
        fixture_home
            .as_ref()
            .map(|home| home.join(name).to_string_lossy().into_owned())
    };
    let plan = home_path("fixture-plan")
        .and_then(|path| std::fs::read_to_string(path).ok())
        .map(|value| value.trim().to_owned())
        .or_else(|| std::env::var("FIXTURE_PLAN").ok())
        .unwrap_or_else(|| "echo 1 1".to_owned());
    let plan_file =
        home_path("fixture-turn-started").or_else(|| std::env::var("FIXTURE_PLAN_FILE").ok());
    let pid_file = home_path("fixture-pids").or_else(|| std::env::var("FIXTURE_PID_FILE").ok());
    let requests_file =
        home_path("fixture-requests").or_else(|| std::env::var("FIXTURE_REQUESTS_FILE").ok());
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
    let mut turn_count = 0_u64;
    let mut active: Option<(String, String, mpsc::UnboundedSender<serde_json::Value>)> = None;
    let children = Arc::new(tokio::sync::Mutex::new(Vec::<Child>::new()));
    let steer_notify = Arc::new(Notify::new());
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
            JsonRpcMessage::Error(error) => {
                if let Some((_, _, replies)) = &active {
                    let _ = replies
                        .send(serde_json::to_value(&error).expect("fixture error response json"));
                }
                continue;
            }
            JsonRpcMessage::Notification(notification) => {
                record_notification(requests_file.as_deref(), &notification.method);
                continue;
            }
        };
        match request.method.as_str() {
            methods::MODELPROVIDER_LIST => {
                record_request(requests_file.as_deref(), &request.method, &request.id);
                tokio::time::sleep(handshake_delay(&plan, methods::MODELPROVIDER_LIST)).await;
                if plan == "provider-list-timeout" {
                    continue;
                }
                if plan == "provider-list-error" {
                    error_response(
                        &writer,
                        &request.id,
                        -32603,
                        "fixture provider/list failure",
                    )
                    .await;
                    continue;
                }
                if matches!(
                    plan.as_str(),
                    "models-legacy-custom"
                        | "models-legacy-default"
                        | "models-legacy-unsafe"
                        | "config-read-error"
                        | "config-read-timeout"
                ) {
                    error_response(&writer, &request.id, -32601, "method not supported").await;
                    continue;
                }
                let (default_provider, providers) = match plan.as_str() {
                    "models-no-providers" => ("", vec!["", "../../unsafe", "bad secret"]),
                    "models-multi-provider" => (
                        "custom-gw",
                        vec![
                            "openai",
                            "custom-gw",
                            "custom-gw",
                            "empty-provider",
                            "bad-provider",
                            "../../unsafe",
                        ],
                    ),
                    "models-many-providers" => (
                        "provider-0",
                        vec![
                            "provider-0",
                            "provider-1",
                            "provider-2",
                            "provider-3",
                            "provider-4",
                            "provider-5",
                            "provider-6",
                            "provider-7",
                            "provider-8",
                            "provider-9",
                            "provider-10",
                            "provider-11",
                            "provider-12",
                            "provider-13",
                            "provider-14",
                            "provider-15",
                            "provider-16",
                            "provider-17",
                            "provider-18",
                            "provider-19",
                            "provider-20",
                        ],
                    ),
                    "models-secondary-error" => {
                        ("openai", vec!["bad-provider", "secondary-provider"])
                    }
                    "models-secondary-timeout" => ("openai", vec!["slow-provider"]),
                    "models-secondary-io" => ("openai", vec!["closed-provider"]),
                    "models-shared-page-budget" => ("custom-gw", vec!["openai", "third"]),
                    _ => ("openai", vec!["openai"]),
                };
                let response = serde_json::from_value::<codex_codes::ModelProviderListResponse>(
                    provider_list(default_provider, &providers),
                )
                .expect("provider/list response");
                respond(&writer, &request.id, &response).await;
            }
            methods::CONFIG_READ => {
                record_request(requests_file.as_deref(), &request.method, &request.id);
                tokio::time::sleep(handshake_delay(&plan, methods::CONFIG_READ)).await;
                if plan == "config-read-timeout" {
                    continue;
                }
                if plan == "config-read-error" {
                    error_response(&writer, &request.id, -32603, "fixture config/read failure")
                        .await;
                    continue;
                }
                let provider = match plan.as_str() {
                    "models-legacy-custom" => Some("custom-gw"),
                    "models-legacy-unsafe" => Some("../../unsafe"),
                    _ => None,
                };
                let response = serde_json::from_value::<codex_codes::ConfigReadResponse>(
                    serde_json::json!({"config": {"model_provider": provider}}),
                )
                .expect("config/read response");
                respond(&writer, &request.id, &response).await;
            }
            methods::ACCOUNT_READ => {
                record_request(requests_file.as_deref(), &request.method, &request.id);
                match plan.as_str() {
                    "account-ready" => {
                        let response = codex_codes::GetAccountResponse {
                            account: Some(codex_codes::Account::Chatgpt {
                                email: Some(SENTINEL_EMAIL.to_owned()),
                                plan_type: codex_codes::PlanType::Plus,
                                workspace_name: Some(SENTINEL_ACCOUNT.to_owned()),
                            }),
                            requires_openai_auth: true,
                            user_id: Some(SENTINEL_USER.to_owned()),
                        };
                        respond(&writer, &request.id, &response).await;
                    }
                    "account-unavailable" => {
                        let response = codex_codes::GetAccountResponse {
                            account: None,
                            requires_openai_auth: true,
                            user_id: Some(SENTINEL_USER.to_owned()),
                        };
                        respond(&writer, &request.id, &response).await;
                    }
                    "account-custom" => {
                        let response = codex_codes::GetAccountResponse {
                            account: None,
                            requires_openai_auth: false,
                            user_id: Some(SENTINEL_USER.to_owned()),
                        };
                        respond(&writer, &request.id, &response).await;
                    }
                    "account-unsupported" => {
                        error_response(
                            &writer,
                            &request.id,
                            -32601,
                            &format!(
                                "method not supported for {SENTINEL_EMAIL} token={SENTINEL_TOKEN} path={SENTINEL_PATH}"
                            ),
                        )
                        .await;
                    }
                    _ => error_response(&writer, &request.id, -32601, "method not supported").await,
                }
            }
            methods::MODEL_LIST => {
                record_request(requests_file.as_deref(), &request.method, &request.id);
                if let (Some(path), Some(params)) = (&requests_file, &request.params) {
                    record_model_list_params(path, params);
                }
                tokio::time::sleep(handshake_delay(&plan, methods::MODEL_LIST)).await;
                let cursor = request
                    .params
                    .as_ref()
                    .and_then(|params| params.get("cursor"))
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned);
                let provider = request
                    .params
                    .as_ref()
                    .and_then(|params| params.get("modelProvider"))
                    .and_then(serde_json::Value::as_str);
                if plan == "models-secondary-timeout" && provider == Some("slow-provider") {
                    tokio::time::sleep(Duration::from_secs(6)).await;
                    continue;
                }
                if plan == "models-secondary-io" && provider == Some("closed-provider") {
                    std::process::exit(0);
                }
                if plan == "models-secondary-error" && provider == Some("bad-provider") {
                    error_response(
                        &writer,
                        &request.id,
                        -32600,
                        "fixture secondary provider failure",
                    )
                    .await;
                    continue;
                }
                if plan == "models-multi-provider" {
                    let data = match provider {
                        None => vec![model_entry("custom-default-model", false)],
                        Some("openai") => vec![model_entry("openai-model", false)],
                        Some("empty-provider") => vec![model_entry("hidden-model", true)],
                        Some("secondary-provider") => {
                            vec![model_entry("secondary-model", false)]
                        }
                        _ => Vec::new(),
                    };
                    respond(
                        &writer,
                        &request.id,
                        &serde_json::json!({"data": data, "nextCursor": null}),
                    )
                    .await;
                    continue;
                }
                if plan == "models-empty-provider" {
                    respond(
                        &writer,
                        &request.id,
                        &serde_json::json!({
                            "data": [
                                model_entry("hidden-model", true),
                                model_entry("../../unsafe-model", false),
                                model_entry("", false)
                            ],
                            "nextCursor": null
                        }),
                    )
                    .await;
                    continue;
                }
                if plan == "models-many-providers" {
                    let provider = provider.unwrap_or("provider-0");
                    respond(
                        &writer,
                        &request.id,
                        &serde_json::json!({
                            "data": [model_entry(&format!("{provider}-model"), false)],
                            "nextCursor": null
                        }),
                    )
                    .await;
                    continue;
                }
                if matches!(
                    plan.as_str(),
                    "models-legacy-custom" | "models-legacy-default" | "models-legacy-unsafe"
                ) && provider.is_none()
                {
                    respond(
                        &writer,
                        &request.id,
                        &serde_json::json!({
                            "data": [model_entry("fixture-visible", false)],
                            "nextCursor": null
                        }),
                    )
                    .await;
                    continue;
                }
                if plan == "models-secondary-error" {
                    let data = match provider {
                        None => vec![model_entry("fixture-visible", false)],
                        Some("secondary-provider") => vec![model_entry("secondary-model", false)],
                        _ => Vec::new(),
                    };
                    respond(
                        &writer,
                        &request.id,
                        &serde_json::json!({"data": data, "nextCursor": null}),
                    )
                    .await;
                    continue;
                }
                if plan == "models-shared-page-budget" {
                    let provider = provider.unwrap_or("custom-gw");
                    let page = cursor
                        .as_deref()
                        .and_then(|value| value.strip_prefix("page-"))
                        .and_then(|value| value.parse::<usize>().ok())
                        .unwrap_or(1);
                    let next = (page < 8).then(|| format!("page-{}", page + 1));
                    respond(
                        &writer,
                        &request.id,
                        &serde_json::json!({
                            "data": [model_entry(&format!("{provider}-page-{page}"), false)],
                            "nextCursor": next
                        }),
                    )
                    .await;
                    continue;
                }
                if plan == "model-list-error" {
                    error_response(&writer, &request.id, -32603, "fixture model/list failure")
                        .await;
                } else if plan == "models" {
                    respond(
                        &writer,
                        &request.id,
                        &serde_json::json!({
                            "data": [
                                {
                                    "id": "fixture-visible",
                                    "model": "fixture-visible",
                                    "displayName": "Fixture Visible",
                                    "description": "fixture",
                                    "defaultReasoningEffort": "medium",
                                    "hidden": false,
                                    "isDefault": true
                                },
                                {
                                    "id": "fixture-hidden",
                                    "model": "fixture-hidden",
                                    "displayName": "Fixture Hidden",
                                    "description": "fixture",
                                    "defaultReasoningEffort": "medium",
                                    "hidden": true
                                }
                            ]
                        }),
                    )
                    .await;
                } else if plan == "models-unsafe" {
                    const KEY_48: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUV";
                    respond(
                        &writer,
                        &request.id,
                        &serde_json::json!({
                            "data": [
                                model_entry("fixture-visible", false),
                                model_entry("openai/gpt-5", false),
                                model_entry("/Users/alice/private-model", false),
                                model_entry("https://gateway.example/v1?api_key=secret", false),
                                model_entry("file://localhost/Users/alice/models", false),
                                model_entry("user:pass@gateway.example", false),
                                model_entry("../../private-model", false),
                                model_entry(KEY_48, false),
                                model_entry(&format!("sk-proj-{KEY_48}"), false),
                                model_entry("org/secret-token", false),
                                model_entry("eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.payload", false),
                                model_entry("", false),
                                model_entry("fixture-hidden", true)
                            ]
                        }),
                    )
                    .await;
                } else if plan == "models-paginated" {
                    if cursor.as_deref() == Some("page-2") {
                        respond(
                            &writer,
                            &request.id,
                            &serde_json::json!({
                                "data": [model_entry("fixture-page-2", false)],
                                "nextCursor": null
                            }),
                        )
                        .await;
                    } else {
                        respond(
                            &writer,
                            &request.id,
                            &serde_json::json!({
                                "data": [
                                    model_entry("fixture-page-1", false),
                                    model_entry("fixture-page-hidden", true)
                                ],
                                "nextCursor": "page-2"
                            }),
                        )
                        .await;
                    }
                } else {
                    respond(
                        &writer,
                        &request.id,
                        &codex_codes::ModelListResponse::default(),
                    )
                    .await;
                }
            }
            methods::INITIALIZE => {
                record_request(requests_file.as_deref(), &request.method, &request.id);
                respond(
                    &writer,
                    &request.id,
                    &serde_json::json!({
                        "codexHome": "/fixture",
                        "platformFamily": "unix",
                        "platformOs": "macos",
                        "userAgent": "codex-fixture"
                    }),
                )
                .await;
                notify(&writer, methods::INITIALIZED, &serde_json::json!({})).await;
            }
            methods::THREAD_START => {
                record_request(requests_file.as_deref(), &request.method, &request.id);
                let is_ephemeral = request
                    .params
                    .as_ref()
                    .and_then(|params| params.get("ephemeral"))
                    .and_then(serde_json::Value::as_bool)
                    == Some(true);
                if plan == "withhold-ephemeral-thread-start" && is_ephemeral {
                    if let Some(path) = &plan_file {
                        std::fs::write(path, "withheld").expect("write turn readiness");
                    }
                    continue;
                }
                tokio::time::sleep(handshake_delay(&plan, methods::THREAD_START)).await;
                if let (Some(path), Some(params)) = (&requests_file, &request.params) {
                    fs::write(
                        format!("{path}.thread-start"),
                        serde_json::to_vec(params).expect("thread/start params json"),
                    )
                    .expect("write thread/start witness");
                }
                let params: ThreadStartParams =
                    serde_json::from_value(request.params.unwrap_or_default())
                        .expect("thread/start params");
                if plan == "start-echo-error" {
                    let config = serde_json::to_string(&params.config).unwrap_or_default();
                    error_response(
                        &writer,
                        &request.id,
                        -32600,
                        &format!("fixture rejects thread/start config={config}"),
                    )
                    .await;
                    continue;
                }
                thread_id = format!("thread-{}", std::process::id());
                if plan == "empty-thread-id" {
                    thread_id.clear();
                }
                let model = match plan.as_str() {
                    "model-mismatch" => "fixture-model".to_owned(),
                    _ => params
                        .model
                        .clone()
                        .unwrap_or_else(|| "fixture-model".to_owned()),
                };
                let model_provider = match plan.as_str() {
                    "provider-mismatch" => "fixture".to_owned(),
                    _ => params
                        .model_provider
                        .clone()
                        .unwrap_or_else(|| "fixture".to_owned()),
                };
                let thread = Thread {
                    id: thread_id.clone(),
                    cli_version: "fixture".to_owned(),
                    cwd: serde_json::json!(params.cwd.unwrap_or_default()),
                    model_provider: model_provider.clone(),
                    model: Some(model.clone()),
                    ..Default::default()
                };
                let response = ThreadStartResponse {
                    approval_policy: AskForApproval::OnRequest,
                    cwd: codex_codes::AbsolutePathBuf(thread.cwd.to_string()),
                    model,
                    model_provider,
                    sandbox: serde_json::json!({"type": "read-only"}),
                    thread,
                    approvals_reviewer: serde_json::Value::Null,
                    disabled_plugin_ids: Vec::new(),
                    instruction_sources: None,
                    reasoning_effort: None,
                    service_tier: None,
                };
                if plan == "malformed-thread-start" {
                    respond(&writer, &request.id, &serde_json::json!({"thread": null})).await;
                } else {
                    respond(&writer, &request.id, &response).await;
                }
            }
            methods::THREAD_RESUME => {
                record_request(requests_file.as_deref(), &request.method, &request.id);
                if let (Some(path), Some(params)) = (&requests_file, &request.params) {
                    fs::write(
                        format!("{path}.thread-resume"),
                        serde_json::to_vec(params).expect("thread/resume params json"),
                    )
                    .expect("write thread/resume witness");
                }
                let params: ThreadResumeParams =
                    serde_json::from_value(request.params.unwrap_or_default())
                        .expect("thread/resume params");
                if plan == "resume-unknown" {
                    let config = serde_json::to_string(&params.config).unwrap_or_default();
                    error_response(
                        &writer,
                        &request.id,
                        -32600,
                        &format!(
                            "no rollout found for thread id {} config {config}",
                            params.thread_id
                        ),
                    )
                    .await;
                    continue;
                }
                thread_id = params.thread_id.clone();
                if plan == "empty-thread-id" {
                    thread_id.clear();
                }
                let model = match plan.as_str() {
                    "model-mismatch" => "fixture-model".to_owned(),
                    _ => params
                        .model
                        .clone()
                        .unwrap_or_else(|| "fixture-model".to_owned()),
                };
                let model_provider = match plan.as_str() {
                    "provider-mismatch" => "fixture".to_owned(),
                    _ => params
                        .model_provider
                        .clone()
                        .unwrap_or_else(|| "fixture".to_owned()),
                };
                let thread = Thread {
                    id: thread_id.clone(),
                    cli_version: "fixture".to_owned(),
                    cwd: serde_json::json!(params.cwd.unwrap_or_default()),
                    model_provider: model_provider.clone(),
                    model: Some(model.clone()),
                    ..Default::default()
                };
                let response = ThreadResumeResponse {
                    approval_policy: AskForApproval::OnRequest,
                    approvals_reviewer: serde_json::Value::Null,
                    collaboration_mode: None,
                    cwd: codex_codes::AbsolutePathBuf(thread.cwd.to_string()),
                    disabled_plugin_ids: Vec::new(),
                    instruction_sources: None,
                    items_backwards_cursor: None,
                    items_revision: None,
                    model,
                    model_provider,
                    reasoning_effort: None,
                    sandbox: serde_json::json!({"type": "read-only"}),
                    service_tier: None,
                    thread,
                    turns_backwards_cursor: None,
                };
                respond(&writer, &request.id, &response).await;
            }
            methods::TURN_START => {
                record_request(requests_file.as_deref(), &request.method, &request.id);
                if let (Some(path), Some(params)) = (&requests_file, &request.params) {
                    fs::write(
                        format!("{path}.turn-start"),
                        serde_json::to_vec(params).expect("turn/start params json"),
                    )
                    .expect("write turn/start witness");
                }
                let _params: TurnStartParams =
                    serde_json::from_value(request.params.unwrap_or_default())
                        .expect("turn/start params");
                if plan == "invalid-params" {
                    error_response(&writer, &request.id, -32602, "InvalidParams").await;
                    continue;
                }
                let turn_index = turn_count;
                turn_count += 1;
                let turn_id = format!("turn-{}-{turn_index}", std::process::id());
                if plan == "withhold-turn-start-hold"
                    && let Some(path) = &plan_file
                {
                    let marker = PathBuf::from(path).with_extension("hold");
                    let child = Command::new("/bin/sh")
                        .arg("-c")
                        .arg("trap '' TERM; touch \"$1\"; exec /bin/sleep 30")
                        .arg("sh")
                        .arg(&marker)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                        .expect("fixture term-hold child");
                    children.lock().await.push(child);
                }
                if let Some(path) = &plan_file {
                    std::fs::write(path, "started").expect("write turn readiness");
                }
                if plan == "withhold-turn-start" || plan == "withhold-turn-start-hold" {
                    continue;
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
                respond(
                    &writer,
                    &request.id,
                    &TurnStartResponse { turn: turn.clone() },
                )
                .await;
                notify(
                    &writer,
                    methods::TURN_STARTED,
                    &TurnStartedNotification {
                        thread_id: thread_id.clone(),
                        turn,
                    },
                )
                .await;
                let (reply_tx, mut reply_rx) = mpsc::unbounded_channel::<serde_json::Value>();
                active = Some((thread_id.clone(), turn_id.clone(), reply_tx));
                let plan = plan.clone();
                let plan_writer = writer.clone();
                let plan_thread_id = thread_id.clone();
                let pid_file = pid_file.clone();
                let plan_file = plan_file.clone();
                let witness_file = requests_file.clone();
                let children = children.clone();
                let steer_notify = Arc::clone(&steer_notify);
                tokio::spawn(async move {
                    run_plan(
                        &plan,
                        &plan_writer,
                        &plan_thread_id,
                        &turn_id,
                        pid_file.as_deref(),
                        plan_file.as_deref(),
                        witness_file.as_deref(),
                        turn_index,
                        &mut reply_rx,
                        &children,
                        steer_notify,
                    )
                    .await;
                });
            }
            methods::TURN_STEER => {
                record_request(requests_file.as_deref(), &request.method, &request.id);
                if let (Some(path), Some(params)) = (&requests_file, &request.params) {
                    fs::write(
                        format!("{path}.turn-steer"),
                        serde_json::to_vec(params).expect("turn/steer params json"),
                    )
                    .expect("write turn/steer witness");
                }
                let params: TurnSteerParams =
                    serde_json::from_value(request.params.unwrap_or_default())
                        .expect("turn/steer params");
                if plan == "hang-steer" {
                    continue;
                }
                respond(
                    &writer,
                    &request.id,
                    &TurnSteerResponse {
                        turn_id: params.expected_turn_id,
                    },
                )
                .await;
                steer_notify.notify_one();
            }
            methods::TURN_INTERRUPT => {
                let _params: TurnInterruptParams =
                    serde_json::from_value(request.params.unwrap_or_default())
                        .expect("turn/interrupt params");
                if let Some((_, _, replies)) = active.take() {
                    let _ = replies.send(serde_json::Value::Null);
                }
                if plan == "silent-interrupt" {
                    std::future::pending::<()>().await;
                }
                respond(&writer, &request.id, &TurnInterruptResponse::default()).await;
            }
            _ => error_response(&writer, &request.id, -32601, "method not supported").await,
        }
    }
    input.abort();
    output.abort();
}

fn model_entry(id: &str, hidden: bool) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "model": id,
        "displayName": id,
        "description": "fixture",
        "defaultReasoningEffort": "medium",
        "hidden": hidden
    })
}

fn provider_list(default_provider: &str, providers: &[&str]) -> serde_json::Value {
    serde_json::json!({
        "data": providers
            .iter()
            .map(|id| {
                serde_json::json!({
                    "id": id,
                    "name": id,
                    "canEdit": false,
                    "baseUrl": null,
                    "settings": {"type": "openai"}
                })
            })
            .collect::<Vec<_>>(),
        "defaultProviderId": default_provider,
        "canChangeDefault": true
    })
}

fn record_model_list_params(path: &str, params: &serde_json::Value) {
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(format!("{path}.model-list"))
        .expect("open fixture model/list params");
    writeln!(file, "{params}").expect("record fixture model/list params");
}

fn record_request(path: Option<&str>, method: &str, id: &RequestId) {
    let Some(path) = path else {
        return;
    };
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .expect("open fixture request log");
    writeln!(file, "{method} {id}").expect("record fixture request");
}

fn record_notification(path: Option<&str>, method: &str) {
    let Some(path) = path else {
        return;
    };
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .expect("open fixture request log");
    writeln!(file, "{method}").expect("record fixture notification");
}

fn handshake_delay(plan: &str, method: &str) -> Duration {
    let delayed = (plan == "delayed-handshake" && method == methods::MODEL_LIST)
        || (plan == "delayed-thread-start" && method == methods::THREAD_START);
    let timeout = (plan == "model-list-timeout" && method == methods::MODEL_LIST)
        || (plan == "thread-start-timeout" && method == methods::THREAD_START)
        || (plan == "provider-list-timeout" && method == methods::MODELPROVIDER_LIST)
        || (plan == "config-read-timeout" && method == methods::CONFIG_READ);
    if timeout {
        Duration::from_secs(6)
    } else if delayed {
        Duration::from_millis(100)
    } else {
        Duration::ZERO
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_plan(
    plan: &str,
    writer: &Arc<tokio::sync::Mutex<mpsc::UnboundedSender<Vec<u8>>>>,
    thread_id: &str,
    turn_id: &str,
    pid_file: Option<&str>,
    plan_file: Option<&str>,
    witness_file: Option<&str>,
    turn_index: u64,
    replies: &mut mpsc::UnboundedReceiver<serde_json::Value>,
    children: &Arc<tokio::sync::Mutex<Vec<Child>>>,
    steer_notify: Arc<Notify>,
) {
    let mut parts = plan.split_whitespace();
    let name = parts.next().unwrap_or("echo");
    match name {
        "steer" | "hang-steer" => {
            notify(
                writer,
                methods::AGENT_MESSAGE_DELTA,
                &AgentMessageDeltaNotification {
                    delta: "ready".to_owned(),
                    item_id: "item-ready".to_owned(),
                    thread_id: thread_id.to_owned(),
                    turn_id: turn_id.to_owned(),
                },
            )
            .await;
            steer_notify.notified().await;
            notify(
                writer,
                methods::AGENT_MESSAGE_DELTA,
                &AgentMessageDeltaNotification {
                    delta: "steered".to_owned(),
                    item_id: "item-steered".to_owned(),
                    thread_id: thread_id.to_owned(),
                    turn_id: turn_id.to_owned(),
                },
            )
            .await;
            complete(writer, thread_id, turn_id, TurnStatus::Completed).await;
        }
        "malformed-mid-turn" => {
            notify(
                writer,
                methods::AGENT_MESSAGE_DELTA,
                &AgentMessageDeltaNotification {
                    delta: "before-corrupt".to_owned(),
                    item_id: "item-before".to_owned(),
                    thread_id: thread_id.to_owned(),
                    turn_id: turn_id.to_owned(),
                },
            )
            .await;
            let _ = writer.lock().await.send(b"{not-valid-json\n".to_vec());
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
        "cancel-then-echo" => {
            if turn_index == 0 {
                let _ = replies.recv().await;
                complete(writer, thread_id, turn_id, TurnStatus::Interrupted).await;
            } else {
                notify(
                    writer,
                    methods::AGENT_MESSAGE_DELTA,
                    &AgentMessageDeltaNotification {
                        delta: "second-turn".to_owned(),
                        item_id: "item-second".to_owned(),
                        thread_id: thread_id.to_owned(),
                        turn_id: turn_id.to_owned(),
                    },
                )
                .await;
                complete(writer, thread_id, turn_id, TurnStatus::Completed).await;
            }
        }
        "cancel-double" | "cancel-drain-timeout" => {
            if turn_index == 0 {
                notify(
                    writer,
                    methods::AGENT_MESSAGE_DELTA,
                    &AgentMessageDeltaNotification {
                        delta: "active".to_owned(),
                        item_id: "item-active".to_owned(),
                        thread_id: thread_id.to_owned(),
                        turn_id: turn_id.to_owned(),
                    },
                )
                .await;
                let _ = replies.recv().await;
                if name == "cancel-double" {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    complete(writer, thread_id, turn_id, TurnStatus::Interrupted).await;
                } else {
                    std::future::pending::<()>().await;
                }
            } else {
                notify(
                    writer,
                    methods::AGENT_MESSAGE_DELTA,
                    &AgentMessageDeltaNotification {
                        delta: "second-turn".to_owned(),
                        item_id: "item-second".to_owned(),
                        thread_id: thread_id.to_owned(),
                        turn_id: turn_id.to_owned(),
                    },
                )
                .await;
                match tokio::time::timeout(Duration::from_millis(300), replies.recv()).await {
                    Ok(_) => {
                        complete(writer, thread_id, turn_id, TurnStatus::Interrupted).await;
                    }
                    Err(_) => {
                        complete(writer, thread_id, turn_id, TurnStatus::Completed).await;
                    }
                }
            }
        }
        "slow" => {
            let ms = parts
                .next()
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(100);
            tokio::time::sleep(Duration::from_millis(ms)).await;
            notify(
                writer,
                methods::AGENT_MESSAGE_DELTA,
                &AgentMessageDeltaNotification {
                    delta: "slow-turn".to_owned(),
                    item_id: "item-slow".to_owned(),
                    thread_id: thread_id.to_owned(),
                    turn_id: turn_id.to_owned(),
                },
            )
            .await;
            complete(writer, thread_id, turn_id, TurnStatus::Completed).await;
        }
        "rich" => {
            notify(
                writer,
                methods::CMD_OUTPUT_DELTA,
                &CommandExecutionOutputDeltaNotification {
                    delta: "out".to_owned(),
                    item_id: "cmd-1".to_owned(),
                    thread_id: thread_id.to_owned(),
                    turn_id: turn_id.to_owned(),
                },
            )
            .await;
            notify(
                writer,
                methods::FILE_CHANGE_OUTPUT_DELTA,
                &FileChangeOutputDeltaNotification {
                    delta: "+new".to_owned(),
                    item_id: "fc-1".to_owned(),
                    thread_id: thread_id.to_owned(),
                    turn_id: turn_id.to_owned(),
                },
            )
            .await;
            notify(
                writer,
                methods::TURN_DIFF_UPDATED,
                &TurnDiffUpdatedNotification {
                    diff: "--- a\n+++ b\n+line".to_owned(),
                    thread_id: thread_id.to_owned(),
                    turn_id: turn_id.to_owned(),
                },
            )
            .await;
            notify(
                writer,
                methods::TURN_PLAN_UPDATED,
                &TurnPlanUpdatedNotification {
                    explanation: Some("Plan".to_owned()),
                    plan: vec![TurnPlanStep {
                        status: TurnPlanStepStatus::InProgress,
                        step: "step one".to_owned(),
                    }],
                    thread_id: thread_id.to_owned(),
                    turn_id: turn_id.to_owned(),
                },
            )
            .await;
            notify(
                writer,
                methods::THREAD_TOKEN_USAGE_UPDATED,
                &ThreadTokenUsageUpdatedNotification {
                    thread_id: thread_id.to_owned(),
                    turn_id: turn_id.to_owned(),
                    token_usage: ThreadTokenUsage {
                        last: TokenUsageBreakdown {
                            cache_write_input_tokens: Some(10),
                            cached_input_tokens: 40,
                            input_tokens: 100,
                            output_tokens: 20,
                            reasoning_output_tokens: 5,
                            total_tokens: 120,
                        },
                        total: TokenUsageBreakdown {
                            input_tokens: 100,
                            output_tokens: 20,
                            total_tokens: 120,
                            ..Default::default()
                        },
                        model_context_window: Some(200_000),
                    },
                },
            )
            .await;
            complete(writer, thread_id, turn_id, TurnStatus::Completed).await;
        }
        "rate-limit" => {
            notify(
                writer,
                methods::TURN_COMPLETED,
                &TurnCompletedNotification {
                    thread_id: thread_id.to_owned(),
                    turn: Turn {
                        id: turn_id.to_owned(),
                        status: TurnStatus::Failed,
                        items: Vec::new(),
                        error: Some(TurnError {
                            additional_details: None,
                            codex_error_info: Some(CodexErrorInfo::RateLimitExceeded),
                            message: "429 Too Many Requests: rate limit exceeded for API_KEY=sk-live-secret path=/Users/private/.config".to_owned(),
                            misalignment: None,
                        }),
                        client_turn_id: None,
                        completed_at: None,
                        duration_ms: None,
                        items_view: None,
                        root_turn_id: None,
                        started_at: None,
                    },
                },
            )
            .await;
        }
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
                    )
                    .await;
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
                    )
                    .await;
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
            )
            .await;
            complete(writer, thread_id, turn_id, TurnStatus::Completed).await;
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
            )
            .await;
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
            )
            .await;
            complete(writer, thread_id, turn_id, TurnStatus::Completed).await;
        }
        "approval-kinds" => {
            let mut witness = Vec::new();
            let file_change = JsonRpcRequest {
                id: RequestId::String("file-change-1".to_owned()),
                method: methods::FILE_CHANGE_APPROVAL.to_owned(),
                params: Some(
                    serde_json::to_value(FileChangeRequestApprovalParams {
                        grant_root: None,
                        item_id: "file-item".to_owned(),
                        reason: Some("write file".to_owned()),
                        started_at_ms: 0,
                        thread_id: thread_id.to_owned(),
                        turn_id: turn_id.to_owned(),
                    })
                    .expect("file change params"),
                ),
            };
            let response = read(writer, file_change, replies).await.unwrap_or_default();
            let parsed =
                serde_json::from_value::<FileChangeRequestApprovalResponse>(response.clone())
                    .unwrap_or(FileChangeRequestApprovalResponse::decline());
            witness.push(serde_json::json!({
                "kind": "file-change",
                "response": response,
                "decision": parsed.decision,
            }));
            let apply_patch = JsonRpcRequest {
                id: RequestId::String("apply-patch-1".to_owned()),
                method: methods::APPLY_PATCH_APPROVAL.to_owned(),
                params: Some(
                    serde_json::to_value(ApplyPatchApprovalParams {
                        call_id: "patch-call".to_owned(),
                        conversation_id: codex_codes::ThreadId(thread_id.to_owned()),
                        file_changes: Default::default(),
                        grant_root: None,
                        reason: Some("patch files".to_owned()),
                    })
                    .expect("apply patch params"),
                ),
            };
            let response = read(writer, apply_patch, replies).await.unwrap_or_default();
            let parsed = serde_json::from_value::<ApplyPatchApprovalResponse>(response.clone())
                .unwrap_or_else(|_| ApplyPatchApprovalResponse::denied("malformed"));
            witness.push(serde_json::json!({
                "kind": "apply-patch",
                "response": response,
                "decision": parsed.decision,
            }));
            let exec_command = JsonRpcRequest {
                id: RequestId::String("exec-command-1".to_owned()),
                method: methods::EXEC_COMMAND_APPROVAL.to_owned(),
                params: Some(
                    serde_json::to_value(ExecCommandApprovalParams {
                        approval_id: None,
                        call_id: "exec-call".to_owned(),
                        command: vec!["echo".to_owned(), "hi".to_owned()],
                        conversation_id: codex_codes::ThreadId(thread_id.to_owned()),
                        cwd: "/fixture".to_owned(),
                        parsed_cmd: Vec::new(),
                        reason: Some("run echo".to_owned()),
                    })
                    .expect("exec command params"),
                ),
            };
            let response = read(writer, exec_command, replies)
                .await
                .unwrap_or_default();
            let parsed = serde_json::from_value::<ExecCommandApprovalResponse>(response.clone())
                .unwrap_or_else(|_| ExecCommandApprovalResponse::denied("malformed"));
            witness.push(serde_json::json!({
                "kind": "exec-command",
                "response": response,
                "decision": parsed.decision,
            }));
            if let Some(path) = witness_file {
                let body = witness
                    .iter()
                    .map(|entry| entry.to_string())
                    .collect::<Vec<_>>()
                    .join("\n");
                let _ = std::fs::write(format!("{path}.approvals"), body);
            }
            complete(writer, thread_id, turn_id, TurnStatus::Completed).await;
        }
        "user-input" => {
            let request = JsonRpcRequest {
                id: RequestId::String("user-input-1".to_owned()),
                method: methods::TOOL_REQUEST_USER_INPUT.to_owned(),
                params: Some(
                    serde_json::to_value(ToolRequestUserInputParams {
                        auto_resolution_ms: None,
                        is_blocking: true,
                        item_id: "question-item".to_owned(),
                        questions: vec![ToolRequestUserInputQuestion {
                            header: "Question".to_owned(),
                            id: "q1".to_owned(),
                            is_other: None,
                            is_secret: None,
                            options: None,
                            question: "What value?".to_owned(),
                        }],
                        thread_id: thread_id.to_owned(),
                        turn_id: turn_id.to_owned(),
                    })
                    .expect("user input params"),
                ),
            };
            let response = read(writer, request, replies).await.unwrap_or_default();
            let parsed = serde_json::from_value::<ToolRequestUserInputResponse>(response.clone())
                .unwrap_or_default();
            if let Some(path) = witness_file {
                let _ = std::fs::write(
                    format!("{path}.user-input-response"),
                    serde_json::json!({
                        "response": response,
                        "answers": parsed.answers,
                    })
                    .to_string(),
                );
            }
            complete(writer, thread_id, turn_id, TurnStatus::Completed).await;
        }
        "permissions-approval" => {
            let request = JsonRpcRequest {
                id: RequestId::String("permissions-1".to_owned()),
                method: methods::PERMISSIONS_REQUEST_APPROVAL.to_owned(),
                params: Some(serde_json::json!({
                    "cwd": "/fixture",
                    "itemId": "permissions-item",
                    "permissions": {
                        "fileSystem": {
                            "read": ["/fixture/read"],
                            "write": ["/fixture/write"]
                        },
                        "network": {"enabled": true}
                    },
                    "reason": "grant fixture permissions",
                    "startedAtMs": 0,
                    "threadId": thread_id,
                    "turnId": turn_id
                })),
            };
            let response = read(writer, request, replies).await.unwrap_or_default();
            if let Some(path) = witness_file {
                let _ =
                    std::fs::write(format!("{path}.permissions-response"), response.to_string());
            }
            complete(writer, thread_id, turn_id, TurnStatus::Completed).await;
        }
        "user-input-multi" => {
            let request = JsonRpcRequest {
                id: RequestId::String("user-input-multi-1".to_owned()),
                method: methods::TOOL_REQUEST_USER_INPUT.to_owned(),
                params: Some(
                    serde_json::to_value(ToolRequestUserInputParams {
                        auto_resolution_ms: None,
                        is_blocking: true,
                        item_id: "question-multi-item".to_owned(),
                        questions: vec![
                            ToolRequestUserInputQuestion {
                                header: "First".to_owned(),
                                id: "q1".to_owned(),
                                is_other: None,
                                is_secret: None,
                                options: None,
                                question: "First value?".to_owned(),
                            },
                            ToolRequestUserInputQuestion {
                                header: "Second".to_owned(),
                                id: "q2".to_owned(),
                                is_other: None,
                                is_secret: None,
                                options: None,
                                question: "Second value?".to_owned(),
                            },
                        ],
                        thread_id: thread_id.to_owned(),
                        turn_id: turn_id.to_owned(),
                    })
                    .expect("multi user input params"),
                ),
            };
            let response = read(writer, request, replies).await.unwrap_or_default();
            if let Some(path) = witness_file {
                let _ = std::fs::write(
                    format!("{path}.user-input-multi-response"),
                    response.to_string(),
                );
            }
            complete(writer, thread_id, turn_id, TurnStatus::Completed).await;
        }
        "command-stream" => {
            let started_payload = ThreadItemPayload::CommandExecution {
                aggregated_output: None,
                command: "fixture-command".to_owned(),
                command_actions: Vec::new(),
                cwd: serde_json::json!("/fixture"),
                duration_ms: None,
                exit_code: None,
                id: "cmd-stream".to_owned(),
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
                    item: started_payload.into(),
                    thread_id: thread_id.to_owned(),
                    turn_id: turn_id.to_owned(),
                    started_at_ms: 0,
                },
            )
            .await;
            for delta in ["hel", "lo"] {
                notify(
                    writer,
                    methods::CMD_OUTPUT_DELTA,
                    &CommandExecutionOutputDeltaNotification {
                        delta: delta.to_owned(),
                        item_id: "cmd-stream".to_owned(),
                        thread_id: thread_id.to_owned(),
                        turn_id: turn_id.to_owned(),
                    },
                )
                .await;
            }
            let completed_payload = ThreadItemPayload::CommandExecution {
                aggregated_output: Some("hello".to_owned()),
                command: "fixture-command".to_owned(),
                command_actions: Vec::new(),
                cwd: serde_json::json!("/fixture"),
                duration_ms: None,
                exit_code: Some(0),
                id: "cmd-stream".to_owned(),
                plugin_id: None,
                process_id: None,
                script_path: None,
                source: None,
                status: CommandExecutionStatus::Completed,
            };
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
            )
            .await;
            complete(writer, thread_id, turn_id, TurnStatus::Completed).await;
        }
        "hang" | "hang-ignore-cancel" => {
            notify(
                writer,
                methods::AGENT_MESSAGE_DELTA,
                &AgentMessageDeltaNotification {
                    delta: "active".to_owned(),
                    item_id: "item-active".to_owned(),
                    thread_id: thread_id.to_owned(),
                    turn_id: turn_id.to_owned(),
                },
            )
            .await;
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
        "stubborn-child" => {
            let child = Command::new("/bin/sh")
                .arg("-c")
                .arg("trap '' TERM; exec /bin/sleep 30")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("fixture stubborn child");
            if let Some(path) = pid_file {
                let _ = std::fs::write(path, format!("{}\n{}\n", std::process::id(), child.id()));
            }
            children.lock().await.push(child);
            complete(writer, thread_id, turn_id, TurnStatus::Completed).await;
            if let Some(path) = plan_file {
                let _ = std::fs::write(path, "stubborn-child-ready");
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

async fn emit_items(
    writer: &Arc<tokio::sync::Mutex<mpsc::UnboundedSender<Vec<u8>>>>,
    thread_id: &str,
    turn_id: &str,
) {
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
    )
    .await;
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
    )
    .await;
}

async fn respond(
    writer: &Arc<tokio::sync::Mutex<mpsc::UnboundedSender<Vec<u8>>>>,
    id: &RequestId,
    result: &impl serde::Serialize,
) {
    let response = JsonRpcResponse {
        id: id.clone(),
        result: serde_json::to_value(result).expect("serialize response"),
    };
    send_message(writer, &response).await;
}

async fn notify(
    writer: &Arc<tokio::sync::Mutex<mpsc::UnboundedSender<Vec<u8>>>>,
    method: &str,
    params: &impl serde::Serialize,
) {
    let notification = JsonRpcNotification {
        method: method.to_owned(),
        params: Some(serde_json::to_value(params).expect("serialize notification")),
    };
    send_message(writer, &notification).await;
}

async fn send_message(
    writer: &Arc<tokio::sync::Mutex<mpsc::UnboundedSender<Vec<u8>>>>,
    message: &impl serde::Serialize,
) {
    let mut bytes = serde_json::to_vec(message).expect("serialize message");
    bytes.push(b'\n');
    send_bytes(writer, bytes).await;
}

async fn send_bytes(
    writer: &Arc<tokio::sync::Mutex<mpsc::UnboundedSender<Vec<u8>>>>,
    bytes: Vec<u8>,
) {
    writer
        .lock()
        .await
        .send(bytes)
        .expect("fixture output closed");
}

async fn complete(
    writer: &Arc<tokio::sync::Mutex<mpsc::UnboundedSender<Vec<u8>>>>,
    thread_id: &str,
    turn_id: &str,
    status: TurnStatus,
) {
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
    )
    .await;
}

async fn error_response(
    writer: &Arc<tokio::sync::Mutex<mpsc::UnboundedSender<Vec<u8>>>>,
    id: &RequestId,
    code: i64,
    message: &str,
) {
    send_message(
        writer,
        &codex_codes::JsonRpcError {
            id: id.clone(),
            error: codex_codes::JsonRpcErrorData {
                code,
                message: message.to_owned(),
                data: None,
            },
        },
    )
    .await;
}
