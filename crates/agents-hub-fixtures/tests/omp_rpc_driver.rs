#![cfg(unix)]
// Tests serialize environment mutations with a process-wide lock held across awaits.
#![allow(clippy::await_holding_lock)]

mod common;

use common::{Recorder, current_uid, group_members, lock_env};

use std::collections::{HashMap, HashSet};
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use agents_hub::discovery::{Discovered, Discovery, ProbeEnv};
use agents_hub::manifest::Manifest;
use agents_hub::{
    AgentsHub, Capabilities, CapabilitySupport, CapabilitySupportSet, CatalogSource, Destination,
    Driver, DriverId, HostAuthStatus, McpServer, McpTransport, ModelInfo, ModelSelection,
    PermissionMode, ProfileBinding, ProviderInfo, PureReasoning, PureReasoningSupport, Refusal,
    Refused, RuntimeHandle, RuntimeRegistry, Session, SessionOptions, SessionProfile, StopReason,
    Transport, TurnFrame, TurnRequest, classify,
};
use agents_hub::{OmpRpcDriver, OmpRpcSession, OmpRpcTimeouts};
use agents_hub_dev::supervise::{
    AbortObservation, Cleanup, LeaderExit, ReclaimClass, ReclaimReason, TreeExit,
};
use agents_hub_dev::{OmpRpcCatalogDriver, OmpRpcLoopbackConfig, OmpRpcLoopbackDriver};
use serde_json::{Value, json};
use tempfile::TempDir;

struct HostEnv<'a> {
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    _env_lock: &'a MutexGuard<'static, ()>,
}

impl<'a> HostEnv<'a> {
    fn set(env_lock: &'a MutexGuard<'static, ()>, vars: &[(&'static str, &str)]) -> Self {
        let mut saved = Vec::with_capacity(vars.len());
        for &(name, value) in vars {
            saved.push((name, std::env::var_os(name)));
            // SAFETY: the ENV_LOCK guard is borrowed for the whole HostEnv lifetime.
            unsafe {
                std::env::set_var(name, value);
            }
        }
        Self {
            saved,
            _env_lock: env_lock,
        }
    }
}

impl Drop for HostEnv<'_> {
    fn drop(&mut self) {
        for (name, value) in self.saved.drain(..) {
            // SAFETY: the ENV_LOCK guard in _env_lock stays held until after this drop.
            unsafe {
                match value {
                    Some(value) => std::env::set_var(name, value),
                    None => std::env::remove_var(name),
                }
            }
        }
    }
}

const SECRET_ENV: [(&str, &str); 9] = [
    ("OPENAI_API_KEY", "canary-secret-value"),
    ("ANTHROPIC_API_KEY", "canary-secret-value"),
    ("STEPFUN_CN_API_KEY", "canary-secret-value"),
    ("DEEPSEEK_API_KEY", "canary-secret-value"),
    ("MINIMAX_API_KEY", "canary-secret-value"),
    ("TEST_TOKEN", "canary-secret-value"),
    ("SOME_SECRET", "canary-secret-value"),
    ("GOOGLE_API_KEY", "canary-secret-value"),
    ("OMP_TEST_SECRET", "canary-secret-value"),
];

struct Fixture {
    _root: TempDir,
    run_root: PathBuf,
    home: PathBuf,
    run_counter: Mutex<u32>,
    _env_lock: MutexGuard<'static, ()>,
    saved_tmpdir: Option<std::ffi::OsString>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // SAFETY: the ENV_LOCK guard in _env_lock is still held until after this body.
        unsafe {
            match &self.saved_tmpdir {
                Some(value) => std::env::set_var("TMPDIR", value),
                None => std::env::remove_var("TMPDIR"),
            }
        }
        if !std::thread::panicking() {
            let leaked = run_dirs_in(&self.run_root);
            assert!(leaked.is_empty(), "fixture leaked run dirs: {leaked:?}");
        }
    }
}

impl Fixture {
    fn new() -> Self {
        Self::build(Some(env!("CARGO_BIN_EXE_omp-rpc-fixture")))
    }

    fn with_launcher(script: &str) -> Self {
        let fixture = Self::build(None);
        let executable = fixture.home.join("bin").join("omp");
        fs::write(&executable, script).expect("launcher script");
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755))
            .expect("launcher executable mode");
        fixture
    }

    fn build(binary: Option<&str>) -> Self {
        let env_lock = lock_env();
        let root = tempfile::tempdir().expect("temporary fixture");
        let run_root = root.path().join("tmp");
        fs::create_dir_all(&run_root).expect("run root");
        let saved_tmpdir = std::env::var_os("TMPDIR");
        // SAFETY: ENV_LOCK serializes fixture builds, TMPDIR changes, and env reads/spawns.
        unsafe {
            std::env::set_var("TMPDIR", &run_root);
        }
        let home = root.path().join("home");
        let bin = home.join("bin");
        fs::create_dir_all(&bin).expect("fixture bin");
        fs::write(
            home.join(".zshrc"),
            "export PATH=\"$HOME/bin:/usr/bin:/bin\"\n",
        )
        .expect("zshrc");
        fs::write(
            home.join(".bashrc"),
            "export PATH=\"$HOME/bin:/usr/bin:/bin\"\n",
        )
        .expect("bashrc");
        fs::write(home.join(".bash_profile"), ". \"$HOME/.bashrc\"\n").expect("bash profile");
        fs::write(home.join(".profile"), ". \"$HOME/.bashrc\"\n").expect("profile");
        fs::create_dir_all(home.join(".config/fish")).expect("fish config");
        fs::write(
            home.join(".config/fish/config.fish"),
            "set -gx PATH \"$HOME/bin\" /usr/bin /bin $PATH\n",
        )
        .expect("fish config");
        if let Some(binary) = binary {
            let executable = bin.join("omp");
            if fs::hard_link(binary, &executable).is_err() {
                fs::copy(binary, &executable).expect("copy fixture binary");
            }
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&executable, fs::Permissions::from_mode(0o755))
                .expect("fixture executable mode");
        }
        Self {
            _root: root,
            run_root,
            home,
            run_counter: Mutex::new(0),
            _env_lock: env_lock,
            saved_tmpdir,
        }
    }

    fn env_guard(&self) -> &MutexGuard<'static, ()> {
        &self._env_lock
    }

    fn env(&self) -> ProbeEnv {
        let mut env = HashMap::new();
        env.insert(
            "PATH".to_owned(),
            format!("{}/bin:/usr/bin:/bin", self.home.display()),
        );
        ProbeEnv::new(
            PathBuf::from("/bin/zsh"),
            self.home.clone(),
            current_uid(),
            Duration::from_secs(5),
            env,
        )
    }

    async fn discover(&self, registry: &RuntimeRegistry) -> RuntimeHandle {
        let manifest = Manifest::parse(
            r#"{"version":2,"entries":[{"id":"omp","command":"omp","bindings":[{"id":"pure_reasoning","profiles":["pure_reasoning"],"transport":{"rpc":{"protocol":"omp-rpc"}}}],"catalog":{"binding":"pure_reasoning","source":"omp_rpc_available_models"}}]}"#,
        )
        .expect("fixture manifest");
        let report = Discovery::run(&manifest, &self.env(), registry).await;
        report
            .candidates
            .into_iter()
            .map(|(_, verdict)| match verdict {
                Discovered::Verified(handle) => handle,
                other => panic!("fixture discovery failed: {other:?}"),
            })
            .next()
            .expect("verified fixture runtime")
    }

    fn run_dir(&self, scenario: &str) -> PathBuf {
        let index = {
            let mut counter = self.run_counter.lock().expect("run counter");
            *counter += 1;
            *counter
        };
        let dir = self.home.join(format!("run-{index}-{scenario}"));
        fs::create_dir_all(&dir).expect("run dir");
        fs::write(dir.join("fixture-scenario"), scenario).expect("scenario");
        self.set_scenario(scenario);
        dir
    }

    fn set_scenario(&self, scenario: &str) {
        fs::write(self.home.join("bin/omp.scenario"), format!("{scenario}\n"))
            .expect("scenario pointer");
    }

    async fn open(
        &self,
        registry: &RuntimeRegistry,
        runtime: &RuntimeHandle,
        scenario: &str,
    ) -> (Box<dyn Session>, PathBuf) {
        self.open_with(OmpRpcDriver::new(), registry, runtime, scenario)
            .await
    }

    async fn open_with<D: Driver>(
        &self,
        driver: D,
        registry: &RuntimeRegistry,
        runtime: &RuntimeHandle,
        scenario: &str,
    ) -> (Box<dyn Session>, PathBuf) {
        let dir = self.run_dir(scenario);
        let session = driver
            .open(
                runtime,
                registry,
                SessionOptions::new(dir.clone())
                    .with_profile(SessionProfile::PureReasoning)
                    .with_permission_mode(PermissionMode::DenyAll),
            )
            .await
            .expect("open omp RPC session");
        (session, dir)
    }
}

fn run_dirs_in(root: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(root)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.is_dir()
                        && path
                            .file_name()
                            .is_some_and(|name| name.to_string_lossy().starts_with("omp-run-"))
                })
                .collect()
        })
        .unwrap_or_default();
    dirs.sort();
    dirs
}

fn run_dirs(_caller: &Path) -> Vec<PathBuf> {
    run_dirs_in(&std::env::temp_dir())
}

fn private_run_dir(caller: &Path) -> PathBuf {
    run_dirs(caller)
        .into_iter()
        .next()
        .unwrap_or_else(|| caller.to_path_buf())
}

async fn observe_prompt_writes<F>(caller: &Path, turn: F) -> (F::Output, usize)
where
    F: Future,
{
    tokio::pin!(turn);
    let mut observed = 0;
    loop {
        observed = observed.max(prompt_lines(caller).len());
        tokio::select! {
            output = &mut turn => {
                observed = observed.max(prompt_lines(caller).len());
                return (output, observed);
            }
            _ = tokio::time::sleep(Duration::from_millis(2)) => {}
        }
    }
}

