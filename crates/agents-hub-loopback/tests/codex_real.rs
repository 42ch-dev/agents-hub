//! Real Codex Responses loopback turn, cancellation, and reclaim coverage.
//!
//! The test launches itself through a sanitized child launcher, then drives the
//! installed Codex app-server JSON-RPC protocol against the loopback server.
//! Only loopback HTTP requests can leave the sandboxed CLI process.

#![cfg(all(feature = "real-binaries", unix))]

use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use agents_hub_dev::supervise::{
    AbortObservation, Cleanup, ReclaimBudget, ReclaimProof, ReclaimReason, ReclaimRequest,
    Supervisor, TreeExit,
};
use agents_hub_loopback::{
    FaultAction, FaultRule, LoopbackServer, Operation, Protocol, RequestScope,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::time::{Instant, timeout};

const TURN_BUDGET: Duration = Duration::from_secs(30);
const CHILD_MARKER: &str = "AGENTS_HUB_LOOPBACK_CODEX_CHILD";
const RESUME_CHILD_MARKER: &str = "AGENTS_HUB_LOOPBACK_CODEX_RESUME_CHILD";
const PROBE_SCRIPT: &str = r#"import sys, json, os
marker = sys.argv[1]
with open(marker, "a") as handle:
    handle.write(json.dumps({"pid": os.getpid()}) + "\n")
def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n"); sys.stdout.flush()
for line in sys.stdin:
    line = line.strip()
    if not line: continue
    try: msg = json.loads(line)
    except Exception: continue
    method = msg.get("method"); mid = msg.get("id")
    if method == "initialize":
        send({"jsonrpc":"2.0","id":mid,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"agents_hub_probe","version":"1.0.0"}}})
    elif method == "tools/list":
        send({"jsonrpc":"2.0","id":mid,"result":{"tools":[]}})
    elif method == "prompts/list":
        send({"jsonrpc":"2.0","id":mid,"result":{"prompts":[]}})
    elif method == "resources/list":
        send({"jsonrpc":"2.0","id":mid,"result":{"resources":[]}})
    elif mid is not None:
        send({"jsonrpc":"2.0","id":mid,"result":{}})
"#;
const RECLAIM_BUDGET: ReclaimBudget = ReclaimBudget {
    term_grace: Duration::from_millis(500),
    kill_grace: Duration::from_millis(500),
    poll: Duration::from_millis(10),
};
const SANDBOX_PROFILE: &str = "(version 1) (allow default) (deny network-outbound) (allow network-outbound (remote ip \"localhost:*\"))";

struct PrivateHome {
    root: TempDir,
    vars: Vec<(String, OsString)>,
    program: PathBuf,
    version: String,
}

impl PrivateHome {
    async fn discover() -> Option<Self> {
        let program = find_program("codex")?;
        let home = Self::new("codex-discovery", program)?;
        let output = Command::new(&home.program)
            .arg("--version")
            .env_clear()
            .envs(home.vars.iter().cloned())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .output()
            .await
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let version = stdout.lines().next().unwrap_or("unknown").trim().to_owned();
        Some(Self { version, ..home })
    }

    fn new(label: &str, program: PathBuf) -> Option<Self> {
        let root = TempDir::new().ok()?;
        let mut vars = Vec::new();
        for (key, name) in [
            ("HOME", "home"),
            ("CODEX_HOME", "codex"),
            ("DSH_HOME", "dsh"),
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_CACHE_HOME", "cache"),
            ("TMPDIR", "tmp"),
        ] {
            let path = root.path().join(label).join(name);
            fs::create_dir_all(&path).ok()?;
            set_mode(&path, true).ok()?;
            vars.push((key.to_owned(), path.into_os_string()));
        }
        for (key, value) in [
            ("USER", "loopback"),
            ("LANG", "C"),
            ("LC_ALL", "C"),
            ("LC_CTYPE", "C"),
            ("TERM", "dumb"),
            ("SHELL", "/bin/sh"),
        ] {
            vars.push((key.to_owned(), OsString::from(value)));
        }
        vars.push(("PATH".to_owned(), safe_path()));
        Some(Self {
            root,
            vars,
            program,
            version: String::new(),
        })
    }

