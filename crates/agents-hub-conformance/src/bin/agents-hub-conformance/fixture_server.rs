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

fn run_acp(parsed: &FixtureArgs, writer: Writer) {
    let cancelled = Arc::new(AtomicBool::new(false));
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
        match method {
            Some("initialize") => {
                if let Some(id) = id {
                    send_acp_result(
                        &writer,
                        id,
                        json!({
                            "protocolVersion": 1,
                            "agentCapabilities": {
                                "loadSession": false,
                                "promptCapabilities": {"image": false, "audio": false, "embeddedContext": false},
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
                    send_acp_result(&writer, id, json!({"sessionId": "fixture-session"}));
                }
            }
            Some("session/prompt") => {
                if let Some(id) = id {
                    increment_prompt(parsed.prompt_count_file.as_deref());
                    cancelled.store(false, Ordering::SeqCst);
                    let plan = parsed.plan.clone();
                    let frames = parsed.frames;
                    let writer = writer.clone();
                    let cancelled = cancelled.clone();
                    std::thread::spawn(move || {
                        acp_prompt(plan, frames, id, writer, cancelled);
                    });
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

fn run_codex(parsed: &FixtureArgs, writer: Writer) {
    let interrupted = Arc::new(AtomicBool::new(false));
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
                                "model": "fixture-model",
                                "modelProvider": model_provider,
                                "sandbox": {"type": "read-only"},
                                "thread": {
                                    "cliVersion": "fixture",
                                    "createdAt": 0,
                                    "cwd": cwd,
                                    "ephemeral": false,
                                    "id": thread_id,
                                    "model": "fixture-model",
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
            Some("turn/start") => {
                if let Some(id) = id {
                    increment_prompt(parsed.prompt_count_file.as_deref());
                    interrupted.store(false, Ordering::SeqCst);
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
                    std::thread::spawn(move || {
                        codex_turn(plan, frames, &plan_thread_id, &turn_id, writer, interrupted);
                    });
                }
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
            "session/prompt" => {
                increment_prompt(Some(&cwd.join("prompt-count")));
                let session_id = request
                    .pointer("/params/sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or("fixture-session");
                // Scenario names such as `missing-receipts` describe MCP readiness
                // files, not DSH no-receipt negatives. Every prompt emits the
                // durable inbox receipt required by the DSH driver.
                match scenario.as_str() {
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
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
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
                } else if scenario == "cancel" {
                    claude_assistant(
                        &mut out,
                        vec![json!({"type": "text", "text": "cancel-ready"})],
                    );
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
    let scenario = fs::read_to_string(cwd.join("fixture-scenario"))
        .map(|value| value.trim().to_owned())
        .unwrap_or_else(|_| "positive".to_owned());
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        if line.trim().is_empty() {
            continue;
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
                    "data": {"sessionId": "fixture", "isStreaming": false}
                }),
            ),
            "prompt" => {
                increment_prompt(Some(&cwd.join("prompt-count")));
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
                } else if scenario == "cancel" {
                    write_json_line(
                        &mut out,
                        &json!({
                            "type": "message_update",
                            "assistantMessageEvent": {
                                "type": "text_delta",
                                "delta": "cancel-ready"
                            }
                        }),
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
