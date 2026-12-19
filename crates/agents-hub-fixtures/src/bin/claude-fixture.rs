//! Deterministic fixture for the supervised Claude Code driver.
//!
//! Scenario selection is read from `fixture-scenario` in the isolated working
//! directory. The fixture never reads credentials or contacts a provider.

use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Write};
use std::process::{Child, Command, Stdio};

use serde_json::{Map, Value, json};

const SESSION_ID: &str = "00000000-0000-0000-0000-000000000001";

fn main() {
    let cwd = std::env::current_dir().expect("fixture cwd");
    let Ok(scenario) = fs::read_to_string(cwd.join("fixture-scenario")) else {
        let mut out = io::stdout().lock();
        send_line(
            &mut out,
            &json!({
                "type": "system",
                "subtype": "init",
                "cwd": cwd,
                "session_id": SESSION_ID
            }),
        );
        wait_on_stdin();
        return;
    };
    let scenario = scenario.trim().to_owned();
    let args: Vec<String> = std::env::args().collect();
    write_json(&cwd.join("fixture-args.json"), &json!(args));
    if let Some(index) = args.iter().position(|arg| arg == "--mcp-config")
        && let Some(path) = args.get(index + 1)
    {
        let contents = fs::read_to_string(path).expect("read mcp config file");
        let config: Value = serde_json::from_str(&contents).expect("parse mcp config file");
        write_json(&cwd.join("fixture-mcp-config.json"), &config);
    }
    let mut env_map = Map::new();
    for (key, value) in std::env::vars_os() {
        env_map.insert(
            key.to_string_lossy().into_owned(),
            Value::String(value.to_string_lossy().into_owned()),
        );
    }
    write_json(&cwd.join("fixture-env.json"), &Value::Object(env_map));

    let child: Option<Child> = if matches!(scenario.as_str(), "cancel" | "cancel-eof") {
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
    let _ = fs::write(
        cwd.join("fixture-pids"),
        format!(
            "{}\n",
            pids.iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        ),
    );

    let stdout = io::stdout();
    let mut out = stdout.lock();
    let stdin = io::stdin();
    let mut lines = stdin.lock().lines();
    let mut cancel_interrupted = false;
    loop {
        let line = match lines.next() {
            Some(Ok(line)) => line,
            _ => hang(),
        };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(parsed) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        match parsed.get("type").and_then(Value::as_str).unwrap_or("") {
            "user" => {
                append_line(&cwd.join("fixture-prompts.log"), &line);
                match scenario.as_str() {
                    "positive" => positive_turn(&mut out),
                    "stderr-flood" => {
                        let stderr = io::stderr();
                        let mut err = stderr.lock();
                        let block = vec![b'x'; 4096];
                        let mut written = 0_usize;
                        for _ in 0..48 {
                            if err.write_all(&block).is_ok() {
                                written += block.len();
                            }
                        }
                        let _ = err.flush();
                        let _ = fs::write(cwd.join("fixture-stderr-bytes"), written.to_string());
                        positive_turn(&mut out);
                    }
                    "cancel" | "cancel-held" if !cancel_interrupted => {
                        send_line(&mut out, &assistant_text("partial"));
                        wait_for_interrupt(&mut lines, &mut out, &cwd);
                        cancel_interrupted = true;
                    }
                    "cancel" | "cancel-held" => send_text_result(&mut out, "after-cancel"),
                    "cancel-silent" => {
                        send_line(&mut out, &assistant_text("partial"));
                        hang();
                    }
                    "cancel-eof" => {
                        send_line(&mut out, &assistant_text("partial"));
                        wait_for_interrupt_eof(&mut lines, &cwd);
                    }
                    "sentinel-malformed" => {
                        let _ = out.write_all(b"sentinel-secret-token /private/host\n");
                        let _ = out.flush();
                        hang();
                    }
                    "error-result" => send_line(
                        &mut out,
                        &json!({
                            "type": "result",
                            "subtype": "error_during_execution",
                            "is_error": true,
                            "duration_ms": 1,
                            "duration_api_ms": 1,
                            "num_turns": 1,
                            "session_id": SESSION_ID,
                            "total_cost_usd": 0.0
                        }),
                    ),
                    "malformed" => {
                        let _ = out.write_all(b"not-json\n");
                        let _ = out.flush();
                        hang();
                    }
                    "eof" => {
                        unsafe extern "C" {
                            fn close(fd: i32) -> i32;
                        }
                        unsafe {
                            close(1);
                        }
                        hang();
                    }
                    _ => send_text_result(&mut out, "reply"),
                }
            }
            "control_request"
                if parsed
                    .get("request")
                    .and_then(|value| value.get("subtype"))
                    .and_then(Value::as_str)
                    == Some("interrupt") =>
            {
                append_line(&cwd.join("fixture-interrupts.log"), &line);
                let request_id = parsed
                    .get("request_id")
                    .and_then(Value::as_str)
                    .unwrap_or("interrupt");
                send_line(
                    &mut out,
                    &json!({
                        "type": "control_response",
                        "response": {
                            "subtype": "success",
                            "request_id": request_id
                        }
                    }),
                );
                send_result(&mut out);
            }
            _ => {}
        }
    }
}

fn wait_for_interrupt_eof(lines: &mut io::Lines<io::StdinLock<'_>>, cwd: &std::path::Path) -> ! {
    loop {
        let line = match lines.next() {
            Some(Ok(line)) => line,
            _ => hang(),
        };
        let Ok(parsed) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if parsed.get("type").and_then(Value::as_str) != Some("control_request")
            || parsed
                .get("request")
                .and_then(|value| value.get("subtype"))
                .and_then(Value::as_str)
                != Some("interrupt")
        {
            continue;
        }
        append_line(&cwd.join("fixture-interrupts.log"), &line);
        unsafe extern "C" {
            fn close(fd: i32) -> i32;
        }
        unsafe {
            close(1);
        }
        hang();
    }
}

fn wait_for_interrupt(
    lines: &mut io::Lines<io::StdinLock<'_>>,
    out: &mut io::StdoutLock<'_>,
    cwd: &std::path::Path,
) {
    loop {
        let line = match lines.next() {
            Some(Ok(line)) => line,
            _ => hang(),
        };
        let Ok(parsed) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if parsed.get("type").and_then(Value::as_str) != Some("control_request")
            || parsed
                .get("request")
                .and_then(|value| value.get("subtype"))
                .and_then(Value::as_str)
                != Some("interrupt")
        {
            continue;
        }
        append_line(&cwd.join("fixture-interrupts.log"), &line);
        let request_id = parsed
            .get("request_id")
            .and_then(Value::as_str)
            .unwrap_or("interrupt");
        send_line(
            out,
            &json!({
                "type": "control_response",
                "response": {"subtype": "success", "request_id": request_id}
            }),
        );
        if cwd.join("hold-result").exists() {
            while !cwd.join("release-result").exists() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        send_result(out);
        return;
    }
}

fn positive_turn(out: &mut impl Write) {
    send_line(
        out,
        &json!({
            "type": "system",
            "subtype": "init",
            "session_id": SESSION_ID,
            "model": "fixture-model",
            "tools": [],
            "mcp_servers": []
        }),
    );
    send_line(
        out,
        &assistant(
            vec![json!({"type": "text", "text": "hello "})],
            Some(json!({"input_tokens": 2, "output_tokens": 1})),
        ),
    );
    send_line(
        out,
        &assistant(
            vec![
                json!({"type": "text", "text": "world"}),
                json!({"type": "thinking", "thinking": "because", "signature": "sig"}),
                json!({
                    "type": "tool_use",
                    "id": "toolu_1",
                    "name": "Bash",
                    "input": {"command": "echo hi"}
                }),
            ],
            Some(json!({"input_tokens": 2, "output_tokens": 2})),
        ),
    );
    send_line(
        out,
        &json!({
            "type": "user",
            "message": {
                "role": "user",
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": "toolu_1",
                    "content": "done"
                }]
            },
            "session_id": SESSION_ID
        }),
    );
    send_line(
        out,
        &json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "duration_ms": 1,
            "duration_api_ms": 1,
            "num_turns": 1,
            "session_id": SESSION_ID,
            "total_cost_usd": 0.0,
            "usage": {"input_tokens": 5, "output_tokens": 7}
        }),
    );
}

