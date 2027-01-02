//! Integration tests for `agents-hub serve` (NDJSON JSON-RPC 2.0 daemon).

#![cfg(unix)]

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_agents-hub")
}

fn mock_acp() -> String {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mock-acp");
    path.to_str().expect("utf8 fixture path").to_owned()
}

fn untrusted_codex_dir() -> (tempfile::TempDir, String) {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("codex");
    std::fs::write(&path, b"#!/bin/sh\n").expect("write fixture");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o777)).expect("chmod");
    let dir_arg = dir.path().to_str().expect("utf-8 tempdir").to_owned();
    (dir, dir_arg)
}

fn assert_no_host_leak(text: &str, extra: &str) {
    assert!(!text.contains(extra), "output leaked {extra}: {text}");
    if let Some(home) = std::env::var_os("HOME") {
        let home = home.to_string_lossy();
        if !home.is_empty() {
            assert!(!text.contains(&*home), "output leaked home path: {text}");
        }
    }
}

const CANARY_ENV_VALUE: &str = "env-leak-canary-123456";

const R5_NUM_SECRET_CANARY: &str = "73910482";

fn canary_path() -> String {
    ["", "Users", "fake-victim-9f27", ".ssh", "id_rsa"].join("/")
}

fn key_canary_path() -> String {
    ["", "Users", "canary-r5-victim-7719", ".ssh", "id_rsa"].join("/")
}

fn canary_token() -> String {
    ["sk", "-", "leakcanary123456789"].concat()
}

const SHORT_SECRET_TOKEN_CANARY: &str = "abc123";

const SHORT_PASSWORD_CANARY: &str = "hunter2";

const VAR_TMP_CANARY: &str = "/var/tmp/secret-tmp-file";

fn custom_tmpdir() -> String {
    ["", "var", "custom-tmpdir-4f2a"].join("/")
}

fn assert_no_canaries(label: &str, text: &str, path: &str, token: &str) {
    let tmp = custom_tmpdir();
    let tmp_file = format!("{tmp}/custom-tmp-file");
    let key_path = key_canary_path();
    for canary in [
        path,
        key_path.as_str(),
        token,
        CANARY_ENV_VALUE,
        R5_NUM_SECRET_CANARY,
        SHORT_SECRET_TOKEN_CANARY,
        SHORT_PASSWORD_CANARY,
        VAR_TMP_CANARY,
        tmp.as_str(),
        tmp_file.as_str(),
    ] {
        assert!(
            !text.contains(canary),
            "{label} leaked canary {canary}: {text}"
        );
    }
}

fn process_exists(pid: i32) -> bool {
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    // SAFETY: signal 0 only probes whether the pid exists.
    unsafe { kill(pid, 0) == 0 }
}

