//! Bounded real-binary acceptance probe for the loopback chat-completions endpoint.
//!
//! Every CLI gets a fresh private HOME, an explicit environment allowlist, and
//! only the loopback endpoint. Missing binaries and unsupported protocols are
//! observations, not fabricated successes.

#![cfg(feature = "real-binaries")]

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{SystemTime, UNIX_EPOCH};

use agents_hub_loopback::{CapturedRequest, LoopbackServer};
use serde_json::{Value, json};
use tokio::process::Command;
use tokio::time::{Duration, timeout};

const RUN_TIMEOUT: Duration = Duration::from_secs(25);
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CAPTURE_BYTES: usize = 64 * 1024;
#[cfg(target_os = "macos")]
const SANDBOX_PROFILE: &str = "(version 1) (allow default) (deny network-outbound) (allow network-outbound (remote ip \"localhost:*\"))";

struct PrivateHome {
    root: PathBuf,
    vars: Vec<(String, OsString)>,
}

impl PrivateHome {
    fn new(label: &str) -> io::Result<Self> {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "agents-hub-loopback-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&root)?;
        set_permissions(&root, true)?;
        let mut home = Self {
            root,
            vars: Vec::new(),
        };
        for (key, name) in [
            ("HOME", "home"),
            ("CODEX_HOME", "codex"),
            ("DSH_HOME", "dsh"),
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_CACHE_HOME", "cache"),
            ("TMPDIR", "tmp"),
        ] {
            let path = home.root.join(name);
            fs::create_dir_all(&path)?;
            set_permissions(&path, true)?;
            home.vars.push((key.to_owned(), path.into_os_string()));
        }
        for (key, value) in [
            ("USER", "loopback"),
            ("LANG", "C"),
            ("LC_ALL", "C"),
            ("LC_CTYPE", "C"),
            ("TERM", "dumb"),
            ("SHELL", "/bin/sh"),
        ] {
            home.vars.push((key.to_owned(), OsString::from(value)));
        }
        home.vars.push(("PATH".to_owned(), safe_path()));
        Ok(home)
    }

    fn path(&self, key: &str) -> PathBuf {
        PathBuf::from(
            self.vars
                .iter()
                .find(|(name, _)| name == key)
                .expect("private variable exists")
                .1
                .clone(),
        )
    }

    fn command(&self, program: &Path, args: &[&str]) -> Command {
        // macOS sandboxing also covers descendants spawned by the CLI.
        #[cfg(target_os = "macos")]
        let mut command = {
            let mut sandboxed = Command::new("/usr/bin/sandbox-exec");
            sandboxed.arg("-p").arg(SANDBOX_PROFILE).arg(program);
            sandboxed
        };
        #[cfg(not(target_os = "macos"))]
        let mut command = Command::new(program);
        command.env_clear();
        for (key, value) in &self.vars {
            command.env(key, value);
        }
        #[cfg(unix)]
        command.process_group(0);
        command.args(args);
        command.stdin(Stdio::null());
        command.stdout(Stdio::piped());
        command.stderr(Stdio::piped());
        command
    }
}

