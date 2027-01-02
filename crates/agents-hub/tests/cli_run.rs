//! Integration tests for `agents-hub run`.

use std::process::{Command, Output};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_agents-hub")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[cfg(unix)]
fn mock_acp() -> String {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mock-acp");
    path.to_str().expect("utf8 fixture path").to_owned()
}

#[cfg(unix)]
fn run(args: &[&str]) -> Output {
    Command::new(bin())
        .args(args)
        .output()
        .expect("run agents-hub")
}

#[cfg(unix)]
const CANARY_ENV_VALUE: &str = "env-leak-canary-123456";

#[cfg(unix)]
const R5_NUM_SECRET_CANARY: &str = "73910482";

#[cfg(unix)]
fn canary_path() -> String {
    ["", "Users", "fake-victim-9f27", ".ssh", "id_rsa"].join("/")
}

#[cfg(unix)]
fn key_canary_path() -> String {
    ["", "Users", "canary-r5-victim-7719", ".ssh", "id_rsa"].join("/")
}

#[cfg(unix)]
fn canary_token() -> String {
    ["sk", "-", "leakcanary123456789"].concat()
}

#[cfg(unix)]
const SHORT_SECRET_TOKEN_CANARY: &str = "abc123";

#[cfg(unix)]
const SHORT_PASSWORD_CANARY: &str = "hunter2";

#[cfg(unix)]
const VAR_TMP_CANARY: &str = "/var/tmp/secret-tmp-file";

#[cfg(unix)]
fn custom_tmpdir() -> String {
    ["", "var", "custom-tmpdir-4f2a"].join("/")
}