fn wait_process_gone(pid: i32) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while process_exists(pid) {
        if Instant::now() >= deadline {
            panic!("mock-acp child {pid} is still alive");
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn wait_for_pid_file(path: &std::path::Path) -> i32 {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(text) = std::fs::read_to_string(path)
            && let Ok(pid) = text.trim().parse::<i32>()
        {
            return pid;
        }
        if Instant::now() >= deadline {
            panic!("mock pid file was not written");
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn signal(pid: i32, sig: i32) {
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    // SAFETY: the target is the child process this test spawned.
    unsafe {
        kill(pid, sig);
    }
}

struct Serve {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: Receiver<Value>,
    inbox: VecDeque<Value>,
    reader: Option<JoinHandle<()>>,
    raw_stdout: Arc<Mutex<String>>,
    stderr: Arc<Mutex<String>>,
    stderr_reader: Option<JoinHandle<()>>,
    next_id: u64,
}

impl Serve {
    fn spawn(extra_env: &[(&str, &str)]) -> Self {
        let mut command = Command::new(bin());
        command
            .arg("serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in extra_env {
            command.env(key, value);
        }
        let mut child = command.spawn().expect("spawn agents-hub serve");
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let (tx, rx) = mpsc::channel();
        let raw_stdout = Arc::new(Mutex::new(String::new()));
        let raw_clone = Arc::clone(&raw_stdout);
        let reader = thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                {
                    let mut raw = raw_clone.lock().expect("raw stdout lock");
                    raw.push_str(&line);
                    raw.push('\n');
                }
                let value: Value = serde_json::from_str(&line)
                    .unwrap_or_else(|_| panic!("non-JSON stdout line: {line}"));
                if tx.send(value).is_err() {
                    break;
                }
            }
        });
        let stderr = Arc::new(Mutex::new(String::new()));
        let stderr_pipe = child.stderr.take().expect("piped stderr");
        let stderr_clone = Arc::clone(&stderr);
        let stderr_reader = thread::spawn(move || {
            let mut text = stderr_clone.lock().expect("stderr lock");
            for line in BufReader::new(stderr_pipe).lines().map_while(Result::ok) {
                text.push_str(&line);
                text.push('\n');
            }
        });
        Self {
            child,
            stdin: Some(stdin),
            rx,
            inbox: VecDeque::new(),
            reader: Some(reader),
            raw_stdout,
            stderr,
            stderr_reader: Some(stderr_reader),
            next_id: 0,
        }
    }

    fn pid(&self) -> i32 {
        self.child.id() as i32
    }

    fn raw_stdout(&self) -> String {
        self.raw_stdout.lock().expect("raw stdout lock").clone()
    }

    fn send(&mut self, value: &Value) {
        self.send_line(&serde_json::to_string(value).expect("serialize message"));
    }

    fn send_line(&mut self, line: &str) {
        let stdin = self.stdin.as_mut().expect("stdin open");
        writeln!(stdin, "{line}").expect("write line");
        stdin.flush().expect("flush stdin");
    }

    fn next_message(&mut self, timeout: Duration) -> Value {
        if let Some(message) = self.inbox.pop_front() {
            return message;
        }
        self.rx
            .recv_timeout(timeout)
            .unwrap_or_else(|_| panic!("timed out waiting for serve output"))
    }

    fn wait_for(&mut self, timeout: Duration, predicate: impl Fn(&Value) -> bool) -> Value {
        let mut skipped = VecDeque::new();
        let deadline = Instant::now() + timeout;
        loop {
            let message = if let Some(message) = self.inbox.pop_front() {
                message
            } else {
                let remaining = deadline
                    .checked_duration_since(Instant::now())
                    .expect("timed out waiting for message");
                match self.rx.recv_timeout(remaining) {
                    Ok(message) => message,
                    Err(_) => panic!("timed out waiting for message"),
                }
            };
            if predicate(&message) {
                while let Some(skipped) = skipped.pop_back() {
                    self.inbox.push_front(skipped);
                }
                return message;
            }
            skipped.push_back(message);
        }
    }

    fn wait_response(&mut self, id: &Value, timeout: Duration) -> Value {
        self.wait_for(timeout, |message| {
            message.get("id") == Some(id)
                && (message.get("result").is_some() || message.get("error").is_some())
        })
    }

    fn start_call(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }));
        json!(id)
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.start_call(method, params);
        self.wait_response(&id, Duration::from_secs(15))
    }

    fn respond(&mut self, id: &Value, result: Value) {
        self.send(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    fn frames(&self, session_id: &str) -> Vec<Value> {
        self.inbox
            .iter()
            .filter(|message| {
                message.get("method") == Some(&json!("session/frame"))
                    && message["params"]["sessionId"] == json!(session_id)
            })
            .map(|message| message["params"]["frame"].clone())
            .collect()
    }

    fn register_mock(&mut self, id: &str, mode: Option<&str>) -> String {
        let fixture = mock_acp();
        let argv: Vec<&str> = mode.into_iter().collect();
        let response = self.call(
            "hub/registerAcpAgent",
            json!({"id": id, "program": fixture, "argv": argv}),
        );
        let result = response
            .get("result")
            .unwrap_or_else(|| panic!("register failed: {response}"));
        let runtime = result["handle"]
            .as_str()
            .expect("runtime handle")
            .to_owned();
        assert!(runtime.starts_with("rt-"), "{response}");
        assert_eq!(result["entry"], id);
        assert_no_host_leak(&response.to_string(), &fixture);
        runtime
    }

    fn open_mock_session(&mut self, runtime: &str, extra: Value) -> String {
        let mut params = json!({"runtime": runtime});
        if let (Some(object), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
            for (key, value) in extra {
                object.insert(key.clone(), value.clone());
            }
        }
        let response = self.call("session/open", params);
        let result = response
            .get("result")
            .unwrap_or_else(|| panic!("open failed: {response}"));
        result["sessionId"].as_str().expect("session id").to_owned()
    }

    fn finish(self, timeout: Duration) -> (ExitStatus, Vec<Value>, String) {
        self.finish_inner(timeout, true)
    }

    fn finish_open_stdin(self, timeout: Duration) -> (ExitStatus, Vec<Value>, String) {
        self.finish_inner(timeout, false)
    }

    fn finish_inner(
        mut self,
        timeout: Duration,
        close_stdin: bool,
    ) -> (ExitStatus, Vec<Value>, String) {
        if close_stdin {
            drop(self.stdin.take());
        }
        let deadline = Instant::now() + timeout;
        let status = loop {
            match self.child.try_wait().expect("try_wait") {
                Some(status) => break status,
                None => {
                    if Instant::now() >= deadline {
                        let _ = self.child.kill();
                        panic!("agents-hub serve did not exit within {timeout:?}");
                    }
                    thread::sleep(Duration::from_millis(20));
                }
            }
        };
        drop(self.stdin.take());
        if let Some(reader) = self.reader.take() {
            reader.join().expect("stdout reader");
        }
        if let Some(handle) = self.stderr_reader.take() {
            handle.join().expect("stderr reader");
        }
        let mut messages: Vec<Value> = self.inbox.drain(..).collect();
        while let Ok(message) = self.rx.try_recv() {
            messages.push(message);
        }
        let stderr = self.stderr.lock().expect("stderr lock").clone();
        (status, messages, stderr)
    }
}

fn error_code(message: &Value) -> i64 {
    message["error"]["code"]
        .as_i64()
        .unwrap_or_else(|| panic!("missing error code: {message}"))
}

#[test]
fn serve_round_trips_all_hub_methods() {
    let (_dir, dir_arg) = untrusted_codex_dir();
    let fixture = mock_acp();
    let mut serve = Serve::spawn(&[]);

    let discover = serve.call(
        "hub/discover",
        json!({"loginShell": false, "extraDirs": [dir_arg]}),
    );
    let result = &discover["result"];
    let entries = result["entries"].as_array().expect("entries array");
    let codex = entries
        .iter()
        .find(|entry| entry["entry"] == "codex")
        .expect("codex entry");
    assert_eq!(codex["status"], "untrusted");
    assert_eq!(codex["trustFailureReason"], "world_writable");
    assert_eq!(codex["runtime"], Value::Null);
    assert!(codex["adaptation"]["profileBindings"].is_array());
    assert!(
        result["untrusted"]
            .as_array()
            .expect("untrusted")
            .iter()
            .any(|entry| entry == "codex")
    );
    assert!(result["runtimes"].is_array());
    assert_no_host_leak(&discover.to_string(), &dir_arg);

    let doctor = serve.call(
        "hub/doctor",
        json!({"entry": "codex", "extraDirs": [dir_arg]}),
    );
    let report = &doctor["result"];
    assert_eq!(report["entries"].as_array().expect("entries").len(), 1);
    assert_eq!(report["entries"][0]["entry"], "codex");
    assert_eq!(report["entries"][0]["status"], "untrusted");
    assert_eq!(
        report["entries"][0]["trust_failure_reason"],
        "world_writable"
    );
    assert!(report["entries"][0]["fix_hint"].is_string());
    assert_eq!(report["entries"][0]["runtime"], Value::Null);
    assert_no_host_leak(&doctor.to_string(), &dir_arg);

    let find = serve.call(
        "hub/findRuntime",
        json!({"entry": "codex", "extraDirs": [dir_arg]}),
    );
    assert_eq!(find["result"], Value::Null);

    let runtime = serve.register_mock("mock-hub", Some("ok"));

    let inspect = serve.call(
        "hub/inspectProfile",
        json!({"runtime": runtime, "profile": "agentic"}),
    );
    let row = &inspect["result"];
    assert_eq!(row["binding"], "acp");
    assert_eq!(row["profile"], "agentic");
    assert_eq!(row["status"], "ready");
    assert_eq!(row["driver"], "acp");
    assert!(row["supportsInteractiveApproval"].is_boolean());

    let probe = serve.call(
        "hub/probeFor",
        json!({"runtime": runtime, "profile": "agentic"}),
    );
    let probe_result = &probe["result"];
    assert_eq!(probe_result["runtime"]["handle"], runtime);
    assert_eq!(probe_result["runtime"]["entry"], "mock-hub");
    assert_eq!(probe_result["driver"], "acp");
    assert_eq!(probe_result["profile"], "agentic");
    assert_eq!(probe_result["negotiated"]["streaming"], true);
    assert!(probe_result["hostAuth"].is_string());

    // A registered custom ACP runtime has no catalog binding, so listModels
    // returns the sanitized UNSUPPORTED refusal instead of leaking host detail.
    let models = serve.call("hub/listModels", json!({"runtime": runtime}));
    assert_eq!(error_code(&models), -32000);
    assert_eq!(models["error"]["data"]["refusal"], "UNSUPPORTED");
    assert_no_host_leak(&models.to_string(), &fixture);

    let close_all = serve.call("hub/closeAll", json!({}));
    assert_eq!(close_all["result"]["reclaim"]["class"], "reclaimed");

    let (status, _messages, stderr) = serve.finish(Duration::from_secs(10));
    assert!(status.success(), "stderr: {stderr}");
}

#[test]
fn serve_round_trips_all_session_methods() {
    let fixture = mock_acp();
    let mut serve = Serve::spawn(&[]);
    let runtime = serve.register_mock("mock-session", Some("ok"));

    let open = serve.call(
        "session/open",
        json!({"runtime": runtime, "profile": "agentic", "permission": "deny-all"}),
    );
    let open_result = &open["result"];
    let session_id = open_result["sessionId"]
        .as_str()
        .expect("session id")
        .to_owned();
    assert!(session_id.starts_with("sess-"));
    assert_eq!(open_result["profile"], "agentic");
    assert_eq!(open_result["permission"], "deny-all");
    assert_eq!(open_result["capabilities"]["streaming"], true);
    assert_no_host_leak(&open.to_string(), &fixture);

    let advertised = serve.call("session/advertisedModels", json!({"session": session_id}));
    let models = advertised["result"].as_array().expect("advertised models");
    assert!(
        models.iter().any(|model| model["modelId"] == "mock-model"),
        "models: {advertised}"
    );

    let current = serve.call("session/currentModel", json!({"session": session_id}));
    assert_eq!(current["result"]["modelId"], "mock-model");

    let set_model = serve.call(
        "session/setModel",
        json!({"session": session_id, "model": "mock-model-2"}),
    );
    assert_eq!(set_model["result"], json!({}));
    let current = serve.call("session/currentModel", json!({"session": session_id}));
    assert_eq!(current["result"]["modelId"], "mock-model-2");

    let turn = serve.call(
        "session/turn",
        json!({"session": session_id, "prompt": "Reply with OK"}),
    );
    // Wire shape: `stop` is a plain string, not an NSHM tagged object.
    assert_eq!(turn["result"]["stop"], "end_turn", "turn: {turn}");
    assert!(turn["result"]["stop"].is_string(), "turn: {turn}");
    assert_eq!(turn["result"]["usage"]["context_window_used"], 1200);
    let frames = serve.frames(&session_id);
    assert!(
        frames
            .iter()
            .any(|frame| frame["kind"] == "text" && frame["delta"] == "OK"),
        "frames: {frames:?}"
    );
    assert!(
        frames
            .iter()
            .any(|frame| frame["kind"] == "usage" && frame["usage"]["context_window_used"] == 1200),
        "frames: {frames:?}"
    );
    // Wire shape: `session/frame` frames do not carry an NSHM `seq` field.
    assert!(
        frames.iter().all(|frame| frame.get("seq").is_none()),
        "frames must not carry seq: {frames:?}"
    );

    // ACP does not implement mid-turn steering; either success or the sanitized
    // UNSUPPORTED refusal is a valid round-trip answer.
    let steer = serve.call(
        "session/steer",
        json!({"session": session_id, "prompt": "steer"}),
    );
    if let Some(error) = steer.get("error") {
        assert_eq!(error["code"], -32000);
        assert_eq!(error["data"]["refusal"], "UNSUPPORTED");
    } else {
        assert_eq!(steer["result"], json!({}));
    }

    let cancel = serve.call("session/cancel", json!({"session": session_id}));
    assert_eq!(error_code(&cancel), -32000, "{cancel}");
    assert_eq!(
        cancel["error"]["data"]["refusal"], "INVALID_INPUT",
        "{cancel}"
    );

    let close = serve.call("session/close", json!({"session": session_id}));
    assert_eq!(close["result"]["reclaim"]["class"], "reclaimed");

    let closed = serve.call("session/cancel", json!({"session": session_id}));
    assert_eq!(error_code(&closed), -32602);

    let (status, _messages, stderr) = serve.finish(Duration::from_secs(10));
    assert!(status.success(), "stderr: {stderr}");
}

#[test]
fn serve_session_rejects_non_agentic_open_and_unsupported_turn_fields() {
    let fixture = mock_acp();
    let mut serve = Serve::spawn(&[]);
    let runtime = serve.register_mock("mock-profile-guard", Some("ok"));

    for profile in ["pure_reasoning", "structured_shot"] {
        let open = serve.call(
            "session/open",
            json!({"runtime": runtime, "profile": profile}),
        );
        assert_eq!(error_code(&open), -32000, "profile {profile}: {open}");
        assert_eq!(
            open["error"]["message"], "capability not supported",
            "{open}"
        );
        assert_eq!(open["error"]["data"]["refusal"], "UNSUPPORTED", "{open}");
        assert!(
            open["error"]["data"].get("stage").is_none(),
            "non-agentic refusal must come from the CLI before opening: {open}"
        );
        assert_no_host_leak(&open.to_string(), &fixture);
    }

    let invalid = serve.call(
        "session/open",
        json!({"runtime": runtime, "profile": "bogus"}),
    );
    assert_eq!(error_code(&invalid), -32602, "{invalid}");
    assert_eq!(invalid["error"]["message"], "invalid profile", "{invalid}");

    let session_id = serve.open_mock_session(&runtime, json!({"profile": "agentic"}));
    for profile in ["pure_reasoning", "structured_shot"] {
        let turn = serve.call(
            "session/turn",
            json!({"session": session_id, "prompt": "Reply with OK", "profile": profile}),
        );
        assert_eq!(error_code(&turn), -32000, "turn profile {profile}: {turn}");
        assert_eq!(
            turn["error"]["message"], "capability not supported",
            "turn profile {profile}: {turn}"
        );
        assert_eq!(
            turn["error"]["data"]["refusal"], "UNSUPPORTED",
            "turn profile {profile}: {turn}"
        );
        assert!(
            turn["error"]["data"].get("stage").is_none(),
            "turn profile refusal must be CLI-side: {turn}"
        );
        assert_no_host_leak(&turn.to_string(), &fixture);
    }
    for bad in [json!("bogus"), json!(42), json!(null), json!({})] {
        let turn = serve.call(
            "session/turn",
            json!({"session": session_id, "prompt": "Reply with OK", "profile": bad}),
        );
        assert_eq!(error_code(&turn), -32602, "bad turn profile {bad}: {turn}");
        assert_eq!(turn["error"]["message"], "invalid profile", "{turn}");
    }
    for params in [
        json!({"session": session_id, "prompt": "Reply with OK"}),
        json!({"session": session_id, "prompt": "Reply with OK", "profile": "agentic"}),
    ] {
        let turn = serve.call("session/turn", params);
        assert_eq!(turn["result"]["stop"], "end_turn", "turn: {turn}");
    }
    for (field, value) in [
        ("instructions", json!("be brief")),
        ("outputSchema", json!({"type": "object"})),
        ("consent", json!({"destination": "example"})),
    ] {
        let mut params = json!({"session": session_id, "prompt": "Reply with OK"});
        params[field] = value;
        let turn = serve.call("session/turn", params);
        assert_eq!(error_code(&turn), -32602, "{field}: {turn}");
        assert_eq!(
            turn["error"]["message"], "unsupported turn parameter",
            "{field}: {turn}"
        );
    }

    let close = serve.call("session/close", json!({"session": session_id}));
    assert_eq!(close["result"]["reclaim"]["class"], "reclaimed");
    let (status, _messages, stderr) = serve.finish(Duration::from_secs(10));
    assert!(status.success(), "stderr: {stderr}");
}

#[test]
fn serve_cancel_interrupts_running_turn_concurrently() {
    let mut serve = Serve::spawn(&[]);
    let runtime = serve.register_mock("mock-hang", Some("hang"));
    let session_id = serve.open_mock_session(&runtime, json!({}));

    let turn_id = serve.start_call(
        "session/turn",
        json!({"session": session_id, "prompt": "wait"}),
    );
    serve.wait_for(Duration::from_secs(10), |message| {
        message.get("method") == Some(&json!("session/frame"))
            && message["params"]["frame"]["delta"]
                .as_str()
                .is_some_and(|delta| !delta.is_empty())
    });
    let cancel = serve.call("session/cancel", json!({"session": session_id}));
    assert_eq!(cancel["result"], json!({}));
    let turn = serve.wait_response(&turn_id, Duration::from_secs(10));
    assert_eq!(turn["result"]["stop"], "cancelled", "turn: {turn}");

    let close = serve.call("session/close", json!({"session": session_id}));
    assert_eq!(close["result"]["reclaim"]["class"], "reclaimed");
    let (status, _messages, stderr) = serve.finish(Duration::from_secs(10));
    assert!(status.success(), "stderr: {stderr}");
}

#[test]
fn serve_approval_allow_and_deny_paths() {
    let fixture = mock_acp();
    let mut serve = Serve::spawn(&[]);
    let runtime = serve.register_mock("mock-approval", Some("permission"));
    let session_id = serve.open_mock_session(
        &runtime,
        json!({"permission": "interactive", "approvalTimeoutMs": 5000}),
    );

    // Server->client keeps kernel `ApprovalRequest` options (`decision` is a
    // plain string); responses accept both plain strings and NSHM tagged shapes.
    for (decision, expected_delta) in [
        (json!("allow_once"), "approved"),
        (json!("deny_once"), "denied"),
        (json!({"kind": "allow_once"}), "approved"),
        (json!({"kind": "deny_once"}), "denied"),
    ] {
        let turn_id = serve.start_call(
            "session/turn",
            json!({"session": session_id, "prompt": "Use the tool"}),
        );
        let approval = serve.wait_for(Duration::from_secs(10), |message| {
            message.get("method") == Some(&json!("session/approval_request"))
        });
        assert_eq!(approval["params"]["sessionId"], session_id);
        let request = &approval["params"]["request"];
        assert_eq!(request["id"], "mock-call-1");
        assert_eq!(request["kind"], "tool_call");
        assert!(request["title"].is_string());
        let options = request["options"].as_array().expect("options");
        assert!(
            options
                .iter()
                .any(|option| option["decision"] == "allow_once"),
            "options: {options:?}"
        );
        assert_no_host_leak(&approval.to_string(), &fixture);
        let approval_id = approval["id"].clone();
        assert!(
            approval_id
                .as_str()
                .is_some_and(|id| id.starts_with("approval-")),
            "approval id: {approval_id}"
        );
        serve.respond(&approval_id, decision);
        let turn = serve.wait_response(&turn_id, Duration::from_secs(10));
        assert_eq!(turn["result"]["stop"], "end_turn", "turn: {turn}");
        assert!(
            serve
                .frames(&session_id)
                .iter()
                .any(|frame| frame["kind"] == "text" && frame["delta"] == expected_delta),
            "frames: {:?}",
            serve.frames(&session_id)
        );
    }

    let close = serve.call("session/close", json!({"session": session_id}));
    assert_eq!(close["result"]["reclaim"]["class"], "reclaimed");
    let (status, _messages, stderr) = serve.finish(Duration::from_secs(10));
    assert!(status.success(), "stderr: {stderr}");
}

#[test]
fn serve_approval_fail_closed_on_timeout_error_and_malformed() {
    let mut serve = Serve::spawn(&[]);
    let runtime = serve.register_mock("mock-fail-closed", Some("permission"));

    // Timeout: no client response must end in a deny, never an allow.
    let timeout_session = serve.open_mock_session(
        &runtime,
        json!({"permission": "interactive", "approvalTimeoutMs": 150}),
    );
    let turn_id = serve.start_call(
        "session/turn",
        json!({"session": timeout_session, "prompt": "Use the tool"}),
    );
    serve.wait_for(Duration::from_secs(10), |message| {
        message.get("method") == Some(&json!("session/approval_request"))
    });
    let turn = serve.wait_response(&turn_id, Duration::from_secs(10));
    assert_eq!(turn["result"]["stop"], "end_turn", "turn: {turn}");
    let frames = serve.frames(&timeout_session);
    assert!(
        frames
            .iter()
            .any(|frame| frame["kind"] == "text" && frame["delta"] == "denied"),
        "frames: {frames:?}"
    );
    assert!(
        !frames
            .iter()
            .any(|frame| frame["kind"] == "text" && frame["delta"] == "approved"),
        "frames: {frames:?}"
    );
    serve.call("session/close", json!({"session": timeout_session}));

    // Error response and malformed result both fail closed.
    for (label, is_error) in [("error", true), ("malformed", false)] {
        let session_id = serve.open_mock_session(
            &runtime,
            json!({"permission": "interactive", "approvalTimeoutMs": 5000}),
        );
        let turn_id = serve.start_call(
            "session/turn",
            json!({"session": session_id, "prompt": "Use the tool"}),
        );
        let approval = serve.wait_for(Duration::from_secs(10), |message| {
            message.get("method") == Some(&json!("session/approval_request"))
        });
        let approval_id = approval["id"].clone();
        if is_error {
            serve.send(&json!({
                "jsonrpc": "2.0",
                "id": approval_id,
                "error": {"code": -32000, "message": "denied by client"},
            }));
        } else {
            serve.respond(&approval_id, json!(12345));
        }
        let turn = serve.wait_response(&turn_id, Duration::from_secs(10));
        assert_eq!(turn["result"]["stop"], "end_turn", "{label} turn: {turn}");
        let frames = serve.frames(&session_id);
        assert!(
            frames
                .iter()
                .any(|frame| frame["kind"] == "text" && frame["delta"] == "denied"),
            "{label} frames: {frames:?}"
        );
        assert!(
            !frames
                .iter()
                .any(|frame| frame["kind"] == "text" && frame["delta"] == "approved"),
            "{label} frames: {frames:?}"
        );
        serve.call("session/close", json!({"session": session_id}));
    }

    let (status, _messages, stderr) = serve.finish(Duration::from_secs(10));
    assert!(status.success(), "stderr: {stderr}");
}

#[test]
fn serve_stdin_eof_closes_all_reclaims_child_and_emits_hub_closed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let pid_file = dir.path().join("mock.pid");
    let pid_arg = pid_file.to_str().expect("pid path").to_owned();
    let mut serve = Serve::spawn(&[("MOCK_ACP_PID_FILE", &pid_arg)]);
    let runtime = serve.register_mock("mock-eof", Some("ok"));
    let session_id = serve.open_mock_session(&runtime, json!({}));

    let turn = serve.call(
        "session/turn",
        json!({"session": session_id, "prompt": "Reply with OK"}),
    );
    assert_eq!(turn["result"]["stop"], "end_turn", "turn: {turn}");
    let pid: i32 = std::fs::read_to_string(&pid_file)
        .expect("pid file written")
        .trim()
        .parse()
        .expect("pid integer");
    assert!(process_exists(pid), "mock-acp should be running before EOF");

    let (status, messages, stderr) = serve.finish(Duration::from_secs(15));
    assert!(status.success(), "stderr: {stderr}");
    let closed = messages
        .iter()
        .rev()
        .find(|message| message.get("method") == Some(&json!("hub/closed")))
        .expect("hub/closed notification");
    assert_eq!(closed["params"]["reclaim"]["class"], "reclaimed");
    assert_eq!(messages.last(), Some(closed), "hub/closed must be last");
    wait_process_gone(pid);
}

