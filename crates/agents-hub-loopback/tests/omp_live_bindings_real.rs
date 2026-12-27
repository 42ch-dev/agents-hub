//! Real omp StructuredShot and RPC catalog loopback matrix.
//!
//! Exercises the installed local `omp` headless binding against a scripted
//! loopback model server (yield, retry, malformed/exception yield, cancel,
//! timeout, reclaim soak) and the live `omp-rpc` catalog read, all under a
//! private HOME with zero host credentials.

#![cfg(all(feature = "real-binaries", target_os = "macos"))]

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agents_hub::{
    CatalogBinding, CatalogSource, Driver, FrameSink, ModelSelection, OmpRpcDriver,
    OmpStructuredShotDriver, ProfileBinding, Refusal, Refused, RuntimeRegistry, Session,
    SessionOptions, SessionProfile, StopReason, StructuredShotTask, Transport, TurnFrame,
    TurnRequest, VerifiedRuntime,
};
use agents_hub_dev::supervise::{Cleanup, ReclaimBudget, ReclaimProof, TreeExit};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;
use tokio::sync::watch;
use tokio::time::timeout;

mod support;
use support::{spawn_isolated_merged, supervise_wait};

const STRUCTURED_CHILD_MARKER: &str = "AGENTS_HUB_LOOPBACK_OMP_STRUCTURED_CHILD";
const CATALOG_CHILD_MARKER: &str = "AGENTS_HUB_LOOPBACK_OMP_CATALOG_CHILD";
const TURN_BUDGET: Duration = Duration::from_secs(30);
const CHILD_BUDGET: Duration = Duration::from_secs(240);
const RECLAIM_BUDGET: ReclaimBudget = ReclaimBudget {
    term_grace: Duration::from_millis(500),
    kill_grace: Duration::from_millis(500),
    poll: Duration::from_millis(10),
};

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

fn allowed_environment_keys(marker: &str) -> Vec<&str> {
    vec![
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
        marker,
    ]
}

fn assert_child_environment(marker: &str) {
    let allowed = allowed_environment_keys(marker);
    for (key, _) in std::env::vars_os() {
        let key = key.to_string_lossy();
        if key.starts_with("__CF_") {
            continue;
        }
        assert!(
            allowed.contains(&key.as_ref()),
            "inherited environment variable {key}"
        );
    }
    assert!(PathBuf::from(std::env::var_os("HOME").expect("HOME")).is_dir());
}

fn launcher(
    home: &PrivateHome,
    marker: &str,
    test_name: &str,
) -> (PathBuf, Vec<OsString>, Vec<(String, OsString)>) {
    let program = std::env::current_exe().expect("test executable");
    let args = vec![
        OsString::from("--exact"),
        OsString::from(test_name),
        OsString::from("--nocapture"),
    ];
    let mut env = home.vars.clone();
    env.push((marker.to_owned(), OsString::from("1")));
    (program, args, env)
}

