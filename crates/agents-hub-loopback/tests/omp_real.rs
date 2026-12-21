//! Real omp PureReasoning loopback positive turn and refusal matrix.
//!
//! The harness launches the installed real `omp` binary through a test-only
//! runtime wrapper. For the sealed positive turn the wrapper passes the exact
//! production argv through. For refusal states the wrapper injects runtime
//! drift (config/argv changes, or RPC response corruption for the two states
//! real omp cannot produce under the sealed launch) while keeping the driver's
//! own sealed argv logged and unchanged at the transport boundary.

#![cfg(all(feature = "real-binaries", target_os = "macos"))]

use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;

use agents_hub_dev::supervise::{
    AbortObservation, Cleanup, ReclaimBudget, ReclaimProof, ReclaimReason, ReclaimRequest,
    Supervisor, TreeExit,
};
use agents_hub::{
    CapabilitySupport, Destination, Driver, FrameSink, McpServer, McpTransport, ProfileBinding,
    PureReasoning, Refusal, Refused, RuntimeRegistry, SessionOptions, SessionProfile, StopReason,
    Transport, TurnFrame, TurnRequest, VerifiedRuntime,
};
use agents_hub::{OmpRpcDriver, OmpRpcSession};
use agents_hub_dev::{OmpRpcLoopbackConfig, OmpRpcLoopbackDriver};
use agents_hub_loopback::LoopbackServer;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::process::Command;
use tokio::time::timeout;

const CHILD_MARKER: &str = "AGENTS_HUB_LOOPBACK_OMP_CHILD";
const TURN_BUDGET: Duration = Duration::from_secs(60);
const CHILD_BUDGET: Duration = Duration::from_secs(180);
const RECLAIM_BUDGET: ReclaimBudget = ReclaimBudget {
    term_grace: Duration::from_millis(500),
    kill_grace: Duration::from_millis(500),
    poll: Duration::from_millis(10),
};
const SANDBOX_PROFILE: &str = "(version 1) (allow default) (deny network-outbound) (allow network-outbound (remote ip \"localhost:*\"))";

const REFUSAL_CASES: &[(&str, Refusal)] = &[
    ("state-missing", Refusal::PreludeStateMissing),
    ("system-prompt", Refusal::SealSystemPromptNotEmpty),
    ("tools", Refusal::SealToolsNotEmpty),
    ("history", Refusal::SealHistoryNotEmpty),
    ("model-unreadable", Refusal::PreludeModelUnreadable),
    ("model-list-not-pinned", Refusal::PreludeModelListNotPinned),
    ("destination-changed", Refusal::DestinationChanged),
    ("upstream-changed", Refusal::UpstreamChanged),
];

const PY_WRAPPER: &str = r#"import json, os, re, subprocess, sys
REAL_OMP = __REAL_OMP__
LOG_PATH = __LOG_PATH__
args = sys.argv[1:]
if args in (["--version"], ["-v"]):
    os.execv(REAL_OMP, [REAL_OMP] + args)
try:
    fd = os.open(LOG_PATH, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600)
    with os.fdopen(fd, "a") as log:
        log.write(json.dumps({
            "argv": args,
            "cwd": os.getcwd(),
            "env": {k: os.environ.get(k) for k in sorted(os.environ)},
        }) + "\n")
except Exception:
    pass

overlay_path = None
model_index = None
for index, value in enumerate(args):
    if value == "--config" and index + 1 < len(args):
        overlay_path = args[index + 1]
    if value == "--model" and index + 1 < len(args):
        model_index = index + 1

def read(path):
    try:
        with open(path, "r") as handle:
            return handle.read()
    except Exception:
        return ""

def write(path, contents):
    with open(path, "w") as handle:
        handle.write(contents)

overlay_text = read(overlay_path) if overlay_path else ""
match = re.search(r"__omp_case__/([A-Za-z0-9_-]+)", overlay_text)
scenario = match.group(1) if match else "positive"
cwd = os.getcwd()

if scenario == "system-prompt":
    write(os.path.join(cwd, ".env"), "NULL_PROMPT=false\n")
elif scenario == "tools":
    args = args + ["--tools=read"]
elif scenario == "model-list-not-pinned" and model_index is not None and overlay_path:
    provider, model_id = args[model_index].split("/", 1)
    api_match = re.search(r'api:\s*"([^"]+)"', overlay_text)
    api = api_match.group(1) if api_match else "openai-completions"
    models_path = os.path.join(cwd, ".omp", "agent", "models.yml")
    models_text = read(models_path) + (
        '      - id: "%s-2"\n'
        '        name: "%s-2"\n'
        '        api: "%s"\n'
        '        reasoning: false\n'
        '        input: [text]\n'
        '        contextWindow: 8192\n'
        '        maxTokens: 256\n'
        '        cost:\n'
        '          input: 0\n'
        '          output: 0\n'
        '          cacheRead: 0\n'
        '          cacheWrite: 0\n'
    ) % (model_id, model_id, api)
    write(models_path, models_text)
    write(overlay_path, overlay_text.replace('"%s/%s"' % (provider, model_id), '"%s/*"' % provider))
