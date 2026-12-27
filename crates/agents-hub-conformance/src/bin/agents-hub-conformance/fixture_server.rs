use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

type Writer = Arc<Mutex<BufWriter<std::io::Stdout>>>;

struct FixtureArgs {
    protocol: String,
    plan: String,
    frames: usize,
    prompt_count_file: Option<PathBuf>,
}

fn parse_args(args: &[String]) -> FixtureArgs {
    let mut parsed = FixtureArgs {
        protocol: args.first().cloned().unwrap_or_else(|| "acp".to_owned()),
        plan: "basic".to_owned(),
        frames: 4,
        prompt_count_file: None,
    };
    let mut index = 1usize;
    while index < args.len() {
        let flag = args[index].as_str();
        let value = args.get(index + 1).cloned().unwrap_or_default();
        match flag {
            "--plan" => parsed.plan = value,
            "--frames" => parsed.frames = value.parse().unwrap_or(4),
            "--prompt-count-file" => parsed.prompt_count_file = Some(PathBuf::from(value)),
            _ => {}
        }
        index += 2;
    }
    parsed
}

fn send(writer: &Writer, value: &Value) {
    if let Ok(mut output) = writer.lock()
        && serde_json::to_writer(&mut *output, value).is_ok()
    {
        let _ = output.write_all(b"\n");
        let _ = output.flush();
    }
}

fn increment_prompt(path: Option<&Path>) {
    let Some(path) = path else {
        return;
    };
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(b"1\n");
    }
}

pub fn run(args: &[String]) {
    let parsed = parse_args(args);
    let writer = Arc::new(Mutex::new(BufWriter::new(std::io::stdout())));
    match parsed.protocol.as_str() {
        "acp" => run_acp(&parsed, writer),
        "codex" => run_codex(&parsed, writer),
        "claude" => run_claude(),
        "dsh" => run_dsh_runtime(args),
        "omp-rpc" => run_omp_runtime(args),
        "pi-rpc" => run_pi_rpc(),
        "omp-structured-shot" => run_omp_structured_shot(args),
        other => {
            eprintln!("unknown fixture protocol: {other}");
            std::process::exit(2);
        }
    }
}

fn send_acp_result(writer: &Writer, id: Value, result: Value) {
    send(
        writer,
        &json!({"jsonrpc": "2.0", "id": id, "result": result}),
    );
}

fn send_acp_update(writer: &Writer, update: Value) {
    send(
        writer,
        &json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {"sessionId": "fixture-session", "update": update}
        }),
    );
}

fn acp_text(writer: &Writer, kind: &str, text: String) {
    send_acp_update(
        writer,
        json!({
            "sessionUpdate": kind,
            "content": {"type": "text", "text": text}
        }),
    );
}

fn jsonrpc_key(id: &Value) -> String {
    match id {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn send_jsonrpc_error(writer: &Writer, id: Value, code: i64, message: &str) {
    send(
        writer,
        &json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": code, "message": message}
        }),
    );
}

fn acp_config_options(current_model: &str) -> Value {
    json!([{
        "id": "model-sel",
        "name": "Model",
        "category": "model",
        "type": "select",
        "currentValue": current_model,
        "options": [
            {"value": "fixture-model-a", "name": "Model A"},
            {"value": "fixture-model-b", "name": "Model B"}
        ]
    }])
}

fn acp_rich_prompt(writer: &Writer, id: Value) {
    let update = |writer: &Writer, value: Value| {
        send(
            writer,
            &json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {"sessionId": "fixture-session", "update": value}
            }),
        );
    };
    update(
        writer,
        json!({
            "sessionUpdate": "plan",
            "entries": [
                {"content": "inspect", "priority": "high", "status": "pending"},
                {"content": "fix", "priority": "medium", "status": "in_progress"}
            ]
        }),
    );
    update(
        writer,
        json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-1",
            "status": "in_progress"
        }),
    );
    update(
        writer,
        json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-1",
            "status": "completed",
            "content": [
                {
                    "type": "diff",
                    "path": "/tmp/fixture.rs",
                    "oldText": "old line",
                    "newText": "new line"
                },
                {"type": "content", "content": {"type": "text", "text": "done"}}
            ],
            "rawOutput": {"exitCode": 0}
        }),
    );
    update(
        writer,
        json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-2",
            "status": "failed",
            "content": [{"type": "terminal", "terminalId": "term-1"}]
        }),
    );
    update(
        writer,
        json!({
            "sessionUpdate": "usage_update",
            "used": 1200,
            "size": 8192,
            "cost": {"amount": 0.25, "currency": "USD"}
        }),
    );
    send_acp_result(writer, id, json!({"stopReason": "end_turn"}));
}

fn acp_permission_prompt(
    writer: Writer,
    id: Value,
    pending: Arc<Mutex<std::collections::HashMap<String, std::sync::mpsc::Sender<Value>>>>,
) {
    let (sender, receiver) = std::sync::mpsc::channel();
    if let Ok(mut map) = pending.lock() {
        map.insert("perm-1".to_owned(), sender);
    }
    send(
        &writer,
        &json!({
            "jsonrpc": "2.0",
            "id": "perm-1",
            "method": "session/request_permission",
            "params": {
                "sessionId": "fixture-session",
                "toolCall": {
                    "toolCallId": "fixture-call-1",
                    "title": "Run the fixture tool",
                    "name": "fixture.tool"
                },
                "options": [
                    {"optionId": "deny-once", "name": "Deny", "kind": "reject_once"},
                    {"optionId": "allow-once", "name": "Allow once", "kind": "allow_once"}
                ]
            }
        }),
    );
    let response = receiver
        .recv_timeout(Duration::from_secs(5))
        .unwrap_or(Value::Null);
    let allowed = response.pointer("/result/outcome").is_some_and(|outcome| {
        outcome.get("outcome").and_then(Value::as_str) == Some("selected")
            && outcome.get("optionId").and_then(Value::as_str) == Some("allow-once")
    });
    acp_text(
        &writer,
        "agent_message_chunk",
        if allowed {
            "permission-allowed".to_owned()
        } else {
            "permission-denied".to_owned()
        },
    );
    send_acp_result(
        &writer,
        id,
        json!({"stopReason": if allowed { "end_turn" } else { "cancelled" }}),
    );
}