impl Drop for PrivateHome {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn safe_path() -> OsString {
    let mut paths = Vec::new();
    for name in ["node", "omp", "codex", "dsh", "opencode", "kimi"] {
        if let Some(path) = find_program(name)
            && let Some(parent) = path.parent()
            && !paths.contains(&parent.to_path_buf())
        {
            paths.push(parent.to_path_buf());
        }
    }
    for fixed in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"] {
        let path = PathBuf::from(fixed);
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    std::env::join_paths(paths).expect("safe PATH has no semicolon")
}

fn find_program(name: &str) -> Option<PathBuf> {
    for directory in std::env::split_paths(&std::env::var_os("PATH")?) {
        let candidate = directory.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

async fn run(mut command: Command, budget: Duration) -> io::Result<(bool, String, String)> {
    let mut child = command
        .spawn()
        .map_err(|error| io::Error::new(error.kind(), format!("spawn failed: {error}")))?;
    #[cfg(unix)]
    let pid = child.id();
    // Keep stdout/stderr draining concurrently and bound child exit in the same
    // deadline so a pipe-closing child cannot outlive the probe budget.
    use tokio::io::{AsyncRead, AsyncReadExt};
    async fn drain<R: AsyncRead + Unpin>(mut reader: Option<R>) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut buffer = [0_u8; 4096];
        let Some(reader) = reader.as_mut() else {
            return bytes;
        };
        loop {
            match reader.read(&mut buffer).await {
                Ok(0) => break,
                Ok(read) => {
                    let keep = read.min(MAX_CAPTURE_BYTES - bytes.len());
                    bytes.extend_from_slice(&buffer[..keep]);
                }
                Err(_) => break,
            }
        }
        bytes
    }
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_fut = drain(stdout_pipe);
    let stderr_fut = drain(stderr_pipe);
    let collect = async {
        let (stdout, stderr, status) = tokio::join!(stdout_fut, stderr_fut, child.wait());
        (stdout, stderr, status)
    };
    match timeout(budget, collect).await {
        Ok((stdout, stderr, status)) => {
            status?;
            Ok((
                false,
                String::from_utf8_lossy(&stdout).into_owned(),
                String::from_utf8_lossy(&stderr).into_owned(),
            ))
        }
        Err(_) => {
            #[cfg(unix)]
            if let Some(pid) = pid {
                let _ = std::process::Command::new("/bin/kill")
                    .args(["-KILL", &format!("-{pid}")])
                    .status();
            }
            let _ = child.start_kill();
            let _ = timeout(Duration::from_secs(5), child.wait()).await;
            Ok((true, String::new(), String::new()))
        }
    }
}

fn write_private(path: &Path, contents: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, contents)?;
    set_permissions(path, false)
}

fn set_permissions(path: &Path, directory: bool) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(
            path,
            fs::Permissions::from_mode(if directory { 0o700 } else { 0o600 }),
        )?;
    }
    Ok(())
}

fn configure_omp(home: &PrivateHome, base_url: &str) -> io::Result<Vec<OsString>> {
    write_private(
        &home.path("HOME").join(".omp/agent/models.yml"),
        &format!(
            "providers:\n  loopback:\n    baseUrl: {}\n    api: openai-completions\n    auth: none\n    serverSideFallback: false\n    models:\n      - id: loopback-model\n        name: loopback-model\n        api: openai-completions\n        reasoning: false\n        input: [text]\n        contextWindow: 8192\n        maxTokens: 256\n        cost:\n          input: 0\n          output: 0\n          cacheRead: 0\n          cacheWrite: 0\n",
            json!(base_url)
        ),
    )?;
    let overlay = home.root.join("overlay.yml");
    write_private(
        &overlay,
        &format!(
            "enabledModels:\n  - loopback/loopback-model\nretry:\n  modelFallback: false\n  fallbackOn: any\nproviders:\n  loopback:\n    serverSideFallback: false\n    api: openai-completions\n    baseUrl: {}\n    model: loopback-model\nadvisor:\n  enabled: false\nmagicKeywords:\n  enabled: false\nmodels:\n  offline: true\n  noJudge: true\n  noSpotlight: true\nupdate:\n  auto: false\ntelemetry:\n  otlpExportEnabled: false\n",
            json!(base_url)
        ),
    )?;
    Ok([
        "--mode",
        "text",
        "--print",
        "--no-session",
        "--no-tools",
        "--no-context-files",
        "--no-rules",
        "--no-skills",
        "--no-extensions",
        "--no-lsp",
        "--no-pty",
        "--no-judge",
        "--no-spotlight",
        "--thinking",
        "off",
        "--model",
        "loopback/loopback-model",
        "--system-prompt",
        "",
        "--append-system-prompt",
        "",
        "--offline",
        "--config",
    ]
    .into_iter()
    .map(OsString::from)
    .chain([
        overlay.into_os_string(),
        OsString::from("Reply with the word loopback"),
    ])
    .collect())
}