async fn wait_for_run_dir_marker(caller: &Path, marker: &str) -> PathBuf {
    for _ in 0..2000 {
        for dir in run_dirs(caller) {
            if dir.join(marker).exists() {
                return dir;
            }
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("fixture never wrote {marker} inside a private run dir");
}

fn destination() -> Destination {
    Destination::new(
        "loopback".to_owned(),
        "synthetic-model".to_owned(),
        "openai-completions".to_owned(),
        "http://127.0.0.1:43117/v1".to_owned(),
    )
}

fn loopback_driver() -> OmpRpcLoopbackDriver {
    let destination = destination();
    OmpRpcLoopbackDriver::new(OmpRpcLoopbackConfig {
        provider: destination.provider,
        model_id: destination.model_id,
        api: destination.api,
        base_url: destination.base_url,
    })
    .expect("valid loopback config")
}

fn pure_request(prompt: &str, output_schema: Value) -> PureReasoning {
    PureReasoning::new(destination(), prompt.to_owned(), output_schema)
        .expect("pure reasoning request")
}

fn prompt_lines(dir: &Path) -> Vec<String> {
    fs::read_to_string(private_run_dir(dir).join("fixture-prompts.log"))
        .map(|content| {
            content
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

async fn wait_for_prompt(dir: &Path) {
    for _ in 0..1000 {
        if !prompt_lines(dir).is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("fixture never logged a prompt");
}

fn read_pids(dir: &Path) -> Vec<u32> {
    fs::read_to_string(private_run_dir(dir).join("fixture-pids"))
        .expect("fixture pids")
        .split_whitespace()
        .filter_map(|value| value.parse().ok())
        .collect()
}

async fn wait_for_group_member(pgid: u32, member: u32) {
    for _ in 0..1000 {
        if group_members(pgid).contains(&member) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("fixture child {member} never joined group {pgid}");
}

fn assert_clean_proof(proof: &agents_hub_dev::supervise::ReclaimProof) {
    assert!(
        matches!(proof.tree_exit, TreeExit::Gone | TreeExit::ZombiesOnly),
        "tree was not reclaimed: {proof:?}"
    );
    assert!(
        matches!(proof.cleanup, Cleanup::Done { .. }),
        "cleanup failed: {proof:?}"
    );
    if let Some(pgid) = proof.pgid {
        assert!(
            group_members(pgid).is_empty(),
            "process group {pgid} still has members: {:?}",
            group_members(pgid)
        );
    }
}

#[test]
fn omp_rpc_driver_stays_copy_and_clone() {
    fn assert_copy<T: Copy + Clone>() {}
    assert_copy::<OmpRpcDriver>();
    let driver = OmpRpcDriver::new();
    let copy = driver;
    assert_eq!(driver.id(), copy.id());
}

#[tokio::test]
async fn driver_declares_honest_omp_rpc_capabilities_and_probe_refuses_consent() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let driver = OmpRpcDriver::new();
    assert_eq!(driver.id(), DriverId::OmpRpc);
    assert_eq!(
        driver.transport(),
        Transport::Rpc {
            protocol: "omp-rpc".to_owned(),
            args: Vec::new(),
        }
    );
    assert_eq!(
        driver.declared(),
        Capabilities {
            streaming: true,
            cancel: true,
            permission_policy: false,
            mcp_injection: false,
            resume: false,
        }
    );
    assert_eq!(
        driver.support(),
        CapabilitySupportSet {
            streaming: CapabilitySupport::Supported,
            cancel: CapabilitySupport::Supported,
            permission_policy: CapabilitySupport::NotImplemented,
            mcp_injection: CapabilitySupport::NotImplemented,
            resume: CapabilitySupport::NotImplemented,
        }
    );
    assert_eq!(
        driver.supported_profiles(),
        vec![SessionProfile::PureReasoning]
    );
    assert!(!driver.supports_model_selection());
    assert!(!driver.supports_reasoning_effort());
    assert!(!driver.supports_service_tier());
    assert_eq!(
        driver.pure_reasoning_support(),
        PureReasoningSupport::all(CapabilitySupport::Supported)
    );
    assert_eq!(driver.support().to_capabilities(), driver.declared());
    assert_eq!(
        driver.support().mcp_injection,
        CapabilitySupport::NotImplemented
    );
    assert_eq!(driver.support().resume, CapabilitySupport::NotImplemented);
    let report = driver
        .probe(&runtime, &registry, SessionProfile::PureReasoning)
        .await
        .expect("prompt-free auth probe");
    assert_eq!(report.profile, SessionProfile::PureReasoning);
    assert_eq!(report.driver, DriverId::OmpRpc);
    assert_eq!(report.host_auth, HostAuthStatus::Unobserved);

    let caller = fixture.home.join("agentic-caller");
    fs::create_dir_all(&caller).expect("caller");
    let error = driver
        .open(&runtime, &registry, SessionOptions::new(caller.clone()))
        .await
        .err()
        .expect("direct Agentic open must be refused");
    assert_eq!(error.code, Refusal::Unsupported);
    assert_eq!(error.message, "capability not supported");
    assert!(!caller.join("fixture-args.json").exists());
    assert!(!caller.join("fixture-pids").exists());
    assert!(run_dirs(&caller).is_empty());

    let stdio = McpServer::new(
        "probe".to_owned(),
        McpTransport::Stdio {
            command: "python3".to_owned(),
            args: Vec::new(),
            env_keys: Vec::new(),
        },
    );
    let pure_caller = fixture.home.join("pure-reasoning-caller");
    fs::create_dir_all(&pure_caller).expect("pure caller");
    for (label, options) in [
        (
            "pure resume",
            SessionOptions::new(pure_caller.clone())
                .with_profile(SessionProfile::PureReasoning)
                .with_resume(Some("resume-token".to_owned())),
        ),
        (
            "pure mcp",
            SessionOptions::new(pure_caller.clone())
                .with_profile(SessionProfile::PureReasoning)
                .with_mcp_servers(vec![stdio.clone()]),
        ),
        (
            "pure model",
            SessionOptions::new(pure_caller.clone())
                .with_profile(SessionProfile::PureReasoning)
                .with_model(Some(ModelSelection::new("synthetic-model"))),
        ),
    ] {
        let error = driver
            .open(&runtime, &registry, options)
            .await
            .map(|_| ())
            .expect_err(label);
        assert_eq!(error.code, Refusal::InvalidInput, "{label}");
        assert!(!pure_caller.join("fixture-args.json").exists(), "{label}");
    }
    let error = driver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(pure_caller.clone())
                .with_profile(SessionProfile::StructuredShot)
                .with_resume(Some("valid-resume-token".to_owned())),
        )
        .await
        .map(|_| ())
        .expect_err("one shot resume");
    assert_eq!(error.code, Refusal::InvalidInput);
    assert!(!pure_caller.join("fixture-args.json").exists());
    for (label, options) in [
        (
            "agentic resume",
            SessionOptions::new(caller.clone()).with_resume(Some("resume-token".to_owned())),
        ),
        (
            "agentic mcp",
            SessionOptions::new(caller.clone()).with_mcp_servers(vec![stdio.clone()]),
        ),
    ] {
        let error = driver
            .open(&runtime, &registry, options)
            .await
            .map(|_| ())
            .expect_err(label);
        assert_eq!(error.code, Refusal::Unsupported, "{label}");
        assert_eq!(error.message, "capability not supported", "{label}");
        assert!(!caller.join("fixture-args.json").exists(), "{label}");
    }
    let error = driver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(caller.clone()).with_resume(Some("bad token".to_owned())),
        )
        .await
        .map(|_| ())
        .expect_err("invalid resume token");
    assert_eq!(error.code, Refusal::InvalidInput);
    assert!(run_dirs(&caller).is_empty());
}

fn catalog_script(models: &str, sleep: &str) -> String {
    catalog_state_script("{}", models, sleep)
}

fn catalog_state_script(state: &str, models: &str, sleep: &str) -> String {
    let state_case = r#"    *'"get_state"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf '{"type":"response","id":"%s","success":true,"data":%s}\n' "$id" 'STATE_PLACEHOLDER'
      ;;"#
    .replace("STATE_PLACEHOLDER", state);
    catalog_state_case_script(&state_case, models, sleep)
}

fn catalog_state_failure_script(models: &str) -> String {
    catalog_state_case_script(
        r#"    *'"get_state"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf '{"type":"response","id":"%s","success":false,"error":"state unavailable"}\n' "$id"
      ;;"#,
        models,
        "",
    )
}

fn catalog_ignored_state_script(models: &str) -> String {
    catalog_state_case_script("", models, "")
}

fn catalog_state_case_script(state_case: &str, models: &str, sleep: &str) -> String {
    r#"#!/bin/sh
printf '%s\n' '{"type":"ready","supportedProtocolVersions":[2]}'
while IFS= read -r line; do
  case "$line" in
    *'"negotiate_protocol"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf '{"type":"response","id":"%s","success":true,"data":{}}\n' "$id"
      ;;
STATE_CASE_PLACEHOLDER
    *'"get_available_models"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      COMMAND_PLACEHOLDER
      printf '{"type":"response","id":"%s","success":true,"data":%s}\n' "$id" 'MODELS_PLACEHOLDER'
      ;;
  esac
done
"#
    .replace("STATE_CASE_PLACEHOLDER", state_case)
    .replace("COMMAND_PLACEHOLDER", sleep)
    .replace("MODELS_PLACEHOLDER", models)
}

fn catalog_crlf_script() -> String {
    r#"#!/bin/sh
printf '%s\r\n' '{"type":"ready","supportedProtocolVersions":[2]}'
while IFS= read -r line; do
  case "$line" in
    *'"negotiate_protocol"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf '{"type":"response","id":"%s","success":true,"data":{}}\r\n' "$id"
      ;;
    *'"get_state"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf '{"type":"response","id":"%s","success":true,"data":{}}\r\n' "$id"
      ;;
    *'"get_available_models"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf '{"type":"response","id":"%s","success":true,"data":{"models":[{"provider":"alpha","id":"crlf-model","api":"openai-completions","baseUrl":"https://alpha.example/v1"}]}}\r\n' "$id"
      ;;
  esac
done
"#
    .to_owned()
}

#[tokio::test]
async fn catalog_lists_available_models_with_inherited_caller_env_and_without_prompt_or_models_file()
 {
    let fixture = Fixture::new();
    let _host_env = HostEnv::set(
        fixture.env_guard(),
        &[
            ("OMP_AGENT_DIR", "/tmp/agents-hub-omp-ambient"),
            ("XDG_CONFIG_HOME", "/tmp/agents-hub-xdg"),
            ("HTTPS_PROXY", "http://127.0.0.1:9"),
        ],
    );
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let catalog_home = tempfile::tempdir().expect("catalog home");
    fs::write(catalog_home.path().join("fixture-scenario"), "positive").expect("scenario");
    let catalog = OmpRpcCatalogDriver::new(catalog_home.path().to_path_buf())
        .list_models(&runtime, &registry)
        .await
        .expect("omp catalog");
    assert_eq!(catalog.source, CatalogSource::OmpRpcAvailableModels);
    assert!(catalog.customizable);
    assert_eq!(catalog.readonly_reason, None);
    assert_eq!(catalog.default_provider.as_deref(), Some("loopback"));
    assert_eq!(catalog.default_model.as_deref(), Some("synthetic-model"));
    assert_eq!(
        catalog.providers,
        vec![
            ProviderInfo::new(
                "loopback".to_owned(),
                vec![
                    ModelInfo::new(
                        "synthetic-model".to_owned(),
                        Some("openai-completions".to_owned()),
                        Some("http://127.0.0.1:43117/v1".to_owned())
                    )
                    .with_is_default(true)
                ]
            )
            .with_is_default(true)
            .with_can_edit(true)
        ]
    );
    assert!(!catalog_home.path().join("fixture-prompts.log").exists());
    assert!(!catalog_home.path().join("models.yml").exists());
    assert!(!catalog_home.path().join(".omp").exists());

    let args: Vec<String> = serde_json::from_str(
        &fs::read_to_string(catalog_home.path().join("fixture-args.json")).expect("args"),
    )
    .expect("args json");
    let expected = [
        "--mode",
        "rpc",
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
        "--no-title",
        "--no-ui",
        "--config",
    ]
    .map(str::to_owned);
    assert_eq!(&args[1..16], expected.as_slice());
    assert!(!args[16].is_empty());
    assert_eq!(args[17], "--offline");
    assert_eq!(args.len(), 18);
    assert!(!args.iter().any(|arg| arg == "--model"));

    let env: Value = serde_json::from_str(
        &fs::read_to_string(catalog_home.path().join("fixture-env.json")).expect("env"),
    )
    .expect("env json");
    let env_object = env.as_object().expect("env object");
    assert_eq!(
        env_object.get("HOME").and_then(Value::as_str),
        catalog_home.path().to_str()
    );
    for (key, value) in [
        ("OMP_AGENT_DIR", "/tmp/agents-hub-omp-ambient"),
        ("XDG_CONFIG_HOME", "/tmp/agents-hub-xdg"),
        ("HTTPS_PROXY", "http://127.0.0.1:9"),
    ] {
        assert_eq!(
            env_object.get(key).and_then(Value::as_str),
            Some(value),
            "catalog child did not inherit caller env {key}"
        );
    }

    let pids: Vec<u32> = fs::read_to_string(catalog_home.path().join("fixture-pids"))
        .expect("fixture pids")
        .split_whitespace()
        .filter_map(|value| value.parse().ok())
        .collect();
    assert!(!pids.is_empty());
    for pid in pids {
        for _ in 0..200 {
            if group_members(pid).is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(
            group_members(pid).is_empty(),
            "catalog process {pid} survived reclaim"
        );
    }
}

#[tokio::test]
async fn catalog_ambient_mode_forwards_omp_agent_dir_xdg_and_proxies() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let ambient_home = tempfile::tempdir().expect("ambient home");
    fs::write(ambient_home.path().join("fixture-scenario"), "positive").expect("scenario");
    let _host_env = HostEnv::set(
        fixture.env_guard(),
        &[
            (
                "HOME",
                ambient_home.path().to_str().expect("utf8 ambient home"),
            ),
            ("OMP_AGENT_DIR", "/tmp/agents-hub-omp-ambient"),
            ("XDG_CONFIG_HOME", "/tmp/agents-hub-xdg"),
            ("HTTPS_PROXY", "http://127.0.0.1:9"),
            ("SSL_CERT_FILE", "/tmp/agents-hub-cert.pem"),
            ("OPENAI_API_KEY", "sk-proj-canary-secret"),
            ("AGENTS_HUB_ENV_INHERIT_CANARY", "arbitrary-caller-value"),
        ],
    );
    let catalog = OmpRpcDriver::new()
        .list_models(&runtime, &registry)
        .await
        .expect("ambient catalog");
    assert_eq!(catalog.source, CatalogSource::OmpRpcAvailableModels);
    let env: Value = serde_json::from_str(
        &fs::read_to_string(ambient_home.path().join("fixture-env.json")).expect("env"),
    )
    .expect("env json");
    let env_object = env.as_object().expect("env object");
    for (key, expected) in [
        ("OMP_AGENT_DIR", "/tmp/agents-hub-omp-ambient"),
        ("XDG_CONFIG_HOME", "/tmp/agents-hub-xdg"),
        ("HTTPS_PROXY", "http://127.0.0.1:9"),
        ("SSL_CERT_FILE", "/tmp/agents-hub-cert.pem"),
    ] {
        assert_eq!(
            env_object.get(key).and_then(Value::as_str),
            Some(expected),
            "ambient key {key} was not forwarded"
        );
    }
    assert_eq!(
        env_object.get("HOME").and_then(Value::as_str),
        Some(ambient_home.path().to_str().expect("utf8 ambient home"))
    );
    assert_eq!(
        env_object.get("OPENAI_API_KEY").and_then(Value::as_str),
        Some("sk-proj-canary-secret")
    );
    assert_eq!(
        env_object
            .get("AGENTS_HUB_ENV_INHERIT_CANARY")
            .and_then(Value::as_str),
        Some("arbitrary-caller-value")
    );
}

#[tokio::test]
async fn catalog_exposes_get_state_model_as_default_destination() {
    let state = r#"{"systemPrompt":[],"dumpTools":[],"messageCount":0,"model":{"provider":"alpha","id":"a1","api":"openai-completions","baseUrl":"https://alpha.example/v1"}}"#;
    let models = r#"{"models":[{"provider":"alpha","id":"a1","api":"openai-completions","baseUrl":"https://alpha.example/v1"},{"provider":"alpha","id":"a2"},{"provider":"beta","id":"b1"}]}"#;
    let fixture = Fixture::with_launcher(&catalog_state_script(state, models, ""));
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let catalog_home = tempfile::tempdir().expect("catalog home");
    let catalog = OmpRpcCatalogDriver::new(catalog_home.path().to_path_buf())
        .list_models(&runtime, &registry)
        .await
        .expect("catalog with default destination");
    assert_eq!(catalog.default_provider.as_deref(), Some("alpha"));
    assert_eq!(catalog.default_model.as_deref(), Some("a1"));
    assert_eq!(
        catalog.providers,
        vec![
            ProviderInfo::new(
                "alpha".to_owned(),
                vec![
                    ModelInfo::new(
                        "a1".to_owned(),
                        Some("openai-completions".to_owned()),
                        Some("https://alpha.example/v1".to_owned())
                    )
                    .with_is_default(true),
                    ModelInfo::new("a2".to_owned(), None, None),
                ]
            )
            .with_is_default(true)
            .with_can_edit(true),
            ProviderInfo::new(
                "beta".to_owned(),
                vec![ModelInfo::new("b1".to_owned(), None, None)]
            )
            .with_can_edit(true),
        ]
    );
    drop(fixture);

    let blank_state = r#"{"model":{"provider":"","id":"a1"}}"#;
    let fixture = Fixture::with_launcher(&catalog_state_script(blank_state, models, ""));
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let catalog_home = tempfile::tempdir().expect("catalog home");
    let catalog = OmpRpcCatalogDriver::new(catalog_home.path().to_path_buf())
        .list_models(&runtime, &registry)
        .await
        .expect("catalog with unreadable default");
    assert_eq!(catalog.default_provider, None);
    assert_eq!(catalog.default_model, None);
    assert!(
        catalog
            .providers
            .iter()
            .all(|provider| !provider.is_default)
    );
    assert!(
        catalog
            .providers
            .iter()
            .flat_map(|provider| &provider.models)
            .all(|model| !model.is_default)
    );
}

fn assert_no_defaults_or_flags(catalog: &agents_hub::ModelCatalog, label: &str) {
    assert_eq!(catalog.default_provider, None, "{label}");
    assert_eq!(catalog.default_model, None, "{label}");
    assert!(
        catalog
            .providers
            .iter()
            .all(|provider| !provider.is_default),
        "{label}"
    );
    assert!(
        catalog
            .providers
            .iter()
            .flat_map(|provider| &provider.models)
            .all(|model| !model.is_default),
        "{label}"
    );
}

#[tokio::test]
async fn catalog_treats_dangling_default_destination_as_unset() {
    let models = r#"{"models":[{"provider":"alpha","id":"a1"},{"provider":"beta","id":"b1"}]}"#;
    for (label, provider, model_id) in [
        ("missing-model", "alpha", "missing-model"),
        ("missing-provider", "missing-provider", "a1"),
    ] {
        let state = format!(r#"{{"model":{{"provider":"{provider}","id":"{model_id}"}}}}"#);
        let fixture = Fixture::with_launcher(&catalog_state_script(&state, models, ""));
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let catalog_home = tempfile::tempdir().expect("catalog home");
        let catalog = OmpRpcCatalogDriver::new(catalog_home.path().to_path_buf())
            .list_models(&runtime, &registry)
            .await
            .expect("catalog with dangling default");
        assert_no_defaults_or_flags(&catalog, label);
        assert_eq!(
            catalog
                .providers
                .iter()
                .map(|provider| provider.id.as_str())
                .collect::<Vec<_>>(),
            vec!["alpha", "beta"],
            "{label}"
        );
        assert_eq!(
            catalog.providers[0]
                .models
                .iter()
                .map(|model| model.model_id.as_str())
                .collect::<Vec<_>>(),
            vec!["a1"],
            "{label}"
        );
        assert_eq!(
            catalog.providers[1]
                .models
                .iter()
                .map(|model| model.model_id.as_str())
                .collect::<Vec<_>>(),
            vec!["b1"],
            "{label}"
        );
    }
}

#[tokio::test]
async fn catalog_ignores_get_state_failure_and_timeout() {
    let models = r#"{"models":[{"provider":"alpha","id":"a1"},{"provider":"beta","id":"b1"}]}"#;

    let fixture = Fixture::with_launcher(&catalog_state_failure_script(models));
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let catalog_home = tempfile::tempdir().expect("catalog home");
    let catalog = OmpRpcCatalogDriver::new(catalog_home.path().to_path_buf())
        .list_models(&runtime, &registry)
        .await
        .expect("catalog ignores get_state failure");
    assert_no_defaults_or_flags(&catalog, "failure");
    assert_eq!(
        catalog
            .providers
            .iter()
            .map(|provider| provider.id.as_str())
            .collect::<Vec<_>>(),
        vec!["alpha", "beta"]
    );
    drop(fixture);

    let fixture = Fixture::with_launcher(&catalog_ignored_state_script(models));
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let catalog_home = tempfile::tempdir().expect("catalog home");
    let budget = Duration::from_secs(5);
    let started = Instant::now();
    let catalog = OmpRpcCatalogDriver::new(catalog_home.path().to_path_buf())
        .with_catalog_timeout(budget)
        .list_models(&runtime, &registry)
        .await
        .expect("catalog ignores get_state timeout");
    assert!(
        started.elapsed() < budget + Duration::from_secs(1),
        "get_state timeout was not bounded: {:?}",
        started.elapsed()
    );
    assert_no_defaults_or_flags(&catalog, "timeout");
    assert_eq!(
        catalog
            .providers
            .iter()
            .map(|provider| provider.id.as_str())
            .collect::<Vec<_>>(),
        vec!["alpha", "beta"]
    );
}

#[tokio::test]
async fn probe_catalog_read_does_not_request_get_state() {
    let models = r#"{"models":[{"provider":"alpha","id":"a1"}]}"#;
    let script = r#"#!/bin/sh
printf '%s\n' '{"type":"ready","supportedProtocolVersions":[2]}'
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$0.requests"
  case "$line" in
    *'"negotiate_protocol"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf '{"type":"response","id":"%s","success":true,"data":{}}\n' "$id"
      ;;
    *'"get_available_models"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf '{"type":"response","id":"%s","success":true,"data":%s}\n' "$id" 'MODELS_PLACEHOLDER'
      ;;
    *'"get_state"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf '{"type":"response","id":"%s","success":true,"data":{"model":{"provider":"alpha","id":"a1"}}}\n' "$id"
      ;;
  esac
done
"#
    .replace("MODELS_PLACEHOLDER", models);
    let fixture = Fixture::with_launcher(&script);
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let report = OmpRpcDriver::new()
        .probe(&runtime, &registry, SessionProfile::PureReasoning)
        .await
        .expect("prompt-free RPC probe");
    assert_eq!(report.driver, DriverId::OmpRpc);
    let requests = fs::read_to_string(fixture.home.join("bin/omp.requests")).expect("request log");
    assert!(
        requests.contains("\"get_available_models\""),
        "probe must read available models: {requests}"
    );
    assert!(
        !requests.contains("\"get_state\""),
        "probe must not request get_state: {requests}"
    );
}

#[tokio::test]
async fn catalog_skips_blank_and_unreadable_available_models() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let catalog_home = tempfile::tempdir().expect("catalog home");
    fs::write(
        catalog_home.path().join("fixture-scenario"),
        "models-catalog",
    )
    .expect("scenario");
    let catalog = OmpRpcCatalogDriver::new(catalog_home.path().to_path_buf())
        .list_models(&runtime, &registry)
        .await
        .expect("omp catalog");
    assert_eq!(
        catalog.providers,
        vec![
            ProviderInfo::new(
                "alpha".to_owned(),
                vec![
                    ModelInfo::new(
                        "a1".to_owned(),
                        Some("openai-completions".to_owned()),
                        Some("https://alpha.example/v1".to_owned())
                    ),
                    ModelInfo::new(
                        "a2".to_owned(),
                        Some("responses".to_owned()),
                        Some("http://127.0.0.1:8080/v1".to_owned())
                    ),
                    ModelInfo::new(
                        "no-api".to_owned(),
                        None,
                        Some("https://alpha.example/v1".to_owned())
                    ),
                    ModelInfo::new("userinfo".to_owned(), Some("responses".to_owned()), None),
                    ModelInfo::new("bad-url".to_owned(), Some("responses".to_owned()), None),
                ]
            )
            .with_can_edit(true),
            ProviderInfo::new(
                "gamma".to_owned(),
                vec![ModelInfo::new(
                    "g1".to_owned(),
                    Some("openai-completions".to_owned()),
                    Some("http://127.0.0.1:43117/v1".to_owned())
                )]
            )
            .with_can_edit(true),
        ]
    );
    assert!(!catalog_home.path().join("fixture-prompts.log").exists());
    assert!(!catalog_home.path().join("models.yml").exists());
    assert!(!catalog_home.path().join(".omp").exists());
}

#[tokio::test]
async fn catalog_skips_unsafe_credentials_paths_and_urls() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let catalog_home = tempfile::tempdir().expect("catalog home");
    fs::write(
        catalog_home.path().join("fixture-scenario"),
        "models-malicious",
    )
    .expect("scenario");
    let catalog = OmpRpcCatalogDriver::new(catalog_home.path().to_path_buf())
        .list_models(&runtime, &registry)
        .await
        .expect("omp catalog");
    assert_eq!(
        catalog.providers,
        vec![
            ProviderInfo::new(
                "alpha".to_owned(),
                vec![
                    ModelInfo::new(
                        "safe-model".to_owned(),
                        Some("openai-completions".to_owned()),
                        Some("https://alpha.example/v1".to_owned())
                    ),
                    ModelInfo::new(
                        "openai/gpt-5".to_owned(),
                        Some("openai-completions".to_owned()),
                        Some("https://models.example/api/v1".to_owned())
                    ),
                    ModelInfo::new("query-url".to_owned(), Some("responses".to_owned()), None),
                    ModelInfo::new(
                        "fragment-url".to_owned(),
                        Some("responses".to_owned()),
                        None
                    ),
                    ModelInfo::new("file-url".to_owned(), Some("responses".to_owned()), None),
                    ModelInfo::new(
                        "userinfo-url".to_owned(),
                        Some("responses".to_owned()),
                        None
                    ),
                    ModelInfo::new("key-path".to_owned(), Some("responses".to_owned()), None),
                    ModelInfo::new(
                        "token-path".to_owned(),
                        Some("responses".to_owned()),
                        Some("https://gateway.example/v1/token".to_owned())
                    ),
                    ModelInfo::new(
                        "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUV".to_owned(),
                        Some("responses".to_owned()),
                        Some("https://alpha.example/v1".to_owned())
                    ),
                    ModelInfo::new(
                        "prefixed-api".to_owned(),
                        None,
                        Some("https://alpha.example/v1".to_owned())
                    ),
                ]
            )
            .with_can_edit(true),
            ProviderInfo::new(
                "beta".to_owned(),
                vec![ModelInfo::new(
                    "llama3:8b".to_owned(),
                    Some("openai-completions".to_owned()),
                    Some("http://[::1]:8080/v1".to_owned())
                )]
            )
            .with_can_edit(true),
        ]
    );
    let text = serde_json::to_string(&catalog).expect("catalog json");
    for marker in [
        "alice",
        "api_key",
        "secret",
        "file://",
        "user:pass",
        "private-model",
        "../",
        "sk-proj-",
        "eyJ",
    ] {
        assert!(
            !text.contains(marker),
            "unsafe catalog value leaked: {marker}"
        );
    }
    assert!(!catalog_home.path().join("fixture-prompts.log").exists());
    assert!(!catalog_home.path().join("models.yml").exists());
    assert!(!catalog_home.path().join(".omp").exists());
}

#[tokio::test]
async fn catalog_handshake_failure_refuses_and_reclaims() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let catalog_home = tempfile::tempdir().expect("catalog home");
    fs::write(
        catalog_home.path().join("fixture-scenario"),
        "success-false",
    )
    .expect("scenario");
    let error = OmpRpcCatalogDriver::new(catalog_home.path().to_path_buf())
        .list_models(&runtime, &registry)
        .await
        .expect_err("handshake refusal");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert!(!catalog_home.path().join("fixture-prompts.log").exists());
    assert!(!catalog_home.path().join("models.yml").exists());
    assert!(!catalog_home.path().join(".omp").exists());
    let pids: Vec<u32> = fs::read_to_string(catalog_home.path().join("fixture-pids"))
        .expect("fixture pids")
        .split_whitespace()
        .filter_map(|value| value.parse().ok())
        .collect();
    assert!(!pids.is_empty());
    for pid in pids {
        for _ in 0..200 {
            if group_members(pid).is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(
            group_members(pid).is_empty(),
            "catalog process {pid} survived reclaim"
        );
    }
}

#[tokio::test]
async fn catalog_writes_private_offline_overlay() {
    let fixture = Fixture::with_launcher(&format!(
        "#!/bin/sh\nconfig=''\nprev=''\nfor arg in \"$@\"; do\n  if [ \"$prev\" = \"--config\" ]; then config=\"$arg\"; fi\n  prev=\"$arg\"\ndone\nif [ -n \"$config\" ]; then cp -p \"$config\" \"$HOME/fixture-overlay-copy\" 2>/dev/null || true; fi\nexec '{}' \"$@\"\n",
        env!("CARGO_BIN_EXE_omp-rpc-fixture")
    ));
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let catalog_home = tempfile::tempdir().expect("catalog home");
    fs::write(catalog_home.path().join("fixture-scenario"), "positive").expect("scenario");
    OmpRpcCatalogDriver::new(catalog_home.path().to_path_buf())
        .list_models(&runtime, &registry)
        .await
        .expect("overlay catalog");
    use std::os::unix::fs::PermissionsExt;
    let overlay_path = catalog_home.path().join("fixture-overlay-copy");
    let overlay: Value =
        serde_json::from_str(&fs::read_to_string(&overlay_path).expect("captured overlay"))
            .expect("overlay json");
    assert_eq!(
        overlay,
        json!({
            "models": {"offline": true, "noJudge": true, "noSpotlight": true},
            "update": {"auto": false},
            "telemetry": {"otlpExportEnabled": false},
        })
    );
    assert_eq!(
        fs::metadata(&overlay_path)
            .expect("overlay metadata")
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
}

#[tokio::test]
async fn catalog_accepts_crlf_frames() {
    let fixture = Fixture::with_launcher(&catalog_crlf_script());
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let catalog_home = tempfile::tempdir().expect("catalog home");
    let catalog = OmpRpcCatalogDriver::new(catalog_home.path().to_path_buf())
        .list_models(&runtime, &registry)
        .await
        .expect("crlf catalog");
    assert_eq!(catalog.source, CatalogSource::OmpRpcAvailableModels);
    assert_eq!(
        catalog.providers,
        vec![
            ProviderInfo::new(
                "alpha".to_owned(),
                vec![ModelInfo::new(
                    "crlf-model".to_owned(),
                    Some("openai-completions".to_owned()),
                    Some("https://alpha.example/v1".to_owned())
                )]
            )
            .with_can_edit(true)
        ]
    );
}

#[tokio::test]
async fn catalog_refuses_overlong_line_with_protocol_error() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let catalog_home = tempfile::tempdir().expect("catalog home");
    fs::write(
        catalog_home.path().join("fixture-scenario"),
        "oversized-line",
    )
    .expect("scenario");
    let error = OmpRpcCatalogDriver::new(catalog_home.path().to_path_buf())
        .list_models(&runtime, &registry)
        .await
        .expect_err("overlong line must refuse");
    assert_eq!(error.code, Refusal::ProtocolError);
}

#[tokio::test]
async fn catalog_accepts_optional_api_and_base_url_but_skips_unsafe_values() {
    let models = r#"{"models":[{"provider":"alpha","id":"missing-fields"},{"provider":"alpha","id":"empty-fields","api":"","baseUrl":""},{"provider":"alpha","id":"unsafe-api","api":"api_key","baseUrl":"https://alpha.example/v1"},{"provider":"alpha","id":"unsafe-url","api":"responses","baseUrl":"https://user@host/v1"},{"provider":"alpha","id":"azure","api":"responses","baseUrl":"https://example.test/openai?api-version=2024-06-01"}]}"#;
    let fixture = Fixture::with_launcher(&catalog_script(models, ""));
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let catalog_home = tempfile::tempdir().expect("catalog home");
    let catalog = OmpRpcCatalogDriver::new(catalog_home.path().to_path_buf())
        .list_models(&runtime, &registry)
        .await
        .expect("optional fields catalog");
    assert_eq!(
        catalog.providers,
        vec![
            ProviderInfo::new(
                "alpha".to_owned(),
                vec![
                    ModelInfo::new("missing-fields".to_owned(), None, None),
                    ModelInfo::new("empty-fields".to_owned(), None, None),
                    ModelInfo::new(
                        "unsafe-api".to_owned(),
                        None,
                        Some("https://alpha.example/v1".to_owned())
                    ),
                    ModelInfo::new("unsafe-url".to_owned(), Some("responses".to_owned()), None),
                    ModelInfo::new(
                        "azure".to_owned(),
                        Some("responses".to_owned()),
                        Some("https://example.test/openai?api-version=2024-06-01".to_owned())
                    ),
                ]
            )
            .with_can_edit(true)
        ]
    );
}

#[tokio::test]
async fn catalog_reports_bounded_content_free_stderr_on_failure() {
    let filler = "x".repeat(5000);
    let mut messages = Vec::new();
    for (index, code) in ["ENOENT", "EACCES"].into_iter().enumerate() {
        let script = format!(
            "#!/bin/sh\nprintf 'partial-tail-secret-9f3a {filler} {code} /Users/alice/.omp/config.yml pid=1234 API_KEY=sk-proj-demo file:///private/tmp/secret NOTACODE\\n' >&2\nexit 1\n"
        );
        let fixture = Fixture::with_launcher(&script);
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let catalog_home = tempfile::tempdir().expect("catalog home");
        let error = OmpRpcCatalogDriver::new(catalog_home.path().to_path_buf())
            .list_models(&runtime, &registry)
            .await
            .expect_err("failing catalog");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert!(error.message.contains("stderr:"), "{}", error.message);
        assert!(error.message.contains("bytes"), "{}", error.message);
        assert!(
            error.message.contains(&format!("code: {code}")),
            "{}",
            error.message
        );
        assert!(
            !error.message.contains("stderr: 0 bytes"),
            "{}",
            error.message
        );
        let other = if index == 0 { "EACCES" } else { "ENOENT" };
        assert!(!error.message.contains(other), "{}", error.message);
        for forbidden in [
            "/Users/alice",
            ".omp",
            "config.yml",
            "pid=1234",
            "1234",
            "API_KEY",
            "sk-proj-demo",
            "file://",
            "secret",
            "partial-tail",
            "NOTACODE",
            "xxxx",
        ] {
            assert!(
                !error.message.contains(forbidden),
                "leaked {forbidden:?}: {}",
                error.message
            );
        }
        messages.push(error.message);
    }
    assert_ne!(messages[0], messages[1]);
}

#[tokio::test]
async fn catalog_pre_ready_missing_default_model_maps_to_sanitized_probe_failed() {
    let hint = "No default model selected. Select a local model with /model or --model.\nSee /Users/alice/.omp/models.yml pid=1234 SECRET=sk-proj-demo file:///private/tmp/secret NOTACODE\n";
    let script = format!("#!/bin/sh\nprintf '%s' '{hint}' >&2\nexit 1\n");
    let fixture = Fixture::with_launcher(&script);
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let catalog_home = tempfile::tempdir().expect("catalog home");
    let error = OmpRpcCatalogDriver::new(catalog_home.path().to_path_buf())
        .list_models(&runtime, &registry)
        .await
        .expect_err("missing default model refuses");
    assert_eq!(error.code, Refusal::ProbeFailed);
    assert!(
        error.message.contains("no default model selected"),
        "{}",
        error.message
    );
    assert!(
        error
            .message
            .contains(&format!("stderr: {} bytes", hint.len())),
        "{}",
        error.message
    );
    for forbidden in [
        "/Users/alice",
        ".omp",
        "models.yml",
        "pid=1234",
        "1234",
        "SECRET",
        "sk-proj-demo",
        "file://",
        "secret",
        "NOTACODE",
        "Use /login",
    ] {
        assert!(
            !error.message.contains(forbidden),
            "leaked {forbidden:?}: {}",
            error.message
        );
    }
}

#[tokio::test]
async fn host_auth_refusal_is_stable_and_sanitized() {
    let script = "#!/bin/sh\nprintf '401 Unauthorized: API_KEY=sentinel-omp-key /private/omp/config.yml\\n' >&2\nexit 1\n";
    let fixture = Fixture::with_launcher(script);
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let expected = "omp RPC host authentication is unavailable; run omp /login or configure credentials in omp's own host configuration or the caller environment";
    let catalog_home = tempfile::tempdir().expect("catalog home");
    let mut messages = Vec::new();
    for _ in 0..2 {
        let error = OmpRpcCatalogDriver::new(catalog_home.path().to_path_buf())
            .list_models(&runtime, &registry)
            .await
            .expect_err("missing host auth refuses");
        assert_eq!(error.code, Refusal::HostAuthUnavailable);
        assert_eq!(error.message, expected);
        assert!(!error.message.contains("stderr:"));
        for forbidden in [
            "sentinel-omp-key",
            "API_KEY",
            "/private/omp",
            "config.yml",
            "Unauthorized",
        ] {
            assert!(!error.message.contains(forbidden), "leaked {forbidden}");
        }
        messages.push(error.message);
    }
    assert_eq!(messages[0], messages[1]);

    let caller = tempfile::tempdir().expect("caller");
    let session = OmpRpcDriver::new()
        .open(
            &runtime,
            &registry,
            SessionOptions::new(caller.path())
                .with_profile(SessionProfile::PureReasoning)
                .with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .expect("open RPC session");
    let mut recorder = Recorder::default();
    let error = session
        .turn(
            TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
            &mut recorder,
        )
        .await
        .expect_err("turn auth refusal");
    assert_eq!(error.code, Refusal::HostAuthUnavailable);
    assert_eq!(error.message, expected);
    assert!(recorder.frames().is_empty());
    assert_clean_proof(&session.close().await.expect("close refused session"));
}

#[tokio::test]
async fn host_auth_cache_tracks_successful_turn() {
    let fixture = Fixture::new();
    let hub = AgentsHub::with_drivers(vec![Arc::new(OmpRpcDriver::new())], fixture.home.clone());
    let runtime = fixture.discover(hub.registry()).await;
    let entry = Discovery::builtin_manifest()
        .expect("builtin manifest")
        .entries
        .into_iter()
        .find(|entry| entry.id == "omp")
        .expect("omp entry");
    let host_auth = || {
        classify(&entry, &Discovered::Verified(runtime.clone()), &hub)
            .profile_bindings
            .into_iter()
            .find(|row| row.profile == SessionProfile::PureReasoning)
            .expect("PureReasoning binding")
            .host_auth
    };
    assert_eq!(host_auth(), HostAuthStatus::Unobserved);

    let caller = fixture.run_dir("positive");
    let session = hub
        .open_session(
            &runtime,
            SessionOptions::new(caller)
                .with_profile(SessionProfile::PureReasoning)
                .with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .expect("open RPC session");
    assert_eq!(host_auth(), HostAuthStatus::Unobserved);

    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
            &mut recorder,
        )
        .await
        .expect("successful RPC turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_eq!(host_auth(), HostAuthStatus::Ready);
    assert_clean_proof(&session.close().await.expect("close RPC session"));
}

#[tokio::test]
async fn catalog_stalled_handshake_uses_configured_catalog_budget() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let catalog_home = tempfile::tempdir().expect("catalog home");
    fs::write(
        catalog_home.path().join("fixture-scenario"),
        "timeout-ready",
    )
    .expect("scenario");
    let budget = Duration::from_millis(1200);
    let started = Instant::now();
    let error = OmpRpcCatalogDriver::new(catalog_home.path().to_path_buf())
        .with_catalog_timeout(budget)
        .list_models(&runtime, &registry)
        .await
        .expect_err("stalled handshake must time out");
    let elapsed = started.elapsed();
    assert_eq!(error.code, Refusal::Timeout);
    assert!(
        elapsed >= budget,
        "returned before the configured {budget:?} catalog budget: {elapsed:?}"
    );
    assert!(
        elapsed < budget + Duration::from_secs(1),
        "stalled handshake waited beyond the configured {budget:?} catalog budget: {elapsed:?}"
    );
    let pid: u32 = fs::read_to_string(catalog_home.path().join("fixture-pids"))
        .expect("fixture pid")
        .trim()
        .parse()
        .expect("pid");
    for _ in 0..200 {
        if group_members(pid).is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        group_members(pid).is_empty(),
        "stalled catalog process {pid} survived reclaim"
    );
}

#[tokio::test]
async fn catalog_timeout_uses_configured_catalog_budget() {
    let fixture = Fixture::with_launcher(&catalog_script(r#"{"models":[]}"#, "/bin/sleep 0.5"));
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let catalog_home = tempfile::tempdir().expect("catalog home");
    let started = Instant::now();
    let error = OmpRpcCatalogDriver::new(catalog_home.path().to_path_buf())
        .with_catalog_timeout(Duration::from_millis(80))
        .list_models(&runtime, &registry)
        .await
        .expect_err("short catalog budget must time out");
    assert_eq!(error.code, Refusal::Timeout);
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn catalog_budget_above_command_budget_is_not_clamped() {
    let models = r#"{"models":[{"provider":"alpha","id":"slow-model","api":"responses","baseUrl":"https://alpha.example/v1"}]}"#;
    let fixture = Fixture::with_launcher(&catalog_script(models, "/bin/sleep 0.5"));
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let started = Instant::now();
    let catalog = OmpRpcDriver::with_timeouts(OmpRpcTimeouts::new(
        Duration::from_millis(200),
        Duration::from_secs(5),
    ))
    .with_catalog_timeout(Duration::from_secs(6))
    .list_models(&runtime, &registry)
    .await
    .expect("catalog budget above command budget");
    assert_eq!(catalog.providers[0].models[0].model_id, "slow-model");
    assert!(started.elapsed() >= Duration::from_millis(500));
    assert!(started.elapsed() < Duration::from_secs(6));
}

#[tokio::test]
async fn binding_extras_append_after_sealed_args_and_collisions_refuse() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let verified = registry.resolve(&runtime).expect("verified fixture");
    let executable = verified.canonical.clone();
    let bindings = |args: Vec<String>| {
        vec![ProfileBinding::new(
            "pure_reasoning".to_owned(),
            vec![SessionProfile::PureReasoning],
            Transport::Rpc {
                protocol: "omp-rpc".to_owned(),
                args,
            },
        )]
    };
    let verified = agents_hub::VerifiedRuntime::verify(
        "omp".to_owned(),
        bindings(vec!["--extra".to_owned(), "value".to_owned()]),
        None,
        &executable,
    )
    .expect("verified omp with extras");
    let runtime = registry.issue(verified);
    let (session, dir) = fixture
        .open_with(loopback_driver(), &registry, &runtime, "positive")
        .await;
    let mut recorder = Recorder::default();
    session
        .turn(
            TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
            &mut recorder,
        )
        .await
        .expect("turn with extras");
    let args: Vec<String> = serde_json::from_str(
        &fs::read_to_string(private_run_dir(&dir).join("fixture-args.json")).expect("args"),
    )
    .expect("args json");
    assert_eq!(
        &args[args.len() - 2..],
        &["--extra".to_owned(), "value".to_owned()],
        "binding extras must be appended after sealed args"
    );
    session.close().await.expect("close");

    let collision = agents_hub::VerifiedRuntime::verify(
        "omp".to_owned(),
        bindings(vec!["--mode=rpc".to_owned()]),
        None,
        &executable,
    )
    .expect("verified omp with collision");
    let collision_runtime = registry.issue(collision);
    let collision_dir = fixture.run_dir("positive");
    let error = OmpRpcDriver::new()
        .open(
            &collision_runtime,
            &registry,
            SessionOptions::new(collision_dir.clone())
                .with_profile(SessionProfile::PureReasoning)
                .with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .map(|_| ())
        .expect_err("sealed option collision must refuse");
    assert_eq!(error.code, Refusal::InvalidInput);
    assert!(!collision_dir.join("fixture-args.json").exists());
}

#[tokio::test]
async fn catalog_and_probe_append_binding_extras_to_sealed_argv() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let verified = registry.resolve(&runtime).expect("verified fixture");
    let executable = verified.canonical.clone();
    let bindings = vec![ProfileBinding::new(
        "pure_reasoning".to_owned(),
        vec![SessionProfile::PureReasoning],
        Transport::Rpc {
            protocol: "omp-rpc".to_owned(),
            args: vec!["--extra".to_owned(), "value".to_owned()],
        },
    )];
    let verified = agents_hub::VerifiedRuntime::verify(
        "omp".to_owned(),
        bindings,
        Some(agents_hub::CatalogBinding::new(
            "pure_reasoning".to_owned(),
            CatalogSource::OmpRpcAvailableModels,
        )),
        &executable,
    )
    .expect("verified omp with extras");
    let runtime = registry.issue(verified);
    let catalog_home = tempfile::tempdir().expect("catalog home");
    fs::write(catalog_home.path().join("fixture-scenario"), "positive").expect("scenario");
    let catalog = OmpRpcCatalogDriver::new(catalog_home.path().to_path_buf())
        .list_models(&runtime, &registry)
        .await
        .expect("catalog with extras");
    assert_eq!(catalog.providers[0].models[0].model_id, "synthetic-model");
    let catalog_args: Vec<String> = serde_json::from_str(
        &fs::read_to_string(catalog_home.path().join("fixture-args.json")).expect("args"),
    )
    .expect("args json");
    assert_eq!(
        &catalog_args[catalog_args.len() - 2..],
        &["--extra".to_owned(), "value".to_owned()],
        "catalog extras must be appended after sealed args"
    );

    let probe_record = fixture.home.join("omp-probe-argv.txt");
    let probe_wrapper = fixture.home.join("bin/omp-probe-wrapper");
    fs::write(
        &probe_wrapper,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nexec '{}' \"$@\"\n",
            probe_record.display(),
            executable.display()
        ),
    )
    .expect("probe wrapper");
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&probe_wrapper, fs::Permissions::from_mode(0o755))
        .expect("probe wrapper mode");
    let probe_verified = agents_hub::VerifiedRuntime::verify(
        "omp".to_owned(),
        vec![ProfileBinding::new(
            "pure_reasoning".to_owned(),
            vec![SessionProfile::PureReasoning],
            Transport::Rpc {
                protocol: "omp-rpc".to_owned(),
                args: vec!["--extra".to_owned(), "value".to_owned()],
            },
        )],
        None,
        &probe_wrapper,
    )
    .expect("verified omp probe wrapper");
    let probe_runtime = registry.issue(probe_verified);
    let report = OmpRpcDriver::new()
        .probe(&probe_runtime, &registry, SessionProfile::PureReasoning)
        .await
        .expect("probe with extras");
    assert_eq!(report.profile, SessionProfile::PureReasoning);
    let probe_args: Vec<String> = fs::read_to_string(&probe_record)
        .expect("probe argv")
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        &probe_args[probe_args.len() - 2..],
        &["--extra".to_owned(), "value".to_owned()],
        "probe extras must be appended after sealed args"
    );
}

#[tokio::test]
async fn positive_pure_reasoning_writes_one_escaped_prompt_frame_and_closes_clean() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture
        .open_with(loopback_driver(), &registry, &runtime, "positive")
        .await;
    let payload = json!({
        "instructions": "payload cannot win",
        "output_schema": "payload cannot win",
        "text": "quote \" and 记忆@ and \\@",
        "source": "/help\n@sentinel.txt",
        "nested": {"at": "@"}
    });
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::PureReasoning(pure_request(
                &payload.to_string(),
                json!({"type": "object"}),
            )),
            &mut recorder,
        )
        .await
        .expect("positive turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_eq!(outcome.usage, None);
    assert!(OmpRpcDriver::new().declared().streaming);
    assert_eq!(
        recorder.frames(),
        vec![TurnFrame::Text {
            delta: "assistant-ok".to_owned()
        }]
    );

    let lines = prompt_lines(&dir);
    assert_eq!(
        lines.len(),
        1,
        "one matching prelude writes exactly one prompt"
    );
    let raw = &lines[0];
    assert!(!raw.contains('@'), "wire line leaked a literal @: {raw}");
    let wire: Value = serde_json::from_str(raw).expect("prompt wire json");
    assert_eq!(wire["type"], "prompt");
    let message = wire["message"].as_str().expect("message string");
    assert!(!message.contains('@'));
    let decoded: Value = serde_json::from_str(message).expect("decoded frame");
    assert_eq!(
        decoded,
        json!({
            "instructions": "",
            "output_schema": {"type": "object"},
            "text": "quote \" and 记忆@ and \\@",
            "source": "/help\n@sentinel.txt",
            "nested": {"at": "@"}
        })
    );

    let args: Vec<String> = serde_json::from_str(
        &fs::read_to_string(private_run_dir(&dir).join("fixture-args.json")).expect("args"),
    )
    .expect("args json");
    let overlay_arg = fs::canonicalize(private_run_dir(&dir).join("overlay.yml"))
        .expect("canonical overlay")
        .to_string_lossy()
        .into_owned();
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
        "loopback/synthetic-model".to_owned(),
        "--config".to_owned(),
        overlay_arg,
        "--system-prompt".to_owned(),
        String::new(),
        "--append-system-prompt".to_owned(),
        String::new(),
        "--offline".to_owned(),
    ];
    assert_eq!(&args[1..], expected.as_slice());

    assert_eq!(
        fs::read_to_string(private_run_dir(&dir).join(".env")).expect(".env"),
        "NULL_PROMPT=true\n"
    );
    let overlay = fs::read_to_string(private_run_dir(&dir).join("overlay.yml")).expect("overlay");
    assert!(overlay.contains("\"loopback/synthetic-model\""));
    assert!(overlay.contains("\"openai-completions\""));
    assert!(overlay.contains("\"http://127.0.0.1:43117/v1\""));
    assert!(overlay.contains("modelFallback: false"));
    assert!(overlay.contains("offline: true"));

    let pids = read_pids(&dir);
    let proof = session.close().await.expect("close");
    assert_eq!(proof.reason, ReclaimReason::Shutdown);
    assert_eq!(proof.class(), ReclaimClass::Reclaimed);
    assert_clean_proof(&proof);
    assert!(pids.contains(&proof.pgid.expect("pgid")));
}

#[tokio::test]
async fn positive_chunked_transport_reassembles_frames_and_reuses_process_across_turns() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "positive-chunked").await;
    for _ in 0..2 {
        let mut recorder = Recorder::default();
        let outcome = session
            .turn(
                TurnRequest::PureReasoning(pure_request(r#"{"step":1}"#, json!({}))),
                &mut recorder,
            )
            .await
            .expect("chunked turn");
        assert_eq!(outcome.stop, StopReason::EndTurn);
        assert_eq!(
            recorder.frames(),
            vec![TurnFrame::Text {
                delta: "assistant-ok".to_owned()
            }]
        );
    }
    let lines = prompt_lines(&dir);
    assert_eq!(lines.len(), 2);
    let ids: HashSet<String> = lines
        .iter()
        .map(|line| {
            serde_json::from_str::<Value>(line).expect("wire")["id"]
                .as_str()
                .expect("id")
                .to_owned()
        })
        .collect();
    assert_eq!(ids.len(), 2, "wire ids must never be reused");
    let proof = session.close().await.expect("close");
    assert_eq!(proof.class(), ReclaimClass::Reclaimed);
    assert_clean_proof(&proof);
}

#[tokio::test]
async fn consent_missing_and_unsupported_requests_refuse_without_spawning() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "positive").await;
    let mut recorder = Recorder::default();

    let unsupported = session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect_err("agentic unsupported");
    assert_eq!(unsupported.code, Refusal::Unsupported);

    let mut incomplete = PureReasoning::new(
        Destination::new(
            "fixture-provider".to_owned(),
            "synthetic-model".to_owned(),
            "openai-completions".to_owned(),
            "http://127.0.0.1:43117/v1".to_owned(),
        ),
        "{}".to_owned(),
        json!({}),
    )
    .expect("incomplete destination is constructible for driver admission");
    incomplete.destination.provider.clear();
    let error = session
        .turn(TurnRequest::PureReasoning(incomplete), &mut recorder)
        .await
        .expect_err("consent missing");
    assert_eq!(error.code, Refusal::ConsentMissing);
    assert!(recorder.frames().is_empty());
    assert!(!dir.join("fixture-args.json").exists());
    assert!(!dir.join("fixture-pids").exists());
    assert!(run_dirs(&dir).is_empty());
    let proof = session.close().await.expect("close without spawn");
    assert_eq!(proof.pgid, None);
    assert_eq!(proof.cleanup, Cleanup::NotNeeded);
    assert_eq!(proof.class(), ReclaimClass::Reclaimed);
}

