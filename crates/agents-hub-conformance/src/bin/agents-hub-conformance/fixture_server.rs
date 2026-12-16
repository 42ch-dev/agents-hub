use std::fs::OpenOptions;
use std::io::{BufRead, BufWriter, Write};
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
    if let Ok(mut output) = writer.lock() {
        if serde_json::to_writer(&mut *output, value).is_ok() {
            let _ = output.write_all(b"\n");
            let _ = output.flush();
        }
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
                                "modelProvider": "fixture",
                                "sandbox": {"type": "read-only"},
                                "thread": {
                                    "cliVersion": "fixture",
                                    "createdAt": 0,
                                    "cwd": cwd,
                                    "ephemeral": false,
                                    "id": thread_id,
                                    "model": "fixture-model",
                                    "modelProvider": "fixture",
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
