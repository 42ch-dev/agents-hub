//! Deterministic DeepSeek Harness SDK fixture.
//!
//! Scenario selection is read from `fixture-scenario` in the isolated working
//! directory. The fixture never reads credentials or contacts a provider.

use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};

use serde_json::{Value, json};

const SESSION_ID: &str = "00000000-0000-0000-0000-000000000001";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|arg| arg == "--dump-config") {
        let mut out = io::stdout().lock();
        let _ = out.write_all(
            br#"- id: llm
  name: '@deepseek-ai/dsh-llm'
  config: {}
- id: agent-default-model
  name: '@deepseek-ai/dsh-agent-default-model'
  config:
    provider: deepseek-official
    model: deepseek-flash
- id: trailing-plugin
  name: '@deepseek-ai/dsh-other'
  config:
    provider: wrong-provider
    model: wrong-model
"#,
        );
        let _ = out.flush();
        return;
    }
    let cwd = std::env::current_dir().expect("fixture cwd");
    let Ok(scenario_text) = fs::read_to_string(cwd.join("fixture-scenario")) else {
        probe_loop();
        return;
    };
    let scenario = scenario_text.trim().to_owned();
    write_json(&cwd.join("fixture-args.json"), &json!(args));
    let mut env = serde_json::Map::new();
    for (key, value) in std::env::vars_os() {
        env.insert(
            key.to_string_lossy().into_owned(),
            Value::String(value.to_string_lossy().into_owned()),
        );
    }
    write_json(&cwd.join("fixture-env.json"), &Value::Object(env));

    let child: Option<Child> = if scenario.starts_with("cancel") {
        Command::new("/bin/sleep")
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()
    } else {
        None
    };
    let mut pids = vec![std::process::id()];
    if let Some(child) = child.as_ref() {
        pids.push(child.id());
    }
    fs::write(
        cwd.join("fixture-pids"),
        pids.iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .expect("pids");
    drop(child);

    if scenario == "cancel-waiting" {
        let stdin = io::stdin();
        let mut lines = BufReader::new(stdin.lock()).lines();
        while let Some(Ok(line)) = lines.next() {
            let Ok(request) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if request.get("method").and_then(Value::as_str) == Some("initialize") {
                write_json(
                    &cwd.join("fixture-init.json"),
                    request.get("params").unwrap_or(&Value::Null),
                );
            }
        }
        return;
    }

    let stdin = io::stdin();
    let mut lines = BufReader::new(stdin.lock()).lines();
    let stdout = io::stdout();
    let mut out = stdout.lock();
    let mut prompt_count = 0_u32;
    loop {
        let line = match lines.next() {
            Some(Ok(line)) => line,
            _ => hang(),
        };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(request) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let method = request.get("method").and_then(Value::as_str).unwrap_or("");
        if !method.is_empty() {
            append_line(&cwd.join("fixture-methods.log"), method);
        }
        match method {
            "initialize" => {
                write_json(
                    &cwd.join("fixture-init.json"),
                    request.get("params").unwrap_or(&Value::Null),
                );
                if scenario == "sentinel-error" {
                    send_line(
                        &mut out,
                        &json!({
                            "jsonrpc": "2.0",
                            "id": request.get("id"),
                            "error": {"code": -32603, "message": "sentinel-secret-token /private/host"}
                        }),
                    );
                    hang();
                }
                if scenario == "rate-limit-error" {
                    send_line(
                        &mut out,
                        &json!({
                            "jsonrpc": "2.0",
                            "id": request.get("id"),
                            "error": {
                                "code": -32000,
                                "message": "429 Too Many Requests: rate limit exceeded for API_KEY=sk-live-secret path=/private/host"
                            }
                        }),
                    );
                    hang();
                }
                if scenario == "init-events" {
                    notify(
                        &mut out,
                        "session.event",
                        json!({"sessionId": SESSION_ID, "event": json!({"type": "assistant/message", "data": {"message": {"content": [{"type": "text", "text": "init-noise"}]}}})}),
                    );
                }
                let identity = if scenario == "wrong-identity" {
                    json!({"name": "other", "version": "1"})
                } else {
                    json!({"name": "deepseek-harness-sdk-runtime", "version": "fixture"})
                };
                respond(&mut out, &request, json!({"serverInfo": identity}));
                if scenario == "stalled-write" {
                    write_json(&cwd.join("fixture-initialized"), &json!({}));
                    hang();
                }
            }
            "session/resume" => {
                write_json(
                    &cwd.join("fixture-resume.json"),
                    request.get("params").unwrap_or(&Value::Null),
                );
                if scenario == "reject-resume" {
                    send_line(
                        &mut out,
                        &json!({
                            "jsonrpc": "2.0",
                            "id": request.get("id"),
                            "error": {"code": -32603, "message": "sentinel-secret-token /private/host"}
                        }),
                    );
                    continue;
                }
                respond(&mut out, &request, json!({}));
            }
            "session/prompt" => {
                append_line(&cwd.join("fixture-prompts.log"), &line);
                let session_id = request
                    .pointer("/params/sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or(SESSION_ID);
                prompt_count += 1;
                let message_id = format!("msg-{prompt_count}");
                if scenario == "steer-active" {
                    if prompt_count == 1 {
                        respond(&mut out, &request, json!({"messageId": message_id}));
                        write_json(&cwd.join("fixture-prompt-received"), &json!({}));
                        continue;
                    }
                    if prompt_count == 2 {
                        respond(&mut out, &request, json!({"messageId": message_id}));
                        inbox_receipt(&mut out, session_id, "msg-1");
                        notify(
                            &mut out,
                            "session.event",
                            json!({"sessionId": session_id, "event": json!({"type": "assistant/message", "data": {"message": {"content": [{"type": "text", "text": "steered"}]}}})}),
                        );
                        notify(
                            &mut out,
                            "session.event",
                            json!({"sessionId": session_id, "event": json!({"type": "turn/end", "data": {"reason": {"kind": "completed"}}})}),
                        );
                        continue;
                    }
                }
                if scenario == "cancel-waiting" || scenario == "cancel-stream" {
                    write_json(&cwd.join("prompt-received"), &json!({}));
                    wait_on_stdin();
                }
                if scenario == "wrong-response-id" {
                    send_line(
                        &mut out,
                        &json!({"jsonrpc": "2.0", "id": "wrong-id", "result": {"messageId": "msg-1"}}),
                    );
                    hang();
                }
                if scenario == "early-events" {
                    notify(
                        &mut out,
                        "session.event",
                        json!({"sessionId": session_id, "event": json!({"type": "assistant/message", "data": {"message": {"content": [{"type": "text", "text": "early"}]}}})}),
                    );
                    notify(
                        &mut out,
                        "session.status",
                        json!({"sessionId": session_id, "status": "idle"}),
                    );
                }
                if scenario == "two-turns" && prompt_count == 2 {
                    // Release turn one's delayed receipt and idle only after prompt two is read.
                    inbox_receipt(&mut out, session_id, "msg-1");
                    notify(
                        &mut out,
                        "session.status",
                        json!({"sessionId": session_id, "status": "idle"}),
                    );
                }
                respond(&mut out, &request, json!({"messageId": message_id}));
                if scenario == "early-events" {
                    inbox_receipt(&mut out, session_id, &message_id);
                    notify(
                        &mut out,
                        "session.event",
                        json!({"sessionId": session_id, "event": json!({"type": "assistant/message", "data": {"message": {"content": [{"type": "text", "text": "after-receipt"}]}}})}),
                    );
                    notify(
                        &mut out,
                        "session.status",
                        json!({"sessionId": session_id, "status": "idle"}),
                    );
                    continue;
                }
                if scenario == "two-turns" {
                    inbox_receipt(&mut out, session_id, &message_id);
                    let text = if prompt_count == 1 {
                        "first-turn"
                    } else {
                        "second-turn"
                    };
                    notify(
                        &mut out,
                        "session.event",
                        json!({"sessionId": session_id, "event": json!({"type": "assistant/message", "data": {"message": {"content": [{"type": "text", "text": text}]}}})}),
                    );
                    notify(
                        &mut out,
                        "session.event",
                        json!({"sessionId": session_id, "event": json!({"type": "turn/end", "data": {"reason": {"kind": "completed"}}})}),
                    );
                    continue;
                }
                if scenario == "late-response-id" {
                    send_line(
                        &mut out,
                        &json!({"jsonrpc": "2.0", "id": 999, "result": {}}),
                    );
                    hang();
                }
                if scenario == "silent-after-receipt" {
                    inbox_receipt(&mut out, session_id, &message_id);
                    write_json(&cwd.join("fixture-prompt-ack"), &json!({}));
                    hang();
                }
                if scenario == "wrong-receipt" {
                    inbox_receipt(&mut out, session_id, "prior-turn");
                    notify(
                        &mut out,
                        "session.event",
                        json!({"sessionId": session_id, "event": json!({"type": "assistant/message", "data": {"message": {"content": [{"type": "text", "text": "stale"}]}}})}),
                    );
                    notify(
                        &mut out,
                        "session.event",
                        json!({"sessionId": session_id, "event": json!({"type": "turn/end", "data": {"reason": {"kind": "completed"}}})}),
                    );
                    hang();
                }
                if scenario == "slow-turn-45s" {
                    std::thread::sleep(std::time::Duration::from_secs(45));
                    positive_turn(&mut out, session_id, &message_id);
                    continue;
                }
                if scenario == "hang-turn" {
                    hang();
                }
                match scenario.as_str() {
                    "two-turns" | "early-events" | "wrong-receipt" => {}
                    "eof" => {
                        unsafe extern "C" {
                            fn close(fd: i32) -> i32;
                        }
                        unsafe {
                            close(1);
                        }
                        hang();
                    }
                    "wrong-event-shape" => {
                        notify(
                            &mut out,
                            "session.event",
                            json!({"sessionId": session_id, "event": json!({"type": 7})}),
                        );
                    }
                    "stalled-read" => {
                        notify(
                            &mut out,
                            "session.event",
                            json!({"sessionId": "foreign", "event": json!({"type": "assistant/message", "data": {"message": {"content": []}}})}),
                        );
                    }
                    "wrong-prompt-shape" => {
                        respond(&mut out, &request, json!({"messageId": 7}));
                        hang();
                    }
                    "malformed" => {
                        let _ = out.write_all(b"not-json\n");
                        let _ = out.flush();
                        hang();
                    }
                    "malformed-frame" => {
                        send_line(
                            &mut out,
                            &json!({"jsonrpc": "2.0", "id": request.get("id"), "result": {"messageId": "msg-1"}, "error": {"code": -32603, "message": "ambiguous"}}),
                        );
                        hang();
                    }
                    _ => positive_turn(&mut out, session_id, &message_id),
                }
            }
            _ => {}
        }
    }
}

fn respond(out: &mut impl Write, request: &Value, result: Value) {
    send_line(
        out,
        &json!({"jsonrpc": "2.0", "id": request.get("id"), "result": result}),
    );
}

fn notify(out: &mut impl Write, method: &str, params: Value) {
    send_line(
        out,
        &json!({"jsonrpc": "2.0", "method": method, "params": params}),
    );
}

fn inbox_receipt(out: &mut impl Write, session_id: &str, message_id: &str) {
    notify(
        out,
        "session.event",
        json!({"sessionId": session_id, "event": json!({"type": "agent/inbox/spliced", "data": {"inserted": [{"id": message_id}]}})}),
    );
}

fn positive_turn(out: &mut impl Write, session_id: &str, message_id: &str) {
    inbox_receipt(out, session_id, message_id);
    notify(
        out,
        "session.event",
        json!({"sessionId": session_id, "event": json!({"type": "assistant/message", "data": {"message": {"content": [
            json!({"type": "text", "text": "hello "}),
            json!({"type": "text", "text": "world"}),
            json!({"type": "reasoning", "text": "because"}),
            json!({"type": "tool-call", "id": "tool-1", "name": "escalate_to_human", "arguments": "{\"reason\":\"fixture\"}"}),
            json!({"type": "tool-result", "toolCallId": "tool-1", "content": [{"type": "text", "text": "done"}]})
        ]}}})}),
    );
    notify(
        out,
        "session.status",
        json!({"sessionId": session_id, "status": "idle"}),
    );
}

fn send_line(out: &mut impl Write, value: &Value) {
    let _ = writeln!(out, "{value}");
    let _ = out.flush();
}

fn probe_loop() {
    let stdin = io::stdin();
    let mut lines = BufReader::new(stdin.lock()).lines();
    let stdout = io::stdout();
    let mut out = stdout.lock();
    while let Some(Ok(line)) = lines.next() {
        if let Ok(request) = serde_json::from_str::<Value>(&line)
            && request.get("method").and_then(Value::as_str) == Some("initialize")
        {
            respond(
                &mut out,
                &request,
                json!({"serverInfo": {"name": "deepseek-harness-sdk-runtime", "version": "fixture"}}),
            );
        }
    }
}

fn wait_on_stdin() {
    let mut input = String::new();
    let _ = io::stdin().read_to_string(&mut input);
}

fn hang() -> ! {
    loop {
        std::thread::sleep(std::time::Duration::from_secs(3600));
    }
}

fn append_line(path: &std::path::Path, line: &str) {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .expect("append");
    let _ = writeln!(file, "{line}");
}

fn write_json(path: &std::path::Path, value: &Value) {
    let _ = fs::write(path, value.to_string());
}