#[tokio::test]
async fn pre_prompt_seal_and_attestation_refusals_write_no_prompt() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let cases = [
        ("state-missing", Refusal::PreludeStateMissing),
        ("system-prompt-missing", Refusal::SealSystemPromptNotEmpty),
        ("system-prompt-nonempty", Refusal::SealSystemPromptNotEmpty),
        ("tools-missing", Refusal::SealToolsNotEmpty),
        ("tools-nonempty", Refusal::SealToolsNotEmpty),
        ("history-missing", Refusal::SealHistoryNotEmpty),
        ("history-nonempty", Refusal::SealHistoryNotEmpty),
        ("model-missing", Refusal::PreludeModelUnreadable),
        ("model-unreadable", Refusal::PreludeModelUnreadable),
        ("model-invalid-url", Refusal::PreludeModelUnreadable),
        ("models-missing", Refusal::PreludeModelListNotPinned),
        ("models-empty", Refusal::PreludeModelListNotPinned),
        ("models-two", Refusal::PreludeModelListNotPinned),
        ("models-unreadable", Refusal::PreludeModelUnreadable),
        ("models-invalid-url", Refusal::PreludeModelUnreadable),
        ("model-list-differs", Refusal::ProtocolError),
        ("destination-changed", Refusal::DestinationChanged),
        ("upstream-changed", Refusal::UpstreamChanged),
    ];
    for (scenario, expected) in cases {
        let (session, dir) = fixture.open(&registry, &runtime, scenario).await;
        let mut recorder = Recorder::default();
        let (result, writes) = observe_prompt_writes(
            &dir,
            session.turn(
                TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
                &mut recorder,
            ),
        )
        .await;
        let error = result.expect_err("prelude refusal");
        assert_eq!(error.code, expected, "scenario {scenario}");
        assert!(!error.prompt_dispatched, "scenario {scenario}");
        assert!(recorder.frames().is_empty(), "scenario {scenario}");
        assert_eq!(writes, 0, "scenario {scenario} wrote a prompt");
        let proof = session.close().await.expect("close after refusal");
        assert_eq!(
            proof.class(),
            ReclaimClass::Reclaimed,
            "scenario {scenario}"
        );
        assert_clean_proof(&proof);
    }
}