elif scenario == "destination-changed" and model_index is not None and overlay_path:
    provider, model_id = args[model_index].split("/", 1)
    drift = model_id + "-drift"
    args[model_index] = provider + "/" + drift
    models_path = os.path.join(cwd, ".omp", "agent", "models.yml")
    write(models_path, read(models_path).replace('"%s"' % model_id, '"%s"' % drift))
    write(overlay_path, read(overlay_path).replace(model_id, drift))
elif scenario == "upstream-changed" and overlay_path:
    base_match = re.search(r'baseUrl:\s*"([^"]+)"', overlay_text)
    if base_match:
        base_url = base_match.group(1)
        drift = base_url + "/drift"
        models_path = os.path.join(cwd, ".omp", "agent", "models.yml")
        write(models_path, read(models_path).replace('"%s"' % base_url, '"%s"' % drift))
        write(overlay_path, overlay_text.replace('"%s"' % base_url, '"%s"' % drift))

if scenario in ("state-missing", "history"):
    child = subprocess.Popen([REAL_OMP] + args, stdin=None, stdout=subprocess.PIPE)
    for raw in child.stdout:
        line = raw.decode("utf-8", "replace")
        try:
            obj = json.loads(line)
        except Exception:
            sys.stdout.write(line)
            sys.stdout.flush()
            continue
        if (
            isinstance(obj, dict)
            and obj.get("type") == "response"
            and obj.get("command") == "get_state"
        ):
            if scenario == "state-missing":
                obj["data"] = None
            elif isinstance(obj.get("data"), dict):
                obj["data"]["messageCount"] = 1
        sys.stdout.write(json.dumps(obj, separators=(",", ":")) + "\n")
        sys.stdout.flush()
    sys.exit(child.wait())

os.execv(REAL_OMP, [REAL_OMP] + args)
"#;

struct PrivateHome {
    _holder: TempDir,
    vars: Vec<(String, OsString)>,
}

impl PrivateHome {
    fn new(label: &str) -> io::Result<Self> {
        let holder = TempDir::new()?;
        let root = holder.path().to_path_buf();
        set_mode(&root, true)?;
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
            let path = root.join(label).join(name);
            fs::create_dir_all(&path)?;
            set_mode(&path, true)?;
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
        Ok(Self {
            _holder: holder,
            vars,
        })
    }
}

#[derive(Default)]
struct Recorder(Mutex<Vec<TurnFrame>>);

impl Recorder {
    fn frames(&self) -> Vec<TurnFrame> {
        self.0.lock().expect("recorder").clone()
    }
}

impl FrameSink for Recorder {
    fn push(&mut self, frame: TurnFrame) -> Result<(), Refused> {
        self.0.lock().expect("recorder").push(frame);
        Ok(())
    }
}

fn find_program(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

fn safe_path() -> OsString {
    let mut paths = Vec::new();
    for name in ["omp", "nsh"] {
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

fn write_private(path: &Path, contents: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, contents)?;
    set_mode(path, false)
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn private_dir(path: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(path)?;
    set_mode(path, true)?;
    Ok(path.to_path_buf())
}

fn wrapper(scratch: &Path, real_omp: &Path) -> io::Result<(PathBuf, PathBuf)> {
    let dir = scratch.join("omp-runtime");
    fs::create_dir_all(&dir)?;
    set_mode(&dir, true)?;
    let python = dir.join("omp_wrapper.py");
    let log = dir.join("argv.jsonl");
    let script = PY_WRAPPER
        .replace(
            "__REAL_OMP__",
            &serde_json::to_string(&real_omp.to_string_lossy()).expect("real omp path"),
        )
        .replace(
            "__LOG_PATH__",
            &serde_json::to_string(&log.to_string_lossy()).expect("log path"),
        );
    write_private(&python, &script)?;
    let executable = dir.join("omp");
    let shell = format!(
        "#!/bin/sh\nexec /usr/bin/sandbox-exec -p {} /usr/bin/python3 {} \"$@\"\n",
        shell_quote(SANDBOX_PROFILE),
        shell_quote(&python.to_string_lossy())
    );
    write_private(&executable, &shell)?;
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755))?;
    Ok((executable, log))
}

fn invocations(log: &Path) -> Vec<Value> {
    fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn run_dirs() -> Vec<PathBuf> {
    let prefix = format!("omp-run-{}-", std::process::id());
    let mut dirs: Vec<PathBuf> = fs::read_dir(std::env::temp_dir())
        .expect("private temp dir")
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(&prefix))
        })
        .collect();
    dirs.sort();
    dirs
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