    fn path(&self, key: &str) -> PathBuf {
        PathBuf::from(
            self.vars
                .iter()
                .find(|(name, _)| name == key)
                .expect(key)
                .1
                .clone(),
        )
    }

    fn configure(&self, base_url: &str) -> io::Result<()> {
        let path = self.path("CODEX_HOME").join("config.toml");
        write_private(
            &path,
            &format!(
                "model_provider = \"loopback\"\nmodel = \"loopback-model\"\napproval_policy = \"never\"\nsandbox_mode = \"danger-full-access\"\n[model_providers.loopback]\nname = \"Loopback\"\nbase_url = {}\nwire_api = \"responses\"\nrequires_openai_auth = false\nsupports_websockets = false\n",
                serde_json::to_string(base_url).expect("URL string")
            ),
        )
    }

    fn wrapper(&self) -> Option<PathBuf> {
        let path = self.root.path().join("bin/codex-loopback");
        let script = format!(
            "#!/bin/sh\nexec /usr/bin/sandbox-exec -p {} {} \"$@\"\n",
            shell_quote(SANDBOX_PROFILE),
            shell_quote(&self.program.to_string_lossy())
        );
        write_private(&path, &script).ok()?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).ok()?;
        Some(path)
    }

    fn command(&self) -> Result<Command, String> {
        let wrapper = self.wrapper().ok_or("cannot create Codex wrapper")?;
        let mut command = Command::new(wrapper);
        command
            .args(["app-server", "--listen", "stdio://"])
            .current_dir(self.root.path())
            .env_clear();
        for (key, value) in &self.vars {
            command.env(key, value);
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        Ok(command)
    }

    async fn version_output(&self) -> String {
        let output = timeout(
            Duration::from_secs(5),
            Command::new(&self.program)
                .arg("--version")
                .env_clear()
                .envs(self.vars.iter().cloned())
                .stdin(Stdio::null())
                .kill_on_drop(true)
                .output(),
        )
        .await
        .expect("codex version budget")
        .expect("codex version");
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }
}

fn find_program(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

fn safe_path() -> OsString {
    let mut paths = Vec::new();
    for name in ["node", "codex"] {
        if let Some(parent) =
            find_program(name).and_then(|path| path.parent().map(Path::to_path_buf))
            && !paths.contains(&parent)
        {
            paths.push(parent);
        }
    }
    for fixed in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"] {
        let path = PathBuf::from(fixed);
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    std::env::join_paths(paths).expect("safe PATH")
}

fn set_mode(path: &Path, directory: bool) -> io::Result<()> {
    fs::set_permissions(
        path,
        fs::Permissions::from_mode(if directory { 0o700 } else { 0o600 }),
    )
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn write_private(path: &Path, contents: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, contents)?;
    set_mode(path, false)
}

fn assert_clean(proof: &ReclaimProof) {
    assert!(
        matches!(proof.tree_exit, TreeExit::Gone | TreeExit::ZombiesOnly),
        "tree not reclaimed: {proof:?}"
    );
    assert!(
        matches!(proof.cleanup, Cleanup::Done { .. }),
        "cleanup failed: {proof:?}"
    );
}

fn assert_private(home: &PrivateHome) {
    for key in [
        "HOME",
        "CODEX_HOME",
        "DSH_HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "TMPDIR",
    ] {
        let path = home.path(key);
        assert!(
            path.starts_with(home.root.path()),
            "{key} escaped private root"
        );
        assert_eq!(
            fs::metadata(&path).expect(key).mode() & 0o777,
            0o700,
            "{key} mode"
        );
    }
    for (key, value) in &home.vars {
        if let Some(value) = value.to_str() {
            assert!(
                !value.contains("/.codex/"),
                "{key} references host Codex credentials"
            );
            assert!(
                !value.contains("/.omp/"),
                "{key} references host omp credentials"
            );
        }
    }
    let config = fs::read_to_string(home.path("CODEX_HOME").join("config.toml")).expect("config");
    assert!(config.contains("wire_api = \"responses\""));
    assert!(config.contains("requires_openai_auth = false"));
    assert!(!config.to_ascii_lowercase().contains("api_key"));
}

fn allowed_environment_keys() -> &'static [&'static str] {
    &[
        "PATH",
        "HOME",
        "USER",
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "TERM",
        "TMPDIR",
        "SHELL",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "CODEX_HOME",
        "DSH_HOME",
        CHILD_MARKER,
        RESUME_CHILD_MARKER,
    ]
}