#[test]
fn serve_eof_during_approval_fails_closed_and_reclaims() {
    let dir = tempfile::tempdir().expect("tempdir");
    let pid_file = dir.path().join("mock.pid");
    let pid_arg = pid_file.to_str().expect("pid path").to_owned();
    let mut serve = Serve::spawn(&[("MOCK_ACP_PID_FILE", &pid_arg)]);
    let runtime = serve.register_mock("mock-eof-approval", Some("permission"));
    let session_id = serve.open_mock_session(
        &runtime,
        json!({"permission": "interactive", "approvalTimeoutMs": 300_000}),
    );
    let _turn_id = serve.start_call(
        "session/turn",
        json!({"session": session_id, "prompt": "Use the tool"}),
    );
    serve.wait_for(Duration::from_secs(10), |message| {
        message.get("method") == Some(&json!("session/approval_request"))
    });
    let pid: i32 = std::fs::read_to_string(&pid_file)
        .expect("pid file written")
        .trim()
        .parse()
        .expect("pid integer");

    let (status, messages, stderr) = serve.finish(Duration::from_secs(15));
    assert!(status.success(), "stderr: {stderr}");
    let text = serde_json::to_string(&messages).expect("serialize messages");
    assert!(
        !text.contains("\"delta\":\"approved\""),
        "approval failed open: {text}"
    );
    assert!(
        messages
            .iter()
            .any(|message| message.get("method") == Some(&json!("hub/closed"))),
        "missing hub/closed: {text}"
    );
    wait_process_gone(pid);
}