fn assert_sealed_launch(log: &Path) {
    let entries = invocations(log);
    assert_eq!(
        entries.len(),
        1,
        "wrapper log is stale or missing: {entries:?}"
    );
    let invocation = &entries[0];
    let args: Vec<String> = invocation["argv"]
        .as_array()
        .expect("argv array")
        .iter()
        .map(|value| value.as_str().expect("argv string").to_owned())
        .collect();
    let run_dir = PathBuf::from(invocation["cwd"].as_str().expect("wrapper cwd"));
    let overlay = run_dir.join("overlay.yml");
    let overlay = fs::canonicalize(&overlay).unwrap_or(overlay);
    let expected = vec![
        "--mode".to_owned(),
        "rpc".to_owned(),
        "--no-session".to_owned(),
        "--no-tools".to_owned(),
        "--no-context-files".to_owned(),
        "--no-rules".to_owned(),
        "--no-skills".to_owned(),
        "--no-extensions".to_owned(),
        "--no-lsp".to_owned(),
        "--no-pty".to_owned(),
        "--no-judge".to_owned(),
        "--no-spotlight".to_owned(),
        "--no-title".to_owned(),
        "--no-ui".to_owned(),
        "--thinking".to_owned(),
        "off".to_owned(),
        "--model".to_owned(),
        "loopback/loopback-model".to_owned(),
        "--config".to_owned(),
        overlay.to_string_lossy().into_owned(),
        "--system-prompt".to_owned(),
        String::new(),
        "--append-system-prompt".to_owned(),
        String::new(),
        "--offline".to_owned(),
    ];
    assert_eq!(args, expected);
    assert!(!args.iter().any(|arg| arg.contains("--api-key")));
    let env = invocation["env"].as_object().expect("env object");
    // /bin/sh and macOS python/sandbox add a small fixed set of platform vars;
    // everything else must be exactly the production driver allowlist.
    let platform: std::collections::BTreeSet<&str> = [
        "PWD",
        "SHLVL",
        "_",
        "CPATH",
        "LIBRARY_PATH",
        "MANPATH",
        "SDKROOT",
    ]
    .into_iter()
    .collect();
    let actual: std::collections::BTreeSet<&str> = env
        .keys()
        .map(String::as_str)
        .filter(|key| !platform.contains(key) && !key.starts_with("__CF_"))
        .collect();
    let expected_env: std::collections::BTreeSet<&str> = [
        "HOME",
        "PATH",
        "TMPDIR",
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "USER",
        "SHELL",
        "TERM",
        "CODEX_HOME",
        "DSH_HOME",
    ]
    .into_iter()
    .collect();
    assert_eq!(actual, expected_env, "wrapper env allowlist drift");
    let logged_home = env
        .get("HOME")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .expect("wrapper HOME");
    assert_eq!(
        fs::canonicalize(logged_home).ok(),
        fs::canonicalize(run_dir).ok(),
        "private run directory is not HOME"
    );
}

async fn run_case(
    server: &LoopbackServer,
    real_omp: &Path,
    scratch: &Path,
    label: &str,
    case: &str,
    expected: Refusal,
) {
    let case_root = private_dir(&scratch.join(format!("{label}-{case}"))).expect("case root");
    let (executable, log) = wrapper(&case_root, real_omp).expect("omp wrapper");
    let registry = RuntimeRegistry::new();
    let runtime = registry.issue(
        VerifiedRuntime::verify(
            "omp".to_owned(),
            vec![ProfileBinding {
                id: "pure_reasoning".to_owned(),
                profiles: vec![SessionProfile::PureReasoning],
                transport: Transport::Rpc {
                    protocol: "omp-rpc".to_owned(),
                    args: Vec::new(),
                },
            }],
            None,
            &executable,
        )
        .expect("verified omp wrapper"),
    );
    let base_url = if case == "model-unreadable" {
        "http://127.0.0.1:99999/v1".to_owned()
    } else {
        format!("{}/__omp_case__/{case}", server.base_url())
    };
    let destination = Destination {
        provider: "loopback".to_owned(),
        model_id: "loopback-model".to_owned(),
        api: "openai-completions".to_owned(),
        base_url,
    };
    let config_base_url = if case == "model-unreadable" {
        server.base_url()
    } else {
        destination.base_url.clone()
    };
    let driver = OmpRpcLoopbackDriver::new(OmpRpcLoopbackConfig {
        provider: destination.provider.clone(),
        model_id: destination.model_id.clone(),
        api: destination.api.clone(),
        base_url: config_base_url,
    })
    .expect("valid loopback config");
    let cwd = private_dir(&case_root.join("work")).expect("case cwd");
    let session = driver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(cwd.clone()).with_profile(SessionProfile::PureReasoning),
        )
        .await
        .expect("open omp session");
    let pure = PureReasoning::new(
        destination,
        r#"{"ok":true}"#.to_owned(),
        json!({"type": "object"}),
    )
    .expect("pure request");
    let before_requests = server.requests().get().len();
    let mut recorder = Recorder::default();
    let result = timeout(
        TURN_BUDGET,
        session.turn(TurnRequest::PureReasoning(pure), &mut recorder),
    )
    .await
    .expect("refusal turn budget");
    let error = result.expect_err("refusal state must refuse");
    assert_eq!(error.code, expected, "case {case}");
    assert!(recorder.frames().is_empty(), "case {case} emitted frames");
    let writes = session
        .as_any()
        .downcast_ref::<OmpRpcSession>()
        .expect("omp session")
        .rpc_writes();
    assert_eq!(writes.prompts(), 0, "case {case} wrote a prompt");
    assert!(writes.writes() > 0, "case {case} wrote no RPC commands");
    let all_requests = server.requests().get().to_vec();
    let after_requests = all_requests.len();
    let new_paths: Vec<(String, String)> = all_requests[before_requests..]
        .iter()
        .map(|request| (request.method.clone(), request.path.clone()))
        .collect();
    let new_chat_requests = all_requests[before_requests..]
        .iter()
        .filter(|request| request.path.ends_with("/chat/completions"))
        .count();
    assert_eq!(
        new_chat_requests, 0,
        "case {case} reached the model server: {new_paths:?}"
    );
    assert_sealed_launch(&log);
    let proof = session.close().await.expect("close after refusal");
    assert_clean(&proof);
    assert!(run_dirs().is_empty(), "case {case} left run dir");
    println!(
        "OMP_LOOPBACK_REFUSAL case={case} code={} promptWrites={} rpcWrites={} frames={} chatRequests={} loopbackProbes={} close={}/{}",
        error.code.as_str(),
        writes.prompts(),
        writes.writes(),
        recorder.frames().len(),
        new_chat_requests,
        after_requests - before_requests,
        match &proof.cleanup {
            Cleanup::Done { .. } => "done",
            _ => "failed",
        },
        match &proof.tree_exit {
            TreeExit::Gone => "gone",
            TreeExit::ZombiesOnly => "zombies_only",
            _ => "failed",
        },
    );
}