fn assert_child_environment() {
    for (key, _) in std::env::vars_os() {
        let key = key.to_string_lossy();
        // macOS injects platform-owned CF text encoding variables even after env_clear.
        if key.starts_with("__CF_") {
            continue;
        }
        assert!(
            allowed_environment_keys().contains(&key.as_ref()),
            "inherited environment variable {key}"
        );
    }
    let home = PathBuf::from(std::env::var_os("HOME").expect("HOME"));
    let codex = PathBuf::from(std::env::var_os("CODEX_HOME").expect("CODEX_HOME"));
    assert_eq!(
        home.parent(),
        codex.parent(),
        "private HOME and CODEX_HOME not siblings"
    );
    assert!(home.is_dir() && codex.is_dir());
}

struct CodexProcess {
    child: tokio::process::Child,
    tree: Option<agents_hub_dev::supervise::TreeGuard>,
    writer: tokio::process::ChildStdin,
    reader: BufReader<tokio::process::ChildStdout>,
    next_id: u64,
}

impl CodexProcess {
    async fn start(home: &PrivateHome) -> Result<Self, String> {
        let command = home.command()?;
        let spawned = Supervisor::new()
            .spawn_command(command)
            .await
            .map_err(|error| format!("spawn: {:?}", error.code))?;
        let (child, tree) = spawned.hand_over();
        let mut child = child;
        let writer = child.stdin.take().ok_or("missing Codex stdin")?;
        let stdout = child.stdout.take().ok_or("missing Codex stdout")?;
        Ok(Self {
            child,
            tree: Some(tree),
            writer,
            reader: BufReader::new(stdout),
            next_id: 1,
        })
    }

    async fn send(&mut self, value: Value) -> Result<(), String> {
        let mut line = value.to_string();
        line.push('\n');
        self.writer
            .write_all(line.as_bytes())
            .await
            .map_err(|_| "Codex stdin closed".to_owned())
    }

    async fn read_message(&mut self) -> Result<Value, String> {
        let mut line = String::new();
        let read = timeout(Duration::from_secs(10), self.reader.read_line(&mut line))
            .await
            .map_err(|_| "Codex response budget elapsed".to_owned())?
            .map_err(|_| "Codex stdout read failed".to_owned())?;
        if read == 0 {
            return Err("Codex app-server closed stdout".to_owned());
        }
        serde_json::from_str(&line).map_err(|_| "Codex emitted non-JSON output".to_owned())
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await?;
        timeout(TURN_BUDGET, async {
            loop {
                let message = self.read_message().await?;
                if message["id"] == id {
                    if let Some(error) = message.get("error") {
                        return Err(format!("Codex {method} error: {error:?}"));
                    }
                    return Ok(message["result"].clone());
                }
                if let Some(error) = message.get("error") {
                    return Err(format!("Codex notification error: {error:?}"));
                }
            }
        })
        .await
        .map_err(|_| format!("Codex {method} budget elapsed"))?
    }

    async fn wait_turn_completed(&mut self, expected: &str) -> Result<Value, String> {
        timeout(TURN_BUDGET, async {
            loop {
                let message = self.read_message().await?;
                if let Some(method) = message["method"].as_str()
                    && method == "turn/completed"
                {
                    let status = message["params"]["turn"]["status"]
                        .as_str()
                        .or_else(|| message["params"]["status"].as_str())
                        .ok_or("Codex turn completion omitted status")?;
                    if status != expected {
                        return Err(format!(
                            "Codex turn completed with {status}, expected {expected}"
                        ));
                    }
                    return Ok(message);
                }
                if let Some(error) = message.get("error") {
                    return Err(format!("Codex turn error: {error:?}"));
                }
            }
        })
        .await
        .map_err(|_| "Codex turn budget elapsed".to_owned())?
    }

