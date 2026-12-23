//! Deterministic fixture for the supervised `omp --mode rpc` PureReasoning driver.
//!
//! Scenario selection is read by the fixture from `fixture-scenario` in the
//! caller directory beside its private run directory. The shipped driver never
//! reads or copies that test input. The fixture never reads credentials or
//! contacts a provider.

use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Map, Value, json};

static NEXT_CHUNK_ID: AtomicU64 = AtomicU64::new(1);

struct Consent {
    provider: String,
    model_id: String,
    api: String,
    base_url: String,
}

fn main() {
    run();
}

fn run() {
    let args: Vec<String> = std::env::args().collect();
    let cwd = std::env::current_dir().expect("fixture cwd");
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let observe_home = home
        .as_deref()
        .filter(|home| *home != cwd.as_path() && home.join("fixture-scenario").exists());
    let scenario_path = [
        Some(cwd.join("fixture-scenario")),
        cwd.parent().map(|parent| parent.join("fixture-scenario")),
        home.as_ref().map(|home| home.join("fixture-scenario")),
    ]
    .into_iter()
    .flatten()
    .find(|path| path.exists());
    let scenario = scenario_path
        .and_then(|path| fs::read_to_string(path).ok())
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|exe| fs::read_to_string(exe.with_extension("scenario")).ok())
        })
        .map(|value| value.trim().to_owned())
        .unwrap_or_else(|| "positive".to_owned());
    write_json_observed(&cwd, observe_home, "fixture-args.json", &json!(args));
    let mut env_map = Map::new();
    for (key, value) in std::env::vars_os() {
        env_map.insert(
            key.to_string_lossy().into_owned(),
            Value::String(value.to_string_lossy().into_owned()),
        );
    }
    write_json_observed(
        &cwd,
        observe_home,
        "fixture-env.json",
        &Value::Object(env_map),
    );

    let mut pids = vec![std::process::id()];
    let child: Option<Child> = if matches!(scenario.as_str(), "cancel" | "child") {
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
    if let Some(child) = child.as_ref() {
        pids.push(child.id());
    }
    let pids_text = pids
        .iter()
        .map(|pid| pid.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let pids_content = format!("{pids_text}\n");
    let _ = fs::write(cwd.join("fixture-pids"), &pids_content);
    if let Some(home) = observe_home {
        let _ = fs::write(home.join("fixture-pids"), &pids_content);
    }

    if scenario == "timeout-ready" {
        hang();
    }
    if scenario == "eof" {
        // Close the read end of the driver's pipe without exiting, so reclaim
        // observes a live process tree rather than an already-exited group.
        unsafe extern "C" {
            fn close(fd: i32) -> i32;
        }
        unsafe {
            close(1);
        }
        hang();
    }

    let stdout = io::stdout();
    let mut out = stdout.lock();
    if scenario == "unexpected-ready" {
        send_line(
            &mut out,
            &json!({"type": "ready", "supportedProtocolVersions": [2]}),
        );
        send_line(
            &mut out,
            &json!({"type": "ready", "supportedProtocolVersions": [2]}),
        );
    } else {
        send_frame(
            &mut out,
            &scenario,
            &json!({"type": "ready", "supportedProtocolVersions": [2]}),
        );
    }
    if scenario == "malformed" {
        let _ = out.write_all(b"not-json\n");
        let _ = out.flush();
        hang();
    }
    if scenario == "oversized-line" {
        let padding = "a".repeat(1024 * 1024 + 16);
        let line = json!({"type": "pad", "data": padding}).to_string();
        let _ = out.write_all(line.as_bytes());
        let _ = out.write_all(b"\n");
        let _ = out.flush();
        hang();
    }

    let consent = parse_consent(&args, &cwd);
    let stdin = io::stdin();
    let mut lines = stdin.lock().lines();
    loop {
        let line = match lines.next() {
            Some(Ok(line)) => line,
            // Stay alive after stdin EOF so the supervisor reclaim ladder sees a
            // live process tree instead of a gap where the leader already exited.
            _ => hang(),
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
            "negotiate_protocol" => match scenario.as_str() {
                "wrong-id" => send_frame(
                    &mut out,
                    &scenario,
                    &json!({"type": "response", "id": "wrong-id", "success": true}),
                ),
                "unexpected-response" => send_frame(
                    &mut out,
                    &scenario,
                    &json!({
                        "type": "prompt_result",
                        "id": id,
                        "status": "completed",
                        "sessionSettled": true
                    }),
                ),
                "success-false" => send_frame(
                    &mut out,
                    &scenario,
                    &json!({"type": "response", "id": id, "success": false}),
                ),
                _ => {
                    send_frame(
                        &mut out,
                        &scenario,
                        &json!({"type": "response", "id": id, "success": true, "data": {}}),
                    );
                    if scenario == "fallback" {
                        send_frame(
                            &mut out,
                            &scenario,
                            &json!({"type": "retry_fallback_applied"}),
                        );
                    }
                }
            },
            "set_fast_mode" | "set_auto_compaction" => {
                if scenario == "timeout-command" {
                    continue;
                }
                send_frame(
                    &mut out,
                    &scenario,
                    &json!({
                        "type": "response",
                        "id": id,
                        "success": true,
                        "data": {"enabled": false}
                    }),
                );
            }
            "clear_context" => send_frame(
                &mut out,
                &scenario,
                &json!({"type": "response", "id": id, "success": true, "data": {}}),
            ),
            "get_state" => {
                let response = if scenario == "state-missing" {
                    json!({"type": "response", "id": id, "success": true})
                } else {
                    json!({
                        "type": "response",
                        "id": id,
                        "success": true,
                        "data": state_for(&scenario, &consent)
                    })
                };
                send_frame(&mut out, &scenario, &response);
            }
            "get_available_models" => {
                let response = json!({
                    "type": "response",
                    "id": id,
                    "success": true,
                    "data": models_for(&scenario, &consent)
                });
                send_frame(&mut out, &scenario, &response);
                if scenario == "stalled-write" {
                    write_json(&cwd.join("fixture-prelude-done"), &json!({}));
                    hang();
                }
            }
            "prompt" => {
                append_observed(&cwd, observe_home, "fixture-prompts.log", &line);
                // Keep the run dir observable briefly so zero/one-write tests can
                // inspect it before failure reclaim removes the directory.
                std::thread::sleep(Duration::from_millis(25));
                match scenario.as_str() {
                    "cancel" => hang(),
                    "timeout-result" => {
                        send_frame(
                            &mut out,
                            &scenario,
                            &json!({
                                "type": "response",
                                "id": id,
                                "success": true,
                                "data": {"agentInvoked": true}
                            }),
                        );
                        hang();
                    }
                    "slow-turn-45s" => {
                        send_frame(
                            &mut out,
                            &scenario,
                            &json!({
                                "type": "response",
                                "id": id,
                                "success": true,
                                "data": {"agentInvoked": true}
                            }),
                        );
                        std::thread::sleep(Duration::from_secs(45));
                        send_frame(
                            &mut out,
                            &scenario,
                            &message_end(&consent.provider, &consent.model_id, None, None),
                        );
                        send_prompt_result(&mut out, &scenario, &id, true);
                    }
                    "prompt-rejected" => send_frame(
                        &mut out,
                        &scenario,
                        &json!({"type": "response", "id": id, "success": false}),
                    ),
                    "agent-not-invoked" => send_frame(
                        &mut out,
                        &scenario,
                        &json!({
                            "type": "response",
                            "id": id,
                            "success": true,
                            "data": {"agentInvoked": false}
                        }),
                    ),
                    _ => {
                        send_frame(
                            &mut out,
                            &scenario,
                            &json!({
                                "type": "response",
                                "id": id,
                                "success": true,
                                "data": {"agentInvoked": true}
                            }),
                        );
                        match scenario.as_str() {
                            "assistant-mismatch" => {
                                send_frame(
                                    &mut out,
                                    &scenario,
                                    &message_end(&consent.provider, "other-model", None, None),
                                );
                                send_prompt_result(&mut out, &scenario, &id, true);
                            }
                            "assistant-upstream-mismatch" => {
                                send_frame(
                                    &mut out,
                                    &scenario,
                                    &message_end(
                                        &consent.provider,
                                        &consent.model_id,
                                        Some("other-provider"),
                                        None,
                                    ),
                                );
                                send_prompt_result(&mut out, &scenario, &id, true);
                            }
                            "assistant-missing" => {
                                send_prompt_result(&mut out, &scenario, &id, true);
                            }
                            "result-failed" => {
                                send_frame(
                                    &mut out,
                                    &scenario,
                                    &message_end(&consent.provider, &consent.model_id, None, None),
                                );
                                send_frame(
                                    &mut out,
                                    &scenario,
                                    &json!({
                                        "type": "prompt_result",
                                        "id": id,
                                        "status": "failed",
                                        "sessionSettled": true
                                    }),
                                );
                            }
                            "result-unsettled" => {
                                send_frame(
                                    &mut out,
                                    &scenario,
                                    &message_end(&consent.provider, &consent.model_id, None, None),
                                );
                                send_frame(
                                    &mut out,
                                    &scenario,
                                    &json!({
                                        "type": "prompt_result",
                                        "id": id,
                                        "status": "completed",
                                        "sessionSettled": false
                                    }),
                                );
                            }
                            "streaming-usage" => {
                                send_frame(
                                    &mut out,
                                    &scenario,
                                    &json!({
                                        "type": "message_update",
                                        "assistantMessageEvent": {
                                            "type": "thinking_delta",
                                            "delta": "plan-"
                                        }
                                    }),
                                );
                                send_frame(
                                    &mut out,
                                    &scenario,
                                    &json!({
                                        "type": "message_update",
                                        "assistantMessageEvent": {
                                            "type": "text_delta",
                                            "delta": "hel"
                                        }
                                    }),
                                );
                                send_frame(
                                    &mut out,
                                    &scenario,
                                    &json!({
                                        "type": "message_update",
                                        "assistantMessageEvent": {
                                            "type": "text_delta",
                                            "delta": "lo"
                                        }
                                    }),
                                );
                                send_frame(
                                    &mut out,
                                    &scenario,
                                    &message_end_with_usage(
                                        &consent.provider,
                                        &consent.model_id,
                                        7,
                                        13,
                                    ),
                                );
                                send_prompt_result(&mut out, &scenario, &id, true);
                            }
                            _ => {
                                send_frame(
                                    &mut out,
                                    &scenario,
                                    &message_end(&consent.provider, &consent.model_id, None, None),
                                );
                                send_prompt_result(&mut out, &scenario, &id, true);
                            }
                        }
                    }
                }
            }
            "get_last_assistant_text" => {
                if scenario == "last-text-missing" {
                    send_frame(
                        &mut out,
                        &scenario,
                        &json!({"type": "response", "id": id, "success": true, "data": {}}),
                    );
                } else {
                    send_frame(
                        &mut out,
                        &scenario,
                        &json!({
                            "type": "response",
                            "id": id,
                            "success": true,
                            "data": {"text": "assistant-ok"}
                        }),
                    );
                }
            }
            _ => {}
        }
    }
}

fn hang() -> ! {
    loop {
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn send_prompt_result(out: &mut impl Write, scenario: &str, id: &Value, settled: bool) {
    send_frame(
        out,
        scenario,
        &json!({
            "type": "prompt_result",
            "id": id,
            "status": "completed",
            "sessionSettled": settled
        }),
    );
}

fn message_end_with_usage(provider: &str, model: &str, input: u64, output: u64) -> Value {
    json!({
        "type": "message_end",
        "message": {
            "role": "assistant",
            "provider": provider,
            "model": model,
            "usage": {"input": input, "output": output}
        }
    })
}

fn message_end(
    provider: &str,
    model: &str,
    upstream_provider: Option<&str>,
    upstream_model: Option<&str>,
) -> Value {
    let mut message = Map::new();
    message.insert("role".to_owned(), Value::String("assistant".to_owned()));
    message.insert("provider".to_owned(), Value::String(provider.to_owned()));
    message.insert("model".to_owned(), Value::String(model.to_owned()));
    if let Some(value) = upstream_provider {
        message.insert(
            "upstreamProvider".to_owned(),
            Value::String(value.to_owned()),
        );
    }
    if let Some(value) = upstream_model {
        message.insert("upstreamModel".to_owned(), Value::String(value.to_owned()));
    }
    json!({"type": "message_end", "message": Value::Object(message)})
}

fn model_json(consent: &Consent) -> Value {
    json!({
        "provider": consent.provider,
        "id": consent.model_id,
        "api": consent.api,
        "baseUrl": consent.base_url
    })
}

fn model_with(
    consent: &Consent,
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

fn state_for(scenario: &str, consent: &Consent) -> Value {
    let mut state = json!({
        "systemPrompt": [],
        "dumpTools": [],
        "messageCount": 0,
        "model": model_json(consent)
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
                model_with(consent, None, None, Some("https://:443")),
            );
        }
        "model-invalid-bracketed-host" => {
            object.insert(
                "model".to_owned(),
                model_with(consent, None, None, Some("https://[:::]")),
            );
        }
        "destination-changed" => {
            object.insert(
                "model".to_owned(),
                model_with(consent, Some("other-model"), None, None),
            );
        }
        "upstream-changed" => {
            object.insert(
                "model".to_owned(),
                model_with(consent, None, Some("other-api"), None),
            );
        }
        _ => {}
    }
    state
}

const KEY_48: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUV";

fn models_for(scenario: &str, consent: &Consent) -> Value {
    match scenario {
        "models-catalog" => json!({"models": [
            {"provider": "alpha", "id": "a1", "api": "openai-completions", "baseUrl": "https://alpha.example/v1"},
            {"provider": "alpha", "id": "a2", "api": "responses", "baseUrl": "http://127.0.0.1:8080/v1"},
            {"provider": "alpha", "id": "", "api": "responses", "baseUrl": "https://alpha.example/v1"},
            {"provider": "", "id": "blank-provider", "api": "responses", "baseUrl": "https://blank.example/v1"},
            {"provider": "alpha", "id": "no-api", "api": "", "baseUrl": "https://alpha.example/v1"},
            {"provider": "alpha", "id": "userinfo", "api": "responses", "baseUrl": "https://user:pass@alpha.example/v1"},
            {"provider": "alpha", "id": "bad-url", "api": "responses", "baseUrl": "https://:443"},
            {"provider": "gamma", "id": "g1", "api": "openai-completions", "baseUrl": "http://127.0.0.1:43117/v1"}
        ]}),
        "models-malicious" => json!({"models": [
            {"provider": "alpha", "id": "safe-model", "api": "openai-completions", "baseUrl": "https://alpha.example/v1"},
            {"provider": "alpha", "id": "openai/gpt-5", "api": "openai-completions", "baseUrl": "https://models.example/api/v1"},
            {"provider": "alpha", "id": "query-url", "api": "responses", "baseUrl": "https://gateway.example/v1?api_key=secret"},
            {"provider": "alpha", "id": "fragment-url", "api": "responses", "baseUrl": "https://gateway.example/v1#token=secret"},
            {"provider": "alpha", "id": "file-url", "api": "responses", "baseUrl": "file://localhost/Users/alice/models"},
            {"provider": "alpha", "id": "userinfo-url", "api": "responses", "baseUrl": "https://user:pass@gateway.example/v1"},
            {"provider": "alpha", "id": "/Users/alice/private-model", "api": "responses", "baseUrl": "https://alpha.example/v1"},
            {"provider": "/Users/alice", "id": "path-provider", "api": "responses", "baseUrl": "https://alpha.example/v1"},
            {"provider": "../escape", "id": "traversal-provider", "api": "responses", "baseUrl": "https://alpha.example/v1"},
            {"provider": "alpha", "id": "credential-api", "api": "api_key=secret", "baseUrl": "https://alpha.example/v1"},
            {"provider": "alpha", "id": "key-path", "api": "responses", "baseUrl": format!("https://gateway.example/api_key/{KEY_48}/v1")},
            {"provider": "alpha", "id": "secret-path", "api": "responses", "baseUrl": "https://gateway.example/secret/v1"},
            {"provider": "alpha", "id": "token-path", "api": "responses", "baseUrl": "https://gateway.example/v1/token"},
            {"provider": "alpha", "id": KEY_48, "api": "responses", "baseUrl": "https://alpha.example/v1"},
            {"provider": "alpha", "id": format!("sk-proj-{KEY_48}"), "api": "responses", "baseUrl": "https://alpha.example/v1"},
            {"provider": "alpha", "id": "prefixed-api", "api": format!("sk-proj-{KEY_48}"), "baseUrl": "https://alpha.example/v1"},
            {"provider": "alpha", "id": "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.payload", "api": "responses", "baseUrl": "https://alpha.example/v1"},
            {"provider": "api_key", "id": "credential-provider", "api": "responses", "baseUrl": "https://alpha.example/v1"},
            {"provider": KEY_48, "id": "key-provider", "api": "responses", "baseUrl": "https://alpha.example/v1"},
            {"provider": "beta", "id": "https://gateway.example/v1?api_key=secret", "api": "responses", "baseUrl": "https://beta.example/v1"},
            {"provider": "beta", "id": "user:pass@gateway.example", "api": "responses", "baseUrl": "https://beta.example/v1"},
            {"provider": "beta", "id": "llama3:8b", "api": "openai-completions", "baseUrl": "http://[::1]:8080/v1"}
        ]}),
        "models-missing" => json!({}),
        "models-empty" => json!({"models": []}),
        "models-two" => json!({"models": [model_json(consent), model_json(consent)]}),
        "models-unreadable" => json!({"models": [{
            "provider": consent.provider,
            "id": consent.model_id,
            "baseUrl": consent.base_url
        }]}),
        "models-invalid-url" => {
            json!({"models": [model_with(consent, None, None, Some("https://:443"))]})
        }
        "model-list-differs" | "destination-changed" => {
            json!({"models": [model_with(consent, Some("other-model"), None, None)]})
        }
        "upstream-changed" => {
            json!({"models": [model_with(consent, None, Some("other-api"), None)]})
        }
        _ => json!({"models": [model_json(consent)]}),
    }
}

fn parse_consent(args: &[String], cwd: &std::path::Path) -> Consent {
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
    Consent {
        provider,
        model_id,
        api,
        base_url,
    }
}

fn send_frame(out: &mut impl Write, scenario: &str, value: &Value) {
    let text = value.to_string();
    if scenario == "positive-chunked" {
        let bytes = text.as_bytes();
        let split = bytes.len() / 2;
        let chunk_id = format!("chunk-{}", NEXT_CHUNK_ID.fetch_add(1, Ordering::Relaxed));
        let total = bytes.len();
        send_line(
            out,
            &json!({
                "type": "rpc_chunk",
                "chunkId": chunk_id,
                "index": 0,
                "count": 2,
                "byteLength": total,
                "data": encode_base64(&bytes[..split])
            }),
        );
        send_line(
            out,
            &json!({
                "type": "rpc_chunk",
                "chunkId": chunk_id,
                "index": 1,
                "count": 2,
                "byteLength": total,
                "data": encode_base64(&bytes[split..])
            }),
        );
        return;
    }
    send_line(out, value);
}

fn send_line(out: &mut impl Write, value: &Value) {
    let _ = out.write_all(value.to_string().as_bytes());
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

fn append_line(path: &Path, line: &str) {
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(line.as_bytes());
        let _ = file.write_all(b"\n");
        let _ = file.flush();
    }
}

fn append_observed(cwd: &Path, home: Option<&Path>, name: &str, line: &str) {
    append_line(&cwd.join(name), line);
    if let Some(home) = home.filter(|home| *home != cwd) {
        append_line(&home.join(name), line);
    }
}

fn write_json(path: &Path, value: &Value) {
    let _ = fs::write(path, value.to_string());
}

fn write_json_observed(cwd: &Path, home: Option<&Path>, name: &str, value: &Value) {
    write_json(&cwd.join(name), value);
    if let Some(home) = home.filter(|home| *home != cwd) {
        write_json(&home.join(name), value);
    }
}

fn encode_base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(ALPHABET[(b0 >> 2) as usize] as char);
        out.push(ALPHABET[(((b0 & 0b11) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[(((b1 & 0b1111) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(b2 & 0b111111) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}