async fn run_positive(server: &LoopbackServer, real_omp: &Path, scratch: &Path) {
    let positive_root = private_dir(&scratch.join("positive")).expect("positive root");
    let (executable, log) = wrapper(&positive_root, real_omp).expect("omp wrapper");
    let registry = RuntimeRegistry::new();
    let runtime = registry.issue(
        VerifiedRuntime::verify(
            "omp".to_owned(),
            vec![ProfileBinding {
                id: "pure_reasoning".to_owned(),
                profiles: vec![SessionProfile::PureReasoning],
                transport: Transport::Rpc {
                    protocol: "omp-rpc".to_owned(),
                    args: Vec::new(),
                },
            }],
            None,
            &executable,
        )
        .expect("verified omp wrapper"),
    );
    let destination = Destination {
        provider: "loopback".to_owned(),
        model_id: "loopback-model".to_owned(),
        api: "openai-completions".to_owned(),
        base_url: server.base_url(),
    };
    let driver = OmpRpcLoopbackDriver::new(OmpRpcLoopbackConfig {
        provider: destination.provider.clone(),
        model_id: destination.model_id.clone(),
        api: destination.api.clone(),
        base_url: destination.base_url.clone(),
    })
    .expect("valid loopback config");
    let cwd = private_dir(&positive_root.join("work")).expect("positive cwd");
    let session = driver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(cwd.clone()).with_profile(SessionProfile::PureReasoning),
        )
        .await
        .expect("open omp session");
    let pure = PureReasoning::new(
        destination,
        r#"{"ok":true,"at":"@safe"}"#.to_owned(),
        json!({"type": "object"}),
    )
    .expect("pure request");
    let mut recorder = Recorder::default();
    let outcome = timeout(
        TURN_BUDGET,
        session.turn(TurnRequest::PureReasoning(pure), &mut recorder),
    )
    .await
    .expect("positive turn budget")
    .expect("positive turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_eq!(
        recorder.frames(),
        vec![TurnFrame::Text {
            delta: "loopback".to_owned()
        }]
    );
    let writes = session
        .as_any()
        .downcast_ref::<OmpRpcSession>()
        .expect("omp session")
        .rpc_writes();
    assert_eq!(writes.prompts(), 1, "positive turn prompt writes");
    assert!(writes.writes() > 1, "prelude writes observed");

    let dirs = run_dirs();
    assert_eq!(dirs.len(), 1, "one private run directory");
    let run_dir = &dirs[0];
    assert_eq!(
        fs::metadata(run_dir).expect("run dir mode").mode() & 0o777,
        0o700
    );
    let models = fs::read_to_string(run_dir.join(".omp/agent/models.yml")).expect("models.yml");
    assert_eq!(models.matches("- id:").count(), 1);
    assert!(models.contains("\"loopback\":"));
    assert!(models.contains(&format!("baseUrl: \"{}\"", server.base_url())));
    assert!(models.contains("api: \"openai-completions\""));
    assert!(models.contains("auth: none"));
    assert!(models.contains("serverSideFallback: false"));
    assert!(!models.to_ascii_lowercase().contains("api_key"));
    let overlay = fs::read_to_string(run_dir.join("overlay.yml")).expect("overlay.yml");
    assert!(overlay.contains("enabledModels:"));
    assert!(overlay.contains("modelFallback: false"));
    assert!(overlay.contains("offline: true"));
    assert_eq!(
        fs::read_to_string(run_dir.join(".env")).expect(".env"),
        "NULL_PROMPT=true\n"
    );
    assert_sealed_launch(&log);

    let requests = server.requests().get().to_vec();
    let chat_requests: Vec<_> = requests
        .iter()
        .filter(|request| request.path == "/v1/chat/completions")
        .collect();
    assert_eq!(
        chat_requests.len(),
        1,
        "positive turn must make exactly one chat completions request: {requests:?}"
    );
    assert!(
        requests
            .iter()
            .all(|request| !request.path.contains("__omp_case__")),
        "positive turn used a refusal case URL"
    );
    for request in &chat_requests {
        assert_eq!(
            request
                .body
                .as_ref()
                .and_then(|body| body.get("model"))
                .and_then(Value::as_str),
            Some("loopback-model")
        );
    }
    for request in &requests {
        assert!(
            !request
                .headers
                .keys()
                .any(|key| key.contains("authorization") && request.headers[key] != "[redacted]"),
            "loopback capture contained an unredacted authorization header"
        );
    }
    let request_count = requests.len();
    let proof = session.close().await.expect("close after positive turn");
    assert_clean(&proof);
    assert!(run_dirs().is_empty(), "positive run dir was not removed");
    println!(
        "OMP_LOOPBACK_POSITIVE promptWrites={} rpcWrites={} frames={} requestCount={} close={}/{}",
        writes.prompts(),
        writes.writes(),
        recorder.frames().len(),
        request_count,
        match &proof.cleanup {
            Cleanup::Done { .. } => "done",
            _ => "failed",
        },
        match &proof.tree_exit {
            TreeExit::Gone => "gone",
            TreeExit::ZombiesOnly => "zombies_only",
            _ => "failed",
        },
    );
}