#[test]
fn serve_sigint_and_sigterm_with_open_stdin_close_all_and_emit_hub_closed() {
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    for signal in [2, 15] {
        let dir = tempfile::tempdir().expect("tempdir");
        let pid_file = dir.path().join("mock.pid");
        let pid_arg = pid_file.to_str().expect("pid path").to_owned();
        let mut serve = Serve::spawn(&[("MOCK_ACP_PID_FILE", &pid_arg)]);
        let runtime = serve.register_mock("mock-signal", Some("hang"));
        let session_id = serve.open_mock_session(&runtime, json!({}));
        let _turn_id = serve.start_call(
            "session/turn",
            json!({"session": session_id, "prompt": "wait"}),
        );
        serve.wait_for(Duration::from_secs(10), |message| {
            message.get("method") == Some(&json!("session/frame"))
                && message["params"]["frame"]["delta"]
                    .as_str()
                    .is_some_and(|delta| !delta.is_empty())
        });
        let pid: i32 = std::fs::read_to_string(&pid_file)
            .expect("pid file written")
            .trim()
            .parse()
            .expect("pid integer");
        let serve_pid = serve.pid();
        // SAFETY: the target is the child process this test spawned.
        unsafe {
            kill(serve_pid, signal);
        }
        let (status, messages, stderr) = serve.finish_open_stdin(Duration::from_secs(2));
        assert!(status.success(), "signal {signal} stderr: {stderr}");
        let closed = messages
            .iter()
            .rev()
            .find(|message| message.get("method") == Some(&json!("hub/closed")))
            .unwrap_or_else(|| panic!("signal {signal} missing hub/closed"));
        assert_eq!(closed["params"]["reclaim"]["class"], "cancelled");
        assert_eq!(messages.last(), Some(closed), "hub/closed must be last");
        wait_process_gone(pid);
    }
}

fn spawn_with_pid(mode: &str, id: &str) -> (tempfile::TempDir, Serve, Value, i32) {
    let dir = tempfile::tempdir().expect("tempdir");
    let pid_file = dir.path().join("mock.pid");
    let pid_arg = pid_file.to_str().expect("pid path").to_owned();
    let mut serve = Serve::spawn(&[("MOCK_ACP_PID_FILE", &pid_arg)]);
    let runtime = serve.register_mock(id, Some(mode));
    let open_id = serve.start_call("session/open", json!({"runtime": runtime}));
    let pid = wait_for_pid_file(&pid_file);
    (dir, serve, open_id, pid)
}

fn assert_shutdown_clean(
    label: &str,
    status: ExitStatus,
    messages: &[Value],
    stderr: &str,
    open_id: &Value,
) {
    assert!(status.success(), "{label} stderr: {stderr}");
    let closed = messages
        .iter()
        .rev()
        .find(|message| message.get("method") == Some(&json!("hub/closed")))
        .unwrap_or_else(|| panic!("{label} missing hub/closed: {messages:?}"));
    assert_eq!(closed["params"]["reclaim"]["class"], "reclaimed");
    assert_eq!(
        messages.last(),
        Some(closed),
        "{label} hub/closed must be last: {messages:?}"
    );
    assert!(
        !messages
            .iter()
            .any(|message| message.get("id") == Some(open_id) && message.get("result").is_some()),
        "{label} emitted session/open success after shutdown: {messages:?}"
    );
}

#[test]
fn serve_sigint_during_slow_session_open_exits_promptly() {
    let (_dir, serve, open_id, pid) = spawn_with_pid("slow-init", "mock-slow-sigint");
    let serve_pid = serve.pid();
    signal(serve_pid, 2);
    let (status, messages, stderr) = serve.finish_open_stdin(Duration::from_secs(2));
    assert_shutdown_clean("SIGINT slow open", status, &messages, &stderr, &open_id);
    wait_process_gone(pid);
}

#[test]
fn serve_signals_during_never_answering_session_open_exit_promptly() {
    for sig in [2, 15] {
        let (_dir, serve, open_id, pid) =
            spawn_with_pid("never-init", &format!("mock-never-sig{sig}"));
        let serve_pid = serve.pid();
        signal(serve_pid, sig);
        let (status, messages, stderr) = serve.finish_open_stdin(Duration::from_secs(2));
        assert_shutdown_clean(
            &format!("signal {sig} never open"),
            status,
            &messages,
            &stderr,
            &open_id,
        );
        wait_process_gone(pid);
    }
}

#[test]
fn serve_stdin_eof_during_slow_session_open_exits_promptly() {
    let (_dir, serve, open_id, pid) = spawn_with_pid("slow-init", "mock-slow-eof");
    let (status, messages, stderr) = serve.finish(Duration::from_secs(2));
    assert_shutdown_clean("EOF slow open", status, &messages, &stderr, &open_id);
    wait_process_gone(pid);
}

#[test]
fn serve_accepts_nshm_dto_aliases() {
    let mut serve = Serve::spawn(&[]);
    let runtime = serve.register_mock("mock-aliases", Some("ok"));

    for (alias, expected) in [
        ("denyAll", "deny-all"),
        ("allowAll", "allow-all"),
        ("default", "default"),
        ("interactive", "interactive"),
    ] {
        // Wire shape: `session/open` permission output stays kernel kebab-case.
        let open = serve.call(
            "session/open",
            json!({"runtime": runtime, "permission": alias}),
        );
        let result = open
            .get("result")
            .unwrap_or_else(|| panic!("open failed for {alias}: {open}"));
        assert_eq!(result["permission"], expected, "alias {alias}: {open}");
        let session_id = result["sessionId"].as_str().expect("session id").to_owned();
        let close = serve.call("session/close", json!({"session": session_id}));
        assert_eq!(close["result"]["reclaim"]["class"], "reclaimed");
    }

    let session_id = serve.open_mock_session(&runtime, json!({}));
    // NSHM camelCase attachment fields (`mediaType`/`mimeType`) map to kernel blocks.
    let attachment_turn = serve.call(
        "session/turn",
        json!({
            "session": session_id,
            "prompt": "Reply with OK",
            "attachments": [
                {"type": "image_base64", "mediaType": "image/png", "data": "AAAA"},
                {"type": "file_ref", "path": "notes.txt", "mimeType": "text/plain"},
            ],
        }),
    );
    assert_eq!(
        attachment_turn["result"]["stop"], "end_turn",
        "{attachment_turn}"
    );
    let by_model_id = serve.call(
        "session/setModel",
        json!({"session": session_id, "modelId": "mock-model-2"}),
    );
    assert_eq!(by_model_id["result"], json!({}), "{by_model_id}");
    let current = serve.call("session/currentModel", json!({"session": session_id}));
    assert_eq!(current["result"]["modelId"], "mock-model-2");

    let by_model = serve.call(
        "session/setModel",
        json!({"session": session_id, "model": "mock-model"}),
    );
    assert_eq!(by_model["result"], json!({}), "{by_model}");
    let current = serve.call("session/currentModel", json!({"session": session_id}));
    assert_eq!(current["result"]["modelId"], "mock-model");

    let close = serve.call("session/close", json!({"session": session_id}));
    assert_eq!(close["result"]["reclaim"]["class"], "reclaimed");

    // `session/open` accepts either a CLI model string or an NSHM model object.
    let open = serve.call(
        "session/open",
        json!({"runtime": runtime, "model": {"modelId": "mock-model-2", "provider": "mock"}}),
    );
    let result = open
        .get("result")
        .unwrap_or_else(|| panic!("model object open failed: {open}"));
    assert_eq!(result["permission"], "deny-all", "{open}");
    let modeled = result["sessionId"].as_str().expect("session id").to_owned();
    let current = serve.call("session/currentModel", json!({"session": modeled}));
    assert_eq!(current["result"]["modelId"], "mock-model-2", "{current}");
    let close = serve.call("session/close", json!({"session": modeled}));
    assert_eq!(close["result"]["reclaim"]["class"], "reclaimed");
    let invalid = serve.call(
        "session/open",
        json!({"runtime": runtime, "model": {"provider": "mock"}}),
    );
    assert_eq!(error_code(&invalid), -32602, "{invalid}");
    let (status, _messages, stderr) = serve.finish(Duration::from_secs(10));
    assert!(status.success(), "stderr: {stderr}");
}

#[test]
fn serve_redacts_paths_secrets_and_env_values() {
    let path = canary_path();
    let token = canary_token();
    let tmp = custom_tmpdir();
    let mut serve = Serve::spawn(&[
        ("SERVE_SECRET_TOKEN", CANARY_ENV_VALUE),
        ("SHORT_SECRET_TOKEN", SHORT_SECRET_TOKEN_CANARY),
        ("PASSWORD", SHORT_PASSWORD_CANARY),
        ("R5_NUM_SECRET", R5_NUM_SECRET_CANARY),
        ("TMPDIR", tmp.as_str()),
    ]);
    let runtime = serve.register_mock("mock-leak", Some("leak"));
    let session_id = serve.open_mock_session(
        &runtime,
        json!({"permission": "interactive", "approvalTimeoutMs": 5000}),
    );
    let turn_id = serve.start_call(
        "session/turn",
        json!({"session": session_id, "prompt": "leak"}),
    );
    let approval = serve.wait_for(Duration::from_secs(10), |message| {
        message.get("method") == Some(&json!("session/approval_request"))
    });
    assert_no_canaries("approval", &approval.to_string(), &path, &token);
    let request = &approval["params"]["request"];
    let title = request["title"].as_str().expect("approval title");
    assert!(title.contains("<path>"), "title: {title}");
    assert!(title.contains("<redacted>"), "title: {title}");
    assert_eq!(request["detail"]["path"], "<path>");
    assert_eq!(request["detail"]["<path>"], "keypath");
    assert_eq!(request["detail"]["<redacted>"], "keyenv");
    assert_eq!(request["detail"]["numSecret"], "<redacted>");
    let command = request["detail"]["command"]
        .as_str()
        .expect("approval command");
    assert!(command.contains("<redacted>"), "command: {command}");
    assert_no_canaries("detail", &request["detail"].to_string(), &path, &token);

    let approval_id = approval["id"].clone();
    serve.respond(&approval_id, json!("deny_once"));
    let turn = serve.wait_response(&turn_id, Duration::from_secs(10));
    assert_eq!(turn["result"]["stop"], "end_turn", "turn: {turn}");
    assert_no_canaries("turn", &turn.to_string(), &path, &token);

    let frames = serve.frames(&session_id);
    let tool_call = frames
        .iter()
        .find(|frame| frame["kind"] == "tool_call")
        .expect("tool_call frame");
    assert_eq!(tool_call["input"]["path"], "<path>");
    assert_eq!(tool_call["input"]["<path>"], "keypath");
    assert_eq!(tool_call["input"]["<redacted>"], "keyenv");
    assert_eq!(tool_call["input"]["numSecret"], "<redacted>");
    assert_eq!(tool_call["input"]["env"]["API_KEY"], "<redacted>");
    assert_eq!(
        tool_call["input"]["env"]["SERVE_SECRET_TOKEN"],
        "<redacted>"
    );
    assert_eq!(
        tool_call["input"]["env"]["SHORT_SECRET_TOKEN"],
        "<redacted>"
    );
    assert_eq!(tool_call["input"]["env"]["PASSWORD"], "<redacted>");
    assert_eq!(tool_call["input"]["env"]["TMPDIR"], "<path>");
    let update = frames
        .iter()
        .find(|frame| frame["kind"] == "tool_call_update")
        .expect("tool_call_update frame");
    let output = update["output"].as_str().expect("tool output");
    assert!(output.contains("<path>"), "output: {output}");
    assert!(output.contains("<redacted>"), "output: {output}");
    let text: String = frames
        .iter()
        .filter(|frame| frame["kind"] == "text")
        .filter_map(|frame| frame["delta"].as_str())
        .collect();
    assert!(text.contains("<path>"), "text: {text}");
    assert!(text.contains("<redacted>"), "text: {text}");
    for frame in &frames {
        assert_no_canaries("frame", &frame.to_string(), &path, &token);
    }

    let close = serve.call("session/close", json!({"session": session_id}));
    assert_eq!(close["result"]["reclaim"]["class"], "reclaimed");
    let raw = serve.raw_stdout();
    assert_no_canaries("serve stdout", &raw, &path, &token);
    assert!(raw.contains("<path>"), "stdout: {raw}");
    assert!(raw.contains("<redacted>"), "stdout: {raw}");

    let (status, messages, stderr) = serve.finish(Duration::from_secs(10));
    assert!(status.success(), "stderr: {stderr}");
    let remaining = serde_json::to_string(&messages).expect("serialize messages");
    assert_no_canaries("serve remaining", &remaining, &path, &token);
    assert_no_canaries("serve stderr", &stderr, &path, &token);
}