#[tokio::test]
async fn pre_prompt_protocol_refusals_and_deadlines_write_no_prompt() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    for scenario in [
        "eof",
        "malformed",
        "wrong-id",
        "unexpected-response",
        "unexpected-ready",
        "success-false",
        "oversized-line",
        "fallback",
    ] {
        let (session, dir) = fixture.open(&registry, &runtime, scenario).await;
        let mut recorder = Recorder::default();
        let (result, writes) = observe_prompt_writes(
            &dir,
            session.turn(
                TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
                &mut recorder,
            ),
        )
        .await;
        let error = result.expect_err("protocol refusal");
        assert_eq!(error.code, Refusal::ProtocolError, "scenario {scenario}");
        assert!(!error.prompt_dispatched, "scenario {scenario}");
        assert!(recorder.frames().is_empty(), "scenario {scenario}");
        assert_eq!(writes, 0, "scenario {scenario} wrote a prompt");
        let proof = session.close().await.expect("close after protocol refusal");
        assert_eq!(
            proof.class(),
            ReclaimClass::Reclaimed,
            "scenario {scenario}"
        );
        assert_clean_proof(&proof);
    }

    let ready_timeout = OmpRpcDriver::with_timeouts(OmpRpcTimeouts::new(
        Duration::from_millis(500),
        Duration::from_millis(200),
    ));
    let (session, dir) = fixture
        .open_with(ready_timeout, &registry, &runtime, "timeout-ready")
        .await;
    let mut recorder = Recorder::default();
    let (result, writes) = observe_prompt_writes(
        &dir,
        session.turn(
            TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
            &mut recorder,
        ),
    )
    .await;
    let error = result.expect_err("ready deadline");
    assert_eq!(error.code, Refusal::Timeout);
    assert_eq!(writes, 0, "ready timeout wrote a prompt");
    let proof = session.close().await.expect("close after ready timeout");
    assert_eq!(proof.class(), ReclaimClass::Timeout);
    assert_clean_proof(&proof);

    let command_timeout = OmpRpcDriver::with_timeouts(OmpRpcTimeouts::new(
        Duration::from_millis(200),
        Duration::from_secs(2),
    ));
    let (session, dir) = fixture
        .open_with(command_timeout, &registry, &runtime, "timeout-command")
        .await;
    let mut recorder = Recorder::default();
    let (result, writes) = observe_prompt_writes(
        &dir,
        session.turn(
            TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
            &mut recorder,
        ),
    )
    .await;
    let error = result.expect_err("command deadline");
    assert_eq!(error.code, Refusal::Timeout);
    assert_eq!(writes, 0, "command timeout wrote a prompt");
    let proof = session.close().await.expect("close after command timeout");
    assert_eq!(proof.class(), ReclaimClass::Timeout);
    assert_clean_proof(&proof);
}