fn send_text_result(out: &mut impl Write, text: &str) {
    send_line(out, &assistant_text(text));
    send_result(out);
}

fn assistant_text(text: &str) -> Value {
    assistant(vec![json!({"type": "text", "text": text})], None)
}

fn assistant(content: Vec<Value>, usage: Option<Value>) -> Value {
    let mut message = json!({
        "id": "msg_fixture",
        "type": "message",
        "role": "assistant",
        "model": "fixture-model",
        "content": content
    });
    if let Some(usage) = usage {
        message["usage"] = usage;
    }
    json!({
        "type": "assistant",
        "message": message,
        "session_id": SESSION_ID
    })
}

fn send_result(out: &mut impl Write) {
    send_line(
        out,
        &json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "duration_ms": 1,
            "duration_api_ms": 1,
            "num_turns": 1,
            "session_id": SESSION_ID,
            "total_cost_usd": 0.0,
            "usage": {"input_tokens": 1, "output_tokens": 1}
        }),
    );
}

fn send_line(out: &mut impl Write, value: &Value) {
    let _ = out.write_all(value.to_string().as_bytes());
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

fn wait_on_stdin() {
    let stdin = io::stdin();
    let mut lines = stdin.lock().lines();
    loop {
        match lines.next() {
            Some(_) => {}
            _ => hang(),
        }
    }
}

fn hang() -> ! {
    loop {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

fn append_line(path: &std::path::Path, line: &str) {
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(line.as_bytes());
        let _ = file.write_all(b"\n");
        let _ = file.flush();
    }
}

fn write_json(path: &std::path::Path, value: &Value) {
    let _ = fs::write(path, value.to_string());
}