fn find_program(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

fn safe_path() -> OsString {
    let mut paths = Vec::new();
    if let Some(parent) = find_program("omp").and_then(|path| path.parent().map(Path::to_path_buf))
    {
        paths.push(parent);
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

fn private_dir(path: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(path)?;
    set_mode(path, true)?;
    Ok(path.to_path_buf())
}

fn write_omp_config(home: &Path, base_url: &str) -> io::Result<()> {
    let quoted_base = serde_json::to_string(base_url).expect("quoted base url");
    let omp_dir = home.join(".omp");
    let agent_dir = omp_dir.join("agent");
    fs::create_dir_all(&agent_dir)?;
    set_mode(&omp_dir, true)?;
    set_mode(&agent_dir, true)?;
    let models = format!(
        "providers:\n  \"loopback\":\n    baseUrl: {quoted_base}\n    api: \"openai-completions\"\n    auth: none\n    serverSideFallback: false\n    models:\n      - id: \"loopback-model\"\n        name: \"loopback-model\"\n        api: \"openai-completions\"\n        reasoning: false\n        input: [text]\n        contextWindow: 8192\n        maxTokens: 256\n        cost:\n          input: 0\n          output: 0\n          cacheRead: 0\n          cacheWrite: 0\n"
    );
    let config = format!(
        "modelRoles:\n  default: \"loopback/loopback-model\"\nenabledModels:\n  - \"loopback/loopback-model\"\nretry:\n  modelFallback: false\n  fallbackOn: any\nproviders:\n  \"loopback\":\n    serverSideFallback: false\n    api: \"openai-completions\"\n    baseUrl: {quoted_base}\n    model: \"loopback-model\"\nadvisor:\n  enabled: false\nmagicKeywords:\n  enabled: false\nmodels:\n  offline: true\n  noJudge: true\n  noSpotlight: true\nupdate:\n  auto: false\ntelemetry:\n  otlpExportEnabled: false\n"
    );
    write_private(&agent_dir.join("models.yml"), &models)?;
    write_private(&agent_dir.join("config.yml"), &config)
}

#[derive(Clone, Debug)]
enum Reply {
    Text,
    Yield(Value),
    MalformedYield,
    YieldError,
    Hang,
}

struct ScriptState {
    replies: VecDeque<Reply>,
    last: Reply,
}

impl ScriptState {
    fn next(&mut self) -> Reply {
        if let Some(next) = self.replies.pop_front() {
            self.last = next.clone();
            next
        } else {
            self.last.clone()
        }
    }
}

struct ScriptServer {
    base_url: String,
    chat_requests: Arc<AtomicUsize>,
    script: Arc<Mutex<ScriptState>>,
    shutdown: watch::Sender<bool>,
}

impl ScriptServer {
    async fn bind(replies: Vec<Reply>) -> io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = listener.local_addr()?;
        let chat_requests = Arc::new(AtomicUsize::new(0));
        let last = replies.last().cloned().unwrap_or(Reply::Text);
        let script = Arc::new(Mutex::new(ScriptState {
            replies: replies.into(),
            last,
        }));
        let (shutdown, mut receiver) = watch::channel(false);
        let accept_chat = Arc::clone(&chat_requests);
        let accept_script = Arc::clone(&script);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = receiver.changed() => break,
                    accepted = listener.accept() => {
                        match accepted {
                            Ok((stream, _)) => {
                                let chat = Arc::clone(&accept_chat);
                                let script = Arc::clone(&accept_script);
                                let shutdown_rx = receiver.clone();
                                tokio::spawn(async move {
                                    let _ = serve_connection(stream, chat, script, shutdown_rx).await;
                                });
                            }
                            Err(_) => break,
                        }
                    }
                }
            }
        });
        Ok(Self {
            base_url: format!("http://{address}/v1"),
            chat_requests,
            script,
            shutdown,
        })
    }

    fn set_script(&self, replies: Vec<Reply>) {
        let mut state = self.script.lock().expect("script lock");
        state.last = replies.last().cloned().unwrap_or(Reply::Text);
        state.replies = replies.into();
    }

    fn chat_requests(&self) -> usize {
        self.chat_requests.load(Ordering::Acquire)
    }
}

impl Drop for ScriptServer {
    fn drop(&mut self) {
        let _ = self.shutdown.send(true);
    }
}

fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

async fn read_request(stream: &mut TcpStream) -> io::Result<Option<(String, String, Value)>> {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 4096];
    let header_end = loop {
        if let Some(position) = find_subsequence(&buffer, b"\r\n\r\n") {
            break position + 4;
        }
        if buffer.len() > 64 * 1024 {
            return Ok(None);
        }
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Ok(None);
        }
        buffer.extend_from_slice(&chunk[..read]);
    };
    let header_text = String::from_utf8_lossy(&buffer[..header_end]);
    let mut lines = header_text.split("\r\n");
    let mut request_line = lines.next().unwrap_or_default().split_whitespace();
    let method = request_line.next().unwrap_or_default().to_owned();
    let path = request_line.next().unwrap_or_default().to_owned();
    let mut content_length = 0_usize;
    for line in lines {
        if let Some((key, value)) = line.split_once(':')
            && key.eq_ignore_ascii_case("content-length")
        {
            content_length = value.trim().parse().unwrap_or(0);
        }
    }
    let total = header_end + content_length;
    while buffer.len() < total {
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
    let body_bytes = &buffer[header_end..buffer.len().min(total)];
    let body = if body_bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(body_bytes).unwrap_or(Value::Null)
    };
    Ok(Some((method, path, body)))
}

fn sse_body(frames: &[Value]) -> String {
    let mut body = String::new();
    for frame in frames {
        body.push_str("data: ");
        body.push_str(&frame.to_string());
        body.push_str("\n\n");
    }
    body.push_str("data: [DONE]\n\n");
    body
}