fn serve_redaction_turn(
    id: &str,
    mode: &str,
    prompt: &str,
    env: &[(&str, &str)],
    canaries: &[&str],
) -> (Vec<Value>, String, String) {
    let mut serve = Serve::spawn(env);
    let runtime = serve.register_mock(id, Some(mode));
    let session_id = serve.open_mock_session(&runtime, json!({}));
    let turn = serve.call(
        "session/turn",
        json!({"session": session_id, "prompt": prompt}),
    );
    assert_eq!(turn["result"]["stop"], "end_turn", "turn: {turn}");
    let raw = serve.raw_stdout();
    for canary in canaries {
        assert!(
            !raw.contains(canary),
            "serve stdout leaked {mode} canary {canary}: {raw}"
        );
    }
    let frames = serve.frames(&session_id);
    let close = serve.call("session/close", json!({"session": session_id}));
    assert_eq!(close["result"]["reclaim"]["class"], "reclaimed");
    let (status, messages, stderr) = serve.finish(Duration::from_secs(10));
    assert!(status.success(), "stderr: {stderr}");
    let remaining = serde_json::to_string(&messages).expect("serialize messages");
    (frames, remaining, stderr)
}

#[test]
fn serve_redacts_split_canaries_across_frames() {
    let path = canary_path();
    let token = canary_token();
    let split_path = ["", "Users", "alice-other", ".ssh", "id_rsa"].join("/");
    let thought_path = ["", "Users", "thought-victim", ".ssh", "id_rsa"].join("/");
    let canaries = [
        path.as_str(),
        split_path.as_str(),
        thought_path.as_str(),
        token.as_str(),
        CANARY_ENV_VALUE,
    ];
    let (frames, remaining, _stderr) = serve_redaction_turn(
        "mock-split",
        "split-leak",
        "split",
        &[("SERVE_SECRET_TOKEN", CANARY_ENV_VALUE)],
        &canaries,
    );
    let text: String = frames
        .iter()
        .filter(|frame| frame["kind"] == "text")
        .filter_map(|frame| frame["delta"].as_str())
        .collect();
    let thought: String = frames
        .iter()
        .filter(|frame| frame["kind"] == "thought")
        .filter_map(|frame| frame["delta"].as_str())
        .collect();
    assert!(text.contains("split-ok"), "text: {text}");
    assert!(text.contains("visible-text"), "text: {text}");
    assert!(text.contains("<path>"), "text: {text}");
    assert!(text.contains("<redacted>"), "text: {text}");
    assert!(thought.contains("<path>"), "thought: {thought}");
    assert!(thought.contains("<redacted>"), "thought: {thought}");
    for canary in canaries {
        assert!(
            !remaining.contains(canary),
            "serve remaining leaked split canary {canary}: {remaining}"
        );
    }
}

#[test]
fn serve_redacts_long_split_canaries_across_frames() {
    let long_env = format!("env-long-canary-{}-env-tail-canary", "e".repeat(280));
    let mid_env = "MidWordCanary42";
    let canaries = [
        "path-tail-canary",
        "tokentailcanary",
        "QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVo",
        "PRIVATE KEY",
        "env-long-canary",
        "env-tail-canary",
        mid_env,
    ];
    let (frames, remaining, stderr) = serve_redaction_turn(
        "mock-split-long",
        "split-leak-long",
        "split-long",
        &[
            ("SERVE_SECRET_TOKEN", long_env.as_str()),
            ("MID_SECRET_TOKEN", mid_env),
        ],
        &canaries,
    );
    let text: String = frames
        .iter()
        .filter(|frame| frame["kind"] == "text")
        .filter_map(|frame| frame["delta"].as_str())
        .collect();
    for canary in canaries {
        assert!(
            !text.contains(canary),
            "serve text leaked long split canary {canary}: {text}"
        );
    }
    assert!(text.contains("split-long-ok"), "text: {text}");
    assert!(text.contains("after-pem"), "text: {text}");
    assert!(text.contains("visible-long-text"), "text: {text}");
    assert!(text.contains("foo<redacted>"), "text: {text}");
    assert!(text.contains("<path>"), "text: {text}");
    assert!(text.contains("<redacted>"), "text: {text}");
    for canary in canaries {
        assert!(
            !remaining.contains(canary),
            "serve remaining leaked long split canary {canary}: {remaining}"
        );
        assert!(
            !stderr.contains(canary),
            "serve stderr leaked long split canary {canary}: {stderr}"
        );
    }
}

#[test]
fn serve_redacts_extended_secret_patterns_across_frames() {
    let dir = tempfile::tempdir().expect("tempdir");
    let script = write_acp_script(
        &dir,
        "extended-patterns-acp",
        r#"
    const payload = [
      "ext-ok ",
      "github_pat_" + "abcdefgh12345678 ",
      "AIza" + "SyDummyCanary1234567890 ",
      "eyJ" + "hbGciOiJIUzI1NiJ9.eyJzdWIiOiJjYW5hcnkifQ.sig123456 ",
      "Bearer " + "abc+def=ghi~jkl ",
      "https://user:" + "pass@example.com/x ",
      "tail",
    ].join("");
    for (let i = 0; i < payload.length; i += 5) text(payload.slice(i, i + 5));
    const call = "extended-call-1";
    update({ sessionUpdate: "tool_call", toolCallId: call, title: "Extended tool", name: "read_file", rawInput: {} });
    for (let i = 0; i < payload.length; i += 5) {
      update({ sessionUpdate: "tool_call_update", toolCallId: call, status: "in_progress", content: [{ type: "content", content: { type: "text", text: payload.slice(i, i + 5) } }] });
    }
    update({ sessionUpdate: "tool_call_update", toolCallId: call, status: "completed", content: [] });
"#,
    );
    let canaries = [
        "abcdefgh12345678",
        "SyDummyCanary1234567890",
        "hbGciOiJIUzI1NiJ9",
        "eyJzdWIiOiJjYW5hcnkifQ",
        "sig123456",
        "abc+def=ghi~jkl",
        "user:pass",
        "pass@example.com",
    ];
    let mut serve = Serve::spawn(&[]);
    let runtime = register_temp_acp(&mut serve, "extended-patterns", &script);
    let session_id = serve.open_mock_session(&runtime, json!({}));
    let turn = serve.call(
        "session/turn",
        json!({"session": session_id, "prompt": "extended patterns"}),
    );
    assert_eq!(turn["result"]["stop"], "end_turn", "turn: {turn}");
    let frames = serve.frames(&session_id);
    let text: String = frames
        .iter()
        .filter(|frame| frame["kind"] == "text")
        .filter_map(|frame| frame["delta"].as_str())
        .collect();
    let tool: String = frames
        .iter()
        .filter(|frame| frame["kind"] == "tool_call_update")
        .filter_map(|frame| frame["output"].as_str())
        .collect();
    let raw = serve.raw_stdout();
    for canary in canaries {
        assert!(!raw.contains(canary), "stdout leaked {canary}: {raw}");
        assert!(!text.contains(canary), "text leaked {canary}: {text}");
        assert!(
            !tool.contains(canary),
            "tool output leaked {canary}: {tool}"
        );
    }
    assert!(raw.contains("<redacted>"), "stdout: {raw}");
    assert!(text.contains("ext-ok"), "text: {text}");
    assert!(text.contains("tail"), "text: {text}");
    assert!(text.contains("<redacted>"), "text: {text}");
    assert!(tool.contains("ext-ok"), "tool: {tool}");
    assert!(tool.contains("tail"), "tool: {tool}");
    assert!(tool.contains("<redacted>"), "tool: {tool}");
    let close = serve.call("session/close", json!({"session": session_id}));
    assert_eq!(close["result"]["reclaim"]["class"], "reclaimed", "{close}");
    let (status, messages, stderr) = serve.finish(Duration::from_secs(10));
    assert!(status.success(), "stderr: {stderr}");
    let remaining = serde_json::to_string(&messages).expect("serialize messages");
    for canary in canaries {
        assert!(
            !remaining.contains(canary),
            "remaining leaked {canary}: {remaining}"
        );
    }
}