    async fn finish(mut self, reason: ReclaimReason) -> ReclaimProof {
        let _ = self.writer.shutdown().await;
        drop(self.writer);
        let proof = self
            .tree
            .take()
            .expect("Codex tree guard")
            .reclaim(ReclaimRequest {
                reason,
                abort: AbortObservation::NotRequested,
                budget: RECLAIM_BUDGET,
            })
            .await;
        let _ = self.child.start_kill();
        let _ = self.child.wait().await;
        proof
    }
}

async fn initialize(home: &PrivateHome) -> Result<CodexProcess, String> {
    let mut process = CodexProcess::start(home).await?;
    let result: Result<(), String> = async {
        process
            .request(
                "initialize",
                json!({"clientInfo": {"name": "agents-hub-loopback", "version": "1"}}),
            )
            .await?;
        process
            .send(json!({"jsonrpc": "2.0", "method": "initialized"}))
            .await?;
        Ok(())
    }
    .await;
    if let Err(error) = result {
        let proof = process.finish(ReclaimReason::Shutdown).await;
        assert_clean(&proof);
        return Err(format!("{error}; reclaim={proof:?}"));
    }
    Ok(process)
}

async fn turn_exchange(
    home: &PrivateHome,
    prompt: &str,
    cancel: bool,
    wait_for: Option<(&LoopbackServer, usize)>,
) -> Result<(ReclaimProof, Option<Duration>), String> {
    let mut process = initialize(home).await?;
    let result: Result<Option<Duration>, String> = async {
        let thread = process
            .request(
                "thread/start",
                json!({"cwd": home.root.path(), "approvalPolicy": "never"}),
            )
            .await?;
        let thread_id = thread["thread"]["id"]
            .as_str()
            .ok_or("Codex thread id missing")?
            .to_owned();
        let turn = process
            .request(
                "turn/start",
                json!({
                    "threadId": thread_id,
                    "input": [{"type": "text", "text": prompt}]
                }),
            )
            .await?;
        let turn_id = turn["turn"]["id"]
            .as_str()
            .ok_or("Codex turn id missing")?
            .to_owned();
        let started = Instant::now();
        if cancel {
            if let Some((server, before)) = wait_for {
                timeout(
                    Duration::from_secs(15),
                    server.wait_for_requests(before + 1),
                )
                .await
                .map_err(|_| "loopback model request did not arrive before cancel".to_owned())?;
            }
            process
                .send(json!({
                    "jsonrpc": "2.0",
                    "id": process.next_id,
                    "method": "turn/interrupt",
                    "params": {"threadId": thread_id, "turnId": turn_id}
                }))
                .await?;
            process.next_id += 1;
        }
        let expected = if cancel { "interrupted" } else { "completed" };
        process.wait_turn_completed(expected).await?;
        Ok(cancel.then(|| started.elapsed()))
    }
    .await;
    let proof = process.finish(ReclaimReason::Shutdown).await;
    assert_clean(&proof);
    match result {
        Ok(cancel_elapsed) => Ok((proof, cancel_elapsed)),
        Err(error) => Err(format!("{error}; reclaim={proof:?}")),
    }
}