fn configure_codex(home: &PrivateHome, base_url: &str) -> io::Result<()> {
    write_private(
        &home.path("CODEX_HOME").join("config.toml"),
        &format!(
            "model_provider = \"loopback\"\nmodel = \"loopback-model\"\n[model_providers.loopback]\nbase_url = {}\nwire_api = \"chat\"\nrequires_openai_auth = false\n",
            json!(base_url)
        ),
    )
}

fn configure_dsh(home: &PrivateHome, base_url: &str) -> io::Result<PathBuf> {
    let patch = home.path("DSH_HOME").join("loopback-patch.yml");
    write_private(
        &patch,
        &format!(
            "- id: llm\n  config:\n    allowLoopbackHttp: true\n    providers:\n      loopback:\n        api: openai-completions\n        baseURL: {}\n        models:\n          loopback-model:\n            contextWindow: 8192\n            maxTokens: 256\n- id: agent-default-model\n  config:\n    provider: loopback\n    model: loopback-model\n",
            json!(base_url)
        ),
    )?;
    Ok(patch)
}

fn configure_opencode(home: &PrivateHome, base_url: &str) -> io::Result<()> {
    write_private(
        &home.path("XDG_CONFIG_HOME").join("opencode/opencode.json"),
        &json!({
            "$schema": "https://opencode.ai/config.json",
            "provider": {"loopback": {
                "npm": "@ai-sdk/openai-compatible", "name": "Loopback",
                "options": {"baseURL": base_url, "apiKey": "loopback-placeholder"},
                "models": {"loopback-model": {"name": "Loopback Model"}}
            }},
            "model": "loopback/loopback-model"
        })
        .to_string(),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Accept,
    Reject,
    Missing,
}

impl Verdict {
    fn as_str(self) -> &'static str {
        match self {
            Self::Accept => "accept",
            Self::Reject => "reject",
            Self::Missing => "SKIPPED_NO_RUNTIME",
        }
    }
}

#[derive(Debug)]
struct ProbeResult {
    cli: &'static str,
    version: String,
    verdict: Verdict,
    detail: String,
    requests: usize,
    timed_out: bool,
}

fn classify(requests: &[CapturedRequest], timed_out: bool, stderr: &str) -> (Verdict, String) {
    if requests.iter().any(|request| {
        request.method == "POST" && request.path == "/v1/chat/completions" && request.body.is_some()
    }) {
        return (
            Verdict::Accept,
            "POST /v1/chat/completions reached loopback".to_owned(),
        );
    }
    if requests
        .iter()
        .any(|request| request.path.contains("/responses") || request.path.contains("/messages"))
    {
        return (
            Verdict::Reject,
            "CLI requested a protocol outside the Task 1 chat-completions fixture".to_owned(),
        );
    }
    if timed_out {
        return (
            Verdict::Reject,
            "bounded run timed out without chat-completions".to_owned(),
        );
    }
    let first_error = stderr
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .trim();
    (
        Verdict::Reject,
        if first_error.is_empty() {
            "no loopback request observed".to_owned()
        } else {
            format!("no loopback request; stderr: {}", redact(first_error))
        },
    )
}