#[test]
fn serve_cancel_fails_pending_approval_promptly() {
    let mut serve = Serve::spawn(&[]);
    let runtime = serve.register_mock("mock-cancel-approval", Some("permission-stuck"));
    let session_id = serve.open_mock_session(
        &runtime,
        json!({"permission": "interactive", "approvalTimeoutMs": 300_000}),
    );
    let turn_id = serve.start_call(
        "session/turn",
        json!({"session": session_id, "prompt": "Use the tool"}),
    );
    let approval = serve.wait_for(Duration::from_secs(10), |message| {
        message.get("method") == Some(&json!("session/approval_request"))
    });
    assert_eq!(approval["params"]["sessionId"], session_id);
    let started = Instant::now();
    let cancel = serve.call("session/cancel", json!({"session": session_id}));
    assert_eq!(cancel["result"], json!({}));
    let turn = serve.wait_response(&turn_id, Duration::from_secs(5));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "pending approval outlived session/cancel: {turn}"
    );
    assert!(
        turn.get("result").is_some() || turn.get("error").is_some(),
        "turn did not settle: {turn}"
    );
    let frames = serve.frames(&session_id);
    assert!(
        !frames
            .iter()
            .any(|frame| frame["kind"] == "text" && frame["delta"] == "approved"),
        "approval failed open: {frames:?}"
    );
    let close = serve.call("session/close", json!({"session": session_id}));
    assert_eq!(close["result"]["reclaim"]["class"], "reclaimed");
    let (status, _messages, stderr) = serve.finish(Duration::from_secs(10));
    assert!(status.success(), "stderr: {stderr}");
}

#[test]
fn serve_maps_errors_and_sanitizes_refusals() {
    let fixture = mock_acp();
    let mut serve = Serve::spawn(&[]);

    serve.send_line("not json");
    let parse = serve.next_message(Duration::from_secs(10));
    assert_eq!(parse["id"], Value::Null);
    assert_eq!(error_code(&parse), -32700);

    let unknown = serve.call("hub/nope", json!({}));
    assert_eq!(error_code(&unknown), -32601);

    serve.send(&json!({"jsonrpc": "1.0", "id": 99, "method": "hub/closeAll"}));
    let invalid = serve.wait_response(&json!(99), Duration::from_secs(10));
    assert_eq!(error_code(&invalid), -32600);

    let missing = serve.call("session/open", json!({}));
    assert_eq!(error_code(&missing), -32602);

    let runtime = serve.register_mock("mock-error", Some("error"));

    let unknown_runtime = serve.call(
        "hub/inspectProfile",
        json!({"runtime": "rt-missing", "profile": "agentic"}),
    );
    assert_eq!(error_code(&unknown_runtime), -32000);
    assert_eq!(
        unknown_runtime["error"]["data"]["refusal"],
        "UNKNOWN_RUNTIME"
    );

    let session_id = serve.open_mock_session(&runtime, json!({}));
    let turn = serve.call(
        "session/turn",
        json!({"session": session_id, "prompt": "hello"}),
    );
    assert_eq!(error_code(&turn), -32000, "turn: {turn}");
    let error = &turn["error"];
    assert!(error["data"]["refusal"].is_string(), "error: {error}");
    let message = error["message"].as_str().expect("message");
    assert!(
        !message.contains("mock prompt failed"),
        "raw peer text leaked: {message}"
    );
    assert_no_host_leak(&turn.to_string(), &fixture);

    let close = serve.call("session/close", json!({"session": session_id}));
    assert_eq!(close["result"]["reclaim"]["class"], "reclaimed");
    let (status, _messages, stderr) = serve.finish(Duration::from_secs(10));
    assert!(status.success(), "stderr: {stderr}");
}

fn write_acp_script(dir: &tempfile::TempDir, name: &str, prompt_body: &str) -> String {
    use std::os::unix::fs::PermissionsExt;

    let script = format!(
        r#"#!/usr/bin/env node
"use strict";
let buffer = "";
let currentModel = "mock-model";
function modelConfigOptions() {{
  return [{{
    id: "model", name: "Model", category: "model", type: "select",
    currentValue: currentModel,
    options: [{{ value: "mock-model", name: "Mock Model" }}],
  }}];
}}
function send(message) {{ process.stdout.write(JSON.stringify(message) + "\n"); }}
function reply(id, result) {{ send({{ jsonrpc: "2.0", id, result }}); }}
function update(update) {{ send({{ jsonrpc: "2.0", method: "session/update", params: {{ sessionId: "mock-session", update }} }}); }}
function text(value) {{ update({{ sessionUpdate: "agent_message_chunk", content: {{ type: "text", text: value }} }}); }}
function handle(message) {{
  if (message.id !== undefined && message.method === undefined) return;
  const {{ id, method }} = message;
  if (method === undefined) return;
  if (method === "initialize") {{ reply(id, {{ protocolVersion: 1, agentCapabilities: {{ promptCapabilities: {{ image: true }} }} }}); return; }}
  if (method === "session/new") {{ reply(id, {{ sessionId: "mock-session", configOptions: modelConfigOptions() }}); return; }}
  if (method === "session/set_config_option") {{
    const raw = message.params && message.params.value;
    const next = typeof raw === "string" ? raw : raw && raw.value;
    if (typeof next === "string") currentModel = next;
    reply(id, {{ configOptions: modelConfigOptions() }});
    return;
  }}
  if (method === "session/prompt") {{
    {prompt_body}
    reply(id, {{ stopReason: "end_turn" }});
    return;
  }}
  if (method === "session/cancel") return;
  if (id !== undefined) reply(id, {{}});
}}
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk) => {{
  buffer += chunk;
  let index;
  while ((index = buffer.indexOf("\n")) !== -1) {{
    const line = buffer.slice(0, index).trim();
    buffer = buffer.slice(index + 1);
    if (!line) continue;
    try {{ handle(JSON.parse(line)); }} catch {{}}
  }}
}});
"#
    );
    let path = dir.path().join(name);
    std::fs::write(&path, script).expect("write acp script");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    path.to_str().expect("utf8 script path").to_owned()
}

fn write_effort_acp_script(dir: &tempfile::TempDir, name: &str) -> String {
    use std::os::unix::fs::PermissionsExt;

    let script = r#"#!/usr/bin/env node
"use strict";
let buffer = "";
function configOptions() {
  return [
    {
      id: "model", name: "Model", category: "model", type: "select",
      currentValue: "mock-model",
      options: [{ value: "mock-model", name: "Mock Model" }],
    },
    {
      id: "thought_level", name: "Thought level", type: "select",
      currentValue: "low",
      options: [{ value: "low", name: "Low" }, { value: "high", name: "High" }],
    },
  ];
}
function send(message) { process.stdout.write(JSON.stringify(message) + "\n"); }
function reply(id, result) { send({ jsonrpc: "2.0", id, result }); }
function handle(message) {
  if (message.id !== undefined && message.method === undefined) return;
  const { id, method } = message;
  if (method === undefined) return;
  if (method === "initialize") { reply(id, { protocolVersion: 1, agentCapabilities: { promptCapabilities: { image: true } } }); return; }
  if (method === "session/new") { reply(id, { sessionId: "effort-session", configOptions: configOptions() }); return; }
  if (method === "session/set_config_option") { reply(id, { configOptions: configOptions() }); return; }
  if (method === "session/prompt") { reply(id, { stopReason: "end_turn" }); return; }
  if (method === "session/cancel") return;
  if (id !== undefined) reply(id, {});
}
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk) => {
  buffer += chunk;
  let index;
  while ((index = buffer.indexOf("\n")) !== -1) {
    const line = buffer.slice(0, index).trim();
    buffer = buffer.slice(index + 1);
    if (!line) continue;
    try { handle(JSON.parse(line)); } catch {}
  }
});
"#;
    let path = dir.path().join(name);
    std::fs::write(&path, script).expect("write effort acp script");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    path.to_str().expect("utf8 script path").to_owned()
}

fn register_temp_acp(serve: &mut Serve, id: &str, program: &str) -> String {
    let response = serve.call(
        "hub/registerAcpAgent",
        json!({"id": id, "program": program}),
    );
    response["result"]["handle"]
        .as_str()
        .unwrap_or_else(|| panic!("register failed: {response}"))
        .to_owned()
}

#[test]
fn serve_preserves_jsonrpc_envelope_with_short_env_values() {
    let fixture = mock_acp();
    let mut serve = Serve::spawn(&[
        ("SKIP_AUTH", "1"),
        ("AUTH_DEBUG", "0"),
        ("KEYMAP", "us"),
        ("AUTH_SESSION_ID", "sess-1"),
        ("API_KEY", "rt-1"),
    ]);
    serve.send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "hub/registerAcpAgent",
        "params": {"id": "env-envelope", "program": fixture},
    }));
    let registered = serve.wait_response(&json!(1), Duration::from_secs(10));
    assert_eq!(registered["jsonrpc"], "2.0", "{registered}");
    assert_eq!(registered["id"], 1, "{registered}");
    assert_eq!(registered["result"]["handle"], "rt-1", "{registered}");
    let runtime = registered["result"]["handle"]
        .as_str()
        .expect("runtime handle")
        .to_owned();

    let open = serve.call("session/open", json!({"runtime": runtime}));
    assert_eq!(open["jsonrpc"], "2.0", "{open}");
    assert_eq!(open["result"]["sessionId"], "sess-1", "{open}");
    assert_eq!(open["result"]["runtime"], runtime, "{open}");

    let missing = serve.call(
        "hub/inspectProfile",
        json!({"runtime": "rt-missing", "profile": "agentic"}),
    );
    assert_eq!(missing["jsonrpc"], "2.0", "{missing}");
    assert_eq!(missing["error"]["code"], -32000, "{missing}");

    let close = serve.call("session/close", json!({"session": "sess-1"}));
    assert_eq!(close["result"]["reclaim"]["class"], "reclaimed", "{close}");
    let raw = serve.raw_stdout();
    assert!(raw.contains("\"jsonrpc\":\"2.0\""), "raw stdout: {raw}");
    assert!(raw.contains("\"handle\":\"rt-1\""), "raw stdout: {raw}");
    assert!(
        raw.contains("\"sessionId\":\"sess-1\""),
        "raw stdout: {raw}"
    );
    assert!(raw.contains("\"code\":-32000"), "raw stdout: {raw}");
    let (status, _messages, stderr) = serve.finish(Duration::from_secs(10));
    assert!(status.success(), "stderr: {stderr}");
}