#[cfg(unix)]
fn assert_no_canaries(label: &str, text: &str) {
    let path = canary_path();
    let token = canary_token();
    let key_path = key_canary_path();
    let tmp = custom_tmpdir();
    let tmp_file = format!("{tmp}/custom-tmp-file");
    for canary in [
        path.as_str(),
        key_path.as_str(),
        token.as_str(),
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

#[cfg(unix)]
fn run_with_env(args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut command = Command::new(bin());
    command.args(args);
    for (key, value) in env {
        command.env(key, value);
    }
    command.output().expect("run agents-hub")
}

#[cfg(unix)]
fn run_with_stdin(args: &[&str], input: Option<&str>) -> Output {
    run_with_stdin_env(args, input, &[])
}

#[cfg(unix)]
fn run_with_stdin_env(args: &[&str], input: Option<&str>, env: &[(&str, &str)]) -> Output {
    use std::io::Write;
    use std::process::Stdio;

    let mut command = Command::new(bin());
    command
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in env {
        command.env(key, value);
    }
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

#[cfg(unix)]
#[test]
fn run_acp_streams_ok_and_prints_reclaim() {
    let fixture = mock_acp();
    let output = run(&[
        "run",
        "--profile",
        "agentic",
        "--acp",
        &fixture,
        "--acp-arg",
        "ok",
        "--acp-arg",
        "ignored",
        "Reply with OK",
    ]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let out = stdout(&output);
    assert!(out.contains("OK"), "stdout: {out}");
    assert!(out.contains("reclaim:"), "stdout: {out}");
    assert!(out.contains("class=reclaimed"), "stdout: {out}");
    assert!(out.contains("reason=shutdown"), "stdout: {out}");
    assert!(!out.contains(&fixture), "stdout leaked fixture path: {out}");
    assert!(
        stderr(&output).contains("[usage]"),
        "stderr: {}",
        stderr(&output)
    );
}

#[cfg(unix)]
#[test]
fn run_json_emits_parseable_ndjson() {
    let fixture = mock_acp();
    let output = run(&["run", "--json", "--acp", &fixture, "Reply with OK"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let out = stdout(&output);
    assert!(!out.contains(&fixture), "stdout leaked fixture path: {out}");
    let events: Vec<serde_json::Value> = out
        .lines()
        .map(|line| serde_json::from_str(line).expect("NDJSON event"))
        .collect();
    assert!(
        events.iter().any(|event| event["type"] == "frame"
            && event["kind"] == "text"
            && event["delta"] == "OK"),
        "events: {events:?}"
    );
    assert!(
        events.iter().any(|event| event["type"] == "frame"
            && event["kind"] == "usage"
            && event["usage"]["context_window_used"] == 1200),
        "events: {events:?}"
    );
    assert!(
        events
            .iter()
            .any(|event| event["type"] == "outcome" && event["stop"] == "end_turn"),
        "events: {events:?}"
    );
    assert!(
        events
            .iter()
            .any(|event| event["type"] == "reclaim" && event["class"] == "reclaimed"),
        "events: {events:?}"
    );
}

#[cfg(unix)]
#[test]
fn run_interactive_approval_allows_and_denies() {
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
    let approved = run_with_stdin(&base, Some("y\n"));
    assert!(approved.status.success(), "stderr: {}", stderr(&approved));
    let approved_stdout = stdout(&approved);
    assert!(
        approved_stdout.contains("approved"),
        "stdout: {approved_stdout}"
    );
    assert!(
        approved_stdout.contains("reclaim:"),
        "stdout: {approved_stdout}"
    );
    assert!(
        stderr(&approved).contains("[y/N]"),
        "stderr: {}",
        stderr(&approved)
    );
    assert!(
        !stderr(&approved).contains(&fixture),
        "stderr leaked fixture path: {}",
        stderr(&approved)
    );

    let denied = run_with_stdin(&base, Some("n\n"));
    assert!(denied.status.success(), "stderr: {}", stderr(&denied));
    let denied_stdout = stdout(&denied);
    assert!(denied_stdout.contains("denied"), "stdout: {denied_stdout}");
    assert!(
        denied_stdout.contains("reclaim:"),
        "stdout: {denied_stdout}"
    );
    assert!(
        stderr(&denied).contains("[y/N]"),
        "stderr: {}",
        stderr(&denied)
    );

    let eof = run_with_stdin(&base, None);
    assert!(eof.status.success(), "stderr: {}", stderr(&eof));
    assert!(stdout(&eof).contains("denied"), "stdout: {}", stdout(&eof));
    assert!(
        stdout(&eof).contains("reclaim:"),
        "stdout: {}",
        stdout(&eof)
    );
}

#[cfg(unix)]
fn run_with_signals(
    args: &[&str],
    signals: &[i32],
    timeout: std::time::Duration,
) -> (std::process::ExitStatus, String, String) {
    use std::io::Read;
    use std::process::{ExitStatus, Stdio};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }

    fn wait_with_timeout(child: &mut std::process::Child, timeout: Duration) -> ExitStatus {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = child.try_wait().expect("try_wait") {
                return status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                panic!("agents-hub did not exit within {timeout:?}");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    let mut child = Command::new(bin())
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn agents-hub");
    let mut stdout_pipe = child.stdout.take().expect("piped stdout");
    let (tx, rx) = mpsc::channel::<String>();
    let reader = std::thread::spawn(move || {
        let mut buffer = [0_u8; 1];
        loop {
            match stdout_pipe.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let chunk = String::from_utf8_lossy(&buffer).into_owned();
                    if tx.send(chunk).is_err() {
                        break;
                    }
                }
            }
        }
    });

    let mut seen = String::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while seen.is_empty() {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .expect("turn did not start");
        let chunk = rx.recv_timeout(remaining).expect("turn did not start");
        seen.push_str(&chunk);
    }
    let pid = child.id() as i32;
    for (index, signal) in signals.iter().enumerate() {
        unsafe {
            kill(pid, *signal);
        }
        if index + 1 < signals.len() {
            std::thread::sleep(Duration::from_millis(300));
        }
    }
    let status = wait_with_timeout(&mut child, timeout);
    reader.join().expect("stdout reader");
    while let Ok(chunk) = rx.try_recv() {
        seen.push_str(&chunk);
    }
    let mut stderr_text = String::new();
    if let Some(mut stderr_pipe) = child.stderr.take() {
        stderr_pipe
            .read_to_string(&mut stderr_text)
            .expect("read stderr");
    }
    (status, seen, stderr_text)
}

#[cfg(unix)]
#[test]
fn run_sigint_cancel_paths_print_reclaim() {
    let fixture = mock_acp();
    for (mode, signals, timeout_secs, expect_waiting) in [
        ("hang", &[2_i32][..], 10_u64, true),
        ("ignore-cancel", &[2_i32][..], 5, true),
        ("ignore-cancel", &[2_i32, 2][..], 5, false),
    ] {
        let (status, seen, stderr_text) = run_with_signals(
            &["run", "--acp", &fixture, "--acp-arg", mode, "wait"],
            signals,
            std::time::Duration::from_secs(timeout_secs),
        );
        let label = format!("{mode} {signals:?}");
        assert_eq!(status.code(), Some(130), "{label} stderr: {stderr_text}");
        if expect_waiting {
            assert!(seen.contains("waiting"), "{label} stdout: {seen}");
        }
        assert!(seen.contains("reclaim:"), "{label} stdout: {seen}");
        let expected_class = if mode == "hang" {
            "class=reclaimed"
        } else {
            "class=cancelled"
        };
        assert!(seen.contains(expected_class), "{label} stdout: {seen}");
        assert!(
            stderr_text.contains("cancelled"),
            "{label} stderr: {stderr_text}"
        );
    }
}

#[cfg(unix)]
#[test]
fn run_redacts_paths_secrets_and_env_values() {
    let fixture = mock_acp();
    let env = [
        ("SERVE_SECRET_TOKEN", CANARY_ENV_VALUE),
        ("R5_NUM_SECRET", R5_NUM_SECRET_CANARY),
    ];
    for extra in [Vec::<&str>::new(), vec!["--json"]] {
        let mut args = vec!["run"];
        args.extend(extra);
        args.extend(["--acp", fixture.as_str(), "--acp-arg", "leak", "leak"]);
        let output = run_with_env(&args, &env);
        assert!(
            output.status.success(),
            "args {args:?} stderr: {}",
            stderr(&output)
        );
        let out = stdout(&output);
        let err = stderr(&output);
        assert_no_canaries("run stdout", &out);
        assert_no_canaries("run stderr", &err);
        assert!(out.contains("<path>"), "stdout missing path marker: {out}");
        assert!(
            out.contains("<redacted>"),
            "stdout missing redacted marker: {out}"
        );
        if args.contains(&"--json") {
            let tool_call = out
                .lines()
                .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                .find(|value| value["type"] == "frame" && value["kind"] == "tool_call")
                .unwrap_or_else(|| panic!("missing tool_call frame: {out}"));
            assert_eq!(tool_call["input"]["<path>"], "keypath", "{tool_call}");
            assert_eq!(tool_call["input"]["<redacted>"], "keyenv", "{tool_call}");
            assert_eq!(tool_call["input"]["numSecret"], "<redacted>", "{tool_call}");
        }
    }

    let interactive = run_with_stdin_env(
        &[
            "run",
            "--acp",
            &fixture,
            "--acp-arg",
            "leak",
            "--permission",
            "interactive",
            "leak",
        ],
        Some("n\n"),
        &env,
    );
    assert!(
        interactive.status.success(),
        "stderr: {}",
        stderr(&interactive)
    );
    let out = stdout(&interactive);
    let err = stderr(&interactive);
    assert_no_canaries("interactive stdout", &out);
    assert_no_canaries("interactive stderr", &err);
    assert!(err.contains("[y/N]"), "stderr: {err}");
    assert!(err.contains("<path>"), "stderr: {err}");
    assert!(err.contains("<redacted>"), "stderr: {err}");
}

#[cfg(unix)]
#[test]
fn run_redacts_short_env_values_and_temp_paths() {
    let fixture = mock_acp();
    let tmp = custom_tmpdir();
    let env = [
        ("SHORT_SECRET_TOKEN", SHORT_SECRET_TOKEN_CANARY),
        ("PASSWORD", SHORT_PASSWORD_CANARY),
        ("TMPDIR", tmp.as_str()),
    ];
    for extra in [Vec::<&str>::new(), vec!["--json"]] {
        let mut args = vec!["run"];
        args.extend(extra);
        args.extend(["--acp", fixture.as_str(), "--acp-arg", "leak", "leak"]);
        let output = run_with_env(&args, &env);
        assert!(
            output.status.success(),
            "args {args:?} stderr: {}",
            stderr(&output)
        );
        let out = stdout(&output);
        let err = stderr(&output);
        assert_no_canaries("run stdout", &out);
        assert_no_canaries("run stderr", &err);
        assert!(out.contains("<path>"), "stdout missing path marker: {out}");
        assert!(
            out.contains("<redacted>"),
            "stdout missing redacted marker: {out}"
        );
    }

    let interactive = run_with_stdin_env(
        &[
            "run",
            "--acp",
            &fixture,
            "--acp-arg",
            "leak",
            "--permission",
            "interactive",
            "leak",
        ],
        Some("n\n"),
        &env,
    );
    assert!(
        interactive.status.success(),
        "stderr: {}",
        stderr(&interactive)
    );
    let out = stdout(&interactive);
    let err = stderr(&interactive);
    assert_no_canaries("interactive stdout", &out);
    assert_no_canaries("interactive stderr", &err);
    assert!(err.contains("[y/N]"), "stderr: {err}");
    assert!(err.contains("<path>"), "stderr: {err}");
    assert!(err.contains("<redacted>"), "stderr: {err}");
}

#[cfg(unix)]
fn run_leak_mode(mode: &str, env: &[(&str, &str)], json: bool) -> Output {
    let fixture = mock_acp();
    let mut args = vec!["run"];
    if json {
        args.push("--json");
    }
    args.extend(["--acp", fixture.as_str(), "--acp-arg", mode, "leak"]);
    let output = run_with_env(&args, env);
    assert!(
        output.status.success(),
        "mode {mode} json {json} stderr: {}",
        stderr(&output)
    );
    output
}

#[cfg(unix)]
fn assert_text_free_of(label: &str, text: &str, canaries: &[&str]) {
    for canary in canaries {
        assert!(
            !text.contains(canary),
            "{label} leaked canary {canary}: {text}"
        );
    }
}

#[cfg(unix)]
fn ndjson_deltas(out: &str, kind: &str) -> String {
    let mut deltas = String::new();
    for line in out.lines() {
        let Ok(event) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if event["type"] == "frame"
            && event["kind"] == kind
            && let Some(delta) = event["delta"].as_str()
        {
            deltas.push_str(delta);
        }
    }
    deltas
}

#[cfg(unix)]
#[test]
fn run_redacts_split_canaries_across_streamed_deltas() {
    let path = canary_path();
    let token = canary_token();
    let split_path = ["", "Users", "alice-other", ".ssh", "id_rsa"].join("/");
    let thought_path = ["", "Users", "thought-victim", ".ssh", "id_rsa"].join("/");
    let env = [("SERVE_SECRET_TOKEN", CANARY_ENV_VALUE)];
    let canaries = [
        path.as_str(),
        split_path.as_str(),
        thought_path.as_str(),
        token.as_str(),
        CANARY_ENV_VALUE,
    ];
    for json in [false, true] {
        let output = run_leak_mode("split-leak", &env, json);
        let out = stdout(&output);
        let err = stderr(&output);
        assert_text_free_of("stdout", &out, &canaries);
        assert_text_free_of("stderr", &err, &canaries);
        if json {
            let text = ndjson_deltas(&out, "text");
            let thought = ndjson_deltas(&out, "thought");
            assert!(text.contains("split-ok"), "text: {text}");
            assert!(text.contains("visible-text"), "text: {text}");
            assert!(text.contains("<path>"), "text: {text}");
            assert!(text.contains("<redacted>"), "text: {text}");
            assert!(thought.contains("<path>"), "thought: {thought}");
            assert!(thought.contains("<redacted>"), "thought: {thought}");
        } else {
            assert!(out.contains("split-ok"), "stdout: {out}");
            assert!(
                out.contains("visible-text"),
                "stdout missing trailing text: {out}"
            );
            assert!(out.contains("<path>"), "stdout: {out}");
            assert!(out.contains("<redacted>"), "stdout: {out}");
        }
    }
}

#[cfg(unix)]
#[test]
fn run_redacts_long_split_canaries_across_streamed_deltas() {
    let long_env = format!("env-long-canary-{}-env-tail-canary", "e".repeat(280));
    let mid_env = "MidWordCanary42";
    let env = [
        ("SERVE_SECRET_TOKEN", long_env.as_str()),
        ("MID_SECRET_TOKEN", mid_env),
    ];
    let canaries = [
        "path-tail-canary",
        "tokentailcanary",
        "QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVo",
        "PRIVATE KEY",
        "env-long-canary",
        "env-tail-canary",
        mid_env,
    ];
    for json in [false, true] {
        let output = run_leak_mode("split-leak-long", &env, json);
        let out = stdout(&output);
        let err = stderr(&output);
        assert_text_free_of("stdout", &out, &canaries);
        assert_text_free_of("stderr", &err, &canaries);
        assert!(out.contains("<path>"), "stdout: {out}");
        assert!(out.contains("<redacted>"), "stdout: {out}");
        if json {
            let text = ndjson_deltas(&out, "text");
            assert_text_free_of("text", &text, &canaries);
            assert!(text.contains("split-long-ok"), "text: {text}");
            assert!(text.contains("after-pem"), "text: {text}");
            assert!(text.contains("visible-long-text"), "text: {text}");
            assert!(text.contains("foo<redacted>"), "text: {text}");
            assert!(text.contains("<path>"), "text: {text}");
            assert!(text.contains("<redacted>"), "text: {text}");
        } else {
            assert!(out.contains("split-long-ok"), "stdout: {out}");
            assert!(out.contains("after-pem"), "stdout: {out}");
            assert!(out.contains("visible-long-text"), "stdout: {out}");
            assert!(out.contains("foo<redacted>"), "stdout: {out}");
        }
    }
}

#[cfg(unix)]
#[test]
fn run_sigint_during_slow_open_session_reclaims_and_exits_130() {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }

    let fixture = mock_acp();
    let dir = tempfile::tempdir().expect("tempdir");
    let pid_file = dir.path().join("mock.pid");
    let pid_arg = pid_file.to_str().expect("pid path").to_owned();
    let mut child = Command::new(bin())
        .args(["run", "--acp", &fixture, "--acp-arg", "slow-init", "hello"])
        .env("MOCK_ACP_PID_FILE", &pid_arg)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn agents-hub");

    let startup_deadline = Instant::now() + Duration::from_secs(5);
    while !pid_file.exists() {
        if Instant::now() >= startup_deadline {
            let _ = child.kill();
            panic!("slow handshake did not start");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // SAFETY: the target is the child process this test spawned.
    unsafe {
        kill(child.id() as i32, 2);
    }

    let deadline = Instant::now() + Duration::from_secs(3);
    let status = loop {
        if let Some(status) = child.try_wait().expect("try_wait") {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("agents-hub did not exit within 3s after SIGINT");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let output = child.wait_with_output().expect("wait for output");
    let out = stdout(&output);
    let err = stderr(&output);
    assert_eq!(status.code(), Some(130), "stdout: {out} stderr: {err}");
    assert!(out.contains("reclaim:"), "stdout: {out}");
    assert!(out.contains("class="), "stdout: {out}");
    assert!(!out.contains(&fixture), "stdout leaked fixture path: {out}");
    assert!(err.contains("cancelled"), "stderr: {err}");
}

#[cfg(unix)]
#[test]
fn run_ctrl_c_during_interactive_approval_with_stdin_open_exits_130() {
    use std::io::Read;
    use std::process::Stdio;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }

    let fixture = mock_acp();
    let mut child = Command::new(bin())
        .args([
            "run",
            "--acp",
            &fixture,
            "--acp-arg",
            "permission",
            "--permission",
            "interactive",
            "Use the tool",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn agents-hub");
    // Keep stdin open, as a terminal or supervisor does, until after exit.
    let stdin = child.stdin.take().expect("piped stdin");
    let mut stdout_pipe = child.stdout.take().expect("piped stdout");
    let mut stderr_pipe = child.stderr.take().expect("piped stderr");
    let stderr_text = Arc::new(Mutex::new(String::new()));
    let stderr_clone = Arc::clone(&stderr_text);
    let stderr_reader = std::thread::spawn(move || {
        let mut chunk = [0_u8; 1024];
        loop {
            match stderr_pipe.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => stderr_clone
                    .lock()
                    .expect("stderr buffer")
                    .push_str(&String::from_utf8_lossy(&chunk[..n])),
            }
        }
    });

    let prompt_deadline = Instant::now() + Duration::from_secs(10);
    while !stderr_text.lock().expect("stderr buffer").contains("[y/N]") {
        if Instant::now() >= prompt_deadline {
            let _ = child.kill();
            panic!("approval prompt was not printed");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // SAFETY: the target is the child process this test spawned.
    unsafe {
        kill(child.id() as i32, 2);
    }

    let deadline = Instant::now() + Duration::from_secs(3);
    let status = loop {
        if let Some(status) = child.try_wait().expect("try_wait") {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("agents-hub did not exit within 3s after SIGINT while stdin stayed open");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    drop(stdin);
    let mut out = String::new();
    stdout_pipe.read_to_string(&mut out).expect("read stdout");
    stderr_reader.join().expect("stderr reader");
    let err = stderr_text.lock().expect("stderr buffer").clone();
    assert_eq!(status.code(), Some(130), "stdout: {out} stderr: {err}");
    assert!(out.contains("reclaim:"), "stdout: {out}");
    // mock-acp `permission` settles protocol cancel promptly once interactive
    // approval wakes on cancel, matching `hang` mode in run_sigint_cancel_paths_print_reclaim.
    assert!(out.contains("class=reclaimed"), "stdout: {out}");
    assert!(err.contains("cancelled"), "stderr: {err}");
}

#[cfg(unix)]
#[test]
fn run_turn_error_still_closes_with_reclaim_and_is_sanitized() {
    let fixture = mock_acp();
    let output = run(&[
        "run",
        "--json",
        "--acp",
        &fixture,
        "--acp-arg",
        "error",
        "hello",
    ]);
    assert_eq!(output.status.code(), Some(1));
    let out = stdout(&output);
    assert!(!out.contains(&fixture), "stdout leaked fixture path: {out}");
    let events: Vec<serde_json::Value> = out
        .lines()
        .map(|line| serde_json::from_str(line).expect("NDJSON event"))
        .collect();
    assert!(
        events
            .iter()
            .any(|event| event["type"] == "outcome" && event["status"] == "error"),
        "events: {events:?}"
    );
    assert!(
        events
            .iter()
            .any(|event| event["type"] == "reclaim" && event["class"] == "reclaimed"),
        "events: {events:?}"
    );
    let message = stderr(&output);
    assert!(message.contains("error:"), "stderr: {message}");
    assert!(
        !message.contains(&fixture),
        "stderr leaked fixture path: {message}"
    );
}

#[cfg(unix)]
#[test]
fn run_cwd_is_used_without_leaking_paths() {
    let fixture = mock_acp();
    let dir = tempfile::tempdir().expect("tempdir");
    let cwd = dir.path().to_str().expect("utf8 tempdir");
    let output = run(&["run", "--acp", &fixture, "--cwd", cwd, "hello"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let out = stdout(&output);
    assert!(out.contains("OK"), "stdout: {out}");
    assert!(out.contains("reclaim:"), "stdout: {out}");
    assert!(!out.contains(cwd), "stdout leaked cwd: {out}");
    assert!(
        !stderr(&output).contains(cwd),
        "stderr leaked cwd: {}",
        stderr(&output)
    );
}

#[test]
fn run_unknown_agent_is_sanitized_and_exits_nonzero() {
    let dir = tempfile::tempdir().expect("tempdir");
    let raw = dir.path().to_str().expect("utf8 tempdir");
    let output = run_unix_or_any(&["run", "--agent", raw, "hello"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty(), "stdout: {}", stdout(&output));
    let message = stderr(&output);
    assert!(message.contains("NOT_INSTALLED"), "stderr: {message}");
    assert!(
        !message.contains(raw),
        "stderr leaked agent path: {message}"
    );
}

#[test]
fn run_invalid_flags_and_profiles_exit_2() {
    for args in [
        vec!["run", "--bogus", "hello"],
        vec!["run"],
        vec!["run", "--permission", "nope", "hello"],
        vec!["run", "--timeout-ms", "0", "hello"],
    ] {
        let output = run_unix_or_any(&args);
        assert_eq!(output.status.code(), Some(2), "args: {args:?}");
        assert!(output.stdout.is_empty(), "args: {args:?}");
        let message = stderr(&output);
        assert!(
            message.contains("usage error"),
            "args: {args:?}, stderr: {message}"
        );
    }
}

#[test]
fn run_non_agentic_profiles_report_only_agentic_is_supported() {
    for profile in ["pure_reasoning", "structured_shot", "bogus"] {
        let output = run_unix_or_any(&["run", "--profile", profile, "hello"]);
        assert_eq!(output.status.code(), Some(2), "profile: {profile}");
        assert!(output.stdout.is_empty(), "profile: {profile}");
        assert!(
            stderr(&output).contains("usage error: run supports only --profile agentic"),
            "profile: {profile}, stderr: {}",
            stderr(&output)
        );
    }
}

fn run_unix_or_any(args: &[&str]) -> Output {
    Command::new(bin())
        .args(args)
        .output()
        .expect("run agents-hub")
}

#[cfg(unix)]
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

#[cfg(unix)]
#[test]
fn run_redacts_split_tool_call_updates_across_frames() {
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
    for json_mode in [false, true] {
        let mut args = vec!["run"];
        if json_mode {
            args.push("--json");
        }
        args.extend(["--acp", script.as_str(), "split"]);
        let output = run(&args);
        assert!(
            output.status.success(),
            "json {json_mode} stderr: {}",
            stderr(&output)
        );
        let out = stdout(&output);
        let err = stderr(&output);
        assert!(!out.contains("live1234567890"), "stdout leaked: {out}");
        assert!(!out.contains("sk-live1234567890"), "stdout leaked: {out}");
        assert!(!err.contains("live1234567890"), "stderr leaked: {err}");
        if json_mode {
            let updates: Vec<serde_json::Value> = out
                .lines()
                .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                .filter(|value| value["type"] == "frame" && value["kind"] == "tool_call_update")
                .collect();
            let combined: String = updates
                .iter()
                .filter_map(|value| value["output"].as_str())
                .collect();
            assert!(
                !combined.contains("live1234567890"),
                "split tool token leaked: {combined}"
            );
            assert!(combined.contains("<redacted>"), "output: {combined}");
        }
    }
}

#[cfg(unix)]
#[test]
fn run_redacts_extended_secret_patterns_across_deltas() {
    let dir = tempfile::tempdir().expect("tempdir");
    let script = write_acp_script(
        &dir,
        "patterns-acp",
        r#"
    const payload = [
      "plain ",
      "bEaReR " + "AbCd+EfGh/IjKl=MnOp~Qr ",
      "BASIC " + "dXNlcjpwYXNz+==" + " ",
      "github_pat_" + "abcdefgh12345678 ",
      "AIza" + "SyDummyCanary1234567890 ",
      "ASIA" + "ABCDEFGHIJKLMNOP ",
      "eyJ" + "hbGciOiJIUzI1NiJ9.eyJzdWIiOiJjYW5hcnkifQ.sig123456 ",
      "https://victim:" + "canarypass123" + "@example.com/path ",
      "-----BEGIN " + "PGP PRIVATE KEY BLOCK-----\nPGPBODYcanary\n-----END " + "PGP PRIVATE KEY BLOCK----- ",
      "C:\\Users\\bob\\secret.txt c:/USERS/bob/secret.txt ",
      "tail",
    ].join("");
    for (let i = 0; i < payload.length; i += 7) text(payload.slice(i, i + 7));
"#,
    );
    let canaries = [
        "AbCd+EfGh/IjKl=MnOp~Qr",
        "dXNlcjpwYXNz",
        "abcdefgh12345678",
        "SyDummyCanary1234567890",
        "ABCDEFGHIJKLMNOP",
        "hbGciOiJIUzI1NiJ9",
        "canarypass123",
        "PGPBODYcanary",
        "BEGIN PGP PRIVATE KEY",
        "bob\\secret.txt",
        "bob/secret.txt",
    ];
    for json_mode in [false, true] {
        let mut args = vec!["run"];
        if json_mode {
            args.push("--json");
        }
        args.extend(["--acp", script.as_str(), "patterns"]);
        let output = run(&args);
        assert!(
            output.status.success(),
            "json {json_mode} stderr: {}",
            stderr(&output)
        );
        let out = stdout(&output);
        let err = stderr(&output);
        for canary in canaries {
            assert!(!out.contains(canary), "stdout leaked {canary}: {out}");
            assert!(!err.contains(canary), "stderr leaked {canary}: {err}");
        }
        assert!(out.contains("plain"), "stdout: {out}");
        assert!(out.contains("tail"), "stdout: {out}");
        assert!(out.contains("<redacted>"), "stdout: {out}");
        if json_mode {
            let text = ndjson_deltas(&out, "text");
            assert!(text.contains("plain"), "text: {text}");
            assert!(text.contains("tail"), "text: {text}");
            assert!(text.contains("<redacted>"), "text: {text}");
            assert!(text.contains("<path>"), "text: {text}");
        }
    }
}