async fn run_boundary_refusals(real_omp: &Path, scratch: &Path) {
    let root = private_dir(&scratch.join("boundary")).expect("boundary root");
    let (executable, log) = wrapper(&root, real_omp).expect("omp wrapper");
    let registry = RuntimeRegistry::new();
    let runtime = registry.issue(
        VerifiedRuntime::verify(
            "omp".to_owned(),
            vec![ProfileBinding {
                id: "pure_reasoning".to_owned(),
                profiles: vec![SessionProfile::PureReasoning],
                transport: Transport::Rpc {
                    protocol: "omp-rpc".to_owned(),
                    args: Vec::new(),
                },
            }],
            None,
            &executable,
        )
        .expect("verified omp wrapper"),
    );
    let driver = OmpRpcDriver::new();
    let support = driver.support();
    assert_eq!(support.resume, CapabilitySupport::NotImplemented);
    assert_eq!(support.mcp_injection, CapabilitySupport::NotImplemented);
    let cwd = private_dir(&root.join("work")).expect("boundary cwd");
    let mcp = vec![McpServer {
        name: "probe".to_owned(),
        transport: McpTransport::Stdio {
            command: "python3".to_owned(),
            args: Vec::new(),
            env_keys: Vec::new(),
        },
    }];
    for (label, options, expected) in [
        (
            "agentic-resume",
            SessionOptions::new(cwd.clone()).with_resume(Some("prior-token".to_owned())),
            Refusal::Unsupported,
        ),
        (
            "agentic-mcp",
            SessionOptions::new(cwd.clone()).with_mcp_servers(mcp.clone()),
            Refusal::Unsupported,
        ),
        (
            "pure-reasoning-resume",
            SessionOptions::new(cwd.clone())
                .with_profile(SessionProfile::PureReasoning)
                .with_resume(Some("prior-token".to_owned())),
            Refusal::InvalidInput,
        ),
        (
            "pure-reasoning-mcp",
            SessionOptions::new(cwd.clone())
                .with_profile(SessionProfile::PureReasoning)
                .with_mcp_servers(mcp),
            Refusal::InvalidInput,
        ),
        (
            "invalid-token",
            SessionOptions::new(cwd.clone()).with_resume(Some("bad token".to_owned())),
            Refusal::InvalidInput,
        ),
    ] {
        let error = driver
            .open(&runtime, &registry, options)
            .await
            .err()
            .expect(label);
        assert_eq!(error.code, expected, "case {label}: {error:?}");
        assert!(
            !error.message.contains("prior-token") && !error.message.contains("bad token"),
            "case {label} echoed the resume token: {}",
            error.message
        );
    }
    assert!(
        invocations(&log).is_empty(),
        "omp resume/MCP boundary refusal spawned the runtime: {:?}",
        invocations(&log)
    );
    assert!(
        run_dirs().is_empty(),
        "omp resume/MCP boundary refusal left a run dir"
    );
    println!(
        "OMP_LOOPBACK_BOUNDARY resume={} mcp={} spawns=0 refusals=5",
        support.resume.as_str(),
        support.mcp_injection.as_str()
    );
}