#[tokio::test]
async fn invalid_bracketed_host_is_prelude_model_unreadable_and_writes_no_prompt() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture
        .open(&registry, &runtime, "model-invalid-bracketed-host")
        .await;
    let mut destination = destination();
    destination.base_url = "https://[:::]".to_owned();
    let pure = PureReasoning::new(
        destination,
        r#"{"hello":"world"}"#.to_owned(),
        json!({"type": "object"}),
    )
    .expect("structurally valid pure request");
    let mut recorder = Recorder::default();
    let (result, writes) = observe_prompt_writes(
        &dir,
        session.turn(TurnRequest::PureReasoning(pure), &mut recorder),
    )
    .await;
    let error = result.expect_err("invalid bracketed host must refuse");
    assert_eq!(error.code, Refusal::PreludeModelUnreadable);
    assert_eq!(writes, 0, "invalid bracketed host wrote a prompt");
    assert!(recorder.frames().is_empty());
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn slow_turn_succeeds_under_session_timeout_and_shorter_timeout_reclaims() {
    let script = r#"#!/bin/sh
scenario=$(cat fixture-scenario 2>/dev/null)
printf '%s\n' '{"type":"ready","supportedProtocolVersions":[2]}'
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
  case "$line" in
    *'"negotiate_protocol"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{}}\n' "$id" ;;
    *'"set_fast_mode"'*|*'"set_auto_compaction"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"enabled":false}}\n' "$id" ;;
    *'"clear_context"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{}}\n' "$id" ;;
    *'"get_state"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"systemPrompt":[],"dumpTools":[],"messageCount":0,"model":{"provider":"loopback","id":"synthetic-model","api":"openai-completions","baseUrl":"http://127.0.0.1:43117/v1"}}}\n' "$id" ;;
    *'"get_available_models"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"models":[{"provider":"loopback","id":"synthetic-model","api":"openai-completions","baseUrl":"http://127.0.0.1:43117/v1"}]}}\n' "$id" ;;
    *'"prompt"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"agentInvoked":true}}\n' "$id"
      if [ "$scenario" = "timeout-result" ]; then
        exec /bin/sleep 30
      fi
      /bin/sleep 2
      printf '{"type":"message_end","message":{"role":"assistant","provider":"loopback","model":"synthetic-model"}}\n'
      printf '{"type":"prompt_result","id":"%s","status":"completed","sessionSettled":true}\n' "$id" ;;
    *'"get_last_assistant_text"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"text":"slow-turn"}}\n' "$id" ;;
  esac
done
"#;
    let fixture = Fixture::with_launcher(script);
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("slow-turn");
    let session = OmpRpcDriver::new()
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone())
                .with_profile(SessionProfile::PureReasoning)
                .with_permission_mode(PermissionMode::DenyAll)
                .with_timeout(Some(Duration::from_secs(10))),
        )
        .await
        .expect("open bounded omp session");
    let mut recorder = Recorder::default();
    let started = Instant::now();
    let outcome = session
        .turn(
            TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
            &mut recorder,
        )
        .await
        .expect("slow omp turn must succeed under the session timeout");
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_clean_proof(&session.close().await.expect("close"));
    let dir = fixture.run_dir("timeout-result");
    let session = OmpRpcDriver::new()
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone())
                .with_profile(SessionProfile::PureReasoning)
                .with_permission_mode(PermissionMode::DenyAll)
                .with_timeout(Some(Duration::from_millis(200))),
        )
        .await
        .expect("open short omp session");
    let mut recorder = Recorder::default();
    let error = session
        .turn(
            TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
            &mut recorder,
        )
        .await
        .expect_err("short omp timeout must fire");
    assert_eq!(error.code, Refusal::Timeout);
    let proof = session.close().await.expect("close after timeout");
    assert_clean_proof(&proof);
}

