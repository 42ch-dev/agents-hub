//! Deterministic DeepSeek Harness SDK fixture.
//!
//! Scenario selection is read from `fixture-scenario` in the isolated working
//! directory. Receipt files are created atomically with a monotonic landing
//! proof. The fixture never reads credentials or contacts a provider.

use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};

use serde_json::{Value, json};

const SESSION_ID: &str = "00000000-0000-0000-0000-000000000001";

fn main() {
    let cwd = std::env::current_dir().expect("fixture cwd");
    let Ok(scenario_text) = fs::read_to_string(cwd.join("fixture-scenario")) else {
        probe_loop();
        return;
    };
    let scenario = scenario_text.trim().to_owned();
    let attempt_dir = std::env::var("DSH_ATTEMPT_DIR").expect("attempt directory");
    let attempt_id = std::env::var("DSH_ATTEMPT_ID").expect("attempt id");
    let args: Vec<String> = std::env::args().collect();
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

    if scenario == "closed-before-ready" {
        write_json(
            &std::path::Path::new(&attempt_dir).join("dsh-closed.json"),
            &json!({}),
        );
    }
    match scenario.as_str() {
        "ready-before-poll" => publish_receipts(&attempt_dir, &attempt_id),
        "delayed-ready" => {
            let delayed_dir = attempt_dir.clone();
            let delayed_id = attempt_id.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(120));
                publish_receipts(&delayed_dir, &delayed_id);
            });
        }
        "server-only" => publish_receipt(
            &std::path::Path::new(&attempt_dir).join("mcp-ready.json"),
            &attempt_id,
        ),
        "client-only" => publish_receipt(
            &std::path::Path::new(&attempt_dir).join("dsh-ready.json"),
            &attempt_id,
        ),
        "wrong-attempt" => {
            publish_receipt(
                &std::path::Path::new(&attempt_dir).join("mcp-ready.json"),
                "foreign",
            );
            publish_receipt(
                &std::path::Path::new(&attempt_dir).join("dsh-ready.json"),
                "foreign",
            );
        }
        "wrong-server" => {
            let path = std::path::Path::new(&attempt_dir).join("mcp-ready.json");
            publish_receipt(&path, &attempt_id);
            mutate_receipt(&path, &json!({"serverName": "other"}));
            write_json(
                &std::path::Path::new(&attempt_dir).join("dsh-ready.json"),
                &receipt(&attempt_id),
            );
        }
        "wrong-protocol" => {
            let path = std::path::Path::new(&attempt_dir).join("mcp-ready.json");
            publish_receipt(&path, &attempt_id);
            mutate_receipt(&path, &json!({"protocolVersion": "old"}));
            write_json(
                &std::path::Path::new(&attempt_dir).join("dsh-ready.json"),
                &receipt(&attempt_id),
            );
        }
        "wrong-roster" => {
            let path = std::path::Path::new(&attempt_dir).join("mcp-ready.json");
            publish_receipt(&path, &attempt_id);
            mutate_receipt(&path, &json!({"tools": ["other"]}));
            write_json(
                &std::path::Path::new(&attempt_dir).join("dsh-ready.json"),
                &receipt(&attempt_id),
            );
        }
        "partial-receipt" => {
            write_json(
                &std::path::Path::new(&attempt_dir).join("mcp-ready.json"),
                &json!({"attemptId": attempt_id}),
            );
            write_json(
                &std::path::Path::new(&attempt_dir).join("dsh-ready.json"),
                &receipt(&attempt_id),
            );
        }
        "missing-landing" => {
            let path = std::path::Path::new(&attempt_dir).join("mcp-ready.json");
            publish_receipt(&path, &attempt_id);
            mutate_receipt(&path, &json!({"landedNs": null}));
            write_json(
                &std::path::Path::new(&attempt_dir).join("dsh-ready.json"),
                &receipt(&attempt_id),
            );
        }
        "late-receipt" => {
            let path = std::path::Path::new(&attempt_dir).join("mcp-ready.json");
            publish_receipt(&path, &attempt_id);
            let landed = receipt_after(&attempt_id, 16_000_000_000);
            mutate_receipt(&path, &json!({"landedNs": landed["landedNs"].clone()}));
            write_json(
                &std::path::Path::new(&attempt_dir).join("dsh-ready.json"),
                &receipt(&attempt_id),
            );
        }
        "closed-after-ready" => {
            publish_receipts(&attempt_dir, &attempt_id);
            write_json(
                &std::path::Path::new(&attempt_dir).join("dsh-closed.json"),
                &json!({}),
            );
        }
        "stalled-read" => publish_receipts(&attempt_dir, &attempt_id),
        "cancel-waiting" => {}
        _ => publish_receipts(&attempt_dir, &attempt_id),
    }

    if matches!(
        scenario.as_str(),
        "cancel-waiting"
            | "server-only"
            | "client-only"
            | "wrong-attempt"
            | "wrong-server"
            | "wrong-protocol"
            | "wrong-roster"
            | "partial-receipt"
            | "missing-landing"
            | "closed-before-ready"
            | "closed-after-ready"
    ) {
        wait_on_stdin();
        return;
    }

    let stdin = io::stdin();
    let mut lines = BufReader::new(stdin.lock()).lines();
    let stdout = io::stdout();
    let mut out = stdout.lock();
    let mut two_turn_prompts = 0_u32;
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
        match method {
            "initialize" => {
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
                    json!({"name": "deepseek-harness-sdk-runtime", "version": "0.2.4"})
                };
                respond(&mut out, &request, json!({"serverInfo": identity}));
                if scenario == "stalled-write" {
                    write_json(&cwd.join("fixture-initialized"), &json!({}));
                    hang();
                }
            }
            "session/prompt" => {
                append_line(&cwd.join("fixture-prompts.log"), &line);
                if scenario == "cancel-waiting" || scenario == "cancel-stream" {
                    write_json(
                        &std::path::Path::new(&attempt_dir).join("prompt-received"),
                        &json!({}),
                    );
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
                        json!({"sessionId": SESSION_ID, "event": json!({"type": "assistant/message", "data": {"message": {"content": [{"type": "text", "text": "early"}]}}})}),
                    );
                    notify(
                        &mut out,
                        "session.status",
                        json!({"sessionId": SESSION_ID, "status": "idle"}),
                    );
                }
                if scenario == "two-turns" {
                    two_turn_prompts += 1;
                    if two_turn_prompts == 2 {
                        // Release turn one's delayed idle only after prompt two is read.
                        notify(
                            &mut out,
                            "session.status",
                            json!({"sessionId": SESSION_ID, "status": "idle"}),
                        );
                    }
                    let text = if two_turn_prompts == 1 {
                        "first-turn"
                    } else {
                        "second-turn"
                    };
                    notify(
                        &mut out,
                        "session.event",
                        json!({"sessionId": SESSION_ID, "event": json!({"type": "assistant/message", "data": {"message": {"content": [{"type": "text", "text": text}]}}})}),
                    );
                    notify(
                        &mut out,
                        "session.event",
                        json!({"sessionId": SESSION_ID, "event": json!({"type": "turn/end", "data": {"reason": {"kind": "completed"}}})}),
                    );
                }
                respond(&mut out, &request, json!({"messageId": "msg-1"}));
                if scenario == "late-response-id" {
                    send_line(
                        &mut out,
                        &json!({"jsonrpc": "2.0", "id": 999, "result": {}}),
                    );
                    hang();
                }
                if scenario == "silent-after-receipt" {
                    write_json(&cwd.join("fixture-prompt-ack"), &json!({}));
                    hang();
                }
                match scenario.as_str() {
                    "two-turns" => {}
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
                            json!({"sessionId": SESSION_ID, "event": json!({"type": 7})}),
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
                    _ => positive_turn(&mut out),
                }
            }
            _ => {}
        }
    }
}