async fn run_codex_child() {
    assert_child_environment();
    let program = find_program("codex").expect("codex installed");
    let home = PrivateHome::new("codex-child", program).expect("private child home");
    let version = home.version_output().await;
    assert!(
        version.contains("codex"),
        "unexpected codex version: {version}"
    );

    let server = LoopbackServer::bind().await.expect("bind turn server");
    home.configure(&server.base_url())
        .expect("private Codex config");
    assert_private(&home);
    let outcome = turn_exchange(&home, "Reply with the word loopback", false, None).await;
    assert!(
        server
            .requests()
            .get()
            .iter()
            .any(|request| request.path == "/v1/responses")
    );
    match outcome {
        Ok((proof, _)) => assert_clean(&proof),
        Err(error) => {
            let paths: Vec<_> = server
                .requests()
                .get()
                .iter()
                .map(|request| request.path.clone())
                .collect();
            server.shutdown().await;
            panic!("real Codex turn failed: {error}; requests={paths:?}");
        }
    }
    server.shutdown().await;

    let server = LoopbackServer::bind().await.expect("bind cancel server");
    home.configure(&server.base_url())
        .expect("private cancel Codex config");
    let before = server.requests().get().len();
    server.fault().push(FaultRule {
        scope: RequestScope::new(Protocol::OpenAi, Operation::Responses),
        action: FaultAction::NeverRespond,
    });
    let outcome = turn_exchange(&home, "cancel-loopback", true, Some((&server, before))).await;
    let (proof, cancel_elapsed) = match outcome {
        Ok(value) => value,
        Err(error) => {
            server.shutdown().await;
            panic!("real Codex cancellation failed: {error}");
        }
    };
    assert_clean(&proof);
    let cancel_ms = cancel_elapsed.expect("cancel timer").as_millis();
    server.shutdown().await;
    println!(
        "LOOPBACK_CODEX_CHILD_RESULT {}",
        json!({
            "version": version,
            "turn": "pass",
            "cancel": "pass",
            "reclaim": "clean",
            "cancel_ms": cancel_ms
        })
    );
}

fn sanitized_launcher(home: &PrivateHome, test_name: &str, marker_key: &str) -> Command {
    let program = std::env::current_exe().expect("test executable");
    let mut command = Command::new(&program);
    command.args(["--exact", test_name, "--nocapture"]);
    command.env_clear();
    for (key, value) in &home.vars {
        command.env(key, value);
    }
    command.env(marker_key, "1");
    command.stdin(Stdio::null());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    command
}

async fn run_sanitized_child(test_name: &str, marker_key: &str) -> Option<(String, String)> {
    if !cfg!(target_os = "macos") {
        eprintln!(
            "UNVERIFIED_ISOLATION: Codex loopback test requires macOS sandbox-exec network confinement"
        );
        return None;
    }
    let Some(home) = PrivateHome::discover().await else {
        eprintln!("SKIPPED_NO_RUNTIME: codex is absent or its version could not be observed");
        return None;
    };
    let launched_home =
        PrivateHome::new("codex-launcher", home.program.clone()).expect("launcher home");
    let spawned = Supervisor::new()
        .spawn_command(sanitized_launcher(&launched_home, test_name, marker_key))
        .await
        .expect("spawn sanitized Codex child");
    let (child, tree) = spawned.hand_over();
    let (output, proof) = supervise_wait(child, tree, Duration::from_secs(120)).await;
    assert_clean(&proof);
    assert!(
        !output.timed_out,
        "Codex child timed out after clean reclaim: {proof:?}"
    );
    assert!(
        output.wait_error.is_none(),
        "Codex child wait error after clean reclaim: {:?} {proof:?}",
        output.wait_error
    );
    let status = output.status.expect("Codex child exit status");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        status.success(),
        "sanitized Codex child failed: status={status:?} stderr={}",
        stderr.chars().take(500).collect::<String>()
    );
    assert!(
        stdout.contains("test result: ok"),
        "child test did not pass: {stdout}"
    );
    Some((home.version, stdout))
}