async fn probe(cli: &'static str, program: &Path, base_url: &str) -> io::Result<ProbeResult> {
    let home = PrivateHome::new(cli)?;
    let (version_timed_out, version_stdout, version_stderr) =
        run(home.command(program, &["--version"]), VERSION_TIMEOUT).await?;
    let version = if version_timed_out {
        "version timeout".to_owned()
    } else {
        redact(
            version_stdout
                .lines()
                .next()
                .or_else(|| version_stderr.lines().next())
                .unwrap_or("unknown"),
        )
    };
    let args: Vec<OsString> = match cli {
        "omp" => configure_omp(&home, base_url)?,
        "codex" => {
            configure_codex(&home, base_url)?;
            [
                "exec",
                "--ephemeral",
                "--skip-git-repo-check",
                "Reply with the word loopback",
            ]
            .into_iter()
            .map(OsString::from)
            .collect()
        }
        "dsh" => {
            let patch = configure_dsh(&home, base_url)?;
            vec![
                OsString::from("headless"),
                OsString::from("--patch"),
                patch.into_os_string(),
                OsString::from("Reply with the word loopback"),
            ]
        }
        "opencode" => {
            configure_opencode(&home, base_url)?;
            ["run", "--format", "json", "Reply with the word loopback"]
                .into_iter()
                .map(OsString::from)
                .collect()
        }
        _ => unreachable!("closed CLI table"),
    };
    let args: Vec<&str> = args
        .iter()
        .map(|arg| arg.to_str().expect("probe args are UTF-8"))
        .collect();
    let (timed_out, stdout, stderr) = run(home.command(program, &args), RUN_TIMEOUT).await?;
    if !stdout.trim().is_empty() {
        eprintln!(
            "PROBE_STDOUT {cli}: {}",
            redact(stdout.trim()).chars().take(1200).collect::<String>()
        );
    }
    if !stderr.trim().is_empty() {
        eprintln!(
            "PROBE_STDERR {cli}: {}",
            redact(stderr.trim()).chars().take(1200).collect::<String>()
        );
    }
    Ok(ProbeResult {
        cli,
        version,
        verdict: Verdict::Reject,
        detail: stderr,
        requests: 0,
        timed_out,
    })
}

fn redact(input: &str) -> String {
    input
        .split_whitespace()
        .map(|word| {
            if word == "Bearer" || !word.contains("secret") && word.len() < 20 {
                word.to_owned()
            } else {
                "[redacted]".to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bounded_four_cli_probe_records_acceptance_and_pivot() {
    if !cfg!(target_os = "macos") {
        println!(
            "UNVERIFIED_ISOLATION: non-macOS real-binary probe requires outbound network confinement; no subprocess launched and rows excluded from pivot"
        );
        println!(
            "PROBE_JSON {}",
            json!({"accepted": 0, "isolation": "UNVERIFIED_ISOLATION", "clis": {}})
        );
        println!("PIVOT_VERDICT unverified-isolation");
        return;
    }
    let server = LoopbackServer::bind().await.expect("bind loopback fixture");
    let mut reports = Vec::new();
    for cli in ["omp", "codex", "dsh", "opencode"] {
        let before = server.requests().get().len();
        let mut result = match find_program(cli) {
            Some(program) => probe(cli, &program, &server.base_url())
                .await
                .expect("probe harness remains operational"),
            None => ProbeResult {
                cli,
                version: "unknown".to_owned(),
                verdict: Verdict::Missing,
                detail: "binary missing from host PATH; not a pass".to_owned(),
                requests: 0,
                timed_out: false,
            },
        };
        if result.verdict != Verdict::Missing {
            let snapshot = server.requests();
            let captured = &snapshot.get()[before..];
            (result.verdict, result.detail) = classify(captured, result.timed_out, &result.detail);
            result.requests = captured.len();
        }
        reports.push(result);
    }
    server.shutdown().await;
    let accepted = reports
        .iter()
        .filter(|report| report.verdict == Verdict::Accept)
        .count();
    let rows: BTreeMap<&str, Value> = reports.iter().map(|report| (report.cli, json!({
        "version": report.version, "verdict": report.verdict.as_str(), "detail": report.detail,
        "requests": report.requests, "timed_out": report.timed_out
    }))).collect();
    println!("PROBE_JSON {}", json!({"accepted": accepted, "clis": rows}));
    println!(
        "PIVOT_VERDICT {}",
        if accepted >= 2 {
            "continue-tier2"
        } else {
            "stop-tier2-expansion"
        }
    );
    for report in &reports {
        println!(
            "PROBE_ROW cli={} version={} verdict={} requests={} timed_out={} detail={}",
            report.cli,
            report.version,
            report.verdict.as_str(),
            report.requests,
            report.timed_out,
            report.detail
        );
    }
    assert_eq!(reports.len(), 4, "all four CLI rows must be recorded");
}
