//! Deterministic fixture for the supervised Pi-compatible JSONL RPC driver.
//!
//! Scenario selection is read from `fixture-scenario` in the working directory.
//! The fixture never reads credentials or contacts a provider.

use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Write};
use std::process::{Child, Command, Stdio};

use serde_json::{Value, json};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cwd = std::env::current_dir().expect("fixture cwd");
    let scenario = fs::read_to_string(cwd.join("fixture-scenario"))
        .map(|value| value.trim().to_owned())
        .unwrap_or_else(|_| "positive".to_owned());
    let _ = fs::write(cwd.join("fixture-args.json"), json!(args).to_string());
    let mut env = serde_json::Map::new();
    for (key, value) in std::env::vars_os() {
        env.insert(
            key.to_string_lossy().into_owned(),
            Value::String(value.to_string_lossy().into_owned()),
        );
    }
    let _ = fs::write(cwd.join("fixture-env.json"), Value::Object(env).to_string());

    let mut pids = vec![std::process::id()];
    let child: Option<Child> = if matches!(scenario.as_str(), "cancel" | "child" | "stalled-child")
    {
        let child = Command::new("/bin/sleep")
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::inherit())
            .stderr(Stdio::null())
            .spawn()
            .expect("fixture descendant spawn");
        pids.push(child.id());
        Some(child)
    } else {
        None
    };
    let _ = fs::write(
        cwd.join("fixture-pids"),
        pids.iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    );

    let stdout = io::stdout();
    let mut out = stdout.lock();
    if scenario == "malformed-handshake" {
        let _ = out.write_all(b"not-json\n");
        let _ = out.flush();
    }
    if scenario == "oversized-line" {
        let padding = "a".repeat(1024 * 1024 + 16);
        let line = json!({"type": "pad", "data": padding}).to_string();
        let _ = out.write_all(line.as_bytes());
        let _ = out.write_all(b"\n");
        let _ = out.flush();
    }
    if scenario == "closed-handshake" {
        let _ = out.flush();
        close_stdout();
        hang();
    }

    let stdin = io::stdin();
    let mut active_model =
        flag_value(&args, "--model").unwrap_or_else(|| "fixture-model".to_owned());
    let mut active_provider =
        flag_value(&args, "--provider").unwrap_or_else(|| "fixture".to_owned());
    let mut active_session = flag_value(&args, "--session").unwrap_or_else(|| "fixture".to_owned());
    let mut cancel_mode = false;
    let mut wrong_abort_mode = false;
    let mut duplicate_abort_mode = false;
    let mut late_prompt_count = 0u8;
    let mut late_abort_a: Option<Value> = None;
    let mut late_scenario_prompt_count = 0u8;
    let mut late_steer_a: Option<Value> = None;
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(parsed) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(object) = parsed.as_object() else {
            continue;
        };
        append_line(&cwd.join("fixture-commands.log"), &line);
        let kind = object.get("type").and_then(Value::as_str).unwrap_or("");
        let id = object.get("id").cloned().unwrap_or(Value::Null);
        if scenario == "stale-abort-after-turn"
            && kind != "abort"
            && let Some(abort_id) = late_abort_a.take()
        {
            send_line(
                &mut out,
                &json!({
                    "type": "response",
                    "id": abort_id,
                    "command": "abort",
                    "success": true
                }),
            );
        }
        if scenario == "late-steer-reply"
            && !matches!(kind, "steer" | "abort")
            && let Some(steer_id) = late_steer_a.take()
        {
            send_line(
                &mut out,
                &json!({
                    "type": "response",
                    "id": steer_id,
                    "command": "steer",
                    "success": true,
                    "data": {"disposition": "queued"}
                }),
            );
        }
        match kind {
            "get_state" => match scenario.as_str() {
                frame if frame.starts_with("auth-frame-") => {
                    let marker = match &frame["auth-frame-".len()..] {
                        "unauthorized" => "Unauthorized",
                        "invalid-api-key" => "invalid api key",
                        "missing-api-key" => "missing api key",
                        "authentication-failed" => "authentication failed",
                        "login" => "run pi /login",
                        _ => "unknown",
                    };
                    send_line(
                        &mut out,
                        &json!({
                            "type": "response",
                            "id": id,
                            "command": "get_state",
                            "success": false,
                            "error": marker
                        }),
                    );
                }
                "malformed-handshake" | "oversized-line" | "hang-handshake" => {}
                "wrong-id" => send_line(
                    &mut out,
                    &json!({
                        "type": "response",
                        "id": "wrong",
                        "command": "get_state",
                        "success": true,
                        "data": {}
                    }),
                ),
                "success-false" => send_line(
                    &mut out,
                    &json!({
                        "type": "response",
                        "id": id,
                        "command": "get_state",
                        "success": false,
                        "error": "refused"
                    }),
                ),
                "state-missing" => send_line(
                    &mut out,
                    &json!({
                        "type": "response",
                        "id": id,
                        "command": "get_state",
                        "success": true
                    }),
                ),
                "state-streaming-string" => send_line(
                    &mut out,
                    &json!({
                        "type": "response",
                        "id": id,
                        "command": "get_state",
                        "success": true,
                        "data": {"sessionId": "fixture", "isStreaming": "true"}
                    }),
                ),
                "state-streaming-true" => send_line(
                    &mut out,
                    &json!({
                        "type": "response",
                        "id": id,
                        "command": "get_state",
                        "success": true,
                        "data": {"sessionId": "fixture", "isStreaming": true}
                    }),
                ),
                _ => {
                    send_line(
                        &mut out,
                        &json!({
                            "type": "response",
                            "id": id,
                            "command": "get_state",
                            "success": true,
                            "data": {
                                "sessionId": active_session,
                                "isStreaming": false,
                                "model": {
                                    "id": active_model,
                                    "provider": active_provider
                                }
                            }
                        }),
                    );
                    if scenario == "fast-exit" {
                        std::process::exit(0);
                    }
                }
            },
            "get_available_models" => send_line(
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
                            {
                                "provider": "fixture",
                                "id": "bad-url",
                                "api": "openai-completions",
                                "baseUrl": "https://user:pass@example.invalid/v1"
                            },
                            {
                                "provider": "other",
                                "id": "other-model"
                            }
                        ]
                    }
                }),
            ),
            "set_thinking_level" => {
                let level = object.get("level").and_then(Value::as_str).unwrap_or("");
                if matches!(
                    level,
                    "off" | "none" | "minimal" | "low" | "medium" | "high" | "xhigh"
                ) {
                    send_line(
                        &mut out,
                        &json!({
                            "type": "response",
                            "id": id,
                            "command": "set_thinking_level",
                            "success": true,
                            "data": {"level": level}
                        }),
                    );
                } else {
                    send_line(
                        &mut out,
                        &json!({
                            "type": "response",
                            "id": id,
                            "command": "set_thinking_level",
                            "success": false,
                            "error": "invalid thinking level"
                        }),
                    );
                }
            }
            "set_model" => {
                let provider = object.get("provider").and_then(Value::as_str);
                let model_id = object.get("modelId").and_then(Value::as_str);
                match (provider, model_id) {
                    (Some(provider), Some(model_id)) if model_id != "missing" => {
                        active_provider = provider.to_owned();
                        active_model = model_id.to_owned();
                        send_line(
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
                    _ => send_line(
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
            "switch_session" => {
                let path = object
                    .get("sessionPath")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if path == "cancel-switch" {
                    send_line(
                        &mut out,
                        &json!({
                            "type": "response",
                            "id": id,
                            "command": "switch_session",
                            "success": true,
                            "data": {"cancelled": true}
                        }),
                    );
                } else {
                    active_session = path.to_owned();
                    send_line(
                        &mut out,
                        &json!({
                            "type": "response",
                            "id": id,
                            "command": "switch_session",
                            "success": true,
                            "data": {"cancelled": false}
                        }),
                    );
                }
            }
            "prompt" => {
                let message = object.get("message").and_then(Value::as_str).unwrap_or("");
                append_line(
                    &cwd.join("fixture-prompts.log"),
                    &json!({"message": message}).to_string(),
                );
                match scenario.as_str() {
                    "prompt-refused" => send_line(
                        &mut out,
                        &json!({
                            "type": "response",
                            "id": id,
                            "command": "prompt",
                            "success": false,
                            "error": "refused"
                        }),
                    ),
                    "wrong-prompt-id" => send_line(
                        &mut out,
                        &json!({
                            "type": "response",
                            "id": "wrong",
                            "command": "prompt",
                            "success": true,
                            "data": {"disposition": "started"}
                        }),
                    ),
                    "slow-turn-45s" => {
                        send_line(
                            &mut out,
                            &json!({
                                "type": "response",
                                "id": id,
                                "command": "prompt",
                                "success": true,
                                "data": {"disposition": "started"}
                            }),
                        );
                        std::thread::sleep(std::time::Duration::from_secs(45));
                        send_line(
                            &mut out,
                            &json!({
                                "type": "message_update",
                                "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": "slow-turn"}
                            }),
                        );
                        send_line(
                            &mut out,
                            &json!({"type": "agent_end", "messages": [], "willRetry": false}),
                        );
                        send_line(
                            &mut out,
                            &json!({"type": "agent_settled", "aborted": false}),
                        );
                    }
                    "hang-turn" => {
                        send_line(
                            &mut out,
                            &json!({
                                "type": "response",
                                "id": id,
                                "command": "prompt",
                                "success": true,
                                "data": {"disposition": "started"}
                            }),
                        );
                        hang();
                    }
                    "missing-settled" => {
                        send_line(
                            &mut out,
                            &json!({
                                "type": "response",
                                "id": id,
                                "command": "prompt",
                                "success": true,
                                "data": {"disposition": "started"}
                            }),
                        );
                        send_line(
                            &mut out,
                            &json!({"type": "agent_end", "messages": [], "willRetry": false}),
                        );
                        let _ = out.flush();
                        close_stdout();
                        hang();
                    }
                    "malformed-event" => {
                        send_line(
                            &mut out,
                            &json!({
                                "type": "response",
                                "id": id,
                                "command": "prompt",
                                "success": true,
                                "data": {"disposition": "started"}
                            }),
                        );
                        send_line(
                            &mut out,
                            &json!({
                                "type": "message_update",
                                "assistantMessageEvent": {"type": "text_delta"}
                            }),
                        );
                    }
                    "handled" => send_line(
                        &mut out,
                        &json!({
                            "type": "response",
                            "id": id,
                            "command": "prompt",
                            "success": true,
                            "data": {"disposition": "handled"}
                        }),
                    ),
                    "duplicate-ack" => {
                        send_line(
                            &mut out,
                            &json!({
                                "type": "response",
                                "id": id,
                                "command": "prompt",
                                "success": true,
                                "data": {"disposition": "started"}
                            }),
                        );
                        send_line(
                            &mut out,
                            &json!({
                                "type": "response",
                                "id": id,
                                "command": "prompt",
                                "success": true,
                                "data": {"disposition": "handled"}
                            }),
                        );
                        send_line(
                            &mut out,
                            &json!({"type": "agent_settled", "aborted": false}),
                        );
                    }
                    "unsolicited-abort-response" => {
                        send_line(
                            &mut out,
                            &json!({
                                "type": "response",
                                "id": id,
                                "command": "prompt",
                                "success": true,
                                "data": {"disposition": "started"}
                            }),
                        );
                        send_line(
                            &mut out,
                            &json!({
                                "type": "response",
                                "id": "abort-stale",
                                "command": "abort",
                                "success": true
                            }),
                        );
                        send_line(
                            &mut out,
                            &json!({"type": "agent_settled", "aborted": false}),
                        );
                    }
                    "stale-abort-after-turn" | "late-steer-reply" => {
                        let first = late_scenario_prompt_count == 0;
                        late_scenario_prompt_count += 1;
                        send_line(
                            &mut out,
                            &json!({
                                "type": "response",
                                "id": id,
                                "command": "prompt",
                                "success": true,
                                "data": {"disposition": "started"}
                            }),
                        );
                        if first {
                            let delta = if scenario == "stale-abort-after-turn" {
                                "cancel-ready"
                            } else {
                                cancel_mode = true;
                                "ready"
                            };
                            send_line(
                                &mut out,
                                &json!({
                                    "type": "message_update",
                                    "assistantMessageEvent": {
                                        "type": "text_delta",
                                        "contentIndex": 0,
                                        "delta": delta
                                    }
                                }),
                            );
                        } else {
                            send_line(&mut out, &json!({"type": "agent_start"}));
                            send_line(
                                &mut out,
                                &json!({
                                    "type": "message_update",
                                    "assistantMessageEvent": {
                                        "type": "text_delta",
                                        "contentIndex": 0,
                                        "delta": "second-turn"
                                    }
                                }),
                            );
                            send_line(
                                &mut out,
                                &json!({"type": "agent_end", "messages": [], "willRetry": false}),
                            );
                            send_line(
                                &mut out,
                                &json!({"type": "agent_settled", "aborted": false}),
                            );
                        }
                    }
                    "cancel" => {
                        send_line(
                            &mut out,
                            &json!({
                                "type": "response",
                                "id": id,
                                "command": "prompt",
                                "success": true,
                                "data": {"disposition": "started"}
                            }),
                        );
                        send_line(
                            &mut out,
                            &json!({
                                "type": "message_update",
                                "assistantMessageEvent": {
                                    "type": "text_delta",
                                    "contentIndex": 0,
                                    "delta": "cancel-ready"
                                }
                            }),
                        );
                        cancel_mode = true;
                    }
                    "cancel-late-reply" => {
                        send_line(
                            &mut out,
                            &json!({
                                "type": "response",
                                "id": id,
                                "command": "prompt",
                                "success": true,
                                "data": {"disposition": "started"}
                            }),
                        );
                        late_prompt_count += 1;
                        let delta = if late_prompt_count == 1 {
                            "cancel-ready-a"
                        } else {
                            "cancel-ready-b"
                        };
                        send_line(
                            &mut out,
                            &json!({
                                "type": "message_update",
                                "assistantMessageEvent": {
                                    "type": "text_delta",
                                    "contentIndex": 0,
                                    "delta": delta
                                }
                            }),
                        );
                    }
                    "cancel-duplicate-abort-reply" => {
                        send_line(
                            &mut out,
                            &json!({
                                "type": "response",
                                "id": id,
                                "command": "prompt",
                                "success": true,
                                "data": {"disposition": "started"}
                            }),
                        );
                        send_line(
                            &mut out,
                            &json!({
                                "type": "message_update",
                                "assistantMessageEvent": {
                                    "type": "text_delta",
                                    "contentIndex": 0,
                                    "delta": "cancel-ready"
                                }
                            }),
                        );
                        duplicate_abort_mode = true;
                    }
                    "cancel-wrong-abort-id" => {
                        send_line(
                            &mut out,
                            &json!({
                                "type": "response",
                                "id": id,
                                "command": "prompt",
                                "success": true,
                                "data": {"disposition": "started"}
                            }),
                        );
                        send_line(
                            &mut out,
                            &json!({
                                "type": "message_update",
                                "assistantMessageEvent": {
                                    "type": "text_delta",
                                    "contentIndex": 0,
                                    "delta": "cancel-ready"
                                }
                            }),
                        );
                        wrong_abort_mode = true;
                    }
                    "tools-and-usage" => {
                        send_line(
                            &mut out,
                            &json!({
                                "type": "response",
                                "id": id,
                                "command": "prompt",
                                "success": true,
                                "data": {"disposition": "started"}
                            }),
                        );
                        send_line(
                            &mut out,
                            &json!({
                                "type": "tool_execution_start",
                                "toolCallId": "call-1",
                                "toolName": "read",
                                "args": {"path": "README.md"}
                            }),
                        );
                        send_line(
                            &mut out,
                            &json!({
                                "type": "tool_execution_update",
                                "toolCallId": "call-1",
                                "toolName": "read",
                                "partialResult": {"content": [{"type": "text", "text": "part"}]}
                            }),
                        );
                        send_line(
                            &mut out,
                            &json!({
                                "type": "tool_execution_end",
                                "toolCallId": "call-1",
                                "toolName": "read",
                                "isError": false,
                                "result": {"content": [{"type": "text", "text": "done"}]}
                            }),
                        );
                        send_line(
                            &mut out,
                            &json!({
                                "type": "message_end",
                                "message": {
                                    "role": "assistant",
                                    "usage": {"input": 10, "output": 20}
                                }
                            }),
                        );
                        send_line(
                            &mut out,
                            &json!({"type": "agent_end", "messages": [], "willRetry": false}),
                        );
                        send_line(
                            &mut out,
                            &json!({"type": "agent_settled", "aborted": false}),
                        );
                    }
                    "tools-dedup" => {
                        send_line(
                            &mut out,
                            &json!({
                                "type": "response",
                                "id": id,
                                "command": "prompt",
                                "success": true,
                                "data": {"disposition": "started"}
                            }),
                        );
                        send_line(
                            &mut out,
                            &json!({
                                "type": "tool_execution_start",
                                "toolCallId": "call-2",
                                "toolName": "read",
                                "args": {"path": "README.md"}
                            }),
                        );
                        for partial in ["part", "partial"] {
                            send_line(
                                &mut out,
                                &json!({
                                    "type": "tool_execution_update",
                                    "toolCallId": "call-2",
                                    "toolName": "read",
                                    "partialResult": {"content": [{"type": "text", "text": partial}]}
                                }),
                            );
                        }
                        send_line(
                            &mut out,
                            &json!({
                                "type": "tool_execution_end",
                                "toolCallId": "call-2",
                                "toolName": "read",
                                "isError": false,
                                "result": {"content": [{"type": "text", "text": "partial"}]}
                            }),
                        );
                        send_line(
                            &mut out,
                            &json!({
                                "type": "tool_execution_start",
                                "toolCallId": "call-3",
                                "toolName": "write",
                                "args": {"path": "out.txt"}
                            }),
                        );
                        send_line(
                            &mut out,
                            &json!({
                                "type": "tool_execution_end",
                                "toolCallId": "call-3",
                                "toolName": "write",
                                "isError": true,
                                "result": {"content": [{"type": "text", "text": "boom"}]}
                            }),
                        );
                        send_line(
                            &mut out,
                            &json!({"type": "agent_end", "messages": [], "willRetry": false}),
                        );
                        send_line(
                            &mut out,
                            &json!({"type": "agent_settled", "aborted": false}),
                        );
                    }
                    "steer-active" => {
                        send_line(
                            &mut out,
                            &json!({
                                "type": "response",
                                "id": id,
                                "command": "prompt",
                                "success": true,
                                "data": {"disposition": "started"}
                            }),
                        );
                        let _ = fs::write(cwd.join("fixture-prompt-received"), "1");
                    }
                    _ => {
                        send_line(
                            &mut out,
                            &json!({
                                "type": "response",
                                "id": id,
                                "command": "prompt",
                                "success": true,
                                "data": {"disposition": "started"}
                            }),
                        );
                        send_line(&mut out, &json!({"type": "agent_start"}));
                        send_line(
                            &mut out,
                            &json!({
                                "type": "message_update",
                                "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": "Hello "}
                            }),
                        );
                        send_line(
                            &mut out,
                            &json!({
                                "type": "message_update",
                                "assistantMessageEvent": {"type": "thinking_delta", "contentIndex": 1, "delta": "think"}
                            }),
                        );
                        send_line(
                            &mut out,
                            &json!({
                                "type": "message_update",
                                "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": "world"}
                            }),
                        );
                        send_line(
                            &mut out,
                            &json!({"type": "agent_end", "messages": [], "willRetry": false}),
                        );
                        send_line(
                            &mut out,
                            &json!({"type": "agent_settled", "aborted": false}),
                        );
                    }
                }
            }
            "steer" => {
                let message = object.get("message").and_then(Value::as_str).unwrap_or("");
                append_line(
                    &cwd.join("fixture-steers.log"),
                    &json!({"message": message}).to_string(),
                );
                if scenario == "late-steer-reply" {
                    late_steer_a = Some(id);
                    continue;
                }
                send_line(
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
                    send_line(
                        &mut out,
                        &json!({
                            "type": "message_update",
                            "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": "steered"}
                        }),
                    );
                    send_line(
                        &mut out,
                        &json!({"type": "agent_end", "messages": [], "willRetry": false}),
                    );
                    send_line(
                        &mut out,
                        &json!({"type": "agent_settled", "aborted": false}),
                    );
                }
            }
            "abort" => {
                if scenario == "stale-abort-after-turn" {
                    late_abort_a = Some(id);
                    send_line(&mut out, &json!({"type": "agent_settled", "aborted": true}));
                } else if scenario == "cancel-late-reply" {
                    if late_abort_a.is_none() && late_prompt_count == 1 {
                        late_abort_a = Some(id);
                        send_line(&mut out, &json!({"type": "agent_settled", "aborted": true}));
                    } else {
                        let first = late_abort_a.take().expect("late abort A id");
                        send_line(
                            &mut out,
                            &json!({"type": "response", "id": first, "command": "abort", "success": true}),
                        );
                        send_line(
                            &mut out,
                            &json!({"type": "response", "id": id, "command": "abort", "success": true}),
                        );
                        send_line(&mut out, &json!({"type": "agent_settled", "aborted": true}));
                    }
                } else if duplicate_abort_mode {
                    duplicate_abort_mode = false;
                    send_line(
                        &mut out,
                        &json!({"type": "response", "id": id, "command": "abort", "success": true}),
                    );
                    send_line(
                        &mut out,
                        &json!({"type": "response", "id": id, "command": "abort", "success": true}),
                    );
                    send_line(&mut out, &json!({"type": "agent_settled", "aborted": true}));
                } else if wrong_abort_mode {
                    wrong_abort_mode = false;
                    send_line(
                        &mut out,
                        &json!({"type": "response", "id": "wrong-abort", "command": "abort", "success": true}),
                    );
                    send_line(&mut out, &json!({"type": "agent_settled", "aborted": true}));
                } else {
                    send_line(
                        &mut out,
                        &json!({"type": "response", "id": id, "command": "abort", "success": true}),
                    );
                    if cancel_mode {
                        cancel_mode = false;
                        send_line(&mut out, &json!({"type": "agent_settled", "aborted": true}));
                    }
                }
            }
            _ => send_line(
                &mut out,
                &json!({
                    "type": "response",
                    "id": id,
                    "command": kind,
                    "success": false,
                    "error": "unknown command"
                }),
            ),
        }
    }
    let _ = fs::write(cwd.join("fixture-eof"), "eof\n");
    let _ = out.flush();
    if scenario != "stalled-child" {
        close_stdout();
    }
    let _ = child;
    hang();
}

fn flag_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|arg| arg == flag)
        .and_then(|index| args.get(index + 1))
        .cloned()
}

fn close_stdout() {
    unsafe extern "C" {
        fn close(fd: i32) -> i32;
    }
    unsafe {
        close(1);
    }
}

fn hang() -> ! {
    loop {
        std::thread::sleep(std::time::Duration::from_secs(60));
    }
}

fn send_line(out: &mut impl Write, value: &Value) {
    let _ = out.write_all(value.to_string().as_bytes());
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

fn append_line(path: &std::path::Path, line: &str) {
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(line.as_bytes());
        let _ = file.write_all(b"\n");
    }
}