fn text_frames(model: &str) -> Vec<Value> {
    vec![
        json!({"id":"chatcmpl-loopback","object":"chat.completion.chunk","created":0,"model":model,"choices":[{"index":0,"delta":{"role":"assistant","content":"loopback"},"finish_reason":null}]}),
        json!({"id":"chatcmpl-loopback","object":"chat.completion.chunk","created":0,"model":model,"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}),
    ]
}

fn tool_frames(model: &str, arguments: &str) -> Vec<Value> {
    vec![
        json!({"id":"chatcmpl-loopback","object":"chat.completion.chunk","created":0,"model":model,"choices":[{"index":0,"delta":{"role":"assistant","content":null,"tool_calls":[{"index":0,"id":"call_yield_1","type":"function","function":{"name":"yield","arguments":arguments}}]},"finish_reason":null}]}),
        json!({"id":"chatcmpl-loopback","object":"chat.completion.chunk","created":0,"model":model,"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}),
    ]
}

fn completion_body(model: &str, reply: &Reply, streaming: bool) -> Option<(String, &'static str)> {
    match reply {
        Reply::Hang => None,
        Reply::Text => {
            if streaming {
                Some((sse_body(&text_frames(model)), "text/event-stream"))
            } else {
                Some((
                    json!({"id":"chatcmpl-loopback","object":"chat.completion","created":0,"model":model,"choices":[{"index":0,"message":{"role":"assistant","content":"loopback"},"finish_reason":"stop"}],"usage":{"prompt_tokens":0,"completion_tokens":0,"total_tokens":0}}).to_string(),
                    "application/json",
                ))
            }
        }
        Reply::Yield(_) | Reply::MalformedYield | Reply::YieldError => {
            let arguments = match reply {
                Reply::Yield(data) => json!({"data": data}).to_string(),
                Reply::YieldError => r#"{"error":"boom"}"#.to_owned(),
                _ => "{not-json".to_owned(),
            };
            if streaming {
                Some((
                    sse_body(&tool_frames(model, &arguments)),
                    "text/event-stream",
                ))
            } else {
                Some((
                    json!({"id":"chatcmpl-loopback","object":"chat.completion","created":0,"model":model,"choices":[{"index":0,"message":{"role":"assistant","content":null,"tool_calls":[{"id":"call_yield_1","type":"function","function":{"name":"yield","arguments":arguments}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":0,"completion_tokens":0,"total_tokens":0}}).to_string(),
                    "application/json",
                ))
            }
        }
    }
}

async fn write_response(stream: &mut TcpStream, content_type: &str, body: &str) -> io::Result<()> {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    stream.shutdown().await
}

async fn serve_connection(
    mut stream: TcpStream,
    chat_requests: Arc<AtomicUsize>,
    script: Arc<Mutex<ScriptState>>,
    mut shutdown: watch::Receiver<bool>,
) -> io::Result<()> {
    let Some((method, path, body)) = read_request(&mut stream).await? else {
        return Ok(());
    };
    if method != "POST" || !path.ends_with("/chat/completions") {
        let payload = if path.ends_with("/models") {
            json!({"object":"list","data":[{"id":"loopback-model","object":"model"}]}).to_string()
        } else {
            "{}".to_owned()
        };
        return write_response(&mut stream, "application/json", &payload).await;
    }
    chat_requests.fetch_add(1, Ordering::AcqRel);
    let reply = script.lock().expect("script lock").next();
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("loopback-model")
        .to_owned();
    let streaming = body.get("stream").and_then(Value::as_bool).unwrap_or(false);
    let Some((payload, content_type)) = completion_body(&model, &reply, streaming) else {
        let _ = shutdown.changed().await;
        let _ = stream.shutdown().await;
        return Ok(());
    };
    write_response(&mut stream, content_type, &payload).await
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

fn assert_clean(proof: &ReclaimProof) {
    assert!(
        matches!(proof.tree_exit, TreeExit::Gone | TreeExit::ZombiesOnly),
        "tree not reclaimed: {proof:?}"
    );
    assert!(
        matches!(proof.cleanup, Cleanup::Done { .. } | Cleanup::NotNeeded),
        "cleanup failed: {proof:?}"
    );
}

fn assert_yield_frame(frames: &[TurnFrame], expected: &Value) {
    assert_eq!(frames.len(), 1, "expected one yielded frame: {frames:?}");
    let TurnFrame::Text { delta } = &frames[0] else {
        panic!("expected Text frame, got {:?}", frames[0]);
    };
    assert_eq!(
        &serde_json::from_str::<Value>(delta).expect("yielded JSON"),
        expected
    );
}

fn guard_dirs() -> Vec<PathBuf> {
    fs::read_dir(std::env::temp_dir())
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.is_dir()
                        && path.file_name().is_some_and(|name| {
                            name.to_string_lossy().starts_with("omp-structured-shot-")
                        })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn structured_options(work: &Path) -> SessionOptions {
    SessionOptions::new(work.to_path_buf())
        .with_profile(SessionProfile::StructuredShot)
        .with_binding(Some("structured_shot".to_owned()))
        .with_model(Some(
            ModelSelection::new("loopback-model").with_provider(Some("loopback".to_owned())),
        ))
}

fn structured_request(prompt: &str) -> TurnRequest {
    TurnRequest::StructuredShot(StructuredShotTask::new(
        prompt.to_owned(),
        json!({"type": "object"}),
    ))
}

fn verified_omp(
    omp: &Path,
    bindings: Vec<ProfileBinding>,
    catalog: Option<CatalogBinding>,
) -> VerifiedRuntime {
    VerifiedRuntime::verify("omp".to_owned(), bindings, catalog, omp).expect("verified omp runtime")
}

fn structured_binding() -> ProfileBinding {
    ProfileBinding::new(
        "structured_shot".to_owned(),
        vec![SessionProfile::StructuredShot],
        Transport::Headless {
            protocol: "omp-headless".to_owned(),
            args: Vec::new(),
        },
    )
}

fn rpc_binding() -> ProfileBinding {
    ProfileBinding::new(
        "pure_reasoning".to_owned(),
        vec![SessionProfile::PureReasoning],
        Transport::Rpc {
            protocol: "omp-rpc".to_owned(),
            args: Vec::new(),
        },
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_omp_structured_shot_matrix_uses_private_home() {
    if std::env::var_os(STRUCTURED_CHILD_MARKER).is_some() {
        run_structured_child().await;
        return;
    }
    let omp = find_program("omp").expect("SKIPPED_NO_RUNTIME: omp is absent");
    let version_home = PrivateHome::new("structured-version").expect("version home");
    let version = timeout(
        Duration::from_secs(10),
        Command::new(&omp)
            .arg("--version")
            .env_clear()
            .envs(version_home.vars.iter().cloned())
            .stdin(std::process::Stdio::null())
            .output(),
    )
    .await
    .expect("omp version budget")
    .expect("omp version");
    let version = String::from_utf8_lossy(&version.stdout).trim().to_owned();
    assert!(version.starts_with("omp/"), "unexpected omp version");
    let home = PrivateHome::new("structured-child").expect("private omp home");
    let (program, args, env) = launcher(
        &home,
        STRUCTURED_CHILD_MARKER,
        "real_omp_structured_shot_matrix_uses_private_home",
    );
    let cwd = std::env::current_dir().expect("current directory");
    let spawned = spawn_isolated_merged(&program, &args, &cwd, &env)
        .await
        .expect("spawn sanitized structured child");
    let (tree, stdio) = spawned.into_parts();
    let (output, proof) = supervise_wait(tree, stdio, CHILD_BUDGET, RECLAIM_BUDGET).await;
    assert_clean(&proof);
    assert!(!output.timed_out, "structured child timed out");
    assert_eq!(output.wait_error, None, "structured child wait error");
    let status = output.status.expect("structured child status");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        status.success(),
        "structured child failed: status={status:?} stdout={}",
        stdout.chars().take(800).collect::<String>()
    );
    for marker in [
        "OMP_STRUCTURED_MULTITURN turns=2",
        "OMP_STRUCTURED_RETRY requests=2 outcome=end_turn",
        "OMP_STRUCTURED_MALFORMED code=PROTOCOL_ERROR",
        "OMP_STRUCTURED_EXCEPTION code=PROTOCOL_ERROR",
        "OMP_STRUCTURED_CANCEL stop=cancelled",
        "OMP_STRUCTURED_TIMEOUT code=TIMEOUT",
        "OMP_STRUCTURED_SOAK cycles=10 clean=10",
        "test result: ok",
    ] {
        assert!(stdout.contains(marker), "missing marker {marker}: {stdout}");
    }
    for line in stdout
        .lines()
        .filter(|line| line.starts_with("OMP_STRUCTURED_"))
    {
        println!("{line}");
    }
    println!("REAL_OMP_STRUCTURED version={version}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_omp_catalog_lists_loopback_models_use_private_home() {
    if std::env::var_os(CATALOG_CHILD_MARKER).is_some() {
        run_catalog_child().await;
        return;
    }
    let _omp = find_program("omp").expect("SKIPPED_NO_RUNTIME: omp is absent");
    let home = PrivateHome::new("catalog-child").expect("private omp home");
    let (program, args, env) = launcher(
        &home,
        CATALOG_CHILD_MARKER,
        "real_omp_catalog_lists_loopback_models_use_private_home",
    );
    let cwd = std::env::current_dir().expect("current directory");
    let spawned = spawn_isolated_merged(&program, &args, &cwd, &env)
        .await
        .expect("spawn sanitized catalog child");
    let (tree, stdio) = spawned.into_parts();
    let (output, proof) = supervise_wait(tree, stdio, CHILD_BUDGET, RECLAIM_BUDGET).await;
    assert_clean(&proof);
    assert!(!output.timed_out, "catalog child timed out");
    assert_eq!(output.wait_error, None, "catalog child wait error");
    let status = output.status.expect("catalog child status");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        status.success(),
        "catalog child failed: status={status:?} stdout={}",
        stdout.chars().take(800).collect::<String>()
    );
    assert!(
        stdout.contains("OMP_CATALOG_MODELS source=omp_rpc_available_models")
            && stdout.contains("loopback=true")
            && stdout.contains("test result: ok"),
        "incomplete catalog child result: {stdout}"
    );
    for line in stdout
        .lines()
        .filter(|line| line.starts_with("OMP_CATALOG_"))
    {
        println!("{line}");
    }
}

async fn run_catalog_child() {
    assert_child_environment(CATALOG_CHILD_MARKER);
    let home = PathBuf::from(std::env::var_os("HOME").expect("private HOME"));
    let omp = find_program("omp").expect("installed omp runtime");
    let server = ScriptServer::bind(vec![Reply::Hang])
        .await
        .expect("script server");
    write_omp_config(&home, &server.base_url).expect("private omp config");
    let registry = RuntimeRegistry::new();
    let runtime = registry.issue(verified_omp(
        &omp,
        vec![rpc_binding()],
        Some(CatalogBinding::new(
            "pure_reasoning".to_owned(),
            CatalogSource::OmpRpcAvailableModels,
        )),
    ));
    let catalog = timeout(
        Duration::from_secs(60),
        OmpRpcDriver::new().list_models(&runtime, &registry),
    )
    .await
    .expect("catalog budget")
    .expect("live omp catalog");
    let loopback = catalog
        .providers
        .iter()
        .find(|provider| provider.id == "loopback")
        .expect("loopback provider in live catalog");
    assert!(
        loopback
            .models
            .iter()
            .any(|model| model.model_id == "loopback-model"),
        "loopback-model missing from live catalog: {loopback:?}"
    );
    assert_eq!(catalog.source, CatalogSource::OmpRpcAvailableModels);
    assert_eq!(
        server.chat_requests(),
        0,
        "catalog read must not call the model"
    );
    let models: usize = catalog.providers.iter().map(|p| p.models.len()).sum();
    println!(
        "OMP_CATALOG_MODELS source={} providers={} models={} loopback=true",
        catalog.source.as_str(),
        catalog.providers.len(),
        models
    );
}

async fn run_structured_child() {
    assert_child_environment(STRUCTURED_CHILD_MARKER);
    let home = PathBuf::from(std::env::var_os("HOME").expect("private HOME"));
    let omp = find_program("omp").expect("installed omp runtime");
    let server = ScriptServer::bind(vec![Reply::Text])
        .await
        .expect("script server");
    write_omp_config(&home, &server.base_url).expect("private omp config");
    let work = private_dir(&home.join("work")).expect("private work dir");
    let registry = RuntimeRegistry::new();
    let runtime = registry.issue(verified_omp(&omp, vec![structured_binding()], None));
    let driver = OmpStructuredShotDriver::new();

    // Multi-turn on one live session: each turn spawns one isolated process.
    server.set_script(vec![
        Reply::Yield(json!({"answer": "turn-1"})),
        Reply::Yield(json!({"answer": "turn-2"})),
    ]);
    let before = server.chat_requests();
    let session = driver
        .open(&runtime, &registry, structured_options(&work))
        .await
        .expect("open multi-turn session");
    for (prompt, expected) in [
        ("turn one", json!({"answer": "turn-1"})),
        ("turn two", json!({"answer": "turn-2"})),
    ] {
        let mut recorder = Recorder::default();
        let outcome = timeout(
            TURN_BUDGET,
            session.turn(structured_request(prompt), &mut recorder),
        )
        .await
        .expect("multi-turn budget")
        .expect("multi-turn outcome");
        assert_eq!(outcome.stop, StopReason::EndTurn, "{prompt}");
        assert_yield_frame(&recorder.frames(), &expected);
    }
    let proof = session.close().await.expect("close multi-turn session");
    assert_clean(&proof);
    assert_eq!(
        server.chat_requests() - before,
        2,
        "multi-turn model requests"
    );
    println!("OMP_STRUCTURED_MULTITURN turns=2 frames=2 clean=1");

    // Retry recovery: a text-only agent_end reminder is followed by a valid yield.
    server.set_script(vec![
        Reply::Text,
        Reply::Yield(json!({"answer": "retry-ok"})),
    ]);
    let before = server.chat_requests();
    let session = driver
        .open(&runtime, &registry, structured_options(&work))
        .await
        .expect("open retry session");
    let mut recorder = Recorder::default();
    let outcome = timeout(
        TURN_BUDGET,
        session.turn(structured_request("retry turn"), &mut recorder),
    )
    .await
    .expect("retry budget")
    .expect("retry outcome");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_yield_frame(&recorder.frames(), &json!({"answer": "retry-ok"}));
    let proof = session.close().await.expect("close retry session");
    assert_clean(&proof);
    assert_eq!(server.chat_requests() - before, 2, "retry model requests");
    println!("OMP_STRUCTURED_RETRY requests=2 outcome=end_turn");

    // Malformed yield arguments are refused without emitting a frame.
    server.set_script(vec![Reply::MalformedYield]);
    let before = server.chat_requests();
    let session = driver
        .open(&runtime, &registry, structured_options(&work))
        .await
        .expect("open malformed session");
    let mut recorder = Recorder::default();
    let error = timeout(
        TURN_BUDGET,
        session.turn(structured_request("malformed turn"), &mut recorder),
    )
    .await
    .expect("malformed budget")
    .expect_err("malformed yield must refuse");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert!(error.prompt_dispatched, "malformed turn prompt_dispatched");
    assert!(
        recorder.frames().is_empty(),
        "malformed yield emitted frames"
    );
    let proof = session.close().await.expect("close malformed session");
    assert_clean(&proof);
    println!(
        "OMP_STRUCTURED_MALFORMED code={} frames=0 requests={}",
        error.code.as_str(),
        server.chat_requests() - before
    );

    // Exception yield (`error` envelope) is refused without emitting a frame.
    server.set_script(vec![Reply::YieldError]);
    let before = server.chat_requests();
    let session = driver
        .open(&runtime, &registry, structured_options(&work))
        .await
        .expect("open exception session");
    let mut recorder = Recorder::default();
    let error = timeout(
        TURN_BUDGET,
        session.turn(structured_request("exception turn"), &mut recorder),
    )
    .await
    .expect("exception budget")
    .expect_err("exception yield must refuse");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert!(error.prompt_dispatched, "exception turn prompt_dispatched");
    assert!(
        recorder.frames().is_empty(),
        "exception yield emitted frames"
    );
    let proof = session.close().await.expect("close exception session");
    assert_clean(&proof);
    println!(
        "OMP_STRUCTURED_EXCEPTION code={} frames=0 requests={}",
        error.code.as_str(),
        server.chat_requests() - before
    );

    // Cancel an in-flight turn while omp waits on the loopback model.
    server.set_script(vec![Reply::Hang]);
    let before = server.chat_requests();
    let session: Arc<dyn Session> = Arc::from(
        driver
            .open(&runtime, &registry, structured_options(&work))
            .await
            .expect("open cancel session"),
    );
    let turn_session = Arc::clone(&session);
    let turn_handle = tokio::spawn(async move {
        let mut recorder = Recorder::default();
        let outcome = turn_session
            .turn(structured_request("cancel turn"), &mut recorder)
            .await;
        (outcome, recorder.frames())
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    while server.chat_requests() == before {
        assert!(
            Instant::now() < deadline,
            "omp never reached the loopback model"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let cancel_started = Instant::now();
    session.cancel().await.expect("cancel structured turn");
    let cancel_us = cancel_started.elapsed().as_micros();
    let (outcome, frames) = timeout(Duration::from_secs(15), turn_handle)
        .await
        .expect("cancel join budget")
        .expect("cancel turn task");
    assert!(
        frames.is_empty(),
        "cancelled turn emitted frames: {frames:?}"
    );
    match outcome {
        Ok(outcome) => assert_eq!(outcome.stop, StopReason::Cancelled),
        Err(error) => assert_eq!(error.code, Refusal::Cancelled),
    }
    assert!(
        session.prompt_dispatched(),
        "cancelled turn reported prompt not dispatched"
    );
    let proof = session.close().await.expect("close cancel session");
    assert_clean(&proof);
    println!(
        "OMP_STRUCTURED_CANCEL stop=cancelled cancelUs={cancel_us} requests={}",
        server.chat_requests() - before
    );

    // Bounded turn timeout cancels and reclaims the hung process.
    server.set_script(vec![Reply::Hang]);
    let before = server.chat_requests();
    let session = driver
        .open(
            &runtime,
            &registry,
            structured_options(&work).with_timeout(Some(Duration::from_millis(1500))),
        )
        .await
        .expect("open timeout session");
    let mut recorder = Recorder::default();
    let started = Instant::now();
    let error = timeout(
        TURN_BUDGET,
        session.turn(structured_request("timeout turn"), &mut recorder),
    )
    .await
    .expect("timeout budget")
    .expect_err("hung turn must time out");
    assert_eq!(error.code, Refusal::Timeout);
    assert!(error.prompt_dispatched, "timeout turn prompt_dispatched");
    assert!(recorder.frames().is_empty(), "timeout turn emitted frames");
    let proof = session.close().await.expect("close timeout session");
    assert_clean(&proof);
    println!(
        "OMP_STRUCTURED_TIMEOUT code=TIMEOUT elapsedMs={} requests={}",
        started.elapsed().as_millis(),
        server.chat_requests() - before
    );

    // Reclaim soak: bounded open/turn/close cycles across success, retry, and
    // exception paths with a clean reclaim proof on every cycle.
    const SOAK_CYCLES: usize = 10;
    let mut clean = 0_usize;
    let before = server.chat_requests();
    for index in 0..SOAK_CYCLES {
        let cycle = index + 1;
        let (replies, expect_success) = match index % 4 {
            0 => (vec![Reply::Yield(json!({"cycle": cycle}))], true),
            1 => (vec![Reply::YieldError], false),
            2 => (
                vec![Reply::Text, Reply::Yield(json!({"cycle": cycle}))],
                true,
            ),
            _ => (vec![Reply::MalformedYield], false),
        };
        server.set_script(replies);
        let session = driver
            .open(&runtime, &registry, structured_options(&work))
            .await
            .expect("open soak session");
        let mut recorder = Recorder::default();
        let result = timeout(
            TURN_BUDGET,
            session.turn(
                structured_request(&format!("soak cycle {cycle}")),
                &mut recorder,
            ),
        )
        .await
        .expect("soak turn budget");
        if expect_success {
            let outcome = result.expect("soak success turn");
            assert_eq!(outcome.stop, StopReason::EndTurn);
            assert_yield_frame(&recorder.frames(), &json!({"cycle": cycle}));
        } else {
            let error = result.expect_err("soak refusal turn");
            assert_eq!(error.code, Refusal::ProtocolError);
            assert!(recorder.frames().is_empty());
        }
        let proof = session.close().await.expect("close soak session");
        assert_clean(&proof);
        clean += 1;
    }
    let requests = server.chat_requests() - before;
    let leaked = guard_dirs();
    assert!(
        leaked.is_empty(),
        "structured shot guard dirs leaked: {leaked:?}"
    );
    println!(
        "OMP_STRUCTURED_SOAK cycles={SOAK_CYCLES} clean={clean} requests={requests} guardDirs=0"
    );
}