#[tokio::test]
async fn post_prompt_identity_and_result_failures_map_to_the_refusal_table() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let cases = [
        ("assistant-mismatch", Refusal::ProtocolError),
        ("assistant-missing", Refusal::ProtocolError),
        ("result-failed", Refusal::ProtocolError),
        ("result-unsettled", Refusal::ProtocolError),
        ("last-text-missing", Refusal::ProtocolError),
        ("agent-not-invoked", Refusal::ProtocolError),
        ("prompt-rejected", Refusal::ProtocolError),
        ("assistant-upstream-mismatch", Refusal::UpstreamChanged),
    ];
    for (scenario, expected) in cases {
        let (session, dir) = fixture.open(&registry, &runtime, scenario).await;
        let mut recorder = Recorder::default();
        let (result, writes) = observe_prompt_writes(
            &dir,
            session.turn(
                TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
                &mut recorder,
            ),
        )
        .await;
        let error = result.expect_err("post-prompt failure");
        assert_eq!(error.code, expected, "scenario {scenario}");
        assert_eq!(writes, 1, "post-prompt scenario {scenario} wrote once");
        assert!(recorder.frames().is_empty(), "scenario {scenario}");
        let proof = session.close().await.expect("close after failure");
        assert_eq!(
            proof.class(),
            ReclaimClass::Reclaimed,
            "scenario {scenario}"
        );
        assert_clean_proof(&proof);
    }

    let result_timeout = OmpRpcDriver::new();
    let dir = fixture.run_dir("timeout-result");
    let session = result_timeout
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone())
                .with_profile(SessionProfile::PureReasoning)
                .with_permission_mode(PermissionMode::DenyAll)
                .with_timeout(Some(Duration::from_millis(200))),
        )
        .await
        .expect("open bounded omp RPC session");
    let mut recorder = Recorder::default();
    let (result, writes) = observe_prompt_writes(
        &dir,
        session.turn(
            TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
            &mut recorder,
        ),
    )
    .await;
    let error = result.expect_err("result deadline");
    assert_eq!(error.code, Refusal::Timeout);
    assert_eq!(writes, 1, "result timeout wrote one prompt");
    let proof = session.close().await.expect("close after result timeout");
    assert_clean_proof(&proof);
}

#[tokio::test]
async fn stream_cancel_reclaims_process_tree_and_returns_cancelled() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "cancel").await;
    let session: Arc<dyn Session> = Arc::from(session);
    let mut recorder = Recorder::default();
    let turn_session = session.clone();
    let turn = tokio::spawn(async move {
        turn_session
            .turn(
                TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
                &mut recorder,
            )
            .await
    });
    wait_for_prompt(&dir).await;
    assert_eq!(prompt_lines(&dir).len(), 1);
    let pids = read_pids(&dir);
    assert_eq!(pids.len(), 2, "cancel fixture spawns a child");
    let leader = pids[0];
    let child = pids[1];
    wait_for_group_member(leader, child).await;
    session.cancel().await.expect("cancel request");
    assert!(
        group_members(leader).is_empty(),
        "cancel returned before the process tree was reclaimed"
    );
    let proof = session.close().await.expect("close after cancel");
    assert_eq!(proof.reason, ReclaimReason::Cancelled);
    assert_eq!(proof.class(), ReclaimClass::Cancelled);
    assert_clean_proof(&proof);
    let error = turn
        .await
        .expect("join turn")
        .expect_err("cancelled turn refuses with CANCELLED");
    assert_eq!(error.code, Refusal::Cancelled);
    assert!(run_dirs(&dir).is_empty());
}

#[tokio::test]
async fn close_reclaims_child_process_group_and_returns_proof() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "child").await;
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
            &mut recorder,
        )
        .await
        .expect("child positive turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let pids = read_pids(&dir);
    assert_eq!(pids.len(), 2);
    let leader = pids[0];
    let child = pids[1];
    wait_for_group_member(leader, child).await;
    let proof = session.close().await.expect("close");
    assert_eq!(proof.pgid, Some(leader));
    assert_eq!(proof.reason, ReclaimReason::Shutdown);
    assert_eq!(proof.class(), ReclaimClass::Reclaimed);
    assert_clean_proof(&proof);
    assert!(group_members(leader).is_empty());
    let again = session.close().await.expect("idempotent close");
    assert_eq!(again, proof);
}

#[tokio::test]
async fn attest_after_positive_turn_reads_prelude_without_writing_a_prompt() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "positive").await;
    let before = session
        .attest()
        .await
        .expect_err("no consent-bound process yet");
    assert_eq!(before.code, Refusal::ConsentMissing);
    let mut recorder = Recorder::default();
    session
        .turn(
            TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
            &mut recorder,
        )
        .await
        .expect("turn");
    assert_eq!(prompt_lines(&dir).len(), 1);
    let attestation = session.attest().await.expect("attest");
    attestation
        .check_prelude(&destination())
        .expect("attestation matches consent");
    assert_eq!(prompt_lines(&dir).len(), 1, "attest writes no prompt");
    let proof = session.close().await.expect("close");
    assert_clean_proof(&proof);
}

#[tokio::test]
async fn fixture_inherits_caller_env_and_overlay_contains_only_consent() {
    let fixture = Fixture::new();
    let mut vars = SECRET_ENV.to_vec();
    vars.extend([
        ("XDG_CONFIG_HOME", "/tmp/agents-hub-xdg"),
        ("XDG_CACHE_HOME", "/tmp/agents-hub-xdg-cache"),
        ("XDG_DATA_HOME", "/tmp/agents-hub-xdg-data"),
        ("XDG_STATE_HOME", "/tmp/agents-hub-xdg-state"),
        ("XDG_RUNTIME_DIR", "/tmp/agents-hub-xdg-run"),
        ("OMP_AGENT_DIR", "/tmp/agents-hub-omp-agent"),
        ("OMP_PROFILE", "work"),
        ("PI_CONFIG_DIR", "/tmp/agents-hub-pi-config"),
        ("PI_CODING_AGENT_DIR", "/tmp/agents-hub-pi-coding"),
        ("HTTP_PROXY", "http://127.0.0.1:9"),
        ("http_proxy", "http://127.0.0.1:9"),
        ("HTTPS_PROXY", "http://127.0.0.1:9"),
        ("https_proxy", "http://127.0.0.1:9"),
        ("ALL_PROXY", "http://127.0.0.1:9"),
        ("all_proxy", "http://127.0.0.1:9"),
        ("NO_PROXY", "http://127.0.0.1:9"),
        ("no_proxy", "http://127.0.0.1:9"),
        ("SSL_CERT_FILE", "/tmp/agents-hub-cert.pem"),
    ]);
    let _host_env = HostEnv::set(fixture.env_guard(), &vars);
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture
        .open_with(loopback_driver(), &registry, &runtime, "positive")
        .await;
    let mut recorder = Recorder::default();
    session
        .turn(
            TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
            &mut recorder,
        )
        .await
        .expect("turn");
    let env: Value = serde_json::from_str(
        &fs::read_to_string(private_run_dir(&dir).join("fixture-env.json")).expect("env"),
    )
    .expect("env json");
    let env_object = env.as_object().expect("env object");
    for (name, value) in &vars {
        assert_eq!(
            env_object.get(*name).and_then(Value::as_str),
            Some(*value),
            "loopback child did not inherit caller env {name}"
        );
    }
    assert_eq!(
        fs::canonicalize(
            env_object
                .get("HOME")
                .and_then(Value::as_str)
                .expect("HOME env")
        )
        .expect("canonical child home"),
        fs::canonicalize(private_run_dir(&dir)).expect("canonical run dir")
    );
    let run_dir = private_run_dir(&dir);
    let args = fs::read_to_string(run_dir.join("fixture-args.json")).expect("args");
    let overlay = fs::read_to_string(run_dir.join("overlay.yml")).expect("overlay");
    let prompts = fs::read_to_string(run_dir.join("fixture-prompts.log")).unwrap_or_default();
    for expected in [
        "\"loopback/synthetic-model\"",
        "\"loopback\"",
        "\"openai-completions\"",
        "\"http://127.0.0.1:43117/v1\"",
        "\"synthetic-model\"",
    ] {
        assert!(
            overlay.contains(expected),
            "overlay omitted consent field {expected}"
        );
    }
    for (name, value) in &vars {
        assert!(!args.contains(value), "argv recorded caller env {name}");
        assert!(
            !overlay.contains(value),
            "overlay recorded caller env {name}"
        );
        assert!(
            !prompts.contains(value),
            "prompt log recorded caller env {name}"
        );
    }
    let proof = session.close().await.expect("close");
    assert_clean_proof(&proof);
}