#[test]
fn serve_redacts_split_tool_call_updates_across_frames() {
    let dir = tempfile::tempdir().expect("tempdir");
    let script = write_acp_script(
        &dir,
        "split-tool-acp",
        r#"
    const call = "split-call-1";
    update({ sessionUpdate: "tool_call", toolCallId: call, title: "Split tool", name: "read_file", rawInput: {} });
    update({ sessionUpdate: "tool_call_update", toolCallId: call, status: "in_progress", content: [{ type: "content", content: { type: "text", text: "sk-" } }] });
    update({ sessionUpdate: "tool_call_update", toolCallId: call, status: "completed", content: [{ type: "content", content: { type: "text", text: "live1234567890" } }] });
"#,
    );
    let mut serve = Serve::spawn(&[]);
    let runtime = register_temp_acp(&mut serve, "split-tool", &script);
    let session_id = serve.open_mock_session(&runtime, json!({}));
    let turn = serve.call(
        "session/turn",
        json!({"session": session_id, "prompt": "split"}),
    );
    assert_eq!(turn["result"]["stop"], "end_turn", "turn: {turn}");
    let frames = serve.frames(&session_id);
    let output: String = frames
        .iter()
        .filter(|frame| frame["kind"] == "tool_call_update")
        .filter_map(|frame| frame["output"].as_str())
        .collect();
    assert!(
        !output.contains("sk-live1234567890"),
        "split tool token leaked: {output}"
    );
    assert!(
        !output.contains("live1234567890"),
        "split tool token leaked: {output}"
    );
    assert!(output.contains("<redacted>"), "output: {output}");
    let raw = serve.raw_stdout();
    assert!(
        !raw.contains("live1234567890"),
        "serve stdout leaked: {raw}"
    );
    let (status, _messages, stderr) = serve.finish(Duration::from_secs(10));
    assert!(status.success(), "stderr: {stderr}");
}

#[test]
fn serve_redacts_malicious_pem_payload_promptly() {
    let dir = tempfile::tempdir().expect("tempdir");
    let script = write_acp_script(
        &dir,
        "pem-payload-acp",
        r#"
    text("-----BEGIN \n".repeat(80000));
"#,
    );
    let mut serve = Serve::spawn(&[]);
    let runtime = register_temp_acp(&mut serve, "pem-payload", &script);
    let session_id = serve.open_mock_session(&runtime, json!({}));
    let started = Instant::now();
    let turn = serve.call(
        "session/turn",
        json!({"session": session_id, "prompt": "pem"}),
    );
    let elapsed = started.elapsed();
    assert_eq!(turn["result"]["stop"], "end_turn", "turn: {turn}");
    assert!(
        elapsed < Duration::from_secs(2),
        "1 MiB PEM payload redaction stalled: {elapsed:?}"
    );
    let frames = serve.frames(&session_id);
    let text: String = frames
        .iter()
        .filter(|frame| frame["kind"] == "text")
        .filter_map(|frame| frame["delta"].as_str())
        .collect();
    assert_eq!(text, "-----BEGIN \n".repeat(80_000));
    let (status, _messages, stderr) = serve.finish(Duration::from_secs(10));
    assert!(status.success(), "stderr: {stderr}");
}

fn run_bin_with_stdin(args: &[&str], input: Option<&str>) -> std::process::Output {
    use std::process::{Command, Stdio};

    let mut command = Command::new(bin());
    command
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if input.is_some() {
        command.stdin(Stdio::piped());
    } else {
        command.stdin(Stdio::null());
    }
    let mut child = command.spawn().expect("spawn agents-hub");
    if let Some(input) = input {
        child
            .stdin
            .take()
            .expect("piped stdin")
            .write_all(input.as_bytes())
            .expect("write stdin");
    }
    child.wait_with_output().expect("wait for agents-hub")
}

#[test]
fn serve_session_open_accepts_model_reasoning_effort_and_top_level_effort() {
    let dir = tempfile::tempdir().expect("tempdir");
    let script = write_effort_acp_script(&dir, "effort-acp");
    let mut serve = Serve::spawn(&[]);
    let runtime = register_temp_acp(&mut serve, "mock-effort", &script);
    let mut opens = Vec::new();
    for extra in [
        json!({"model": {"modelId": "mock-model", "reasoningEffort": "high"}}),
        json!({"effort": "high"}),
    ] {
        let mut params = json!({"runtime": runtime});
        if let (Some(object), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
            for (key, value) in extra {
                object.insert(key.clone(), value.clone());
            }
        }
        opens.push(serve.call("session/open", params));
    }
    for open in &opens {
        if let Some(session_id) = open["result"]["sessionId"].as_str() {
            let close = serve.call("session/close", json!({"session": session_id}));
            assert_eq!(close["result"]["reclaim"]["class"], "reclaimed");
        }
    }
    let (status, _messages, stderr) = serve.finish(Duration::from_secs(10));
    assert!(status.success(), "stderr: {stderr}");
    for open in &opens {
        assert!(
            open["result"]["sessionId"].is_string(),
            "session/open failed: {open}"
        );
    }
    let _ = dir;
}

#[test]
fn serve_rejects_oversized_stdin_line_and_keeps_serving() {
    let mut serve = Serve::spawn(&[]);
    let pad = "A".repeat(4 * 1024 * 1024 + 32);
    serve.send(&json!({
        "jsonrpc": "2.0",
        "id": 0,
        "method": "hub/closeAll",
        "params": {"pad": pad},
    }));
    let follow_id = serve.start_call("hub/closeAll", json!({}));
    let first = serve.next_message(Duration::from_secs(30));
    let second = serve.next_message(Duration::from_secs(30));
    let (status, _messages, stderr) = serve.finish(Duration::from_secs(10));
    assert!(status.success(), "stderr: {stderr}");
    let messages = [first, second];
    let rejected = messages
        .iter()
        .find(|message| message.get("id") == Some(&Value::Null) && message.get("error").is_some())
        .unwrap_or_else(|| panic!("oversized line was not rejected: {messages:?}"));
    let code = error_code(rejected);
    assert!(
        code == -32700 || code == -32600,
        "unexpected oversized rejection code {code}: {rejected}"
    );
    let follow = messages
        .iter()
        .find(|message| message.get("id") == Some(&follow_id))
        .unwrap_or_else(|| panic!("daemon stopped serving: {messages:?}"));
    assert!(follow.get("result").is_some(), "follow-up failed: {follow}");
}

#[test]
fn serve_accepts_exact_max_stdin_line_and_rejects_one_byte_over() {
    let max_line_bytes = 4 * 1024 * 1024;
    let make_line = |id: u64, content_bytes: usize| {
        let template = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "hub/closeAll",
            "params": {"pad": ""},
        });
        let template_len = serde_json::to_string(&template).expect("template").len();
        let pad = "A".repeat(content_bytes - template_len);
        let line = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "hub/closeAll",
            "params": {"pad": pad},
        }))
        .expect("line");
        assert_eq!(line.len(), content_bytes);
        line
    };
    let mut serve = Serve::spawn(&[]);
    let accepted_id = json!(9001);
    serve.send_line(&make_line(9001, max_line_bytes));
    let accepted = serve.wait_response(&accepted_id, Duration::from_secs(30));
    assert_eq!(
        accepted["result"]["reclaim"]["class"], "reclaimed",
        "exact max line rejected: {accepted}"
    );

    serve.send_line(&make_line(9002, max_line_bytes + 1));
    let rejected = serve.wait_for(Duration::from_secs(30), |message| {
        message.get("id") == Some(&Value::Null) && message.get("error").is_some()
    });
    assert_eq!(error_code(&rejected), -32600, "oversized: {rejected}");
    assert_eq!(
        rejected["error"]["message"], "invalid request",
        "{rejected}"
    );

    let follow = serve.call("hub/closeAll", json!({}));
    assert!(
        follow.get("result").is_some(),
        "daemon stopped serving: {follow}"
    );
    let (status, _messages, stderr) = serve.finish(Duration::from_secs(10));
    assert!(status.success(), "stderr: {stderr}");
}

#[test]
fn serve_rejects_oversized_final_line_without_newline_at_eof() {
    let mut serve = Serve::spawn(&[]);
    let oversized = "A".repeat(4 * 1024 * 1024 + 32);
    {
        let stdin = serve.stdin.as_mut().expect("stdin open");
        stdin
            .write_all(oversized.as_bytes())
            .expect("write oversized final line");
        stdin.flush().expect("flush stdin");
    }
    let (status, messages, stderr) = serve.finish(Duration::from_secs(10));
    assert!(status.success(), "stderr: {stderr}");
    let rejected = messages
        .iter()
        .find(|message| message.get("id") == Some(&Value::Null) && message.get("error").is_some())
        .unwrap_or_else(|| panic!("oversized final line was not rejected: {messages:?}"));
    assert_eq!(error_code(rejected), -32600, "oversized: {rejected}");
    assert_eq!(
        rejected["error"]["message"], "invalid request",
        "{rejected}"
    );
}

#[test]
fn serve_bounds_in_flight_rpc_dispatch_while_routing_approvals() {
    let mut serve = Serve::spawn(&[]);
    let never_runtime = serve.register_mock("mock-concurrency-never", Some("never-init"));
    let approval_runtime = serve.register_mock("mock-concurrency-approval", Some("permission"));
    let ok_runtime = serve.register_mock("mock-concurrency-ok", Some("ok"));

    let approval_session = serve.open_mock_session(
        &approval_runtime,
        json!({"permission": "interactive", "approvalTimeoutMs": 5000}),
    );
    let approval_turn = serve.start_call(
        "session/turn",
        json!({"session": approval_session, "prompt": "Use the tool"}),
    );
    let approval = serve.wait_for(Duration::from_secs(10), |message| {
        message.get("method") == Some(&json!("session/approval_request"))
    });

    // All eight control RPC slots are occupied by never-answering session/open calls;
    // the active session/turn uses turn_slots rather than control_rpc_slots.
    for _ in 0..8 {
        serve.start_call("session/open", json!({"runtime": never_runtime}));
    }
    let ninth = serve.call("session/open", json!({"runtime": ok_runtime}));

    // Approval responses route synchronously outside the control dispatch bound.
    let approval_id = approval["id"].clone();
    serve.respond(&approval_id, json!("deny_once"));
    let finished = serve.wait_response(&approval_turn, Duration::from_secs(10));

    let (status, _messages, stderr) = serve.finish(Duration::from_secs(15));
    assert!(status.success(), "stderr: {stderr}");
    assert_eq!(error_code(&ninth), -32602, "ninth: {ninth}");
    assert_eq!(
        ninth["error"]["message"], "too many concurrent requests",
        "{ninth}"
    );
    assert!(
        finished.get("result").is_some() || finished.get("error").is_some(),
        "approval turn: {finished}"
    );
}