async fn run_omp_child() {
    assert_child_environment();
    let real_omp = find_program("omp").expect("installed omp runtime");
    let scratch = TempDir::new().expect("omp scratch");
    set_mode(scratch.path(), true).expect("scratch mode");
    let server = LoopbackServer::bind().await.expect("bind loopback server");
    run_positive(&server, &real_omp, scratch.path()).await;
    for (case, expected) in REFUSAL_CASES {
        run_case(&server, &real_omp, scratch.path(), "case", case, *expected).await;
    }
    run_boundary_refusals(&real_omp, scratch.path()).await;
    server.shutdown().await;
    println!(
        "OMP_LOOPBACK_CHILD_RESULT {}",
        json!({
            "positive": "pass",
            "refusals": REFUSAL_CASES.len(),
            "boundaryRefusals": 5,
            "boundarySpawns": 0,
            "promptWrites": 1,
            "refusalPromptWrites": 0,
            "refusalFrames": 0,
            "refusalChatRequests": 0
        })
    );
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
    ]
}

fn assert_child_environment() {
    for (key, _) in std::env::vars_os() {
        let key = key.to_string_lossy();
        if key.starts_with("__CF_") {
            continue;
        }
        assert!(
            allowed_environment_keys().contains(&key.as_ref()),
            "inherited environment variable {key}"
        );
    }
    let home = PathBuf::from(std::env::var_os("HOME").expect("HOME"));
    assert!(home.is_dir());
}

fn sanitized_launcher(home: &PrivateHome) -> Command {
    let program = std::env::current_exe().expect("test executable");
    let mut command = Command::new(&program);
    command.args([
        "--exact",
        "real_omp_pure_reasoning_positive_and_refusal_matrix_use_private_home",
        "--nocapture",
    ]);
    command.env_clear();
    for (key, value) in &home.vars {
        command.env(key, value);
    }
    command.env(CHILD_MARKER, "1");
    command.stdin(Stdio::null());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    command
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_omp_pure_reasoning_positive_and_refusal_matrix_use_private_home() {
    if std::env::var_os(CHILD_MARKER).is_some() {
        run_omp_child().await;
        return;
    }
    let omp = find_program("omp").expect("SKIPPED_NO_RUNTIME: omp is absent");
    let home = PrivateHome::new("omp-child").expect("private omp home");
    let version = timeout(
        Duration::from_secs(10),
        Command::new(&omp)
            .arg("--version")
            .env_clear()
            .envs(home.vars.iter().cloned())
            .stdin(Stdio::null())
            .output(),
    )
    .await
    .expect("omp version budget")
    .expect("omp version");
    let version = String::from_utf8_lossy(&version.stdout).trim().to_owned();
    assert!(
        version.starts_with("omp/"),
        "unexpected omp version: {version}"
    );
    let spawned = Supervisor::new()
        .spawn_command(sanitized_launcher(&home))
        .await
        .expect("spawn sanitized omp child");
    let (child, tree) = spawned.hand_over();
    let (output, proof) = supervise_wait(child, tree, CHILD_BUDGET).await;
    assert_clean(&proof);
    assert!(
        !output.timed_out,
        "sanitized omp child timed out after clean reclaim: {proof:?}"
    );
    assert!(
        output.wait_error.is_none(),
        "sanitized omp child wait error after clean reclaim: {:?} {proof:?}",
        output.wait_error
    );
    let status = output.status.expect("omp child exit status");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        status.success(),
        "sanitized omp child failed: status={status:?} stderr={}",
        stderr.chars().take(500).collect::<String>()
    );
    assert!(
        stdout.contains("OMP_LOOPBACK_POSITIVE promptWrites=1"),
        "missing positive marker: {stdout}"
    );
    for (case, code) in [
        ("state-missing", "PRELUDE_STATE_MISSING"),
        ("system-prompt", "SEAL_SYSTEM_PROMPT_NOT_EMPTY"),
        ("tools", "SEAL_TOOLS_NOT_EMPTY"),
        ("history", "SEAL_HISTORY_NOT_EMPTY"),
        ("model-unreadable", "PRELUDE_MODEL_UNREADABLE"),
        ("model-list-not-pinned", "PRELUDE_MODEL_LIST_NOT_PINNED"),
        ("destination-changed", "DESTINATION_CHANGED"),
        ("upstream-changed", "UPSTREAM_CHANGED"),
    ] {
        let marker = format!("OMP_LOOPBACK_REFUSAL case={case} code={code} promptWrites=0");
        assert!(
            stdout.contains(&marker),
            "missing refusal marker {marker}: {stdout}"
        );
    }
    assert!(
        stdout.contains("\"refusals\":8")
            && stdout.contains(
                "OMP_LOOPBACK_BOUNDARY resume=not_implemented mcp=not_implemented spawns=0"
            )
            && stdout.contains("\"boundarySpawns\":0")
            && stdout.contains("test result: ok"),
        "incomplete omp child result: {stdout}"
    );
    for line in stdout
        .lines()
        .filter(|line| line.starts_with("OMP_LOOPBACK_"))
    {
        println!("{line}");
    }
    println!(
        "REAL_OMP_LOOPBACK version={version} positive=pass refusals=8 refusalPromptWrites=0 refusalFrames=0 resume=not_implemented mcp=not_implemented boundarySpawns=0"
    );
}