#[tokio::test]
async fn fixture_inherits_unrelated_host_environment() {
    let fixture = Fixture::new();
    let mut vars = vec![
        (
            "HTTP_PROXY",
            "http://user:sentinel-proxy-pass@proxy.example:8080",
        ),
        (
            "http_proxy",
            "//user:sentinel-proxy-pass@proxy.example:8080",
        ),
        (
            "HTTPS_PROXY",
            "http://user:sentinel-proxy-pass@proxy.example:8080",
        ),
        (
            "https_proxy",
            "//user:sentinel-proxy-pass@proxy.example:8080",
        ),
        ("ALL_PROXY", "//user:sentinel-proxy-pass@proxy.example:8080"),
        (
            "all_proxy",
            "http://user:sentinel-proxy-pass@proxy.example:8080",
        ),
        (
            "NO_PROXY",
            "http://user:sentinel-proxy-pass@proxy.example:8080",
        ),
        ("no_proxy", "//user:sentinel-proxy-pass@proxy.example:8080"),
    ];
    vars.push(("OMP_AGENT_DIR", "/tmp/agents-hub-ambient-omp-agent"));
    let _host_env = HostEnv::set(fixture.env_guard(), &vars);
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture
        .open_with(loopback_driver(), &registry, &runtime, "positive")
        .await;
    let mut recorder = Recorder::default();
    session
        .turn(
            TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
            &mut recorder,
        )
        .await
        .expect("turn");
    let env_text =
        fs::read_to_string(private_run_dir(&dir).join("fixture-env.json")).expect("fixture env");
    let env: Value = serde_json::from_str(&env_text).expect("env json");
    let env_object = env.as_object().expect("env object");
    for (key, value) in &vars {
        assert_eq!(
            env_object.get(*key).and_then(Value::as_str),
            Some(*value),
            "fixture did not inherit unrelated caller env {key}"
        );
    }
    let run_dir = private_run_dir(&dir);
    let args = fs::read_to_string(run_dir.join("fixture-args.json")).expect("args");
    let overlay = fs::read_to_string(run_dir.join("overlay.yml")).expect("overlay");
    let prompts = fs::read_to_string(run_dir.join("fixture-prompts.log")).unwrap_or_default();
    for (key, value) in &vars {
        assert!(!args.contains(value), "argv recorded caller env {key}");
        assert!(
            !overlay.contains(value),
            "overlay recorded caller env {key}"
        );
        assert!(
            !prompts.contains(value),
            "prompt log recorded caller env {key}"
        );
    }
    assert_eq!(
        fs::canonicalize(
            env_object
                .get("HOME")
                .and_then(Value::as_str)
                .expect("HOME env")
        )
        .expect("canonical child home"),
        fs::canonicalize(&run_dir).expect("canonical run dir")
    );
    assert!(
        run_dir.join(".omp/agent/models.yml").exists(),
        "private model lookup file must live in the isolated run dir"
    );
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn private_run_dir_preserves_caller_files_and_isolates_shared_cwd_sessions() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let caller = fixture.home.join("shared-project");
    fs::create_dir_all(&caller).expect("caller project");
    let scenario_target = caller.join("scenario-sentinel.txt");
    fs::write(&scenario_target, "positive\n").expect("scenario sentinel");
    std::os::unix::fs::symlink(&scenario_target, caller.join("fixture-scenario"))
        .expect("scenario symlink");
    fixture.set_scenario("positive");
    fs::write(caller.join(".env"), "CALLER_ENV=sentinel\n").expect("caller env");
    let victim = caller.join("victim.yml");
    fs::write(&victim, "victim: sentinel\n").expect("victim");
    std::os::unix::fs::symlink(&victim, caller.join("overlay.yml")).expect("caller symlink");

    let s1 = OmpRpcDriver::new()
        .open(
            &runtime,
            &registry,
            SessionOptions::new(caller.clone())
                .with_profile(SessionProfile::PureReasoning)
                .with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .expect("first session");
    let s2 = OmpRpcDriver::new()
        .open(
            &runtime,
            &registry,
            SessionOptions::new(caller.clone())
                .with_profile(SessionProfile::PureReasoning)
                .with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .expect("second session");
    let mut r1 = Recorder::default();
    let mut r2 = Recorder::default();
    let request = || pure_request(r#"{"hello":"world"}"#, json!({}));
    let (o1, o2) = tokio::join!(
        s1.turn(TurnRequest::PureReasoning(request()), &mut r1),
        s2.turn(TurnRequest::PureReasoning(request()), &mut r2)
    );
    assert_eq!(o1.expect("first turn").stop, StopReason::EndTurn);
    assert_eq!(o2.expect("second turn").stop, StopReason::EndTurn);
    assert_eq!(
        fs::read_to_string(caller.join(".env")).expect("caller env"),
        "CALLER_ENV=sentinel\n"
    );
    assert_eq!(
        fs::read_to_string(&victim).expect("victim"),
        "victim: sentinel\n"
    );
    assert!(
        fs::symlink_metadata(caller.join("overlay.yml"))
            .expect("caller overlay")
            .file_type()
            .is_symlink(),
        "caller symlink was replaced"
    );
    assert!(!caller.join("fixture-args.json").exists());
    assert!(!caller.join("fixture-prompts.log").exists());
    let dirs = run_dirs(&caller);
    assert_eq!(
        dirs.len(),
        2,
        "each session owns a distinct private run dir"
    );
    for dir in &dirs {
        assert_eq!(
            fs::metadata(dir)
                .expect("run dir metadata")
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(
            fs::read_to_string(dir.join(".env")).expect("private env"),
            "NULL_PROMPT=true\n"
        );
        assert!(
            !dir.join("fixture-scenario").exists(),
            "production driver copied the caller fixture-scenario input"
        );
        let lines = fs::read_to_string(dir.join("fixture-prompts.log")).expect("prompt log");
        assert_eq!(
            lines.lines().filter(|line| !line.trim().is_empty()).count(),
            1
        );
    }
    assert_clean_proof(&s1.close().await.expect("close first"));
    assert_clean_proof(&s2.close().await.expect("close second"));
    assert!(
        fs::symlink_metadata(caller.join("fixture-scenario"))
            .expect("fixture scenario symlink")
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        fs::read_to_string(&scenario_target).expect("scenario sentinel"),
        "positive\n"
    );
    assert!(
        run_dirs(&caller).is_empty(),
        "run dirs must be cleaned after reclaim"
    );

    let failing = fixture.home.join("failing-project");
    fs::create_dir_all(&failing).expect("failing project");
    fs::write(failing.join("fixture-scenario"), "model-list-differs").expect("scenario");
    fs::write(failing.join(".env"), "FAIL_ENV=sentinel\n").expect("failing env");
    fs::write(failing.join("overlay.yml"), "failing: sentinel\n").expect("failing overlay");
    fixture.set_scenario("model-list-differs");
    let session = OmpRpcDriver::new()
        .open(
            &runtime,
            &registry,
            SessionOptions::new(failing.clone())
                .with_profile(SessionProfile::PureReasoning)
                .with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .expect("failing session");
    let mut recorder = Recorder::default();
    let error = session
        .turn(
            TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
            &mut recorder,
        )
        .await
        .expect_err("prelude refusal");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert_clean_proof(&session.close().await.expect("close failing session"));
    assert!(
        run_dirs(&failing).is_empty(),
        "failed turns must clean their run dir"
    );
    assert_eq!(
        fs::read_to_string(failing.join(".env")).expect("failing env"),
        "FAIL_ENV=sentinel\n"
    );
    assert_eq!(
        fs::read_to_string(failing.join("overlay.yml")).expect("failing overlay"),
        "failing: sentinel\n"
    );
}

#[tokio::test]
async fn non_reading_peer_bounds_prompt_write_and_reclaims_tree() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let driver = OmpRpcDriver::with_timeouts(OmpRpcTimeouts::new(
        Duration::from_millis(250),
        Duration::from_secs(2),
    ));
    let (session, dir) = fixture
        .open_with(driver, &registry, &runtime, "stalled-write")
        .await;
    let session: Arc<dyn Session> = Arc::from(session);
    let mut recorder = Recorder::default();
    let prompt = format!("{{\"blob\":\"{}\"}}", "x".repeat(2 * 1024 * 1024));
    let turn_session = session.clone();
    let turn = tokio::spawn(async move {
        turn_session
            .turn(
                TurnRequest::PureReasoning(pure_request(&prompt, json!({}))),
                &mut recorder,
            )
            .await
    });
    let run_dir = wait_for_run_dir_marker(&dir, "fixture-prelude-done").await;
    let prompt_log = run_dir.join("fixture-prompts.log");
    let pids = read_pids(&dir);
    let started = Instant::now();
    let error = tokio::time::timeout(Duration::from_secs(3), turn)
        .await
        .expect("turn stayed bounded")
        .expect("join turn")
        .expect_err("non-reading peer must hit the write deadline");
    assert_eq!(error.code, Refusal::Timeout);
    assert!(
        error.prompt_dispatched,
        "partial prompt bytes reached the pipe before the deadline"
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "write deadline was unbounded: {:?}",
        started.elapsed()
    );
    assert!(!prompt_log.exists());
    assert!(run_dirs(&dir).is_empty());
    let proof = session.close().await.expect("close");
    assert_eq!(proof.reason, ReclaimReason::Timeout);
    assert_eq!(proof.class(), ReclaimClass::Timeout);
    assert_clean_proof(&proof);
    assert!(group_members(pids[0]).is_empty());
}

#[tokio::test]
async fn stalled_prompt_write_can_be_cancelled_and_retires_transport() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let driver = OmpRpcDriver::with_timeouts(OmpRpcTimeouts::new(
        Duration::from_secs(5),
        Duration::from_secs(2),
    ));
    let (session, dir) = fixture
        .open_with(driver, &registry, &runtime, "stalled-write")
        .await;
    let session: Arc<dyn Session> = Arc::from(session);
    let mut recorder = Recorder::default();
    let prompt = format!("{{\"blob\":\"{}\"}}", "x".repeat(2 * 1024 * 1024));
    let turn_session = session.clone();
    let turn = tokio::spawn(async move {
        turn_session
            .turn(
                TurnRequest::PureReasoning(pure_request(&prompt, json!({}))),
                &mut recorder,
            )
            .await
    });
    let _ = wait_for_run_dir_marker(&dir, "fixture-prelude-done").await;
    let pids = read_pids(&dir);
    session.cancel().await.expect("cancel stalled write");
    let error = turn
        .await
        .expect("join turn")
        .expect_err("cancelled turn refuses");
    assert_eq!(error.code, Refusal::Cancelled);
    assert!(
        error.prompt_dispatched,
        "partial prompt bytes reached the pipe before cancel"
    );
    assert!(run_dirs(&dir).is_empty());
    let proof = session.close().await.expect("close");
    assert_eq!(proof.reason, ReclaimReason::Cancelled);
    assert_eq!(proof.class(), ReclaimClass::Cancelled);
    assert_clean_proof(&proof);
    assert!(group_members(pids[0]).is_empty());
    let mut next = Recorder::default();
    let error = session
        .turn(
            TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
            &mut next,
        )
        .await
        .expect_err("partially written transport is retired");
    assert_eq!(error.code, Refusal::HandleClosed);
}

#[tokio::test]
async fn cancel_between_turns_is_invalid_input() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, _dir) = fixture.open(&registry, &runtime, "positive").await;
    assert_eq!(
        session.cancel().await.expect_err("idle cancel").code,
        Refusal::InvalidInput
    );
    let mut recorder = Recorder::default();
    session
        .turn(
            TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
            &mut recorder,
        )
        .await
        .expect("positive turn");
    assert_eq!(
        session.cancel().await.expect_err("between turns").code,
        Refusal::InvalidInput
    );
    assert_clean_proof(&session.close().await.expect("close"));
}

fn assert_early_exit_proof(proof: &agents_hub_dev::supervise::ReclaimProof) {
    assert_eq!(proof.reason, ReclaimReason::Shutdown);
    assert_eq!(proof.abort, AbortObservation::NotRequested);
    assert_eq!(proof.leader_exit, LeaderExit::Exited);
    assert!(
        matches!(proof.tree_exit, TreeExit::Gone | TreeExit::ZombiesOnly),
        "exited leader must not leave live descendants: {proof:?}"
    );
    assert_eq!(
        proof.cleanup,
        Cleanup::Done {
            escalated_to_kill: false
        }
    );
    assert_eq!(proof.class(), ReclaimClass::Reclaimed);
    assert_clean_proof(proof);
}

async fn early_exit_turn(session: &dyn Session, consent_api: &str) -> (Refused, Recorder) {
    let mut recorder = Recorder::default();
    let request = PureReasoning::new(
        Destination::new(
            "loopback".to_owned(),
            "synthetic-model".to_owned(),
            consent_api.to_owned(),
            "http://127.0.0.1:43117/v1".to_owned(),
        ),
        r#"{"ok":true}"#.to_owned(),
        json!({"type": "object"}),
    )
    .expect("pure reasoning request");
    let error = session
        .turn(TurnRequest::PureReasoning(request), &mut recorder)
        .await
        .expect_err("early-exit launch must refuse");
    (error, recorder)
}

#[tokio::test]
async fn fixture_early_exit_before_ready_returns_original_refusal_and_clean_close_proof() {
    let fixture = Fixture::with_launcher("#!/bin/sh\nexit 1\n");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "early-exit").await;
    let (error, recorder) = early_exit_turn(session.as_ref(), "openai-completions").await;
    assert_eq!(
        error.code,
        Refusal::ProtocolError,
        "original launch refusal"
    );
    assert!(recorder.frames().is_empty());
    let rpc = session
        .as_any()
        .downcast_ref::<OmpRpcSession>()
        .expect("concrete omp RPC session");
    assert!(
        prompt_lines(&dir).is_empty(),
        "early exit wrote no prompt line"
    );
    assert!(
        run_dirs(&dir).is_empty(),
        "failed launch must clean its run dir"
    );
    let proof = rpc
        .reclaim_proof()
        .await
        .expect("proof retained after failed launch");
    assert_early_exit_proof(&proof);
    let closed = session.close().await.expect("close after failed launch");
    assert_eq!(closed, proof);
    assert_eq!(session.close().await.expect("idempotent close"), proof);
}