fn run_acp(parsed: &FixtureArgs, writer: Writer) {
    let cancelled = Arc::new(AtomicBool::new(false));
    let pending: Arc<Mutex<std::collections::HashMap<String, std::sync::mpsc::Sender<Value>>>> =
        Arc::new(Mutex::new(std::collections::HashMap::new()));
    let model_state = Arc::new(Mutex::new("fixture-model-a".to_owned()));
    let cwd = std::env::current_dir().ok();
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let id = message.get("id").cloned();
        let method = message.get("method").and_then(Value::as_str);
        if method.is_none() {
            if let Some(id) = &id
                && let Some(sender) = pending
                    .lock()
                    .ok()
                    .and_then(|mut map| map.remove(&jsonrpc_key(id)))
            {
                let _ = sender.send(message);
            }
            continue;
        }
        match method {
            Some("initialize") => {
                if let Some(id) = id {
                    let image = parsed.plan == "multimodal";
                    let load_session = parsed.plan == "resume";
                    send_acp_result(
                        &writer,
                        id,
                        json!({
                            "protocolVersion": 1,
                            "agentCapabilities": {
                                "loadSession": load_session,
                                "promptCapabilities": {"image": image, "audio": false, "embeddedContext": false},
                                "mcpCapabilities": {"http": false, "sse": false},
                                "sessionCapabilities": {},
                                "auth": {}
                            },
                            "authMethods": []
                        }),
                    );
                }
            }
            Some("session/new") => {
                if let Some(id) = id {
                    let mut result = json!({"sessionId": "fixture-session"});
                    if parsed.plan == "model-config" {
                        let current = model_state
                            .lock()
                            .map(|state| state.clone())
                            .unwrap_or_else(|_| "fixture-model-a".to_owned());
                        result["configOptions"] = acp_config_options(&current);
                    }
                    send_acp_result(&writer, id, result);
                }
            }
            Some("session/load") => {
                if let Some(dir) = &cwd {
                    let body = json!({"params": message.get("params")});
                    let _ = fs::write(
                        dir.join("fixture-load.json"),
                        serde_json::to_string(&body).unwrap_or_default(),
                    );
                }
                if let Some(id) = id {
                    let mut result = json!({});
                    if parsed.plan == "model-config" {
                        let current = model_state
                            .lock()
                            .map(|state| state.clone())
                            .unwrap_or_else(|_| "fixture-model-a".to_owned());
                        result["configOptions"] = acp_config_options(&current);
                    }
                    send_acp_result(&writer, id, result);
                }
            }
            Some("session/set_config_option") => {
                if let Some(id) = id {
                    let params = message.get("params");
                    let config_id = params
                        .and_then(|params| params.get("configId"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let value = params
                        .and_then(|params| params.get("value"))
                        .and_then(|value| {
                            value
                                .as_str()
                                .or_else(|| value.get("value").and_then(Value::as_str))
                        })
                        .unwrap_or("");
                    if config_id == "model-sel"
                        && !value.is_empty()
                        && let Ok(mut state) = model_state.lock()
                    {
                        *state = value.to_owned();
                    }
                    let current = model_state
                        .lock()
                        .map(|state| state.clone())
                        .unwrap_or_else(|_| "fixture-model-a".to_owned());
                    send_acp_result(
                        &writer,
                        id,
                        json!({"configOptions": acp_config_options(&current)}),
                    );
                }
            }
            Some("session/prompt") => {
                if let Some(id) = id {
                    increment_prompt(parsed.prompt_count_file.as_deref());
                    cancelled.store(false, Ordering::SeqCst);
                    let plan = parsed.plan.clone();
                    let frames = parsed.frames;
                    match plan.as_str() {
                        "stream" | "cancel" | "hang" | "timeout" => {
                            let writer = writer.clone();
                            let cancelled = cancelled.clone();
                            std::thread::spawn(move || {
                                acp_prompt(plan, frames, id, writer, cancelled);
                            });
                        }
                        "permission" => {
                            let writer = writer.clone();
                            let pending = Arc::clone(&pending);
                            std::thread::spawn(move || {
                                acp_permission_prompt(writer, id, pending);
                            });
                        }
                        "rich" => {
                            acp_rich_prompt(&writer, id);
                        }
                        "prompt-error" => {
                            send_jsonrpc_error(
                                &writer,
                                id,
                                -32603,
                                "429 Too Many Requests: rate limit exceeded for API_KEY=fixture-key path=/fixture/private/config",
                            );
                        }
                        "multimodal" => {
                            if let Some(dir) = &cwd {
                                let body = json!({"params": message.get("params")});
                                let _ = fs::write(
                                    dir.join("fixture-last-prompt.json"),
                                    serde_json::to_string(&body).unwrap_or_default(),
                                );
                            }
                            send_acp_result(&writer, id, json!({"stopReason": "end_turn"}));
                        }
                        _ => {
                            send_acp_result(&writer, id, json!({"stopReason": "end_turn"}));
                        }
                    }
                }
            }
            Some("session/cancel") => {
                cancelled.store(true, Ordering::SeqCst);
            }
            Some(_) => {
                if let Some(id) = id {
                    send_acp_result(&writer, id, json!({}));
                }
            }
            None => {}
        }
    }
}

fn acp_prompt(plan: String, frames: usize, id: Value, writer: Writer, cancelled: Arc<AtomicBool>) {
    match plan.as_str() {
        "stream" => {
            for index in 0..frames {
                match index % 4 {
                    0 => acp_text(&writer, "agent_message_chunk", format!("text-{index}")),
                    1 => acp_text(&writer, "agent_thought_chunk", format!("thought-{index}")),
                    2 => send_acp_update(
                        &writer,
                        json!({
                            "sessionUpdate": "tool_call",
                            "toolCallId": format!("call-{index}"),
                            "title": "fixture.tool",
                            "name": "fixture.tool",
                            "rawInput": {"key": "value"}
                        }),
                    ),
                    _ => send_acp_update(
                        &writer,
                        json!({
                            "sessionUpdate": "plan",
                            "entries": [{
                                "content": "running",
                                "priority": "medium",
                                "status": "in_progress"
                            }]
                        }),
                    ),
                }
            }
            send_acp_result(&writer, id, json!({"stopReason": "end_turn"}));
        }
        "cancel" => {
            acp_text(&writer, "agent_message_chunk", "cancel-ready".to_owned());
            while !cancelled.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
            send_acp_result(&writer, id, json!({"stopReason": "cancelled"}));
        }
        "hang" => {
            acp_text(&writer, "agent_message_chunk", "hang-start".to_owned());
            while !cancelled.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        "timeout" => {
            acp_text(&writer, "agent_message_chunk", "hang-start".to_owned());
            while !cancelled.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
            send_acp_result(&writer, id, json!({"stopReason": "cancelled"}));
        }
        _ => {
            send_acp_result(&writer, id, json!({"stopReason": "end_turn"}));
        }
    }
}

fn codex_response(id: Value, result: Value) -> Value {
    json!({"id": id, "result": result})
}

fn codex_notification(method: &str, params: Value) -> Value {
    json!({"method": method, "params": params})
}

fn codex_provider_list(default_provider: &str, providers: &[&str]) -> Value {
    json!({
        "data": providers
            .iter()
            .map(|id| {
                json!({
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

fn codex_record_request(cwd: &Path, method: &str, params: Option<&Value>) {
    use std::io::Write as _;
    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(cwd.join("fixture-requests.jsonl"))
    {
        let entry = json!({"method": method, "params": params.cloned().unwrap_or(Value::Null)});
        let _ = writeln!(file, "{entry}");
        let _ = file.flush();
    }
}

fn codex_complete(writer: &Writer, thread_id: &str, turn_id: &str, status: &str) {
    send(
        writer,
        &codex_notification(
            "turn/completed",
            json!({
                "threadId": thread_id,
                "turn": {"id": turn_id, "items": [], "status": status}
            }),
        ),
    );
}

fn codex_request(writer: &Writer, id: &str, method: &str, params: Value) {
    send(
        writer,
        &json!({"id": id, "method": method, "params": params}),
    );
}

fn codex_permission_turn(
    writer: Writer,
    thread_id: String,
    turn_id: String,
    pending: Arc<Mutex<std::collections::HashMap<String, std::sync::mpsc::Sender<Value>>>>,
) {
    let (sender, receiver) = std::sync::mpsc::channel();
    if let Ok(mut map) = pending.lock() {
        map.insert("approval-1".to_owned(), sender);
    }
    send(
        &writer,
        &codex_notification(
            "item/started",
            json!({
                "item": command_item("cmd-perm".to_owned(), "inProgress", None, None),
                "startedAtMs": 0,
                "threadId": thread_id,
                "turnId": turn_id
            }),
        ),
    );
    codex_request(
        &writer,
        "approval-1",
        "item/commandExecution/requestApproval",
        json!({
            "command": "fixture-command",
            "cwd": "/fixture",
            "itemId": "cmd-perm",
            "startedAtMs": 0,
            "threadId": thread_id,
            "turnId": turn_id
        }),
    );
    let response = receiver
        .recv_timeout(Duration::from_secs(5))
        .unwrap_or(Value::Null);
    let decision = response
        .pointer("/result/decision")
        .and_then(Value::as_str)
        .unwrap_or("decline");
    let accepted = decision == "accept";
    send(
        &writer,
        &codex_notification(
            "item/completed",
            json!({
                "completedAtMs": 1,
                "item": command_item(
                    "cmd-perm".to_owned(),
                    if accepted { "completed" } else { "declined" },
                    Some(if accepted { "approved" } else { "declined" }),
                    Some(if accepted { 0 } else { 1 })
                ),
                "threadId": thread_id,
                "turnId": turn_id
            }),
        ),
    );
    codex_complete(&writer, &thread_id, &turn_id, "completed");
}

fn codex_rich_turn(writer: Writer, thread_id: String, turn_id: String) {
    send(
        &writer,
        &codex_notification(
            "item/started",
            json!({
                "item": command_item("cmd-1".to_owned(), "inProgress", None, None),
                "startedAtMs": 0,
                "threadId": thread_id,
                "turnId": turn_id
            }),
        ),
    );
    send(
        &writer,
        &codex_notification(
            "item/completed",
            json!({
                "completedAtMs": 1,
                "item": command_item("cmd-1".to_owned(), "completed", Some("done"), Some(0)),
                "threadId": thread_id,
                "turnId": turn_id
            }),
        ),
    );
    send(
        &writer,
        &codex_notification(
            "item/completed",
            json!({
                "completedAtMs": 1,
                "item": command_item("cmd-2".to_owned(), "failed", Some("boom"), Some(2)),
                "threadId": thread_id,
                "turnId": turn_id
            }),
        ),
    );
    send(
        &writer,
        &codex_notification(
            "thread/tokenUsage/updated",
            json!({
                "threadId": thread_id,
                "turnId": turn_id,
                "tokenUsage": {
                    "last": {
                        "cacheWriteInputTokens": 10,
                        "cachedInputTokens": 40,
                        "inputTokens": 100,
                        "outputTokens": 20,
                        "reasoningOutputTokens": 5,
                        "totalTokens": 120
                    },
                    "total": {"inputTokens": 100, "outputTokens": 20, "totalTokens": 120},
                    "modelContextWindow": 200000
                }
            }),
        ),
    );
    codex_complete(&writer, &thread_id, &turn_id, "completed");
}

fn codex_steer_turn(writer: Writer, thread_id: String, turn_id: String, steered: Arc<AtomicBool>) {
    send(
        &writer,
        &codex_notification(
            "item/agentMessage/delta",
            json!({
                "delta": "ready",
                "itemId": "item-ready",
                "threadId": thread_id,
                "turnId": turn_id
            }),
        ),
    );
    let started = std::time::Instant::now();
    while !steered.load(Ordering::SeqCst) {
        if started.elapsed() >= Duration::from_secs(10) {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    send(
        &writer,
        &codex_notification(
            "item/agentMessage/delta",
            json!({
                "delta": "steered",
                "itemId": "item-steered",
                "threadId": thread_id,
                "turnId": turn_id
            }),
        ),
    );
    codex_complete(&writer, &thread_id, &turn_id, "completed");
}

fn codex_rate_limit_turn(writer: Writer, thread_id: String, turn_id: String) {
    send(
        &writer,
        &codex_notification(
            "turn/completed",
            json!({
                "threadId": thread_id,
                "turn": {
                    "id": turn_id,
                    "items": [],
                    "status": "failed",
                    "error": {
                        "codexErrorInfo": "rateLimitExceeded",
                        "message": "429 Too Many Requests: rate limit exceeded for API_KEY=fixture-key path=/fixture/private/config"
                    }
                }
            }),
        ),
    );
}

fn run_codex(parsed: &FixtureArgs, writer: Writer) {
    let interrupted = Arc::new(AtomicBool::new(false));
    let steered = Arc::new(AtomicBool::new(false));
    let pending: Arc<Mutex<std::collections::HashMap<String, std::sync::mpsc::Sender<Value>>>> =
        Arc::new(Mutex::new(std::collections::HashMap::new()));
    let cwd = std::env::current_dir().expect("fixture cwd");
    let mut thread_id = String::new();
    let mut turn_index = 0u64;
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let id = message.get("id").cloned();
        let method = message.get("method").and_then(Value::as_str);
        if let Some(method) = method {
            codex_record_request(&cwd, method, message.get("params"));
        } else {
            if let Some(id) = &id
                && let Some(sender) = pending
                    .lock()
                    .ok()
                    .and_then(|mut map| map.remove(&jsonrpc_key(id)))
            {
                let _ = sender.send(message);
            }
            continue;
        }
        match method {
            Some("modelProvider/list") => {
                if let Some(id) = id {
                    if parsed.plan == "provider-list-error" {
                        send(
                            &writer,
                            &json!({"id": id, "error": {"code": -32603, "message": "fixture provider/list failure"}}),
                        );
                    } else if matches!(
                        parsed.plan.as_str(),
                        "models-legacy-custom" | "models-legacy-default" | "config-read-error"
                    ) {
                        send(
                            &writer,
                            &json!({"id": id, "error": {"code": -32601, "message": "method not supported"}}),
                        );
                    } else if parsed.plan == "models-multi-provider" {
                        send(
                            &writer,
                            &codex_response(
                                id,
                                codex_provider_list("custom-gw", &["openai", "custom-gw"]),
                            ),
                        );
                    } else {
                        send(
                            &writer,
                            &codex_response(id, codex_provider_list("openai", &["openai"])),
                        );
                    }
                }
            }
            Some("config/read") => {
                if let Some(id) = id {
                    if parsed.plan == "config-read-error" {
                        send(
                            &writer,
                            &json!({"id": id, "error": {"code": -32603, "message": "fixture config/read failure"}}),
                        );
                    } else {
                        let provider =
                            (parsed.plan == "models-legacy-custom").then(|| "custom-gw".to_owned());
                        send(
                            &writer,
                            &codex_response(id, json!({"config": {"model_provider": provider}})),
                        );
                    }
                }
            }
            Some("model/list") => {
                if let Some(id) = id {
                    let provider = message
                        .get("params")
                        .and_then(|params| params.get("modelProvider"))
                        .and_then(Value::as_str);
                    if parsed.plan == "models-secondary-error" && provider == Some("bad-provider") {
                        send(
                            &writer,
                            &json!({"id": id, "error": {"code": -32600, "message": "fixture secondary provider failure"}}),
                        );
                    } else if parsed.plan == "catalog" {
                        send(
                            &writer,
                            &codex_response(
                                id,
                                json!({"data": [{
                                    "id": "fixture-model",
                                    "model": "fixture-model",
                                    "displayName": "Fixture Model",
                                    "description": "fixture",
                                    "defaultReasoningEffort": "medium",
                                    "hidden": false,
                                    "isDefault": true
                                }]}),
                            ),
                        );
                    } else if parsed.plan == "models-multi-provider" && provider == Some("openai") {
                        send(
                            &writer,
                            &codex_response(
                                id,
                                json!({"data": [{
                                    "id": "openai-model",
                                    "model": "openai-model",
                                    "displayName": "openai-model",
                                    "description": "fixture",
                                    "defaultReasoningEffort": "medium",
                                    "hidden": false
                                }]}),
                            ),
                        );
                    } else {
                        send(&writer, &codex_response(id, json!({"data": []})));
                    }
                }
            }
            Some("initialize") => {
                if let Some(id) = id {
                    send(
                        &writer,
                        &codex_response(
                            id,
                            json!({
                                "codexHome": "/fixture",
                                "platformFamily": "unix",
                                "platformOs": "macos",
                                "userAgent": "codex-fixture"
                            }),
                        ),
                    );
                    send(&writer, &codex_notification("initialized", json!({})));
                }
            }
            Some("thread/start") => {
                let cwd = message
                    .get("params")
                    .and_then(|params| params.get("cwd"))
                    .and_then(Value::as_str)
                    .unwrap_or("/tmp")
                    .to_owned();
                let quoted_cwd =
                    serde_json::to_string(&cwd).unwrap_or_else(|_| "\"/tmp\"".to_owned());
                let model = message
                    .get("params")
                    .and_then(|params| params.get("model"))
                    .and_then(Value::as_str)
                    .unwrap_or("fixture-model")
                    .to_owned();
                let model_provider = message
                    .get("params")
                    .and_then(|params| params.get("modelProvider"))
                    .and_then(Value::as_str)
                    .unwrap_or("openai")
                    .to_owned();
                thread_id = "thread-fixture".to_owned();
                if let Some(id) = id {
                    send(
                        &writer,
                        &codex_response(
                            id,
                            json!({
                                "approvalPolicy": "on-request",
                                "approvalsReviewer": null,
                                "cwd": quoted_cwd,
                                "disabledPluginIds": [],
                                "model": model,
                                "modelProvider": model_provider,
                                "sandbox": {"type": "read-only"},
                                "thread": {
                                    "cliVersion": "fixture",
                                    "createdAt": 0,
                                    "cwd": cwd,
                                    "ephemeral": false,
                                    "id": thread_id,
                                    "model": model,
                                    "modelProvider": model_provider,
                                    "preview": "",
                                    "sessionId": "",
                                    "source": null,
                                    "status": null,
                                    "turns": [],
                                    "updatedAt": 0
                                }
                            }),
                        ),
                    );
                }
            }
            Some("thread/resume") => {
                let token = message
                    .pointer("/params/threadId")
                    .and_then(Value::as_str)
                    .unwrap_or("thread-fixture")
                    .to_owned();
                let cwd_value = message
                    .pointer("/params/cwd")
                    .and_then(Value::as_str)
                    .unwrap_or("/fixture")
                    .to_owned();
                let quoted_cwd =
                    serde_json::to_string(&cwd_value).unwrap_or_else(|_| "\"/fixture\"".to_owned());
                let model = message
                    .pointer("/params/model")
                    .and_then(Value::as_str)
                    .unwrap_or("fixture-model")
                    .to_owned();
                let model_provider = message
                    .pointer("/params/modelProvider")
                    .and_then(Value::as_str)
                    .unwrap_or("openai")
                    .to_owned();
                thread_id = token.clone();
                if let Some(id) = id {
                    send(
                        &writer,
                        &codex_response(
                            id,
                            json!({
                                "approvalPolicy": "on-request",
                                "approvalsReviewer": null,
                                "collaborationMode": null,
                                "cwd": quoted_cwd,
                                "disabledPluginIds": [],
                                "instructionSources": null,
                                "itemsBackwardsCursor": null,
                                "itemsRevision": null,
                                "model": model,
                                "modelProvider": model_provider,
                                "reasoningEffort": null,
                                "sandbox": {"type": "read-only"},
                                "serviceTier": null,
                                "thread": {
                                    "cliVersion": "fixture",
                                    "createdAt": 0,
                                    "cwd": cwd_value,
                                    "ephemeral": false,
                                    "id": token,
                                    "model": model,
                                    "modelProvider": model_provider,
                                    "preview": "",
                                    "sessionId": "",
                                    "source": null,
                                    "status": null,
                                    "turns": [],
                                    "updatedAt": 0
                                },
                                "turnsBackwardsCursor": null
                            }),
                        ),
                    );
                }
            }
            Some("turn/start") => {
                if let Some(id) = id {
                    increment_prompt(parsed.prompt_count_file.as_deref());
                    interrupted.store(false, Ordering::SeqCst);
                    steered.store(false, Ordering::SeqCst);
                    let turn_id = format!("turn-fixture-{turn_index}");
                    turn_index += 1;
                    send(
                        &writer,
                        &codex_response(
                            id,
                            json!({
                                "turn": {
                                    "id": turn_id,
                                    "items": [],
                                    "status": "inProgress"
                                }
                            }),
                        ),
                    );
                    send(
                        &writer,
                        &codex_notification(
                            "turn/started",
                            json!({
                                "threadId": thread_id,
                                "turn": {"id": turn_id, "items": [], "status": "inProgress"}
                            }),
                        ),
                    );
                    let plan = parsed.plan.clone();
                    let frames = parsed.frames;
                    let writer = writer.clone();
                    let interrupted = interrupted.clone();
                    let plan_thread_id = thread_id.clone();
                    let pending_for_turn = Arc::clone(&pending);
                    let steered_for_turn = Arc::clone(&steered);
                    std::thread::spawn(move || match plan.as_str() {
                        "permission" => {
                            codex_permission_turn(
                                writer,
                                plan_thread_id,
                                turn_id,
                                pending_for_turn,
                            );
                        }
                        "rich" => codex_rich_turn(writer, plan_thread_id, turn_id),
                        "steer" => {
                            codex_steer_turn(writer, plan_thread_id, turn_id, steered_for_turn);
                        }
                        "rate-limit" | "prompt-error" => {
                            codex_rate_limit_turn(writer, plan_thread_id, turn_id);
                        }
                        _ => {
                            codex_turn(
                                plan,
                                frames,
                                &plan_thread_id,
                                &turn_id,
                                writer,
                                interrupted,
                            );
                        }
                    });
                }
            }
            Some("turn/steer") => {
                let expected_turn = message
                    .pointer("/params/expectedTurnId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                if let Some(id) = id {
                    send(
                        &writer,
                        &codex_response(id, json!({"turnId": expected_turn})),
                    );
                }
                steered.store(true, Ordering::SeqCst);
            }
            Some("turn/interrupt") => {
                if let Some(id) = id {
                    send(&writer, &codex_response(id, json!({})));
                }
                interrupted.store(true, Ordering::SeqCst);
            }
            Some(_) => {
                if let Some(id) = id {
                    send(
                        &writer,
                        &json!({"id": id, "error": {"code": -32601, "message": "method not supported"}}),
                    );
                }
            }
            None => {}
        }
    }
}

fn command_item(id: String, status: &str, output: Option<&str>, exit_code: Option<i64>) -> Value {
    let mut item = json!({
        "command": "fixture-command",
        "commandActions": [],
        "cwd": "/fixture",
        "id": id,
        "status": status,
        "type": "commandExecution"
    });
    if let Some(output) = output {
        item["aggregatedOutput"] = Value::String(output.to_owned());
    }
    if let Some(exit_code) = exit_code {
        item["exitCode"] = json!(exit_code);
    }
    item
}

fn codex_text(writer: &Writer, thread_id: &str, turn_id: &str, index: usize, text: String) {
    send(
        writer,
        &codex_notification(
            "item/agentMessage/delta",
            json!({
                "delta": text,
                "itemId": format!("item-{index}"),
                "threadId": thread_id,
                "turnId": turn_id
            }),
        ),
    );
}

fn codex_turn(
    plan: String,
    frames: usize,
    thread_id: &str,
    turn_id: &str,
    writer: Writer,
    interrupted: Arc<AtomicBool>,
) {
    match plan.as_str() {
        "stream" => {
            for index in 0..frames {
                match index % 4 {
                    0 => codex_text(&writer, thread_id, turn_id, index, format!("text-{index}")),
                    1 => send(
                        &writer,
                        &codex_notification(
                            "item/reasoning/summaryTextDelta",
                            json!({
                                "delta": format!("thought-{index}"),
                                "itemId": format!("item-{index}"),
                                "summaryIndex": 0,
                                "threadId": thread_id,
                                "turnId": turn_id
                            }),
                        ),
                    ),
                    2 => send(
                        &writer,
                        &codex_notification(
                            "item/started",
                            json!({
                                "item": command_item(format!("call-{index}"), "inProgress", None, None),
                                "startedAtMs": 0,
                                "threadId": thread_id,
                                "turnId": turn_id
                            }),
                        ),
                    ),
                    _ => send(
                        &writer,
                        &codex_notification(
                            "item/completed",
                            json!({
                                "completedAtMs": 1,
                                "item": command_item(
                                    format!("call-{}", index.saturating_sub(1)),
                                    "completed",
                                    Some("done"),
                                    Some(0)
                                ),
                                "threadId": thread_id,
                                "turnId": turn_id
                            }),
                        ),
                    ),
                }
            }
            send(
                &writer,
                &codex_notification(
                    "turn/completed",
                    json!({
                        "threadId": thread_id,
                        "turn": {"id": turn_id, "items": [], "status": "completed"}
                    }),
                ),
            );
        }
        "cancel" => {
            codex_text(&writer, thread_id, turn_id, 0, "cancel-ready".to_owned());
            while !interrupted.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
            send(
                &writer,
                &codex_notification(
                    "turn/completed",
                    json!({
                        "threadId": thread_id,
                        "turn": {"id": turn_id, "items": [], "status": "interrupted"}
                    }),
                ),
            );
        }
        "hang" => {
            codex_text(&writer, thread_id, turn_id, 0, "hang-start".to_owned());
            while !interrupted.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        "timeout" => {
            codex_text(&writer, thread_id, turn_id, 0, "hang-start".to_owned());
            while !interrupted.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
            send(
                &writer,
                &codex_notification(
                    "turn/completed",
                    json!({
                        "threadId": thread_id,
                        "turn": {"id": turn_id, "items": [], "status": "interrupted"}
                    }),
                ),
            );
        }
        _ => {
            send(
                &writer,
                &codex_notification(
                    "turn/completed",
                    json!({
                        "threadId": thread_id,
                        "turn": {"id": turn_id, "items": [], "status": "completed"}
                    }),
                ),
            );
        }
    }
}

fn fixture_hang() -> ! {
    loop {
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn monotonic_ns() -> i128 {
    #[repr(C)]
    struct Timespec {
        tv_sec: i64,
        tv_nsec: i64,
    }
    #[cfg(target_os = "macos")]
    const CLOCK_MONOTONIC: i32 = 6;
    #[cfg(target_os = "linux")]
    const CLOCK_MONOTONIC: i32 = 1;
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        return std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos() as i128)
            .unwrap_or(0);
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        unsafe extern "C" {
            fn clock_gettime(clock_id: i32, tp: *mut Timespec) -> i32;
        }
        let mut timespec = Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        let status = unsafe { clock_gettime(CLOCK_MONOTONIC, &mut timespec) };
        if status == 0 {
            i128::from(timespec.tv_sec) * 1_000_000_000 + i128::from(timespec.tv_nsec)
        } else {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos() as i128)
                .unwrap_or(0)
        }
    }
}

fn write_json_line(out: &mut impl Write, value: &Value) {
    let _ = out.write_all(value.to_string().as_bytes());
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

fn jsonrpc_respond(out: &mut impl Write, id: &Value, result: Value) {
    write_json_line(out, &json!({"jsonrpc": "2.0", "id": id, "result": result}));
}

fn jsonrpc_notify(out: &mut impl Write, method: &str, params: Value) {
    write_json_line(
        out,
        &json!({"jsonrpc": "2.0", "method": method, "params": params}),
    );
}

fn dsh_receipt(attempt_id: &str, launch_ns: i128, extra_ns: i128) -> Value {
    let landed = (monotonic_ns() - launch_ns)
        .max(0)
        .saturating_add(extra_ns)
        .to_string();
    json!({
        "attemptId": attempt_id,
        "serverName": "factory",
        "protocolVersion": "2025-11-25",
        "tools": ["escalate_to_human"],
        "landedNs": landed
    })
}

fn publish_dsh_receipt(path: &Path, value: &Value) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let temporary = path.with_extension("tmp");
    let _ = fs::write(&temporary, value.to_string());
    let _ = fs::rename(&temporary, path);
}

fn dsh_event(out: &mut impl Write, session_id: &str, event: Value) {
    jsonrpc_notify(
        out,
        "session.event",
        json!({"sessionId": session_id, "event": event}),
    );
}

fn dsh_inbox_receipt(out: &mut impl Write, session_id: &str) {
    dsh_event(
        out,
        session_id,
        json!({"type": "agent/inbox/spliced", "data": {"inserted": [{"id": "msg-1"}]}}),
    );
}

fn dsh_stream_content(frames: usize) -> Vec<Value> {
    (0..frames)
        .map(|index| match index % 4 {
            0 => json!({"type": "text", "text": format!("text-{index}")}),
            1 => json!({"type": "reasoning", "text": format!("thought-{index}")}),
            2 => json!({
                "type": "tool-call",
                "id": format!("call-{index}"),
                "name": "commandExecution",
                "arguments": json!({"command": "fixture-command"}).to_string()
            }),
            _ => json!({
                "type": "tool-result",
                "toolCallId": format!("call-{}", index.saturating_sub(1)),
                "content": [{"type": "text", "text": "done"}]
            }),
        })
        .collect()
}

fn run_dsh_probe_loop() {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        if let Ok(request) = serde_json::from_str::<Value>(&line)
            && request.get("method").and_then(Value::as_str) == Some("initialize")
        {
            let id = request.get("id").cloned().unwrap_or(Value::Null);
            jsonrpc_respond(
                &mut out,
                &id,
                json!({"serverInfo": {"name": "deepseek-harness-sdk-runtime", "version": "fixture"}}),
            );
        }
    }
}

fn run_dsh_runtime(args: &[String]) {
    if args.iter().any(|arg| arg == "--dump-config") {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(
            b"plugins:\n  - id: agent-default-model\n    name: '@deepseek-ai/dsh-agent-default-model'\n    config:\n      provider: deepseek-official\n      model: deepseek-flash\n",
        );
        let _ = out.flush();
        return;
    }
    let cwd = std::env::current_dir().expect("fixture cwd");
    let Ok(scenario_text) = fs::read_to_string(cwd.join("fixture-scenario")) else {
        run_dsh_probe_loop();
        return;
    };
    let scenario = scenario_text.trim().to_owned();
    let private_dir = tempfile::Builder::new()
        .prefix("dsh-attempt-fixture-")
        .tempdir_in(&cwd)
        .expect("fixture private directory");
    let attempt_dir = private_dir.path();
    let attempt_id = "fixture";
    let launch_ns = std::env::var("DSH_LAUNCH_MONO_NS")
        .ok()
        .and_then(|value| value.parse::<i128>().ok())
        .unwrap_or_else(monotonic_ns);
    let server_path = attempt_dir.join("mcp-ready.json");
    let client_path = attempt_dir.join("dsh-ready.json");
    match scenario.as_str() {
        "missing-receipts" => {
            publish_dsh_receipt(&server_path, &dsh_receipt(attempt_id, launch_ns, 0));
        }
        "foreign-receipts" => {
            publish_dsh_receipt(&server_path, &dsh_receipt("foreign", launch_ns, 0));
            publish_dsh_receipt(&client_path, &dsh_receipt("foreign", launch_ns, 0));
        }
        "closed-receipts" => {
            publish_dsh_receipt(&server_path, &dsh_receipt(attempt_id, launch_ns, 0));
            publish_dsh_receipt(&client_path, &dsh_receipt(attempt_id, launch_ns, 0));
            let _ = fs::write(attempt_dir.join("dsh-closed.json"), "{}");
        }
        "late-receipts" => {
            publish_dsh_receipt(
                &server_path,
                &dsh_receipt(attempt_id, launch_ns, 16_000_000_000),
            );
            publish_dsh_receipt(&client_path, &dsh_receipt(attempt_id, launch_ns, 0));
        }
        _ => {
            publish_dsh_receipt(&server_path, &dsh_receipt(attempt_id, launch_ns, 0));
            publish_dsh_receipt(&client_path, &dsh_receipt(attempt_id, launch_ns, 0));
        }
    }
    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let mut prompt_count = 0_u32;
    loop {
        let line = match lines.next() {
            Some(Ok(line)) => line,
            _ => fixture_hang(),
        };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(request) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let method = request.get("method").and_then(Value::as_str).unwrap_or("");
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        match method {
            "initialize" => jsonrpc_respond(
                &mut out,
                &id,
                json!({"serverInfo": {"name": "deepseek-harness-sdk-runtime", "version": "fixture"}}),
            ),
            "session/resume" => {
                if let Ok(mut file) = OpenOptions::new()
                    .create(true)
                    .truncate(true)
                    .write(true)
                    .open(cwd.join("fixture-resume.json"))
                {
                    let _ = file.write_all(
                        request
                            .get("params")
                            .cloned()
                            .unwrap_or(Value::Null)
                            .to_string()
                            .as_bytes(),
                    );
                    let _ = file.flush();
                }
                jsonrpc_respond(&mut out, &id, json!({}));
            }
            "session/prompt" => {
                increment_prompt(Some(&cwd.join("prompt-count")));
                if let Ok(mut file) = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(cwd.join("fixture-prompts.log"))
                {
                    let _ = writeln!(file, "{}", line.trim());
                    let _ = file.flush();
                }
                prompt_count += 1;
                let session_id = request
                    .pointer("/params/sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or("fixture-session");
                // Scenario names such as `missing-receipts` describe MCP readiness
                // files, not DSH no-receipt negatives. Every prompt emits the
                // durable inbox receipt required by the DSH driver.
                match scenario.as_str() {
                    "wrong-prompt-shape" => {
                        jsonrpc_respond(&mut out, &id, json!({"messageId": 7}));
                    }
                    "cancel" => {
                        jsonrpc_respond(&mut out, &id, json!({"messageId": "msg-1"}));
                        dsh_inbox_receipt(&mut out, session_id);
                        dsh_event(
                            &mut out,
                            session_id,
                            json!({
                                "type": "assistant/message",
                                "data": {"message": {"content": [{"type": "text", "text": "cancel-ready"}]}}
                            }),
                        );
                    }
                    "silent-after-receipt" => {
                        jsonrpc_respond(&mut out, &id, json!({"messageId": "msg-1"}));
                        dsh_inbox_receipt(&mut out, session_id);
                    }
                    "steer-active" => {
                        if prompt_count == 1 {
                            jsonrpc_respond(&mut out, &id, json!({"messageId": "msg-1"}));
                            let _ = fs::write(cwd.join("fixture-prompt-received"), "1");
                        } else {
                            jsonrpc_respond(
                                &mut out,
                                &id,
                                json!({"messageId": format!("msg-{prompt_count}")}),
                            );
                            dsh_inbox_receipt(&mut out, session_id);
                            dsh_event(
                                &mut out,
                                session_id,
                                json!({
                                    "type": "assistant/message",
                                    "data": {"message": {"content": [{"type": "text", "text": "steered"}]}}
                                }),
                            );
                            dsh_event(
                                &mut out,
                                session_id,
                                json!({"type": "turn/end", "data": {"reason": {"kind": "completed"}}}),
                            );
                        }
                    }
                    "multimodal" => {
                        jsonrpc_respond(&mut out, &id, json!({"messageId": "msg-1"}));
                        dsh_inbox_receipt(&mut out, session_id);
                        dsh_event(
                            &mut out,
                            session_id,
                            json!({
                                "type": "assistant/message",
                                "data": {"message": {"content": [{"type": "text", "text": "multimodal-ok"}]}}
                            }),
                        );
                        dsh_event(
                            &mut out,
                            session_id,
                            json!({"type": "turn/end", "data": {"reason": {"kind": "completed"}}}),
                        );
                    }
                    "rich" => {
                        jsonrpc_respond(&mut out, &id, json!({"messageId": "msg-1"}));
                        dsh_inbox_receipt(&mut out, session_id);
                        dsh_event(
                            &mut out,
                            session_id,
                            json!({
                                "type": "assistant/message",
                                "data": {"message": {"content": [
                                    {"type": "text", "text": "txt"},
                                    {"type": "tool-call", "id": "tool-ok", "name": "fixture.tool", "arguments": "{}"},
                                    {"type": "tool-result", "toolCallId": "tool-ok", "content": [{"type": "text", "text": "done"}], "isError": false},
                                    {"type": "tool-call", "id": "tool-bad", "name": "fixture.tool", "arguments": "{}"},
                                    {"type": "tool-result", "toolCallId": "tool-bad", "content": [{"type": "text", "text": "boom"}], "isError": true}
                                ]}}
                            }),
                        );
                        dsh_event(
                            &mut out,
                            session_id,
                            json!({"type": "turn/end", "data": {"reason": {"kind": "completed"}}}),
                        );
                    }
                    other => {
                        jsonrpc_respond(&mut out, &id, json!({"messageId": "msg-1"}));
                        dsh_inbox_receipt(&mut out, session_id);
                        let content = if other.starts_with("stream-") {
                            let frames = other
                                .strip_prefix("stream-")
                                .and_then(|value| value.parse().ok())
                                .unwrap_or(4);
                            dsh_stream_content(frames)
                        } else {
                            vec![json!({"type": "text", "text": "hello"})]
                        };
                        dsh_event(
                            &mut out,
                            session_id,
                            json!({
                                "type": "assistant/message",
                                "data": {"message": {"content": content}}
                            }),
                        );
                        dsh_event(
                            &mut out,
                            session_id,
                            json!({"type": "turn/end", "data": {"reason": {"kind": "completed"}}}),
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

struct OmpConsent {
    provider: String,
    model_id: String,
    api: String,
    base_url: String,
}

fn omp_respond(out: &mut impl Write, id: &Value, data: Value) {
    write_json_line(
        out,
        &json!({"type": "response", "id": id.clone(), "success": true, "data": data}),
    );
}

fn parse_omp_consent(args: &[String], cwd: &Path) -> OmpConsent {
    let mut provider = "loopback".to_owned();
    let mut model_id = "synthetic-model".to_owned();
    let mut api = "openai-completions".to_owned();
    let mut base_url = "http://127.0.0.1:43117/v1".to_owned();
    if let Some(position) = args.iter().position(|arg| arg == "--model")
        && let Some(value) = args.get(position + 1)
        && let Some((head, tail)) = value.split_once('/')
    {
        provider = head.to_owned();
        model_id = tail.to_owned();
    }
    if let Ok(overlay) = fs::read_to_string(cwd.join("overlay.yml")) {
        for line in overlay.lines() {
            let trimmed = line.trim_start();
            if let Some(rest) = trimmed.strip_prefix("api: ")
                && let Ok(value) = serde_json::from_str::<String>(rest.trim())
            {
                api = value;
            } else if let Some(rest) = trimmed.strip_prefix("baseUrl: ")
                && let Ok(value) = serde_json::from_str::<String>(rest.trim())
            {
                base_url = value;
            } else if let Some(rest) = trimmed.strip_prefix("model: ")
                && let Ok(value) = serde_json::from_str::<String>(rest.trim())
            {
                model_id = value;
            }
        }
    }
    OmpConsent {
        provider,
        model_id,
        api,
        base_url,
    }
}

fn omp_model_json(consent: &OmpConsent) -> Value {
    json!({
        "provider": consent.provider,
        "id": consent.model_id,
        "api": consent.api,
        "baseUrl": consent.base_url
    })
}

fn omp_model_with(
    consent: &OmpConsent,
    id: Option<&str>,
    api: Option<&str>,
    base_url: Option<&str>,
) -> Value {
    json!({
        "provider": consent.provider,
        "id": id.unwrap_or(&consent.model_id),
        "api": api.unwrap_or(&consent.api),
        "baseUrl": base_url.unwrap_or(&consent.base_url)
    })
}

fn omp_state_for(scenario: &str, consent: &OmpConsent) -> Value {
    let mut state = json!({
        "systemPrompt": [],
        "dumpTools": [],
        "messageCount": 0,
        "model": omp_model_json(consent)
    });
    let object = state.as_object_mut().expect("state object");
    match scenario {
        "system-prompt-missing" => {
            object.remove("systemPrompt");
        }
        "system-prompt-nonempty" => {
            object.insert(
                "systemPrompt".to_owned(),
                json!([{"type": "text", "text": "ambient"}]),
            );
        }
        "tools-missing" => {
            object.remove("dumpTools");
        }
        "tools-nonempty" => {
            object.insert("dumpTools".to_owned(), json!([{"name": "bash"}]));
        }
        "history-missing" => {
            object.remove("messageCount");
        }
        "history-nonempty" => {
            object.insert("messageCount".to_owned(), json!(1));
        }
        "model-missing" => {
            object.remove("model");
        }
        "model-unreadable" => {
            object.insert(
                "model".to_owned(),
                json!({
                    "provider": "",
                    "id": consent.model_id,
                    "api": consent.api,
                    "baseUrl": "not a URL"
                }),
            );
        }
        "model-invalid-url" => {
            object.insert(
                "model".to_owned(),
                omp_model_with(consent, None, None, Some("https://:443")),
            );
        }
        "destination-changed" => {
            object.insert(
                "model".to_owned(),
                omp_model_with(consent, Some("other-model"), None, None),
            );
        }
        "upstream-changed" => {
            object.insert(
                "model".to_owned(),
                omp_model_with(consent, None, Some("other-api"), None),
            );
        }
        _ => {}
    }
    state
}

fn omp_models_for(scenario: &str, consent: &OmpConsent) -> Value {
    match scenario {
        "models-missing" => json!({}),
        "models-empty" => json!({"models": []}),
        "models-two" => json!({"models": [omp_model_json(consent), omp_model_json(consent)]}),
        "models-unreadable" => json!({"models": [{
            "provider": consent.provider,
            "id": consent.model_id,
            "baseUrl": consent.base_url
        }]}),
        "models-invalid-url" => {
            json!({"models": [omp_model_with(consent, None, None, Some("https://:443"))]})
        }
        "model-list-differs" | "destination-changed" => {
            json!({"models": [omp_model_with(consent, Some("other-model"), None, None)]})
        }
        "upstream-changed" => {
            json!({"models": [omp_model_with(consent, None, Some("other-api"), None)]})
        }
        _ => json!({"models": [omp_model_json(consent)]}),
    }
}

fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|pair| pair[0] == flag)
        .map(|pair| pair[1].as_str())
}

fn run_omp_runtime(args: &[String]) {
    let cwd = std::env::current_dir().expect("fixture cwd");
    let local_scenario = cwd.join("fixture-scenario");
    let (scenario_path, caller_dir) = if local_scenario.exists() {
        (local_scenario, cwd.clone())
    } else {
        let parent = cwd
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| cwd.clone());
        (parent.join("fixture-scenario"), parent)
    };
    let scenario = flag_value(args, "--plan")
        .map(str::to_owned)
        .or_else(|| {
            fs::read_to_string(&scenario_path)
                .ok()
                .map(|value| value.trim().to_owned())
        })
        .unwrap_or_else(|| "positive".to_owned());
    let prompt_count_file = flag_value(args, "--prompt-count-file")
        .map(PathBuf::from)
        .unwrap_or_else(|| caller_dir.join("prompt-count"));
    let args: Vec<String> = std::env::args().collect();
    let consent = parse_omp_consent(&args, &cwd);
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    write_json_line(
        &mut out,
        &json!({"type": "ready", "supportedProtocolVersions": [2]}),
    );
    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines();
    loop {
        let line = match lines.next() {
            Some(Ok(line)) => line,
            _ => fixture_hang(),
        };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(parsed) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(object) = parsed.as_object() else {
            continue;
        };
        let kind = object.get("type").and_then(Value::as_str).unwrap_or("");
        let id = object.get("id").cloned().unwrap_or(Value::Null);
        match kind {
            "negotiate_protocol" => omp_respond(&mut out, &id, json!({})),
            "set_fast_mode" | "set_auto_compaction" => {
                omp_respond(&mut out, &id, json!({"enabled": false}));
            }
            "clear_context" => omp_respond(&mut out, &id, json!({})),
            "get_state" => {
                if scenario == "state-missing" {
                    write_json_line(
                        &mut out,
                        &json!({"type": "response", "id": id.clone(), "success": true}),
                    );
                } else {
                    omp_respond(&mut out, &id, omp_state_for(&scenario, &consent));
                }
            }
            "get_available_models" => {
                omp_respond(&mut out, &id, omp_models_for(&scenario, &consent));
            }
            "prompt" => {
                increment_prompt(Some(&prompt_count_file));
                match scenario.as_str() {
                    "cancel" => {}
                    "timeout-result" => {
                        omp_respond(&mut out, &id, json!({"agentInvoked": true}));
                    }
                    "prompt-rejected" => {
                        write_json_line(
                            &mut out,
                            &json!({
                                "type": "response",
                                "id": id.clone(),
                                "success": false,
                                "error": {
                                    "message": "429 Too Many Requests: rate limit exceeded for API_KEY=fixture-key path=/fixture/private/config"
                                }
                            }),
                        );
                    }
                    "usage" => {
                        omp_respond(&mut out, &id, json!({"agentInvoked": true}));
                        write_json_line(
                            &mut out,
                            &json!({
                                "type": "message_end",
                                "message": {
                                    "role": "assistant",
                                    "provider": consent.provider,
                                    "model": consent.model_id
                                }
                            }),
                        );
                        write_json_line(
                            &mut out,
                            &json!({
                                "type": "prompt_result",
                                "id": id.clone(),
                                "status": "completed",
                                "sessionSettled": true,
                                "usage": {"input": 7, "output": 13}
                            }),
                        );
                    }
                    _ => {
                        omp_respond(&mut out, &id, json!({"agentInvoked": true}));
                        write_json_line(
                            &mut out,
                            &json!({
                                "type": "message_end",
                                "message": {
                                    "role": "assistant",
                                    "provider": consent.provider,
                                    "model": consent.model_id
                                }
                            }),
                        );
                        write_json_line(
                            &mut out,
                            &json!({
                                "type": "prompt_result",
                                "id": id.clone(),
                                "status": "completed",
                                "sessionSettled": true
                            }),
                        );
                    }
                }
            }
            "get_last_assistant_text" => {
                omp_respond(&mut out, &id, json!({"text": "assistant-ok"}));
            }
            _ => {}
        }
    }
}

const CLAUDE_SESSION_ID: &str = "00000000-0000-0000-0000-000000000001";

fn claude_assistant(out: &mut impl Write, content: Vec<Value>) {
    write_json_line(
        out,
        &json!({
            "type": "assistant",
            "message": {
                "id": "msg_fixture",
                "type": "message",
                "role": "assistant",
                "model": "fixture-model",
                "content": content
            },
            "session_id": CLAUDE_SESSION_ID
        }),
    );
}

fn claude_result(out: &mut impl Write) {
    write_json_line(
        out,
        &json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "duration_ms": 1,
            "duration_api_ms": 1,
            "num_turns": 1,
            "session_id": CLAUDE_SESSION_ID,
            "total_cost_usd": 0.0,
            "usage": {"input_tokens": 1, "output_tokens": 1}
        }),
    );
}

fn send_claude_text_result(out: &mut impl Write, text: &str) {
    claude_assistant(out, vec![json!({"type": "text", "text": text})]);
    claude_result(out);
}

fn wait_for_permission_response(lines: &mut std::io::Lines<std::io::StdinLock<'_>>, cwd: &Path) {
    use std::io::Write as _;
    loop {
        let line = match lines.next() {
            Some(Ok(line)) => line,
            _ => fixture_hang(),
        };
        let Ok(parsed) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if parsed.get("type").and_then(Value::as_str) == Some("control_response")
            && parsed
                .pointer("/response/request_id")
                .and_then(Value::as_str)
                == Some("perm-1")
        {
            if let Ok(mut file) = OpenOptions::new()
                .create(true)
                .append(true)
                .open(cwd.join("fixture-permissions.log"))
            {
                let _ = writeln!(file, "{}", line.trim());
                let _ = file.flush();
            }
            return;
        }
    }
}

fn run_claude() {
    let cwd = std::env::current_dir().expect("fixture cwd");
    let scenario = fs::read_to_string(cwd.join("fixture-scenario"))
        .map(|value| value.trim().to_owned())
        .unwrap_or_default();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    if scenario.is_empty() {
        write_json_line(
            &mut out,
            &json!({
                "type": "system",
                "subtype": "init",
                "cwd": cwd,
                "session_id": CLAUDE_SESSION_ID
            }),
        );
        let stdin = std::io::stdin();
        for _ in stdin.lock().lines() {}
        return;
    }
    let args: Vec<String> = std::env::args().collect();
    let _ = fs::write(
        cwd.join("fixture-args.json"),
        serde_json::to_string(&args).unwrap_or_default(),
    );
    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines();
    while let Some(Ok(line)) = lines.next() {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(parsed) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        match parsed.get("type").and_then(Value::as_str).unwrap_or("") {
            "user" => {
                increment_prompt(Some(&cwd.join("prompt-count")));
                if let Some(frames) = scenario.strip_prefix("stream-") {
                    let frames: usize = frames.parse().unwrap_or(4);
                    write_json_line(
                        &mut out,
                        &json!({
                            "type": "system",
                            "subtype": "init",
                            "cwd": cwd,
                            "session_id": CLAUDE_SESSION_ID,
                            "model": "fixture-model",
                            "tools": [],
                            "mcp_servers": []
                        }),
                    );
                    for index in 0..frames {
                        match index % 4 {
                            0 => claude_assistant(
                                &mut out,
                                vec![json!({"type": "text", "text": format!("text-{index}")})],
                            ),
                            1 => claude_assistant(
                                &mut out,
                                vec![json!({
                                    "type": "thinking",
                                    "thinking": format!("thought-{index}"),
                                    "signature": "sig"
                                })],
                            ),
                            2 => claude_assistant(
                                &mut out,
                                vec![json!({
                                    "type": "tool_use",
                                    "id": format!("call-{index}"),
                                    "name": "commandExecution",
                                    "input": {"command": "fixture-command"}
                                })],
                            ),
                            _ => write_json_line(
                                &mut out,
                                &json!({
                                    "type": "user",
                                    "message": {
                                        "role": "user",
                                        "content": [{
                                            "type": "tool_result",
                                            "tool_use_id": format!("call-{}", index - 1),
                                            "content": "done"
                                        }]
                                    },
                                    "session_id": CLAUDE_SESSION_ID
                                }),
                            ),
                        }
                    }
                    claude_result(&mut out);
                } else {
                    match scenario.as_str() {
                        "cancel" => claude_assistant(
                            &mut out,
                            vec![json!({"type": "text", "text": "cancel-ready"})],
                        ),
                        "timeout" => {}
                        "basic" | "resume" => send_claude_text_result(&mut out, "reply"),
                        "structured-shot" => {
                            claude_assistant(
                                &mut out,
                                vec![json!({"type": "text", "text": "ignored prose"})],
                            );
                            write_json_line(
                                &mut out,
                                &json!({
                                    "type": "result",
                                    "subtype": "success",
                                    "is_error": false,
                                    "duration_ms": 1,
                                    "duration_api_ms": 1,
                                    "num_turns": 1,
                                    "session_id": CLAUDE_SESSION_ID,
                                    "total_cost_usd": 0.0,
                                    "usage": {"input_tokens": 3, "output_tokens": 4},
                                    "structured_output": {"answer": 42}
                                }),
                            );
                        }
                        "multimodal" => {
                            let _ = fs::write(cwd.join("fixture-user.json"), line.trim());
                            send_claude_text_result(&mut out, "multimodal-ok");
                        }
                        "rich" => {
                            claude_assistant(
                                &mut out,
                                vec![json!({
                                    "type": "mcp_tool_use",
                                    "id": "mcp-1",
                                    "name": "read",
                                    "server_name": "docs",
                                    "input": {"path": "README.md"}
                                })],
                            );
                            write_json_line(
                                &mut out,
                                &json!({
                                    "type": "user",
                                    "message": {
                                        "role": "user",
                                        "content": [
                                            {
                                                "type": "mcp_tool_result",
                                                "tool_use_id": "mcp-1",
                                                "content": "mcp-ok",
                                                "is_error": false
                                            },
                                            {
                                                "type": "tool_result",
                                                "tool_use_id": "toolu_1",
                                                "content": "failed",
                                                "is_error": true
                                            }
                                        ]
                                    },
                                    "session_id": CLAUDE_SESSION_ID
                                }),
                            );
                            write_json_line(
                                &mut out,
                                &json!({
                                    "type": "result",
                                    "subtype": "success",
                                    "is_error": false,
                                    "duration_ms": 1,
                                    "duration_api_ms": 1,
                                    "num_turns": 1,
                                    "session_id": CLAUDE_SESSION_ID,
                                    "total_cost_usd": 0.25,
                                    "usage": {
                                        "input_tokens": 100,
                                        "output_tokens": 20,
                                        "cache_read_input_tokens": 40,
                                        "cache_creation_input_tokens": 10,
                                        "output_tokens_details": {"thinking_tokens": 5},
                                        "iterations": [{"input_tokens": 90, "output_tokens": 10}]
                                    },
                                    "modelUsage": {"fixture-model": {"contextWindow": 200000}}
                                }),
                            );
                        }
                        "rate-limit" => write_json_line(
                            &mut out,
                            &json!({
                                "type": "result",
                                "subtype": "error_during_execution",
                                "is_error": true,
                                "duration_ms": 1,
                                "duration_api_ms": 1,
                                "num_turns": 1,
                                "session_id": CLAUDE_SESSION_ID,
                                "total_cost_usd": 0.0,
                                "api_error_status": 429,
                                "result": "429 Too Many Requests: rate limit exceeded for API_KEY=fixture-key path=/fixture/private/config"
                            }),
                        ),
                        "permission" => {
                            write_json_line(
                                &mut out,
                                &json!({
                                    "type": "control_request",
                                    "request_id": "perm-1",
                                    "request": {
                                        "subtype": "can_use_tool",
                                        "tool_name": "Bash",
                                        "input": {"command": "echo ok"}
                                    }
                                }),
                            );
                            wait_for_permission_response(&mut lines, &cwd);
                            send_claude_text_result(&mut out, "perm-done");
                        }
                        _ => send_claude_text_result(&mut out, "reply"),
                    }
                }
            }
            "control_request" => {
                let request_id = parsed
                    .get("request_id")
                    .and_then(Value::as_str)
                    .unwrap_or("interrupt");
                let subtype = parsed
                    .get("request")
                    .and_then(|request| request.get("subtype"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                write_json_line(
                    &mut out,
                    &json!({
                        "type": "control_response",
                        "response": {"subtype": "success", "request_id": request_id}
                    }),
                );
                // initialize is consumed by the SDK handshake before the turn
                // starts; an early result would end the first turn with no frames.
                if subtype != "initialize" {
                    claude_result(&mut out);
                }
            }
            _ => {}
        }
    }
}

fn run_pi_rpc() {
    let cwd = std::env::current_dir().expect("fixture cwd");
    let scenario_file = fs::read_to_string(cwd.join("fixture-scenario")).ok();
    let scenario = scenario_file
        .as_deref()
        .map(|value| value.trim().to_owned())
        .unwrap_or_default();
    if scenario_file.is_some() {
        let args: Vec<String> = std::env::args().collect();
        let _ = fs::write(
            cwd.join("fixture-args.json"),
            serde_json::to_string(&args).unwrap_or_default(),
        );
    }
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let stdin = std::io::stdin();
    let mut active_model = "fixture-model".to_owned();
    let mut active_provider = "fixture".to_owned();
    let mut prompt_count = 0_u32;
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        if line.trim().is_empty() {
            continue;
        }
        if scenario_file.is_some()
            && let Ok(mut file) = OpenOptions::new()
                .create(true)
                .append(true)
                .open(cwd.join("fixture-commands.log"))
        {
            let _ = writeln!(file, "{}", line.trim());
            let _ = file.flush();
        }
        let Ok(parsed) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let kind = parsed.get("type").and_then(Value::as_str).unwrap_or("");
        let id = parsed.get("id").cloned().unwrap_or(Value::Null);
        match kind {
            "get_state" => write_json_line(
                &mut out,
                &json!({
                    "type": "response",
                    "id": id,
                    "command": "get_state",
                    "success": true,
                    "data": {
                        "sessionId": "fixture",
                        "isStreaming": false,
                        "model": {"id": active_model, "provider": active_provider}
                    }
                }),
            ),
            "get_available_models" => write_json_line(
                &mut out,
                &json!({
                    "type": "response",
                    "id": id,
                    "command": "get_available_models",
                    "success": true,
                    "data": {
                        "models": [
                            {
                                "provider": "fixture",
                                "id": "fixture-model",
                                "api": "openai-completions",
                                "baseUrl": "http://127.0.0.1:43117/v1"
                            },
                            {"provider": "other", "id": "next-model"}
                        ]
                    }
                }),
            ),
            "set_model" => {
                let provider = parsed.get("provider").and_then(Value::as_str);
                let model_id = parsed.get("modelId").and_then(Value::as_str);
                match (provider, model_id) {
                    (Some(provider), Some(model_id)) if model_id != "missing" => {
                        active_provider = provider.to_owned();
                        active_model = model_id.to_owned();
                        write_json_line(
                            &mut out,
                            &json!({
                                "type": "response",
                                "id": id,
                                "command": "set_model",
                                "success": true,
                                "data": {"provider": active_provider, "id": active_model}
                            }),
                        );
                    }
                    _ => write_json_line(
                        &mut out,
                        &json!({
                            "type": "response",
                            "id": id,
                            "command": "set_model",
                            "success": false,
                            "error": "Model not found"
                        }),
                    ),
                }
            }
            "set_thinking_level" => {
                let level = parsed.get("level").and_then(Value::as_str).unwrap_or("");
                write_json_line(
                    &mut out,
                    &json!({
                        "type": "response",
                        "id": id,
                        "command": "set_thinking_level",
                        "success": true,
                        "data": {"level": level}
                    }),
                );
            }
            "prompt" => {
                increment_prompt(Some(&cwd.join("prompt-count")));
                prompt_count += 1;
                if scenario == "wrong-prompt-id" {
                    write_json_line(
                        &mut out,
                        &json!({
                            "type": "response",
                            "id": "wrong",
                            "command": "prompt",
                            "success": true,
                            "data": {"disposition": "started"}
                        }),
                    );
                    continue;
                }
                write_json_line(
                    &mut out,
                    &json!({
                        "type": "response",
                        "id": id,
                        "command": "prompt",
                        "success": true,
                        "data": {"disposition": "started"}
                    }),
                );
                if let Some(frames) = scenario.strip_prefix("stream-") {
                    let frames: usize = frames.parse().unwrap_or(4);
                    for index in 0..frames {
                        let event = if index % 2 == 0 {
                            json!({"type": "text_delta", "delta": format!("text-{index}")})
                        } else {
                            json!({
                                "type": "thinking_delta",
                                "delta": format!("thought-{index}")
                            })
                        };
                        write_json_line(
                            &mut out,
                            &json!({
                                "type": "message_update",
                                "assistantMessageEvent": event
                            }),
                        );
                    }
                    write_json_line(
                        &mut out,
                        &json!({"type": "agent_settled", "aborted": false}),
                    );
                } else {
                    match scenario.as_str() {
                        "cancel" => write_json_line(
                            &mut out,
                            &json!({
                                "type": "message_update",
                                "assistantMessageEvent": {
                                    "type": "text_delta",
                                    "delta": "cancel-ready"
                                }
                            }),
                        ),
                        "timeout" => {}
                        "steer-active" => {
                            let _ = fs::write(cwd.join("fixture-prompt-received"), "1");
                        }
                        "tools-and-usage" => {
                            write_json_line(
                                &mut out,
                                &json!({
                                    "type": "tool_execution_start",
                                    "toolCallId": "call-1",
                                    "toolName": "read",
                                    "args": {"path": "README.md"}
                                }),
                            );
                            write_json_line(
                                &mut out,
                                &json!({
                                    "type": "tool_execution_update",
                                    "toolCallId": "call-1",
                                    "toolName": "read",
                                    "partialResult": {"content": [{"type": "text", "text": "part"}]}
                                }),
                            );
                            write_json_line(
                                &mut out,
                                &json!({
                                    "type": "tool_execution_end",
                                    "toolCallId": "call-1",
                                    "toolName": "read",
                                    "isError": false,
                                    "result": {"content": [{"type": "text", "text": "done"}]}
                                }),
                            );
                            write_json_line(
                                &mut out,
                                &json!({
                                    "type": "tool_execution_start",
                                    "toolCallId": "call-2",
                                    "toolName": "write",
                                    "args": {"path": "out.txt"}
                                }),
                            );
                            write_json_line(
                                &mut out,
                                &json!({
                                    "type": "tool_execution_end",
                                    "toolCallId": "call-2",
                                    "toolName": "write",
                                    "isError": true,
                                    "result": {"content": [{"type": "text", "text": "boom"}]}
                                }),
                            );
                            write_json_line(
                                &mut out,
                                &json!({
                                    "type": "message_end",
                                    "message": {
                                        "role": "assistant",
                                        "usage": {"input": 10, "output": 20}
                                    }
                                }),
                            );
                            write_json_line(
                                &mut out,
                                &json!({"type": "agent_end", "messages": [], "willRetry": false}),
                            );
                            write_json_line(
                                &mut out,
                                &json!({"type": "agent_settled", "aborted": false}),
                            );
                        }
                        _ => {
                            write_json_line(&mut out, &json!({"type": "agent_start"}));
                            write_json_line(
                                &mut out,
                                &json!({
                                    "type": "message_update",
                                    "assistantMessageEvent": {
                                        "type": "text_delta",
                                        "contentIndex": 0,
                                        "delta": "Hello"
                                    }
                                }),
                            );
                            write_json_line(
                                &mut out,
                                &json!({"type": "agent_end", "messages": [], "willRetry": false}),
                            );
                            write_json_line(
                                &mut out,
                                &json!({"type": "agent_settled", "aborted": false}),
                            );
                        }
                    }
                }
                let _ = prompt_count;
            }
            "steer" => {
                use std::io::Write as _;
                let message = parsed.get("message").and_then(Value::as_str).unwrap_or("");
                if let Ok(mut file) = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(cwd.join("fixture-steers.log"))
                {
                    let _ = writeln!(file, "{}", json!({"message": message}));
                    let _ = file.flush();
                }
                write_json_line(
                    &mut out,
                    &json!({
                        "type": "response",
                        "id": id,
                        "command": "steer",
                        "success": true,
                        "data": {"disposition": "queued"}
                    }),
                );
                if scenario == "steer-active" {
                    write_json_line(
                        &mut out,
                        &json!({
                            "type": "message_update",
                            "assistantMessageEvent": {
                                "type": "text_delta",
                                "contentIndex": 0,
                                "delta": "steered"
                            }
                        }),
                    );
                    write_json_line(
                        &mut out,
                        &json!({"type": "agent_end", "messages": [], "willRetry": false}),
                    );
                    write_json_line(
                        &mut out,
                        &json!({"type": "agent_settled", "aborted": false}),
                    );
                }
            }
            "abort" => {
                write_json_line(
                    &mut out,
                    &json!({
                        "type": "response",
                        "id": id,
                        "command": "abort",
                        "success": true,
                        "data": {}
                    }),
                );
                write_json_line(&mut out, &json!({"type": "agent_settled", "aborted": true}));
            }
            _ => {}
        }
    }
}

fn run_omp_structured_shot(args: &[String]) {
    if args.iter().any(|arg| arg == "--version") {
        return;
    }
    let cwd = std::env::current_dir().expect("fixture cwd");
    let scenario = fs::read_to_string(cwd.join("fixture-scenario"))
        .map(|value| value.trim().to_owned())
        .unwrap_or_else(|_| "success".to_owned());
    increment_prompt(Some(&cwd.join("prompt-count")));
    let mut prompt = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut prompt);
    match scenario.as_str() {
        "hang" | "cancel" => fixture_hang(),
        "malformed-yield" => {
            let stdout = std::io::stdout();
            let mut out = stdout.lock();
            write_json_line(
                &mut out,
                &json!({
                    "type": "tool_execution_end",
                    "toolName": "yield",
                    "isError": false,
                    "result": {"details": {"status": "error"}}
                }),
            );
            write_json_line(&mut out, &json!({"type": "agent_end"}));
        }
        _ => {
            let stdout = std::io::stdout();
            let mut out = stdout.lock();
            write_json_line(
                &mut out,
                &json!({
                    "type": "tool_execution_end",
                    "toolName": "yield",
                    "isError": false,
                    "result": {"details": {"status": "success", "data": {"answer": "structured-ok"}}}
                }),
            );
            write_json_line(&mut out, &json!({"type": "agent_end"}));
        }
    }
}