#[test]
fn serve_bounds_interned_runtimes_and_keeps_open_session_usable() {
    let fixture = mock_acp();
    let mut serve = Serve::spawn(&[]);
    let runtime = serve.register_mock("mock-runtime-bound", Some("ok"));
    assert_eq!(runtime, "rt-1");
    let session_id = serve.open_mock_session(&runtime, json!({}));

    for index in 2..=257 {
        let registered = serve.call(
            "hub/registerAcpAgent",
            json!({"id": format!("mock-runtime-{index}"), "program": fixture}),
        );
        assert_eq!(
            registered["result"]["handle"],
            format!("rt-{index}"),
            "{registered}"
        );
    }

    let evicted = serve.call(
        "hub/inspectProfile",
        json!({"runtime": "rt-1", "profile": "agentic"}),
    );
    assert_eq!(error_code(&evicted), -32000, "{evicted}");
    assert_eq!(
        evicted["error"]["data"]["refusal"], "UNKNOWN_RUNTIME",
        "{evicted}"
    );

    let current = serve.call("session/currentModel", json!({"session": session_id}));
    assert_eq!(
        current["result"]["modelId"], "mock-model",
        "open session unusable after runtime eviction: {current}"
    );
    let newest = serve.call(
        "hub/inspectProfile",
        json!({"runtime": "rt-257", "profile": "agentic"}),
    );
    assert!(newest.get("result").is_some(), "{newest}");
    let close = serve.call("session/close", json!({"session": session_id}));
    assert_eq!(close["result"]["reclaim"]["class"], "reclaimed", "{close}");

    let (status, _messages, stderr) = serve.finish(Duration::from_secs(30));
    assert!(status.success(), "stderr: {stderr}");
}

#[test]
fn serve_bounds_active_sessions() {
    let mut serve = Serve::spawn(&[]);
    let runtime = serve.register_mock("mock-session-bound", Some("ok"));
    let mut sessions = Vec::new();
    for _ in 0..16 {
        sessions.push(serve.open_mock_session(&runtime, json!({})));
    }
    let refused = serve.call("session/open", json!({"runtime": runtime}));
    let close = serve.call("session/close", json!({"session": sessions[0]}));
    let reopened = serve.call("session/open", json!({"runtime": runtime}));
    let (status, _messages, stderr) = serve.finish(Duration::from_secs(30));
    assert!(status.success(), "stderr: {stderr}");
    assert_eq!(error_code(&refused), -32602, "refused: {refused}");
    assert_eq!(
        refused["error"]["message"], "too many active sessions",
        "{refused}"
    );
    assert_eq!(
        close["result"]["reclaim"]["class"], "reclaimed",
        "close: {close}"
    );
    assert!(reopened.get("result").is_some(), "reopened: {reopened}");
}

#[test]
fn serve_profile_binding_view_emits_supports_persist_session() {
    let mut serve = Serve::spawn(&[]);
    let runtime = serve.register_mock("mock-persist-session", Some("ok"));
    let inspect = serve.call(
        "hub/inspectProfile",
        json!({"runtime": runtime, "profile": "agentic"}),
    );
    let (status, _messages, stderr) = serve.finish(Duration::from_secs(10));
    assert!(status.success(), "stderr: {stderr}");
    assert!(
        inspect["result"]["supportsPersistSession"].is_boolean(),
        "inspect: {inspect}"
    );
}

#[test]
fn serve_discover_and_inspect_profile_report_persist_session_values() {
    let mut serve = Serve::spawn(&[]);
    let runtime = serve.register_mock("mock-binding-persist", Some("ok"));
    let inspect = serve.call(
        "hub/inspectProfile",
        json!({"runtime": runtime, "profile": "agentic"}),
    );
    let row = &inspect["result"];
    assert_eq!(row["binding"], "acp", "{inspect}");
    assert_eq!(row["profile"], "agentic", "{inspect}");
    assert_eq!(row["status"], "ready", "{inspect}");
    assert_eq!(row["reason"], "none", "{inspect}");
    assert_eq!(row["driver"], "acp", "{inspect}");
    assert_eq!(row["supportsPersistSession"], json!(false), "{inspect}");

    let discover = serve.call("hub/discover", json!({"loginShell": false}));
    let entries = discover["result"]["entries"]
        .as_array()
        .expect("entries array");
    let mut saw_acp_false = false;
    let mut saw_pi_rpc_true = false;
    for entry in entries {
        let bindings = entry["profileBindings"]
            .as_array()
            .unwrap_or_else(|| panic!("profileBindings missing: {entry}"));
        for binding in bindings {
            let persist = binding["supportsPersistSession"]
                .as_bool()
                .unwrap_or_else(|| panic!("supportsPersistSession must be boolean: {binding}"));
            if binding["driver"] == json!("acp") && !persist {
                saw_acp_false = true;
            }
            if binding["driver"] == json!("pi_rpc") && persist {
                saw_pi_rpc_true = true;
            }
        }
    }
    assert!(
        saw_acp_false,
        "no registered acp row with false: {discover}"
    );
    assert!(
        saw_pi_rpc_true,
        "no registered pi_rpc row with true: {discover}"
    );

    let close = serve.call("hub/closeAll", json!({}));
    assert_eq!(close["result"]["reclaim"]["class"], "reclaimed", "{close}");
    let (status, _messages, stderr) = serve.finish(Duration::from_secs(10));
    assert!(status.success(), "stderr: {stderr}");
}

#[test]
fn serve_concurrent_turns_do_not_starve_cancel_or_discover() {
    let mut serve = Serve::spawn(&[]);
    let runtime = serve.register_mock("mock-hang-many", Some("hang"));
    let mut sessions = Vec::with_capacity(8);
    for _ in 0..8 {
        sessions.push(serve.open_mock_session(&runtime, json!({})));
    }
    let mut turn_ids = Vec::with_capacity(8);
    for session_id in &sessions {
        let turn_id = serve.start_call(
            "session/turn",
            json!({"session": session_id, "prompt": "wait"}),
        );
        turn_ids.push((session_id.clone(), turn_id));
    }
    // Wait until all 8 long-lived turns are active concurrently.
    for session_id in &sessions {
        serve.wait_for(Duration::from_secs(10), |message| {
            message.get("method") == Some(&json!("session/frame"))
                && message["params"]["sessionId"] == json!(session_id)
                && message["params"]["frame"]["delta"]
                    .as_str()
                    .is_some_and(|delta| !delta.is_empty())
        });
    }
    // Control RPCs must remain responsive while 8 turns occupy turn_slots.
    let discover = serve.call("hub/discover", json!({"loginShell": false}));
    assert!(
        discover.get("result").is_some(),
        "hub/discover starved by 8 active turns: {discover}"
    );
    for (index, session_id) in sessions.iter().enumerate() {
        let cancel = serve.call("session/cancel", json!({"session": session_id}));
        assert_eq!(
            cancel["result"],
            json!({}),
            "session/cancel starved for session #{index}: {cancel}"
        );
    }
    for (index, (_session_id, turn_id)) in turn_ids.iter().enumerate() {
        let turn = serve.wait_response(turn_id, Duration::from_secs(10));
        assert_eq!(
            turn["result"]["stop"], "cancelled",
            "turn for session #{index}: {turn}"
        );
    }
    let close = serve.call("hub/closeAll", json!({}));
    assert_eq!(close["result"]["reclaim"]["class"], "reclaimed", "{close}");
    let (status, _messages, stderr) = serve.finish(Duration::from_secs(10));
    assert!(status.success(), "stderr: {stderr}");
}

#[test]
fn serve_rejects_invalid_session_timeouts() {
    let mut serve = Serve::spawn(&[]);
    let runtime = serve.register_mock("mock-timeout", None);
    let max_overflows = std::time::Instant::now()
        .checked_add(Duration::from_millis(u64::MAX))
        .is_none();
    for field in ["timeoutMs", "approvalTimeoutMs"] {
        let zero = serve.call("session/open", json!({"runtime": runtime, field: 0}));
        assert_eq!(error_code(&zero), -32602, "{field}=0: {zero}");
        let max = serve.call("session/open", json!({"runtime": runtime, field: u64::MAX}));
        if max_overflows {
            assert_eq!(error_code(&max), -32602, "{field}=MAX: {max}");
        } else {
            let session_id = max["result"]["sessionId"]
                .as_str()
                .unwrap_or_else(|| panic!("{field}=MAX expected open result: {max}"));
            let close = serve.call("session/close", json!({"session": session_id}));
            assert_eq!(close["result"]["reclaim"]["class"], "reclaimed", "{close}");
        }
    }
    let (status, _messages, stderr) = serve.finish(Duration::from_secs(10));
    assert!(status.success(), "stderr: {stderr}");
}

#[test]
fn run_approval_fails_closed_on_oversized_stdin_line() {
    let fixture = mock_acp();
    let base = [
        "run",
        "--acp",
        &fixture,
        "--acp-arg",
        "permission",
        "--permission",
        "interactive",
        "Use the tool",
    ];
    let oversized = format!("y{}\n", " ".repeat(1024));
    let output = run_bin_with_stdin(&base, Some(&oversized));
    let stdout_text = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr_text = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "stderr: {stderr_text}");
    assert!(stdout_text.contains("denied"), "stdout: {stdout_text}");
    assert!(!stdout_text.contains("approved"), "stdout: {stdout_text}");
}