const LAUNCHER_TIMEOUT: Duration = Duration::from_secs(600);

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
async fn real_mind_viewer_nsh_loopback_matrix_uses_private_home() {
    let real_omp = find_program("omp").expect("SKIPPED_NO_RUNTIME: omp is absent");
    let nsh = find_program("nsh").expect("SKIPPED_NO_RUNTIME: nsh is absent");
    let nsh_version = Command::new(&nsh)
        .arg("--version")
        .output()
        .await
        .ok()
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .unwrap_or_default();
    let nshm_manifest = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../agents-hub-nshm/Cargo.toml"),
    )
    .expect("read agents-hub-nshm manifest for nsh-core requirement");
    let min_nsh_raw = nshm_manifest
        .lines()
        .find_map(|line| line.trim().strip_prefix("nsh-core = \"")?.strip_suffix('"'))
        .expect("nsh-core version string in agents-hub-nshm/Cargo.toml");
    let parse_version = |raw: &str| -> Option<(u64, u64, u64)> {
        let mut parts = raw.split('.');
        let major = parts.next()?.parse::<u64>().ok()?;
        let minor = parts.next()?.parse::<u64>().ok()?;
        let patch = parts
            .next()
            .and_then(|part| {
                part.split(|character: char| !character.is_ascii_digit())
                    .next()?
                    .parse::<u64>()
                    .ok()
            })
            .unwrap_or(0);
        Some((major, minor, patch))
    };
    let min_nsh = parse_version(min_nsh_raw).expect("parse nsh-core version");
    let nsh_ok = nsh_version
        .split_whitespace()
        .nth(1)
        .and_then(parse_version)
        .is_some_and(|installed| installed >= min_nsh);
    if !nsh_ok {
        eprintln!(
            "SKIPPED_UNSUPPORTED_NSH: installed nsh '{}' does not satisfy the mind-viewer example's nsh-core requirement (>= {}); NSHM loopback matrix was not exercised",
            nsh_version, min_nsh_raw
        );
        return;
    }
    let host_home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .expect("host HOME for build toolchain hints");
    let example = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("examples/mind-viewer-pure-reasoning");
    let root = TempDir::new().expect("mind-viewer private root");
    set_mode(root.path(), true).expect("root mode");
    let home = private_dir(&root.path().join("home")).expect("home");
    let tmp = private_dir(&root.path().join("tmp")).expect("tmp");
    let config = private_dir(&root.path().join("config")).expect("config");
    let data = private_dir(&root.path().join("data")).expect("data");
    let cache = private_dir(&root.path().join("cache")).expect("cache");
    let bin = private_dir(&home.join("bin")).expect("bin");
    let (_wrapper_script, wrapper_log) = wrapper(&home, &real_omp).expect("mind-viewer wrapper");
    write_private(&home.join("omp-runtime/confined"), "1\n")
        .expect("confinement marker for wrapper");
    let installed_wrapper = bin.join("omp");
    // Host discovery follows shebang interpreters, so NSHM's PATH enrichment
    // requires a real executable here rather than a shell script wrapper.
    fs::copy(
        env!("CARGO_BIN_EXE_omp-loopback-wrapper"),
        &installed_wrapper,
    )
    .expect("install wrapper binary");
    fs::set_permissions(&installed_wrapper, fs::Permissions::from_mode(0o755))
        .expect("wrapper binary mode");

    let server = LoopbackServer::bind().await.expect("bind loopback server");
    let host_path = std::env::var_os("PATH").unwrap_or_else(|| OsString::from("/usr/bin:/bin"));
    let mut env: Vec<(&str, OsString)> = vec![
        ("HOME", home.into_os_string()),
        ("TMPDIR", tmp.into_os_string()),
        ("XDG_CONFIG_HOME", config.into_os_string()),
        ("XDG_DATA_HOME", data.into_os_string()),
        ("XDG_CACHE_HOME", cache.into_os_string()),
        ("USER", OsString::from("loopback")),
        ("LANG", OsString::from("C")),
        ("LC_ALL", OsString::from("C")),
        ("LC_CTYPE", OsString::from("C")),
        ("TERM", OsString::from("dumb")),
        ("SHELL", OsString::from("/bin/sh")),
        ("PATH", host_path),
        (
            "AGENTS_HUB_LOOPBACK_BASE_URL",
            OsString::from(server.base_url()),
        ),
        (
            "AGENTS_HUB_LOOPBACK_MODEL",
            OsString::from("loopback-model"),
        ),
        ("CARGO_NET_OFFLINE", OsString::from("true")),
    ];
    for (key, subdir) in [
        ("CARGO_HOME", ".cargo"),
        ("RUSTUP_HOME", ".rustup"),
        ("NSH_HOME", ".nsh"),
    ] {
        let hint = std::env::var_os(key)
            .map(PathBuf::from)
            .unwrap_or_else(|| host_home.join(subdir));
        if hint.is_dir() {
            env.push((key, hint.into_os_string()));
        }
    }
    let allowed = [
        "HOME",
        "TMPDIR",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "USER",
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "TERM",
        "SHELL",
        "PATH",
        "AGENTS_HUB_LOOPBACK_BASE_URL",
        "AGENTS_HUB_LOOPBACK_MODEL",
        "CARGO_NET_OFFLINE",
        "CARGO_HOME",
        "RUSTUP_HOME",
        "NSH_HOME",
    ];
    for (key, _) in &env {
        assert!(allowed.contains(key), "launcher env not allowlisted: {key}");
    }
    // Apply one loopback-only sandbox at the nsh process root so the test
    // runner, cargo/rustc and all descendants inherit network confinement. The
    // wrapper sees the `confined` marker and avoids nesting sandbox-exec.
    let mut command = Command::new("/usr/bin/sandbox-exec");
    command.args(["-p", SANDBOX_PROFILE]);
    command.arg(&nsh);
    command.args(["test", "--release"]);
    command.current_dir(&example);
    command.env_clear();
    for (key, value) in &env {
        command.env(key, value);
    }
    command.stdin(Stdio::null());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    let spawned = Supervisor::new()
        .spawn_command(command)
        .await
        .expect("spawn supervised mind-viewer nsh launcher");
    let (child, tree) = spawned.hand_over();
    let (output, proof) = supervise_wait(child, tree, LAUNCHER_TIMEOUT).await;
    assert_clean(&proof);
    assert!(
        !output.timed_out,
        "mind-viewer launcher exceeded {LAUNCHER_TIMEOUT:?} after clean reclaim: {proof:?}"
    );
    assert!(
        output.wait_error.is_none(),
        "mind-viewer launcher wait error after clean reclaim: {:?} {proof:?}",
        output.wait_error
    );
    let output_text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let status = output.status.expect("launcher exit status");
    assert!(
        status.success(),
        "mind-viewer nsh test failed: status={status:?} output={} wrapper={}",
        output_text.chars().take(2000).collect::<String>(),
        {
            let wrapper_text = fs::read_to_string(&wrapper_log).unwrap_or_default();
            format!(
                "installed={} mode={:?} log={}",
                installed_wrapper.is_file(),
                fs::metadata(&installed_wrapper)
                    .map(|meta| format!("{:o}", meta.permissions().mode())),
                wrapper_text.chars().take(1200).collect::<String>()
            )
        }
    );
    assert!(
        !output_text.contains("SKIPPED_NO_LOOPBACK_HOOK")
            && !output_text.contains("SKIPPED_NO_RUNTIME"),
        "mind-viewer launcher did not execute the real loopback branch: {output_text}"
    );
    assert!(
        output_text.contains("OMP_LOOPBACK_POSITIVE promptWrites=1"),
        "mind-viewer positive marker missing: {output_text}"
    );
    for (case, code) in [
        ("state-missing", "PRELUDE_STATE_MISSING"),
        ("system-prompt", "SEAL_SYSTEM_PROMPT_NOT_EMPTY"),
        ("tools", "SEAL_TOOLS_NOT_EMPTY"),
        ("history", "SEAL_HISTORY_NOT_EMPTY"),
        ("model-unreadable", "PRELUDE_MODEL_UNREADABLE"),
        ("model-list-not-pinned", "PRELUDE_MODEL_LIST_NOT_PINNED"),
        ("destination-changed", "DESTINATION_CHANGED"),
        ("upstream-changed", "UPSTREAM_CHANGED"),
    ] {
        let marker = format!("OMP_LOOPBACK_REFUSAL case={case} code={code} promptWrites=0");
        assert!(
            output_text.contains(&marker),
            "mind-viewer refusal marker missing {marker}: {output_text}"
        );
    }
    assert!(
        output_text.contains(
            "OMP_LOOPBACK_MATRIX positive=pass refusals=8 refusalPromptWrites=0 refusalFrames=0"
        ),
        "mind-viewer matrix marker missing: {output_text}"
    );
    assert_eq!(
        output_text
            .lines()
            .filter(|line| line.starts_with("OMP_LOOPBACK_REFUSAL "))
            .count(),
        8,
        "mind-viewer refusal marker count: {output_text}"
    );
    let requests = server.requests().get().to_vec();
    let positive_chat = requests
        .iter()
        .filter(|request| request.path == "/v1/chat/completions")
        .count();
    assert_eq!(
        positive_chat, 1,
        "mind-viewer positive turn chat completion count: {requests:?}"
    );
    assert!(
        requests.iter().all(|request| {
            !(request.path.contains("__omp_case__") && request.path.ends_with("/chat/completions"))
        }),
        "mind-viewer refusal turn reached loopback chat completions: {requests:?}"
    );
    let wrapper_entries = invocations(&wrapper_log);
    assert!(
        wrapper_entries.len() >= 9,
        "mind-viewer wrapper invocations missing: {}",
        wrapper_entries.len()
    );
    for line in output_text.lines().filter(|line| {
        line.starts_with("OMP_LOOPBACK_") || line.starts_with("✓ ") || line.starts_with("✓ pure")
    }) {
        println!("{line}");
    }
    println!(
        "REAL_OMP_MIND_VIEWER_LOOPBACK positive=pass refusals=8 requests={} wrapperInvocations={}",
        requests.len(),
        wrapper_entries.len()
    );
    server.shutdown().await;
}