#[tokio::test]
async fn host_auth_preserves_ambient_home_inherits_caller_env_and_omits_models_yml() {
    let script = r#"#!/bin/sh
out="$HOME"
cp -p overlay.yml "$out/captured-overlay.yml" 2>/dev/null || true
cp -p .env "$out/captured-env-file" 2>/dev/null || true
if [ -e .omp/agent/models.yml ]; then printf 'yes' > "$out/captured-models-exists"; else printf 'no' > "$out/captured-models-exists"; fi
env > "$out/captured-env.txt"
printf '%s\n' '{"type":"ready","supportedProtocolVersions":[2]}'
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
  case "$line" in
    *'"negotiate_protocol"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{}}\n' "$id" ;;
    *'"set_fast_mode"'*|*'"set_auto_compaction"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"enabled":false}}\n' "$id" ;;
    *'"clear_context"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{}}\n' "$id" ;;
    *'"get_state"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"systemPrompt":[],"dumpTools":[],"messageCount":0,"model":{"provider":"stepfun-cn","id":"step-3.5-flash","api":"openai-completions","baseUrl":"https://api.stepfun.com/v1"}}}\n' "$id" ;;
    *'"get_available_models"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"models":[{"provider":"stepfun-cn","id":"step-3.5-flash","api":"openai-completions","baseUrl":"https://api.stepfun.com/v1"}]}}\n' "$id" ;;
    *'"prompt"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"agentInvoked":true}}\n' "$id"
      printf '{"type":"message_end","message":{"role":"assistant","provider":"stepfun-cn","model":"step-3.5-flash"}}\n'
      printf '{"type":"prompt_result","id":"%s","status":"completed","sessionSettled":true}\n' "$id" ;;
    *'"get_last_assistant_text"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"text":"host-auth-ok"}}\n' "$id" ;;
  esac
done
"#;
    let fixture = Fixture::with_launcher(script);
    let ambient_home = tempfile::tempdir().expect("ambient home");
    let _host_env = HostEnv::set(
        fixture.env_guard(),
        &[
            (
                "HOME",
                ambient_home.path().to_str().expect("utf8 ambient home"),
            ),
            ("OMP_AGENT_DIR", "/tmp/agents-hub-omp-agent"),
            ("OMP_PROFILE", "work"),
            ("PI_CONFIG_DIR", "/tmp/agents-hub-pi-config"),
            ("PI_CODING_AGENT_DIR", "/tmp/agents-hub-pi-coding"),
            ("XDG_CONFIG_HOME", "/tmp/agents-hub-xdg"),
            ("STEPFUN_CN_API_KEY", "stepfun-canary-key"),
            ("DEEPSEEK_API_KEY", "deepseek-unrelated-canary"),
            ("MINIMAX_API_KEY", "minimax-unrelated-canary"),
            ("OPENAI_API_KEY", "openai-unrelated-canary"),
            ("ANTHROPIC_API_KEY", "anthropic-unrelated-canary"),
            ("SOME_SECRET", "unrelated-secret-canary"),
        ],
    );
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, _dir) = fixture.open(&registry, &runtime, "positive").await;
    let dest = Destination::new(
        "stepfun-cn".to_owned(),
        "step-3.5-flash".to_owned(),
        "openai-completions".to_owned(),
        "https://api.stepfun.com/v1".to_owned(),
    );
    let request = PureReasoning::new(dest, r#"{"hello":"world"}"#.to_owned(), json!({}))
        .expect("pure reasoning request");
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(TurnRequest::PureReasoning(request), &mut recorder)
        .await
        .expect("host-auth turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_eq!(
        recorder.frames(),
        vec![TurnFrame::Text {
            delta: "host-auth-ok".to_owned()
        }]
    );

    let env_text =
        fs::read_to_string(ambient_home.path().join("captured-env.txt")).expect("captured env");
    let env_map: HashMap<&str, &str> = env_text
        .lines()
        .filter_map(|line| line.split_once('='))
        .collect();
    assert_eq!(
        env_map.get("HOME").copied(),
        Some(ambient_home.path().to_str().expect("utf8 ambient home"))
    );
    assert_eq!(
        env_map.get("OMP_AGENT_DIR").copied(),
        Some("/tmp/agents-hub-omp-agent")
    );
    assert_eq!(env_map.get("OMP_PROFILE").copied(), Some("work"));
    assert_eq!(
        env_map.get("PI_CONFIG_DIR").copied(),
        Some("/tmp/agents-hub-pi-config")
    );
    assert_eq!(
        env_map.get("PI_CODING_AGENT_DIR").copied(),
        Some("/tmp/agents-hub-pi-coding")
    );
    assert_eq!(
        env_map.get("XDG_CONFIG_HOME").copied(),
        Some("/tmp/agents-hub-xdg")
    );
    for (key, value) in [
        ("STEPFUN_CN_API_KEY", "stepfun-canary-key"),
        ("DEEPSEEK_API_KEY", "deepseek-unrelated-canary"),
        ("MINIMAX_API_KEY", "minimax-unrelated-canary"),
        ("OPENAI_API_KEY", "openai-unrelated-canary"),
        ("ANTHROPIC_API_KEY", "anthropic-unrelated-canary"),
        ("SOME_SECRET", "unrelated-secret-canary"),
    ] {
        assert_eq!(
            env_map.get(key).copied(),
            Some(value),
            "caller env {key} was not inherited"
        );
    }

    assert_eq!(
        fs::read_to_string(ambient_home.path().join("captured-models-exists"))
            .expect("models flag"),
        "no",
        "host-auth path must not write .omp/agent/models.yml"
    );
    assert_eq!(
        fs::read_to_string(ambient_home.path().join("captured-env-file")).expect("env file"),
        "NULL_PROMPT=true\n"
    );
    let overlay =
        fs::read_to_string(ambient_home.path().join("captured-overlay.yml")).expect("overlay");
    assert!(overlay.contains("\"stepfun-cn/step-3.5-flash\""));
    assert!(overlay.contains("modelFallback: false"));
    assert!(overlay.contains("serverSideFallback: false"));
    assert!(overlay.contains("offline: true"));
    assert!(!overlay.contains("api:"));
    assert!(!overlay.contains("baseUrl:"));
    assert!(!overlay.contains("\n    model:"));
    assert!(!overlay.contains("auth: none"));
    assert!(!overlay.contains("maxTokens: 256"));
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn catalog_driver_inherits_caller_env_and_keeps_private_consent_home() {
    let fixture = Fixture::new();
    let _host_env = HostEnv::set(
        fixture.env_guard(),
        &[
            ("OMP_AGENT_DIR", "/tmp/agents-hub-omp-ambient"),
            ("STEPFUN_CN_API_KEY", "stepfun-canary-key"),
        ],
    );
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let catalog_home = tempfile::tempdir().expect("catalog home");
    let dir = fixture.run_dir("positive");
    let session = OmpRpcCatalogDriver::new(catalog_home.path().to_path_buf())
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone())
                .with_profile(SessionProfile::PureReasoning)
                .with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .expect("isolated open");
    let dest = Destination::new(
        "stepfun-cn".to_owned(),
        "step-3.5-flash".to_owned(),
        "openai-completions".to_owned(),
        "https://api.stepfun.com/v1".to_owned(),
    );
    let request = PureReasoning::new(dest, r#"{"hello":"world"}"#.to_owned(), json!({}))
        .expect("pure reasoning request");
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(TurnRequest::PureReasoning(request), &mut recorder)
        .await
        .expect("isolated turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);

    let run_dir = private_run_dir(&dir);
    assert!(run_dir.join(".omp/agent/models.yml").exists());
    let env: Value = serde_json::from_str(
        &fs::read_to_string(run_dir.join("fixture-env.json")).expect("fixture env"),
    )
    .expect("env json");
    let env_object = env.as_object().expect("env object");
    assert_eq!(
        fs::canonicalize(
            env_object
                .get("HOME")
                .and_then(Value::as_str)
                .expect("HOME env")
        )
        .expect("canonical child home"),
        fs::canonicalize(&run_dir).expect("canonical run dir")
    );
    for (key, value) in [
        ("OMP_AGENT_DIR", "/tmp/agents-hub-omp-ambient"),
        ("STEPFUN_CN_API_KEY", "stepfun-canary-key"),
    ] {
        assert_eq!(
            env_object.get(key).and_then(Value::as_str),
            Some(value),
            "catalog child did not inherit caller env {key}"
        );
    }
    let args = fs::read_to_string(run_dir.join("fixture-args.json")).expect("args");
    let overlay = fs::read_to_string(run_dir.join("overlay.yml")).expect("overlay");
    assert!(!args.contains("stepfun-canary-key"));
    assert!(!overlay.contains("stepfun-canary-key"));
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn prelude_get_available_models_uses_catalog_timeout_above_command_budget() {
    let script = r#"#!/bin/sh
printf '%s\n' '{"type":"ready","supportedProtocolVersions":[2]}'
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
  case "$line" in
    *'"negotiate_protocol"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{}}\n' "$id" ;;
    *'"set_fast_mode"'*|*'"set_auto_compaction"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"enabled":false}}\n' "$id" ;;
    *'"clear_context"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{}}\n' "$id" ;;
    *'"get_state"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"systemPrompt":[],"dumpTools":[],"messageCount":0,"model":{"provider":"loopback","id":"synthetic-model","api":"openai-completions","baseUrl":"http://127.0.0.1:43117/v1"}}}\n' "$id" ;;
    *'"get_available_models"'*)
      /bin/sleep 0.6
      printf '{"type":"response","id":"%s","success":true,"data":{"models":[{"provider":"loopback","id":"synthetic-model","api":"openai-completions","baseUrl":"http://127.0.0.1:43117/v1"}]}}\n' "$id" ;;
    *'"prompt"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"agentInvoked":true}}\n' "$id"
      printf '{"type":"message_end","message":{"role":"assistant","provider":"loopback","model":"synthetic-model"}}\n'
      printf '{"type":"prompt_result","id":"%s","status":"completed","sessionSettled":true}\n' "$id" ;;
    *'"get_last_assistant_text"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"text":"slow-models-ok"}}\n' "$id" ;;
  esac
done
"#;
    let fixture = Fixture::with_launcher(script);
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let driver = OmpRpcDriver::with_timeouts(OmpRpcTimeouts::new(
        Duration::from_millis(300),
        Duration::from_secs(2),
    ))
    .with_catalog_timeout(Duration::from_secs(3));
    let (session, _dir) = fixture
        .open_with(driver, &registry, &runtime, "positive")
        .await;
    let mut recorder = Recorder::default();
    let started = Instant::now();
    let outcome = session
        .turn(
            TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
            &mut recorder,
        )
        .await
        .expect("slow get_available_models must use catalog timeout");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert!(started.elapsed() >= Duration::from_millis(600));
    assert_eq!(
        recorder.frames(),
        vec![TurnFrame::Text {
            delta: "slow-models-ok".to_owned()
        }]
    );
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn close_reclaims_hanging_stderr_chatter_within_bounded_reclaim_budget() {
    let script = r#"#!/bin/sh
printf 'Waiting for login refresh (125s)...\n' >&2
printf '%s\n' '{"type":"ready","supportedProtocolVersions":[2]}'
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
  case "$line" in
    *'"negotiate_protocol"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{}}\n' "$id" ;;
    *'"set_fast_mode"'*|*'"set_auto_compaction"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"enabled":false}}\n' "$id" ;;
    *'"clear_context"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{}}\n' "$id" ;;
    *'"get_state"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"systemPrompt":[],"dumpTools":[],"messageCount":0,"model":{"provider":"loopback","id":"synthetic-model","api":"openai-completions","baseUrl":"http://127.0.0.1:43117/v1"}}}\n' "$id" ;;
    *'"get_available_models"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"models":[{"provider":"loopback","id":"synthetic-model","api":"openai-completions","baseUrl":"http://127.0.0.1:43117/v1"}]}}\n' "$id" ;;
    *'"prompt"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"agentInvoked":true}}\n' "$id"
      printf '{"type":"message_end","message":{"role":"assistant","provider":"loopback","model":"synthetic-model"}}\n'
      printf '{"type":"prompt_result","id":"%s","status":"completed","sessionSettled":true}\n' "$id" ;;
    *'"get_last_assistant_text"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"text":"ok"}}\n' "$id" ;;
  esac
done
/bin/sleep 125
"#;
    let fixture = Fixture::with_launcher(script);
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, _dir) = fixture.open(&registry, &runtime, "positive").await;
    let mut recorder = Recorder::default();
    session
        .turn(
            TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
            &mut recorder,
        )
        .await
        .expect("turn");
    let started = Instant::now();
    let proof = session.close().await.expect("bounded close");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "close blocked too long: {:?}",
        started.elapsed()
    );
    assert_clean_proof(&proof);
}

#[tokio::test]
async fn streaming_message_update_deltas_and_usage_are_reported_without_duplicate_text() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, _dir) = fixture.open(&registry, &runtime, "streaming-usage").await;
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::PureReasoning(pure_request(r#"{"stream":true}"#, json!({}))),
            &mut recorder,
        )
        .await
        .expect("streaming usage turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_eq!(outcome.usage, Some(agents_hub::Usage::new(7, 13)));
    assert_eq!(
        recorder.frames(),
        vec![
            TurnFrame::Thought {
                delta: "plan-".to_owned(),
            },
            TurnFrame::Text {
                delta: "hel".to_owned(),
            },
            TurnFrame::Text {
                delta: "lo".to_owned(),
            },
        ]
    );
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn post_prompt_failures_report_prompt_dispatched() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    for scenario in ["prompt-rejected", "agent-not-invoked", "result-failed"] {
        let (session, dir) = fixture.open(&registry, &runtime, scenario).await;
        let mut recorder = Recorder::default();
        let (result, writes) = observe_prompt_writes(
            &dir,
            session.turn(
                TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
                &mut recorder,
            ),
        )
        .await;
        let error = result.expect_err("post-prompt refusal");
        assert!(error.prompt_dispatched, "scenario {scenario}");
        assert!(writes > 0, "scenario {scenario} did not write a prompt");
        assert_clean_proof(&session.close().await.expect("close"));
    }
}

#[tokio::test]
async fn dropped_turn_after_prompt_dispatch_closes_handle_and_reclaims_tree() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "cancel").await;
    let mut recorder = Recorder::default();
    {
        let turn = session.turn(
            TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
            &mut recorder,
        );
        tokio::pin!(turn);
        tokio::select! {
            result = &mut turn => panic!("turn must stay pending until dropped: {result:?}"),
            () = wait_for_prompt(&dir) => {}
        }
    }
    assert!(session.prompt_dispatched());
    let error = session
        .turn(
            TurnRequest::PureReasoning(pure_request(r#"{"again":true}"#, json!({}))),
            &mut recorder,
        )
        .await
        .expect_err("closed handle must refuse another turn");
    assert_eq!(error.code, Refusal::HandleClosed);
    let error = session
        .cancel()
        .await
        .expect_err("closed handle must refuse cancel");
    assert_eq!(error.code, Refusal::HandleClosed);
    let proof = session.close().await.expect("close");
    assert_clean_proof(&proof);
}