fn receipt(attempt_id: &str) -> Value {
    receipt_after(attempt_id, 0)
}

fn receipt_after(attempt_id: &str, extra_ns: i128) -> Value {
    let now = agents_hub::dsh_monotonic_ns();
    let launch = std::env::var("DSH_LAUNCH_MONO_NS")
        .ok()
        .and_then(|value| value.parse::<i128>().ok())
        .unwrap_or(now);
    json!({"attemptId": attempt_id, "serverName": "factory", "protocolVersion": "2025-11-25",
        "tools": ["escalate_to_human"], "landedNs": ((now - launch).max(0) + extra_ns).to_string()})
}

fn publish_receipts(dir: &str, attempt_id: &str) {
    publish_receipt(
        &std::path::Path::new(dir).join("mcp-ready.json"),
        attempt_id,
    );
    publish_receipt(
        &std::path::Path::new(dir).join("dsh-ready.json"),
        attempt_id,
    );
}

fn publish_receipt(path: &std::path::Path, attempt_id: &str) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let temporary = path.with_extension("tmp");
    write_json(&temporary, &receipt(attempt_id));
    let _ = fs::rename(&temporary, path);
}

fn mutate_receipt(path: &std::path::Path, patch: &Value) {
    let mut receipt: Value =
        serde_json::from_slice(&fs::read(path).expect("read receipt")).expect("receipt");
    for (key, value) in patch.as_object().expect("patch") {
        if value.is_null() {
            receipt.as_object_mut().expect("receipt object").remove(key);
        } else {
            receipt
                .as_object_mut()
                .expect("receipt object")
                .insert(key.clone(), value.clone());
        }
    }
    write_json(path, &receipt);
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

fn positive_turn(out: &mut impl Write) {
    notify(
        out,
        "session.event",
        json!({"sessionId": SESSION_ID, "event": json!({"type": "assistant/message", "data": {"message": {"content": [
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
        json!({"sessionId": SESSION_ID, "status": "idle"}),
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
                json!({"serverInfo": {"name": "deepseek-harness-sdk-runtime", "version": "0.2.4"}}),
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