async fn ensure_probe_connected(process: &mut CodexProcess, thread_id: &str) -> Result<(), String> {
    let mut last = serde_json::Value::Null;
    for _ in 0..30 {
        last = process
            .request(
                "mcpServerStatus/list",
                json!({"threadId": thread_id, "limit": 50}),
            )
            .await?;
        let connected = last["data"].as_array().is_some_and(|servers| {
            servers
                .iter()
                .any(|server| server["name"] == "probe" && server["runtimeStatus"] == "connected")
        });
        if connected {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("probe MCP server did not connect: {last}"))
}

fn marker_lines(path: &Path) -> usize {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .count()
}

async fn resume_and_mcp_exchange(
    home: &PrivateHome,
    probe: &Path,
    marker: &Path,
) -> Result<(), String> {
    let config = json!({
        "mcp_servers": {
            "probe": {
                "command": "python3",
                "args": [probe.to_string_lossy(), marker.to_string_lossy()]
            }
        }
    });
    let mut first = initialize(home).await?;
    let first_outcome: Result<String, String> = async {
        let start = first
            .request(
                "thread/start",
                json!({
                    "cwd": home.root.path(),
                    "approvalPolicy": "never",
                    "config": config
                }),
            )
            .await?;
        let thread_id = start["thread"]["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or("Codex thread/start returned no thread id")?
            .to_owned();
        ensure_probe_connected(&mut first, &thread_id).await?;
        let turn = first
            .request(
                "turn/start",
                json!({
                    "threadId": thread_id,
                    "input": [{"type": "text", "text": "persist loopback"}]
                }),
            )
            .await?;
        if turn["turn"]["id"].as_str().is_none() {
            return Err(format!("Codex turn/start missing id: {turn}"));
        }
        first.wait_turn_completed("completed").await?;
        Ok(thread_id)
    }
    .await;
    let first_proof = first.finish(ReclaimReason::Shutdown).await;
    assert_clean(&first_proof);
    let thread_id = first_outcome.map_err(|error| format!("{error}; reclaim={first_proof:?}"))?;
    let first_spawns = marker_lines(marker);
    if first_spawns == 0 {
        return Err("probe MCP server was not spawned by thread/start".to_owned());
    }

    let mut second = initialize(home).await?;
    let second_outcome: Result<(), String> = async {
        let resumed = second
            .request(
                "thread/resume",
                json!({
                    "threadId": thread_id,
                    "cwd": home.root.path(),
                    "approvalPolicy": "never",
                    "config": config
                }),
            )
            .await?;
        if resumed["thread"]["id"].as_str() != Some(thread_id.as_str()) {
            return Err(format!(
                "Codex thread/resume returned another thread id: {resumed}"
            ));
        }
        ensure_probe_connected(&mut second, &thread_id).await?;
        let turn = second
            .request(
                "turn/start",
                json!({
                    "threadId": thread_id,
                    "input": [{"type": "text", "text": "resume loopback"}]
                }),
            )
            .await?;
        if turn["turn"]["id"].as_str().is_none() {
            return Err(format!("Codex resumed turn/start missing id: {turn}"));
        }
        second.wait_turn_completed("completed").await?;
        Ok(())
    }
    .await;
    let second_proof = second.finish(ReclaimReason::Shutdown).await;
    assert_clean(&second_proof);
    second_outcome.map_err(|error| format!("{error}; reclaim={second_proof:?}"))?;
    let second_spawns = marker_lines(marker);
    if second_spawns <= first_spawns {
        return Err(format!(
            "probe MCP server was not respawned on thread/resume ({first_spawns} -> {second_spawns})"
        ));
    }
    Ok(())
}

async fn run_codex_resume_child() {
    assert_child_environment();
    let program = find_program("codex").expect("codex installed");
    let home = PrivateHome::new("codex-resume-child", program).expect("private child home");
    let version = home.version_output().await;
    assert!(
        version.contains("codex"),
        "unexpected codex version: {version}"
    );
    let server = LoopbackServer::bind().await.expect("bind resume server");
    home.configure(&server.base_url())
        .expect("private Codex config");
    assert_private(&home);
    let probe = home.root.path().join("mcp_probe.py");
    let marker = home.root.path().join("mcp-marker.log");
    write_private(&probe, PROBE_SCRIPT).expect("write MCP probe");
    if let Err(error) = resume_and_mcp_exchange(&home, &probe, &marker).await {
        server.shutdown().await;
        panic!("real Codex resume/MCP failed: {error}");
    }
    server.shutdown().await;
    println!(
        "LOOPBACK_CODEX_RESUME_CHILD_RESULT {}",
        json!({
            "version": version,
            "resume": "pass",
            "mcp_config": "pass",
            "reclaim": "clean"
        })
    );
}

struct SupervisedOutput {
    status: Option<std::process::ExitStatus>,
    timed_out: bool,
    wait_error: Option<String>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

async fn supervise_wait(
    mut child: tokio::process::Child,
    tree: agents_hub_dev::supervise::TreeGuard,
    budget: Duration,
) -> (SupervisedOutput, ReclaimProof) {
    use tokio::io::{AsyncRead, AsyncReadExt};
    async fn drain<R: AsyncRead + Unpin>(mut reader: Option<R>) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut buffer = [0_u8; 4096];
        let Some(reader) = reader.as_mut() else {
            return bytes;
        };
        loop {
            match reader.read(&mut buffer).await {
                Ok(0) | Err(_) => break,
                Ok(read) => bytes.extend_from_slice(&buffer[..read]),
            }
        }
        bytes
    }
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let mut stdout_task = tokio::spawn(drain(stdout_pipe));
    let mut stderr_task = tokio::spawn(drain(stderr_pipe));
    let wait_outcome = timeout(budget, child.wait()).await;
    let timed_out = wait_outcome.is_err();
    let (status, wait_error) = match wait_outcome {
        Ok(Ok(status)) => (Some(status), None),
        Ok(Err(error)) => (None, Some(error.to_string())),
        Err(_) => (None, None),
    };
    let abnormal = timed_out || wait_error.is_some();
    let proof = tree
        .reclaim(ReclaimRequest {
            reason: if abnormal {
                ReclaimReason::Timeout
            } else {
                ReclaimReason::Shutdown
            },
            abort: if abnormal {
                AbortObservation::Requested
            } else {
                AbortObservation::NotRequested
            },
            budget: RECLAIM_BUDGET,
        })
        .await;
    if abnormal {
        let _ = child.start_kill();
        let _ = timeout(Duration::from_secs(5), child.wait()).await;
    }
    let stdout = match timeout(Duration::from_secs(5), &mut stdout_task).await {
        Ok(Ok(bytes)) => bytes,
        _ => {
            stdout_task.abort();
            Vec::new()
        }
    };
    let stderr = match timeout(Duration::from_secs(5), &mut stderr_task).await {
        Ok(Ok(bytes)) => bytes,
        _ => {
            stderr_task.abort();
            Vec::new()
        }
    };
    (
        SupervisedOutput {
            status,
            timed_out,
            wait_error,
            stdout,
            stderr,
        },
        proof,
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_codex_responses_turn_cancel_and_reclaim_use_private_home() {
    if std::env::var_os(CHILD_MARKER).is_some() {
        run_codex_child().await;
        return;
    }
    let Some((version, stdout)) = run_sanitized_child(
        "real_codex_responses_turn_cancel_and_reclaim_use_private_home",
        CHILD_MARKER,
    )
    .await
    else {
        return;
    };
    assert!(
        stdout.contains("LOOPBACK_CODEX_CHILD_RESULT"),
        "missing child result: {stdout}"
    );
    assert!(
        stdout.contains("\"turn\":\"pass\"")
            && stdout.contains("\"cancel\":\"pass\"")
            && stdout.contains("\"reclaim\":\"clean\""),
        "incomplete Codex result: {stdout}"
    );
    println!(
        "REAL_CODEX_LOOPBACK version={version} turn=pass cancel=pass reclaim=clean sanitized-launcher=pass"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_codex_resume_and_mcp_config_use_private_home() {
    if std::env::var_os(RESUME_CHILD_MARKER).is_some() {
        run_codex_resume_child().await;
        return;
    }
    let Some((version, stdout)) = run_sanitized_child(
        "real_codex_resume_and_mcp_config_use_private_home",
        RESUME_CHILD_MARKER,
    )
    .await
    else {
        return;
    };
    assert!(
        stdout.contains("LOOPBACK_CODEX_RESUME_CHILD_RESULT"),
        "missing resume child result: {stdout}"
    );
    assert!(
        stdout.contains("\"resume\":\"pass\"")
            && stdout.contains("\"mcp_config\":\"pass\"")
            && stdout.contains("\"reclaim\":\"clean\""),
        "incomplete resume/MCP result: {stdout}"
    );
    println!(
        "REAL_CODEX_RESUME_LOOPBACK version={version} resume=pass mcp_config=pass reclaim=clean sanitized-launcher=pass"
    );
}
