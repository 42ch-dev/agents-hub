#![cfg(unix)]
// Tests serialize environment mutations with a process-wide lock held across awaits.
#![allow(clippy::await_holding_lock)]

mod common;

use common::{
    Recorder, assert_error_chain_redacted, assert_no_group_members, current_uid, lock_env,
    wait_for_file,
};

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agents_hub::discovery::{Discovered, Discovery, ProbeEnv};
use agents_hub::manifest::Manifest;
use agents_hub::{
    Capabilities, CapabilitySupport, CapabilitySupportSet, ContentBlock, Driver, DriverId,
    HostAuthStatus, McpServer, McpTransport, PermissionMode, PureReasoningSupport, Refusal,
    RuntimeHandle, RuntimeRegistry, SandboxPolicy, Sdk, Session, SessionOptions, SessionProfile,
    StopReason, Transport, TurnFrame, TurnRequest,
};
use agents_hub::{DshDriver, DshTimeouts};
use agents_hub_dev::supervise::{Cleanup, ReclaimProof, ReclaimReason, TreeExit};
use agents_hub_dev::{DshApi, DshLoopbackDriver, DshModelConfig};
use serde_json::{Value, json};
use tempfile::TempDir;

struct HostEnv {
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
}

impl HostEnv {
    fn set(vars: &[(&'static str, &str)]) -> Self {
        let mut saved = Vec::with_capacity(vars.len());
        for &(name, value) in vars {
            saved.push((name, std::env::var_os(name)));
            unsafe {
                std::env::set_var(name, value);
            }
        }
        Self { saved }
    }
}

impl Drop for HostEnv {
    fn drop(&mut self) {
        for (name, value) in self.saved.drain(..) {
            unsafe {
                match value {
                    Some(value) => std::env::set_var(name, value),
                    None => std::env::remove_var(name),
                }
            }
        }
    }
}

const SECRET_ENV: [(&str, &str); 5] = [
    ("OPENAI_API_KEY", "sentinel-openai-key"),
    ("ANTHROPIC_API_KEY", "sentinel-anthropic-key"),
    ("TEST_TOKEN", "sentinel-test-token"),
    ("SOME_SECRET", "sentinel-some-secret"),
    ("GOOGLE_API_KEY", "sentinel-google-key"),
];

struct Fixture {
    _root: TempDir,
    home: PathBuf,
    counter: Mutex<u32>,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("temporary fixture");
        let home = root.path().join("home");
        let bin = home.join("bin");
        fs::create_dir_all(&bin).expect("fixture bin");
        for name in [".zshrc", ".bashrc", ".profile"] {
            fs::write(home.join(name), "export PATH=\"$HOME/bin:/usr/bin:/bin\"\n")
                .expect("shell rc");
        }
        fs::write(home.join(".bash_profile"), ". \"$HOME/.bashrc\"\n").expect("bash profile");
        fs::create_dir_all(home.join(".config/fish")).expect("fish config");
        fs::write(
            home.join(".config/fish/config.fish"),
            "set -gx PATH \"$HOME/bin\" /usr/bin /bin $PATH\n",
        )
        .expect("fish config");
        let executable = bin.join("dsh");
        if fs::hard_link(env!("CARGO_BIN_EXE_dsh-fixture"), &executable).is_err() {
            fs::copy(env!("CARGO_BIN_EXE_dsh-fixture"), &executable).expect("copy fixture");
        }
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).expect("mode");
        Self {
            _root: root,
            home,
            counter: Mutex::new(0),
        }
    }

    fn track_dump_attempts(&self) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let witness = self.home.join("dump-attempt-paths");
        let real = self.home.join("bin/dsh-real");
        fs::rename(self.home.join("bin/dsh"), &real).expect("relocate fixture binary");
        let wrapper = self.home.join("bin/dsh");
        fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\nfor arg in \"$@\"; do\n  if [ \"$arg\" = \"--dump-config\" ]; then\n    printf '%s\\n' \"$PWD\" >> '{}'\n  fi\ndone\nexec '{}' \"$@\"\n",
                witness.display(),
                real.display()
            ),
        )
        .expect("dump witness wrapper");
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).expect("wrapper mode");
        witness
    }

    fn assert_dump_attempts_removed(&self, witness: &Path) {
        let recorded = fs::read_to_string(witness).unwrap_or_default();
        for path in recorded.lines().filter(|line| !line.is_empty()) {
            assert!(
                !Path::new(path).exists(),
                "DSH dump-config attempt directory was not cleaned up: {path}"
            );
        }
    }

    fn env(&self) -> ProbeEnv {
        let mut env = std::collections::HashMap::new();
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
            r#"{"version":2,"entries":[{"id":"dsh","command":"dsh","bindings":[{"id":"agentic","profiles":["agentic"],"transport":{"native_sdk":{"sdk":"dsh"}}}]}]}"#,
        ).expect("manifest");
        let report = Discovery::run(&manifest, &self.env(), registry).await;
        report
            .candidates
            .into_iter()
            .map(|(_, verdict)| match verdict {
                Discovered::Verified(handle) => handle,
                other => panic!("fixture discovery failed: {other:?}"),
            })
            .next()
            .expect("verified runtime")
    }

    fn run_dir(&self, scenario: &str) -> PathBuf {
        let index = {
            let mut counter = self.counter.lock().expect("counter");
            *counter += 1;
            *counter
        };
        let dir = self.home.join(format!("run-{index}-{scenario}"));
        fs::create_dir_all(&dir).expect("run dir");
        fs::write(dir.join("fixture-scenario"), scenario).expect("scenario");
        dir
    }

    async fn open(
        &self,
        registry: &RuntimeRegistry,
        runtime: &RuntimeHandle,
        scenario: &str,
    ) -> (Box<dyn Session>, PathBuf) {
        let dir = self.run_dir(scenario);
        let session = DshDriver::default()
            .open(
                runtime,
                registry,
                SessionOptions::new(dir.clone()).with_permission_mode(PermissionMode::DenyAll),
            )
            .await
            .expect("open DSH session");
        (session, dir)
    }

    async fn open_with<D: Driver>(
        &self,
        registry: &RuntimeRegistry,
        runtime: &RuntimeHandle,
        scenario: &str,
        driver: D,
    ) -> (Box<dyn Session>, PathBuf) {
        let dir = self.run_dir(scenario);
        let session = driver
            .open(
                runtime,
                registry,
                SessionOptions::new(dir.clone()).with_permission_mode(PermissionMode::DenyAll),
            )
            .await
            .expect("open DSH session");
        (session, dir)
    }
}

fn fixture_pids(dir: &Path) -> Vec<u32> {
    fs::read_to_string(dir.join("fixture-pids"))
        .expect("pids")
        .split_whitespace()
        .filter_map(|value| value.parse().ok())
        .collect()
}

fn prompt_lines(dir: &Path) -> Vec<String> {
    fs::read_to_string(dir.join("fixture-prompts.log"))
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

fn assert_clean_proof(proof: &ReclaimProof) {
    assert!(
        matches!(proof.tree_exit, TreeExit::Gone | TreeExit::ZombiesOnly),
        "tree not reclaimed: {proof:?}"
    );
    assert!(
        matches!(proof.cleanup, Cleanup::Done { .. }),
        "cleanup failed: {proof:?}"
    );
}

async fn wait_for_pids(dir: &Path) -> Vec<u32> {
    wait_for_file(&dir.join("fixture-pids")).await;
    fixture_pids(dir)
}

fn short_driver(_admission: Duration) -> DshDriver {
    DshDriver::with_timeouts(DshTimeouts::new(Duration::from_secs(30)))
}

async fn fixture_env(dir: &Path) -> Value {
    for _ in 0..1000 {
        if let Ok(text) = fs::read_to_string(dir.join("fixture-env.json"))
            && let Ok(value) = serde_json::from_str::<Value>(&text)
        {
            return value;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("fixture never wrote fixture-env.json");
}

fn private_home(env: &Value) -> PathBuf {
    let home = env
        .get("DSH_HOME")
        .and_then(Value::as_str)
        .expect("fixture DSH_HOME");
    assert_eq!(env.get("HOME").and_then(Value::as_str), Some(home));
    PathBuf::from(home)
}

fn assert_no_attempt_env(env: &Value) {
    let env_object = env.as_object().expect("env object");
    assert!(
        !env_object.contains_key("DSH_ATTEMPT_DIR"),
        "removed DSH_ATTEMPT_DIR must be absent"
    );
    assert!(
        !env_object.contains_key("DSH_ATTEMPT_ID"),
        "removed DSH_ATTEMPT_ID must be absent"
    );
}

fn assert_no_caller_attempt_dirs(caller: &Path) {
    assert!(
        fs::read_dir(caller)
            .expect("caller dir")
            .flatten()
            .all(|entry| !entry
                .file_name()
                .to_string_lossy()
                .starts_with(".dsh-attempt-")),
        "attempt directory appeared in caller cwd {}",
        caller.display()
    );
}

fn loopback_driver(base_url: &str) -> DshLoopbackDriver {
    DshLoopbackDriver::with_model_config(DshModelConfig {
        provider: "loopback".to_owned(),
        model: "loopback-model".to_owned(),
        api: DshApi::OpenAiCompletions,
        base_url: base_url.to_owned(),
    })
    .expect("valid loopback configuration")
}

#[tokio::test]
async fn invalid_loopback_configuration_is_rejected_by_the_constructor() {
    let error = DshLoopbackDriver::with_model_config(DshModelConfig {
        provider: "loopback".to_owned(),
        model: "loopback-model".to_owned(),
        api: DshApi::OpenAiCompletions,
        base_url: "https://example.com/v1".to_owned(),
    })
    .expect_err("invalid configuration rejected");
    assert_eq!(error.code, Refusal::InvalidInput);
}

#[tokio::test]
async fn loopback_fixture_writes_only_selected_profile_and_reclaims_after_turn() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let driver = loopback_driver("http://127.0.0.1:8080/v1");
    assert_eq!(driver.declared(), DshDriver::default().declared());
    let (session, dir) = fixture
        .open_with(&registry, &runtime, "positive", driver)
        .await;
    assert_no_caller_attempt_dirs(&dir);
    let env = fixture_env(&dir).await;
    assert_no_attempt_env(&env);
    let attempt = private_home(&env);
    assert!(
        attempt.starts_with(std::env::temp_dir()),
        "private home must live under temp_dir: {}",
        attempt.display()
    );
    assert_eq!(env["HOME"].as_str(), attempt.to_str());
    assert_eq!(env["DSH_HOME"].as_str(), attempt.to_str());
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&attempt)
                .expect("attempt dir metadata")
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }
    let profile = serde_json::from_str::<Value>(
        &fs::read_to_string(attempt.join("profiles/sdk/cordis.patch.yml"))
            .expect("generated profile"),
    )
    .expect("profile");
    assert_eq!(
        profile[0]["config"]["providers"]
            .as_object()
            .expect("providers")
            .len(),
        1
    );
    assert_eq!(
        profile[0]["config"]["providers"]["loopback"]["baseURL"],
        "http://127.0.0.1:8080/v1"
    );
    assert_eq!(
        profile[1]["config"],
        json!({"provider": "loopback", "model": "loopback-model"})
    );
    let profile_text = fs::read_to_string(attempt.join("profiles/sdk/cordis.patch.yml"))
        .expect("profile text")
        .to_ascii_lowercase();
    for forbidden in ["apikey", "credential", "fallback", "deepseek-official"] {
        assert!(
            !profile_text.contains(forbidden),
            "profile contains {forbidden}"
        );
    }
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "loopback".into(),
            },
            &mut recorder,
        )
        .await
        .expect("fixture turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let prompts = prompt_lines(&dir);
    assert_eq!(prompts.len(), 1);
    let prompt: Value = serde_json::from_str(&prompts[0]).expect("prompt request");
    assert_eq!(prompt["params"]["contentBlocks"][0]["text"], "loopback");
    assert!(!recorder.frames().is_empty());
    let pids = wait_for_pids(&dir).await;
    let proof = session.close().await.expect("close");
    assert_clean_proof(&proof);
    drop(session);
    assert!(!attempt.exists(), "attempt dir survived drop");
    assert_no_group_members(pids[0]).await;
}

#[tokio::test]
async fn default_fixture_does_not_write_a_loopback_profile() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let witness = fixture.track_dump_attempts();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "positive").await;
    assert_no_caller_attempt_dirs(&dir);
    let env = fixture_env(&dir).await;
    assert_no_attempt_env(&env);
    assert_eq!(env["HOME"].as_str(), std::env::var("HOME").ok().as_deref());
    let proof = session.close().await.expect("close");
    assert_clean_proof(&proof);
    fixture.assert_dump_attempts_removed(&witness);
}

#[tokio::test]
async fn native_sdk_dsh_refuses_extras_and_sealed_collisions_before_spawn() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let fixture_exe = fixture.home.join("bin/dsh");
    for (args, expected) in [
        (vec!["--extra".to_owned()], Refusal::Unsupported),
        (vec!["--profile=sdk".to_owned()], Refusal::InvalidInput),
    ] {
        let marker = fixture
            .home
            .join(format!("dsh-spawned-{}", expected.as_str()));
        let wrapper = fixture
            .home
            .join("bin")
            .join(format!("dsh-wrapper-{}", expected.as_str()));
        use std::os::unix::fs::PermissionsExt;
        fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\nprintf spawned > '{}'\nexec '{}' \"$@\"\n",
                marker.display(),
                fixture_exe.display()
            ),
        )
        .expect("dsh wrapper");
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).expect("chmod wrapper");
        let verified = agents_hub::VerifiedRuntime::verify(
            "dsh".to_owned(),
            vec![agents_hub::ProfileBinding::new(
                "agentic".to_owned(),
                vec![SessionProfile::Agentic],
                Transport::NativeSdk {
                    sdk: Sdk::Dsh,
                    args,
                },
            )],
            None,
            &wrapper,
        )
        .expect("verified dsh");
        let runtime = registry.issue(verified);
        let dir = fixture.run_dir("positive");
        for result in [
            DshDriver::default()
                .probe(&runtime, &registry, SessionProfile::Agentic)
                .await
                .map(|_| ()),
            DshDriver::default()
                .open(&runtime, &registry, SessionOptions::new(dir.clone()))
                .await
                .map(|_| ()),
        ] {
            let error = result.expect_err("extras must be refused or invalid");
            assert_eq!(error.code, expected);
        }
        assert!(!marker.exists(), "dsh probe/open spawned a child");
        assert!(!dir.join("fixture-args.json").exists());
    }
}

#[tokio::test]
async fn dump_config_argv_uses_driver_sealed_args() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let root = tempfile::tempdir().expect("dump config root");
    let record = root.path().join("dump-args.txt");
    let wrapper = root.path().join("dsh-dump-wrapper");
    let real = fixture.home.join("bin/dsh");
    use std::os::unix::fs::PermissionsExt;
    fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nif [ \"$1\" = \"--profile\" ] && [ \"$2\" = \"sdk\" ] && [ \"$3\" = \"--dump-config\" ]; then\n  printf '%s\\n' \"$@\" > '{}'\n  printf '%s\\n' '- id: agent-default-model' '  config:' '    provider: deepseek-official' '    model: deepseek-flash'\n  exit 0\nfi\nexec '{}' \"$@\"\n",
            record.display(),
            real.display()
        ),
    )
    .expect("dump wrapper");
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).expect("chmod wrapper");
    let verified = agents_hub::VerifiedRuntime::verify(
        "dsh".to_owned(),
        vec![agents_hub::ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            Transport::NativeSdk {
                sdk: Sdk::Dsh,
                args: Vec::new(),
            },
        )],
        None,
        &wrapper,
    )
    .expect("verified dump wrapper");
    let registry = RuntimeRegistry::new();
    let runtime = registry.issue(verified);
    let dir = fixture.run_dir("positive");
    let session = DshDriver::default()
        .open(&runtime, &registry, SessionOptions::new(dir.clone()))
        .await
        .expect("open dsh with sealed dump-config argv");
    let args = fs::read_to_string(&record).expect("dump argv");
    assert_eq!(args, "--profile\nsdk\n--dump-config\n");
    let _ = session;
}

#[tokio::test]
async fn declares_honest_capabilities_and_probe_reclaims() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let witness = fixture.track_dump_attempts();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let driver = DshDriver::default();
    assert_eq!(driver.id(), DriverId::Dsh);
    assert_eq!(
        driver.transport(),
        Transport::NativeSdk {
            sdk: Sdk::Dsh,
            args: Vec::new()
        }
    );
    let expected = Capabilities {
        streaming: true,
        cancel: true,
        permission_policy: false,
        mcp_injection: false,
        resume: true,
    };
    assert_eq!(driver.declared(), expected);
    let support = CapabilitySupportSet {
        streaming: CapabilitySupport::Supported,
        cancel: CapabilitySupport::Supported,
        permission_policy: CapabilitySupport::NotImplemented,
        mcp_injection: CapabilitySupport::ProtocolUnsupported,
        resume: CapabilitySupport::Supported,
    };
    assert_eq!(driver.support(), support);
    assert_eq!(driver.supported_profiles(), vec![SessionProfile::Agentic]);
    assert_eq!(
        driver.pure_reasoning_support(),
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported)
    );
    let report = driver
        .probe(&runtime, &registry, SessionProfile::Agentic)
        .await
        .expect("probe");
    assert_eq!(
        report.negotiated,
        Capabilities {
            streaming: true,
            cancel: true,
            permission_policy: false,
            mcp_injection: false,
            resume: false,
        }
    );
    assert_eq!(
        report.support,
        CapabilitySupportSet {
            resume: CapabilitySupport::Unobserved,
            ..support
        }
    );
    assert_eq!(report.host_auth, HostAuthStatus::Unobserved);
    assert_eq!(report.supported_profiles, driver.supported_profiles());
    assert_eq!(
        report.pure_reasoning_support,
        driver.pure_reasoning_support()
    );
    assert_eq!(report.negotiated, report.support.to_capabilities());
    fixture.assert_dump_attempts_removed(&witness);
}

#[tokio::test]
async fn host_auth_refusal_is_stable_and_sanitized() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let executable = fixture.home.join("bin/dsh");
    fs::remove_file(&executable).expect("remove fixture binary");
    fs::write(
        &executable,
        "#!/bin/sh\nprintf '401 Unauthorized: API_KEY=sentinel-dsh-key /private/dsh/config.yml\\n' >&2\nexit 1\n",
    )
    .expect("auth launcher");
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).expect("launcher mode");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let expected = "DSH host authentication is unavailable; log in with DSH or configure credentials in DSH's own host configuration or the caller environment";
    let mut messages = Vec::new();
    for _ in 0..2 {
        let error = DshDriver::default()
            .probe(&runtime, &registry, SessionProfile::Agentic)
            .await
            .expect_err("missing host auth refuses");
        assert_eq!(error.code, Refusal::HostAuthUnavailable);
        assert_eq!(error.message, expected);
        assert_error_chain_redacted(
            &error,
            &[
                "sentinel-dsh-key",
                "API_KEY",
                "/private/dsh",
                "config.yml",
                "Unauthorized",
            ],
        );
        messages.push(error.message);
    }
    assert_eq!(messages[0], messages[1]);
}

#[tokio::test]
async fn host_auth_stderr_tail_is_classified_in_probe_open_and_turn() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let executable = fixture.home.join("bin/dsh");
    fs::remove_file(&executable).expect("remove fixture binary");
    fs::write(
        &executable,
        "#!/bin/sh\n\
for arg in \"$@\"; do\n\
  if [ \"$arg\" = \"--dump-config\" ]; then\n\
    printf '%s\\n' '- id: agent-default-model' '  config:' '    provider: fixture-provider' '    model: fixture-model'\n\
    exit 0\n\
  fi\n\
done\n\
printf '401 Unauthorized: API_KEY=sentinel-dsh-key /private/dsh/config.yml\\n' >&2\n\
exit 1\n",
    )
    .expect("auth runtime script");
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).expect("script mode");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let expected = "DSH host authentication is unavailable; log in with DSH or configure credentials in DSH's own host configuration or the caller environment";
    let forbidden = [
        "sentinel-dsh-key",
        "API_KEY",
        "/private/dsh",
        "config.yml",
        "Unauthorized",
    ];
    let error = DshDriver::default()
        .probe(&runtime, &registry, SessionProfile::Agentic)
        .await
        .expect_err("probe auth refusal");
    assert_eq!(error.code, Refusal::HostAuthUnavailable);
    assert_eq!(error.message, expected);
    assert_error_chain_redacted(&error, &forbidden);

    let dir = fixture.run_dir("auth-stderr");
    let session = DshDriver::default()
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir).with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .expect("open DSH session");
    let mut recorder = Recorder::default();
    let error = session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect_err("turn auth refusal");
    assert_eq!(error.code, Refusal::HostAuthUnavailable);
    assert_eq!(error.message, expected);
    assert_error_chain_redacted(&error, &forbidden);
}

#[tokio::test]
async fn abandoned_loopback_probe_before_initialize_reply_leaves_no_attempt_dir() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let temp_root = fixture.home.parent().expect("fixture root").join("tmp");
    fs::create_dir_all(&temp_root).expect("isolated temp root");
    let _tmpdir = HostEnv::set(&[("TMPDIR", temp_root.to_str().expect("utf8 temp root"))]);
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let temp = std::env::temp_dir();
    let scenario = temp.join("fixture-scenario");
    let env_file = temp.join("fixture-env.json");
    let init_file = temp.join("fixture-init.json");
    fs::write(&scenario, "cancel-waiting").expect("scenario");
    let driver = loopback_driver("http://127.0.0.1:8080/v1");
    let probe_task = tokio::spawn(async move {
        driver
            .probe(&runtime, &registry, SessionProfile::Agentic)
            .await
    });
    for _ in 0..1000 {
        if env_file.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(env_file.exists(), "loopback child never started");
    for _ in 0..1000 {
        if init_file.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let init: Value = serde_json::from_str(
        &fs::read_to_string(&init_file).expect("fixture initialize parameters"),
    )
    .expect("fixture init json");
    assert_eq!(init["provider"], "loopback");
    assert_eq!(init["model"], "loopback-model");
    let env: Value = serde_json::from_str(&fs::read_to_string(&env_file).expect("fixture env"))
        .expect("fixture env json");
    assert_no_attempt_env(&env);
    let attempt = private_home(&env);
    assert!(
        attempt.starts_with(&temp),
        "private home must live under the owned temp root: {}",
        attempt.display()
    );
    assert!(
        attempt.exists(),
        "observed private home must exist before abort"
    );
    probe_task.abort();
    match probe_task.await {
        Err(error) if error.is_cancelled() => {}
        Err(error) => panic!("probe join failed: {error}"),
        Ok(result) => panic!("aborted probe unexpectedly completed: {result:?}"),
    }
    assert!(!attempt.exists(), "abandoned probe leaked its private home");
}

#[tokio::test]
async fn positive_turn_streams_mapped_frames_with_inherited_caller_env() {
    let _lock = lock_env();
    let mut vars = SECRET_ENV.to_vec();
    vars.extend([
        ("AGENTS_HUB_ENV_INHERIT_CANARY", "arbitrary-caller-value"),
        ("DEEPSEEK_API_KEY", "sentinel-deepseek-key"),
        ("MINIMAX_API_KEY", "sentinel-minimax-key"),
        ("XDG_CONFIG_HOME", "/tmp/agents-hub-xdg"),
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
    let _host_env = HostEnv::set(&vars);
    let fixture = Fixture::new();
    let witness = fixture.track_dump_attempts();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "positive").await;
    assert_no_caller_attempt_dirs(&dir);
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".into(),
            },
            &mut recorder,
        )
        .await
        .unwrap_or_else(|error| panic!("turn failed: {error:?}; dir={dir:?}"));
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_eq!(
        recorder.frames().len(),
        5,
        "mapped text, thought, tool and tool update frames"
    );
    assert_eq!(prompt_lines(&dir).len(), 1);
    let env = fixture_env(&dir).await;
    let env_object = env.as_object().expect("env object");
    assert_eq!(
        env_object
            .get("AGENTS_HUB_ENV_INHERIT_CANARY")
            .and_then(Value::as_str),
        Some("arbitrary-caller-value")
    );
    assert_no_attempt_env(&env);
    assert!(!env_object.contains_key("DSH_LAUNCH_MONO_NS"));
    for (name, value) in SECRET_ENV {
        assert_eq!(
            env_object.get(name).and_then(Value::as_str),
            Some(value),
            "caller env {name} was not inherited"
        );
    }
    for (name, value) in [
        ("DEEPSEEK_API_KEY", "sentinel-deepseek-key"),
        ("MINIMAX_API_KEY", "sentinel-minimax-key"),
    ] {
        assert_eq!(
            env_object.get(name).and_then(Value::as_str),
            Some(value),
            "caller env {name} was not inherited"
        );
    }
    assert_eq!(
        env_object.get("XDG_CONFIG_HOME").and_then(Value::as_str),
        Some("/tmp/agents-hub-xdg")
    );
    assert_eq!(
        env_object.get("HTTPS_PROXY").and_then(Value::as_str),
        Some("http://127.0.0.1:9")
    );
    assert_eq!(
        env_object.get("SSL_CERT_FILE").and_then(Value::as_str),
        Some("/tmp/agents-hub-cert.pem")
    );
    let pids = wait_for_pids(&dir).await;
    assert_eq!(pids.len(), 1);
    let proof = session.close().await.expect("close");
    assert_clean_proof(&proof);
    fixture.assert_dump_attempts_removed(&witness);
    assert_no_group_members(pids[0]).await;
}

#[tokio::test]
async fn authenticated_proxy_values_are_inherited_for_dsh_spawn() {
    let _lock = lock_env();
    let unsafe_proxies = [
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
    let _host_env = HostEnv::set(&unsafe_proxies);
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "positive").await;
    let mut recorder = Recorder::default();
    session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".into(),
            },
            &mut recorder,
        )
        .await
        .expect("turn");
    let env_text = fs::read_to_string(dir.join("fixture-env.json")).expect("fixture env");
    let env: Value = serde_json::from_str(&env_text).expect("env json");
    let env_object = env.as_object().expect("env object");
    for (name, value) in unsafe_proxies {
        assert_eq!(
            env_object.get(name).and_then(Value::as_str),
            Some(value),
            "caller proxy {name} was not inherited"
        );
    }
    session.close().await.expect("close");
}

#[tokio::test]
async fn session_env_overlay_reaches_dsh_child_and_inherits() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("positive");
    let options = SessionOptions::new(dir.clone()).with_env(vec![(
        "FIXTURE_SESSION_KEY".to_owned(),
        "dsh-env-value".to_owned(),
    )]);
    assert!(!format!("{options:?}").contains("dsh-env-value"));
    let session = DshDriver::default()
        .open(&runtime, &registry, options)
        .await
        .expect("open DSH session with env");
    let mut recorder = Recorder::default();
    session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".into(),
            },
            &mut recorder,
        )
        .await
        .expect("turn");
    let env_text = fs::read_to_string(dir.join("fixture-env.json")).expect("fixture env");
    let env: Value = serde_json::from_str(&env_text).expect("env json");
    let env_object = env.as_object().expect("env object");
    assert_eq!(
        env_object
            .get("FIXTURE_SESSION_KEY")
            .and_then(Value::as_str),
        Some("dsh-env-value")
    );
    assert!(env_object.get("HOME").is_some());
    session.close().await.expect("close");
}

#[tokio::test]
async fn unsupported_governance_options_refuse_before_spawn_on_dsh() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("positive");
    for (label, options) in [
        (
            "interactive",
            SessionOptions::new(dir.clone()).with_permission_mode(PermissionMode::Interactive),
        ),
        (
            "instructions",
            SessionOptions::new(dir.clone()).with_instructions(Some("rules".to_owned())),
        ),
        (
            "max_turns",
            SessionOptions::new(dir.clone()).with_max_turns(Some(2)),
        ),
        (
            "read-only sandbox",
            SessionOptions::new(dir.clone()).with_sandbox_policy(SandboxPolicy::ReadOnly),
        ),
        (
            "workspace-write sandbox",
            SessionOptions::new(dir.clone()).with_sandbox_policy(SandboxPolicy::WorkspaceWrite),
        ),
        (
            "full-access sandbox",
            SessionOptions::new(dir.clone()).with_sandbox_policy(SandboxPolicy::FullAccess),
        ),
    ] {
        let error = DshDriver::default()
            .open(&runtime, &registry, options)
            .await
            .err()
            .expect("DSH must refuse unsupported governance option");
        assert_eq!(error.code, Refusal::Unsupported, "{label}");
    }
    assert!(
        !dir.join("fixture-pids").exists(),
        "refusals must happen before spawn"
    );
}

#[tokio::test]
async fn turn_succeeds_without_receipt_files_and_removes_temp_attempt_dir() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let witness = fixture.track_dump_attempts();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "positive").await;
    let env = fixture_env(&dir).await;
    assert_no_attempt_env(&env);
    assert!(!dir.join("mcp-ready.json").exists());
    assert!(!dir.join("dsh-ready.json").exists());
    assert!(!dir.join("dsh-closed.json").exists());
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "no receipts".into(),
            },
            &mut recorder,
        )
        .await
        .expect("receipt-free turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_eq!(prompt_lines(&dir).len(), 1);
    assert!(!recorder.frames().is_empty());
    let proof = session.close().await.expect("close");
    assert_clean_proof(&proof);
    fixture.assert_dump_attempts_removed(&witness);
    assert_no_caller_attempt_dirs(&dir);
}

#[tokio::test]
async fn protocol_and_failure_paths_reclaim_without_orphans() {
    let _lock = lock_env();
    for scenario in [
        "wrong-identity",
        "wrong-event-shape",
        "wrong-prompt-shape",
        "malformed-frame",
        "eof",
    ] {
        let fixture = Fixture::new();
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let dir = fixture.run_dir(scenario);
        let session = DshDriver::default()
            .open(
                &runtime,
                &registry,
                SessionOptions::new(dir.clone()).with_permission_mode(PermissionMode::DenyAll),
            )
            .await
            .expect("open");
        let mut recorder = Recorder::default();
        let result = tokio::time::timeout(
            Duration::from_secs(3),
            session.turn(
                TurnRequest::Agentic {
                    prompt: "trigger".into(),
                },
                &mut recorder,
            ),
        )
        .await
        .unwrap_or_else(|_| panic!("scenario {scenario} exceeded turn deadline"));
        let error = match result {
            Err(error) => error,
            Ok(outcome) => panic!("scenario {scenario} unexpectedly succeeded: {outcome:?}"),
        };
        assert_eq!(
            error.code,
            Refusal::ProtocolError,
            "scenario {scenario}: {error}"
        );
        assert_clean_proof(&session.close().await.expect("close"));
        assert_clean_proof(&session.close().await.expect("proof"));
        let pids = wait_for_pids(&dir).await;
        assert_no_group_members(pids[0]).await;
    }
}

#[tokio::test]
async fn cancel_while_waiting_reclaims_tree_and_can_cancel_stream() {
    let _lock = lock_env();
    for scenario in ["cancel-waiting", "cancel-stream"] {
        let fixture = Fixture::new();
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let dir = fixture.run_dir(scenario);
        let session = short_driver(Duration::from_secs(10))
            .open(
                &runtime,
                &registry,
                SessionOptions::new(dir.clone()).with_permission_mode(PermissionMode::DenyAll),
            )
            .await
            .expect("open");
        let session = Arc::new(session);
        let mut recorder = Recorder::default();
        let turn_session = session.clone();
        let turn = tokio::spawn(async move {
            turn_session
                .turn(
                    TurnRequest::Agentic {
                        prompt: "cancel me".into(),
                    },
                    &mut recorder,
                )
                .await
        });
        wait_for_pids(&dir).await;
        if scenario == "cancel-stream" {
            wait_for_file(&dir.join("prompt-received")).await;
        }
        session.cancel().await.expect("cancel");
        let outcome = turn.await.expect("join").expect("cancelled outcome");
        assert_eq!(outcome.stop, StopReason::Cancelled);
        if scenario == "cancel-waiting" {
            assert!(prompt_lines(&dir).is_empty());
        }
        let pids = wait_for_pids(&dir).await;
        assert_eq!(pids.len(), 2, "leader and child: {pids:?}");
        assert_clean_proof(&session.close().await.expect("close"));
        assert_clean_proof(&session.close().await.expect("proof"));
        assert_no_group_members(pids[0]).await;
    }
}

#[tokio::test]
async fn stalled_read_can_be_cancelled_and_reclaims_tree() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("stalled-read");
    let session = short_driver(Duration::from_secs(10))
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone()).with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .expect("open");
    wait_for_pids(&dir).await;
    let session = Arc::new(session);
    let mut recorder = Recorder::default();
    let turn_session = session.clone();
    let turn = tokio::spawn(async move {
        turn_session
            .turn(
                TurnRequest::Agentic {
                    prompt: "stall".into(),
                },
                &mut recorder,
            )
            .await
    });
    wait_for_file(&dir.join("fixture-prompts.log")).await;
    session.cancel().await.expect("cancel");
    let outcome = turn.await.expect("join").expect("cancelled outcome");
    assert_eq!(outcome.stop, StopReason::Cancelled);
    assert_clean_proof(&session.close().await.expect("close"));
    assert_no_group_members(fixture_pids(&dir)[0]).await;
}

#[tokio::test]
async fn repeated_turns_succeed_without_runtime_receipt_files_even_with_short_admission_budget() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let witness = fixture.track_dump_attempts();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("positive");
    let session = short_driver(Duration::from_millis(1))
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone()).with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .expect("open");
    let env = fixture_env(&dir).await;
    assert_no_attempt_env(&env);
    tokio::time::sleep(Duration::from_millis(50)).await;
    for turn_index in 0..2 {
        let mut recorder = Recorder::default();
        let outcome = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "receipt-free".into(),
                },
                &mut recorder,
            )
            .await
            .unwrap_or_else(|error| panic!("turn {turn_index} failed: {error}"));
        assert_eq!(outcome.stop, StopReason::EndTurn);
        assert_eq!(recorder.frames().len(), 5);
    }
    assert_eq!(prompt_lines(&dir).len(), 2);
    let proof = session.close().await.expect("close");
    assert_clean_proof(&proof);
    fixture.assert_dump_attempts_removed(&witness);
}

#[tokio::test]
async fn slow_turn_succeeds_under_session_timeout_and_shorter_timeout_reclaims() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let script = r#"#!/bin/sh
for arg in "$@"; do
  if [ "$arg" = "--dump-config" ]; then
    printf '%s\n' '- id: agent-default-model' '  config:' '    provider: deepseek-official' '    model: deepseek-flash'
    exit 0
  fi
done
scenario=$(cat fixture-scenario 2>/dev/null)
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -E 's/.*"id":([^,}]+).*/\1/')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"serverInfo":{"name":"deepseek-harness-sdk-runtime","version":"fixture"}}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      sid=$(printf '%s' "$line" | sed -E 's/.*"sessionId":"([^"]+)".*/\1/')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"messageId":"msg-1"}}\n' "$id"
      if [ "$scenario" = "hang-turn" ]; then
        exec /bin/sleep 30
      fi
      /bin/sleep 2
      printf '{"jsonrpc":"2.0","method":"session.event","params":{"sessionId":"%s","event":{"type":"agent/inbox/spliced","data":{"inserted":[{"id":"msg-1"}]}}}}\n' "$sid"
      printf '{"jsonrpc":"2.0","method":"session.event","params":{"sessionId":"%s","event":{"type":"assistant/message","data":{"message":{"content":[{"type":"text","text":"slow-turn"}]}}}}}\n' "$sid"
      printf '{"jsonrpc":"2.0","method":"session.status","params":{"sessionId":"%s","status":"idle"}}\n' "$sid"
      ;;
  esac
done
"#;
    let executable = fixture.home.join("bin/dsh");
    fs::remove_file(&executable).expect("remove fixture binary");
    fs::write(&executable, script).expect("slow dsh script");
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).expect("script mode");
    }
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("slow-turn");
    let session = DshDriver::default()
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone())
                .with_permission_mode(PermissionMode::DenyAll)
                .with_timeout(Some(Duration::from_secs(10))),
        )
        .await
        .expect("open bounded session");
    let mut recorder = Recorder::default();
    let started = Instant::now();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "slow".into(),
            },
            &mut recorder,
        )
        .await
        .expect("slow turn must succeed under the session timeout");
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_clean_proof(&session.close().await.expect("close"));
    let dir = fixture.run_dir("hang-turn");
    let session = DshDriver::default()
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone())
                .with_permission_mode(PermissionMode::DenyAll)
                .with_timeout(Some(Duration::from_millis(200))),
        )
        .await
        .expect("open short bounded session");
    let mut recorder = Recorder::default();
    let error = session
        .turn(
            TurnRequest::Agentic {
                prompt: "hang".into(),
            },
            &mut recorder,
        )
        .await
        .expect_err("short timeout must fire");
    assert_eq!(error.code, Refusal::Timeout);
    let proof = session.close().await.expect("close after timeout");
    assert_clean_proof(&proof);
}

#[tokio::test]
async fn non_reading_peer_bounds_write_and_reclaims_tree() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("stalled-write");
    let session = DshDriver::with_timeouts(DshTimeouts::new(Duration::from_millis(250)))
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone()).with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .expect("open");
    let session = Arc::new(session);
    let mut recorder = Recorder::default();
    let prompt = format!("{{\"blob\":\"{}\"}}", "x".repeat(2 * 1024 * 1024));
    let turn_session = session.clone();
    let turn = tokio::spawn(async move {
        turn_session
            .turn(TurnRequest::Agentic { prompt }, &mut recorder)
            .await
    });
    wait_for_file(&dir.join("fixture-initialized")).await;
    let pids = wait_for_pids(&dir).await;
    let started = Instant::now();
    let error = tokio::time::timeout(Duration::from_secs(3), turn)
        .await
        .expect("turn stayed bounded")
        .expect("join turn")
        .expect_err("non-reading peer must hit the write deadline");
    assert_eq!(error.code, Refusal::Timeout);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "write deadline was unbounded: {:?}",
        started.elapsed()
    );
    let proof = session.close().await.expect("close after timeout");
    assert_eq!(proof.reason, ReclaimReason::Timeout);
    assert_clean_proof(&proof);
    assert_no_group_members(pids[0]).await;
}

#[tokio::test]
async fn stalled_write_can_be_cancelled_and_reclaims_tree() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("stalled-write");
    let session = short_driver(Duration::from_secs(2))
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone()).with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .expect("open");
    let session = Arc::new(session);
    let mut recorder = Recorder::default();
    let turn_session = session.clone();
    let prompt = format!("{{\"blob\":\"{}\"}}", "x".repeat(2 * 1024 * 1024));
    let turn = tokio::spawn(async move {
        turn_session
            .turn(TurnRequest::Agentic { prompt }, &mut recorder)
            .await
    });
    wait_for_file(&dir.join("fixture-initialized")).await;
    let pids = wait_for_pids(&dir).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    session.cancel().await.expect("cancel stalled write");
    let outcome = turn.await.expect("join").expect("cancelled outcome");
    assert_eq!(outcome.stop, StopReason::Cancelled);
    let proof = session.close().await.expect("close after cancel");
    assert_clean_proof(&proof);
    assert_no_group_members(pids[0]).await;
}

#[tokio::test]
async fn silent_after_receipt_times_out_and_cancels_with_tree_proof() {
    let _lock = lock_env();
    {
        let fixture = Fixture::new();
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let dir = fixture.run_dir("silent-after-receipt");
        let session = DshDriver::default()
            .open(
                &runtime,
                &registry,
                SessionOptions::new(dir.clone())
                    .with_permission_mode(PermissionMode::DenyAll)
                    .with_timeout(Some(Duration::from_millis(250))),
            )
            .await
            .expect("open bounded session");
        let mut recorder = Recorder::default();
        let started = Instant::now();
        let error = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "silent".into(),
                },
                &mut recorder,
            )
            .await
            .expect_err("silent terminal wait must time out");
        assert_eq!(error.code, Refusal::Timeout);
        assert!(started.elapsed() < Duration::from_secs(2));
        let pids = fixture_pids(&dir);
        assert_eq!(prompt_lines(&dir).len(), 1);
        let proof = session.close().await.expect("close");
        assert_clean_proof(&proof);
        assert_no_group_members(pids[0]).await;
    }
    {
        let fixture = Fixture::new();
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let dir = fixture.run_dir("silent-after-receipt");
        let session = short_driver(Duration::from_secs(2))
            .open(
                &runtime,
                &registry,
                SessionOptions::new(dir.clone()).with_permission_mode(PermissionMode::DenyAll),
            )
            .await
            .expect("open");
        let session = Arc::new(session);
        let mut recorder = Recorder::default();
        let turn_session = session.clone();
        let turn = tokio::spawn(async move {
            turn_session
                .turn(
                    TurnRequest::Agentic {
                        prompt: "silent".into(),
                    },
                    &mut recorder,
                )
                .await
        });
        wait_for_file(&dir.join("fixture-prompt-ack")).await;
        let pids = fixture_pids(&dir);
        session.cancel().await.expect("cancel silent peer");
        let outcome = turn.await.expect("join").expect("cancelled outcome");
        assert_eq!(outcome.stop, StopReason::Cancelled);
        let proof = session.close().await.expect("close after cancel");
        assert_clean_proof(&proof);
        assert_no_group_members(pids[0]).await;
    }
}

#[tokio::test]
async fn cancel_between_turns_is_invalid_input() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("ready-before-poll");
    let session = DshDriver::default()
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone()).with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .expect("open");
    assert_eq!(
        session.capabilities(),
        Capabilities {
            streaming: true,
            cancel: true,
            ..Capabilities::default()
        }
    );
    assert!(session.resume_token().is_some());
    assert_eq!(
        session.cancel().await.expect_err("idle cancel").code,
        Refusal::InvalidInput
    );
    let mut recorder = Recorder::default();
    session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".into(),
            },
            &mut recorder,
        )
        .await
        .expect("turn");
    assert_eq!(
        session.cancel().await.expect_err("between turns").code,
        Refusal::InvalidInput
    );
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn early_events_before_matching_receipt_are_ignored() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "early-events").await;
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "early".into(),
            },
            &mut recorder,
        )
        .await
        .expect("early events turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_eq!(
        recorder.frames(),
        vec![TurnFrame::Text {
            delta: "after-receipt".to_owned()
        }]
    );
    assert_eq!(prompt_lines(&dir).len(), 1);
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn mismatched_response_ids_are_protocol_errors() {
    let _lock = lock_env();
    for scenario in ["wrong-response-id", "late-response-id"] {
        let fixture = Fixture::new();
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let (session, _dir) = fixture.open(&registry, &runtime, scenario).await;
        let mut recorder = Recorder::default();
        let error = tokio::time::timeout(
            Duration::from_secs(2),
            session.turn(
                TurnRequest::Agentic {
                    prompt: "trigger".into(),
                },
                &mut recorder,
            ),
        )
        .await
        .unwrap_or_else(|_| panic!("scenario {scenario} exceeded deadline"))
        .expect_err("mismatched response id");
        assert_eq!(error.code, Refusal::ProtocolError, "scenario {scenario}");
        assert_clean_proof(&session.close().await.expect("close"));
    }
}

#[tokio::test]
async fn mismatched_receipt_cannot_complete_turn() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("wrong-receipt");
    let session = DshDriver::default()
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone())
                .with_permission_mode(PermissionMode::DenyAll)
                .with_timeout(Some(Duration::from_millis(250))),
        )
        .await
        .expect("open bounded session");
    let mut recorder = Recorder::default();
    let error = session
        .turn(
            TurnRequest::Agentic {
                prompt: "wrong receipt".into(),
            },
            &mut recorder,
        )
        .await
        .expect_err("a prior-turn receipt must not complete this prompt");
    assert_eq!(error.code, Refusal::Timeout);
    assert!(recorder.frames().is_empty());
    assert_eq!(prompt_lines(&dir).len(), 1);
    let proof = session.close().await.expect("close");
    assert_clean_proof(&proof);
    assert_no_group_members(fixture_pids(&dir)[0]).await;
}

#[tokio::test]
async fn delayed_prior_turn_idle_cannot_complete_the_next_prompt() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("two-turns");
    let session = DshDriver::default()
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone()).with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .expect("open");
    let mut first = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "prompt-one".into(),
            },
            &mut first,
        )
        .await
        .expect("first turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_eq!(
        first.frames(),
        vec![TurnFrame::Text {
            delta: "first-turn".to_owned()
        }]
    );
    let mut second = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "prompt-two".into(),
            },
            &mut second,
        )
        .await
        .expect("second turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_eq!(
        second.frames(),
        vec![TurnFrame::Text {
            delta: "second-turn".to_owned()
        }],
        "a previous turn's trailing status must not complete the next turn"
    );
    let prompts = prompt_lines(&dir);
    assert_eq!(prompts.len(), 2);
    assert!(prompts[0].contains("prompt-one"));
    assert!(prompts[1].contains("prompt-two"));
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn successive_turns_do_not_inherit_pre_receipt_events() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "early-events").await;
    for turn_index in 0..2 {
        let mut recorder = Recorder::default();
        let outcome = session
            .turn(
                TurnRequest::Agentic {
                    prompt: format!("prompt-{turn_index}"),
                },
                &mut recorder,
            )
            .await
            .expect("early turn");
        assert_eq!(outcome.stop, StopReason::EndTurn);
        assert_eq!(
            recorder.frames(),
            vec![TurnFrame::Text {
                delta: "after-receipt".to_owned()
            }],
            "turn {turn_index} consumed another turn's pre-receipt events"
        );
    }
    assert_eq!(prompt_lines(&dir).len(), 2);
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn initialization_notifications_are_not_delivered_to_turn() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "init-events").await;
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".into(),
            },
            &mut recorder,
        )
        .await
        .expect("positive turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_eq!(recorder.frames().len(), 5);
    assert!(
        !recorder.frames().iter().any(|frame| matches!(
            frame,
            TurnFrame::Text { delta } if delta == "init-noise"
        )),
        "initialization event leaked into turn frames"
    );
    assert_eq!(prompt_lines(&dir).len(), 1);
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn sentinel_error_exposes_stable_code_without_peer_diagnostics() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "sentinel-error").await;
    let mut recorder = Recorder::default();
    let error = session
        .turn(
            TurnRequest::Agentic {
                prompt: "trigger".into(),
            },
            &mut recorder,
        )
        .await
        .expect_err("peer error");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert_eq!(error.message, "DSH protocol request failed");
    assert_error_chain_redacted(&error, &["sentinel-secret-token", "/private/host"]);
    assert!(prompt_lines(&dir).is_empty());
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn initialize_rate_limit_rpc_error_classifies_as_upstream_refusal() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, _dir) = fixture.open(&registry, &runtime, "rate-limit-error").await;
    let mut recorder = Recorder::default();
    let error = session
        .turn(
            TurnRequest::Agentic {
                prompt: "trigger".into(),
            },
            &mut recorder,
        )
        .await
        .expect_err("rate limit RPC error must refuse");
    assert_eq!(error.code, Refusal::RateLimited);
    assert!(!error.prompt_dispatched);
    assert_error_chain_redacted(&error, &["sk-live-secret", "/private/host", "API_KEY"]);
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn resume_sends_session_resume_once_and_sanitizes_rejection() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let driver = DshDriver::default();
    assert_eq!(driver.support().resume, CapabilitySupport::Supported);

    let dir = fixture.run_dir("two-turns");
    let session = driver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone()).with_resume(Some("prior-session-token".to_owned())),
        )
        .await
        .expect("open resumed DSH session");
    assert_eq!(
        session.resume_token(),
        Some("prior-session-token".to_owned())
    );
    assert_eq!(
        session.capabilities(),
        Capabilities {
            streaming: true,
            cancel: true,
            resume: true,
            ..Capabilities::default()
        }
    );
    for prompt in ["first", "second"] {
        let mut recorder = Recorder::default();
        let outcome = session
            .turn(
                TurnRequest::Agentic {
                    prompt: prompt.to_owned(),
                },
                &mut recorder,
            )
            .await
            .expect("resumed turn");
        assert_eq!(outcome.stop, StopReason::EndTurn);
    }
    let resume_params: Value = serde_json::from_str(
        &fs::read_to_string(dir.join("fixture-resume.json")).expect("resume params"),
    )
    .expect("resume json");
    assert_eq!(resume_params, json!({ "sessionId": "prior-session-token" }));
    let methods: Vec<String> = fs::read_to_string(dir.join("fixture-methods.log"))
        .expect("methods log")
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        methods,
        vec![
            "initialize",
            "session/resume",
            "session/prompt",
            "session/prompt",
        ]
    );
    let prompts = prompt_lines(&dir);
    assert_eq!(prompts.len(), 2);
    for line in prompts {
        let prompt: Value = serde_json::from_str(&line).expect("prompt json");
        assert_eq!(prompt["params"]["sessionId"], "prior-session-token");
    }
    assert_clean_proof(&session.close().await.expect("close"));

    let reject_dir = fixture.run_dir("reject-resume");
    let error = driver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(reject_dir.clone())
                .with_resume(Some("prior-session-token".to_owned())),
        )
        .await
        .err()
        .expect("rejected session/resume must refuse at open");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert_error_chain_redacted(
        &error,
        &[
            "sentinel-secret-token",
            "/private/host",
            "prior-session-token",
        ],
    );
    assert!(prompt_lines(&reject_dir).is_empty());
}

#[tokio::test]
async fn multi_binding_matches_native_dsh_binding_and_rejects_acp_binding() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let exe = fixture.home.join("bin/dsh");
    let verified = agents_hub::VerifiedRuntime::verify(
        "dsh".to_owned(),
        vec![
            agents_hub::ProfileBinding::new(
                "acp".to_owned(),
                vec![SessionProfile::Agentic],
                Transport::Acp {
                    args: vec!["--profile".to_owned(), "acp".to_owned()],
                },
            ),
            agents_hub::ProfileBinding::new(
                "agentic".to_owned(),
                vec![SessionProfile::Agentic],
                Transport::NativeSdk {
                    sdk: Sdk::Dsh,
                    args: Vec::new(),
                },
            ),
        ],
        None,
        &exe,
    )
    .expect("verified multi-binding dsh");
    let runtime = registry.issue(verified);
    let driver = DshDriver::default();
    let report = driver
        .probe(&runtime, &registry, SessionProfile::Agentic)
        .await
        .expect("probe matches native_sdk binding even when listed second");
    assert_eq!(report.driver, DriverId::Dsh);

    let dir = fixture.run_dir("positive");
    let wrong = driver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone()).with_binding(Some("acp".to_owned())),
        )
        .await
        .map(|_| ())
        .expect_err("explicit acp binding must not open via DshDriver");
    assert_eq!(wrong.code, Refusal::Unsupported);

    let session = driver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone()).with_binding(Some("agentic".to_owned())),
        )
        .await
        .expect("explicit native binding opens via DshDriver");
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn direct_open_rejects_zero_and_misplaced_options_and_enforces_timeout() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let driver = DshDriver::default();
    for options in [
        SessionOptions::new(fixture.run_dir("positive")).with_timeout(Some(Duration::ZERO)),
        SessionOptions::new(fixture.run_dir("positive"))
            .with_profile(SessionProfile::PureReasoning)
            .with_permission_mode(PermissionMode::AllowAll),
    ] {
        let error = driver
            .open(&runtime, &registry, options)
            .await
            .map(|_| ())
            .expect_err("invalid direct DSH option");
        assert_eq!(error.code, Refusal::InvalidInput);
    }
    let dir = fixture.run_dir("silent-after-receipt");
    let session = driver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir).with_timeout(Some(Duration::from_millis(200))),
        )
        .await
        .expect("bounded DSH session");
    let error = session
        .turn(
            TurnRequest::Agentic {
                prompt: "silent".into(),
            },
            &mut Recorder::default(),
        )
        .await
        .expect_err("short DSH timeout");
    assert_eq!(error.code, Refusal::Timeout);
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn direct_open_validates_and_refuses_mcp_before_spawn() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let driver = DshDriver::default();
    let invalid_cases = [
        (
            "resume space",
            SessionOptions::new(PathBuf::new()).with_resume(Some("bad token".to_owned())),
        ),
        (
            "pure reasoning mcp",
            SessionOptions::new(PathBuf::new())
                .with_profile(SessionProfile::PureReasoning)
                .with_mcp_servers(vec![McpServer::new(
                    "probe".to_owned(),
                    McpTransport::Stdio {
                        command: "python3".to_owned(),
                        args: Vec::new(),
                        env_keys: Vec::new(),
                    },
                )]),
        ),
        (
            "one shot resume",
            SessionOptions::new(PathBuf::new())
                .with_profile(SessionProfile::StructuredShot)
                .with_resume(Some("valid-resume-token".to_owned())),
        ),
        (
            "mcp name",
            SessionOptions::new(PathBuf::new()).with_mcp_servers(vec![McpServer::new(
                "Bad".to_owned(),
                McpTransport::Http {
                    url: "https://example.test/mcp".to_owned(),
                    header_env_keys: Vec::new(),
                },
            )]),
        ),
        (
            "mcp env key",
            SessionOptions::new(PathBuf::new()).with_mcp_servers(vec![McpServer::new(
                "probe".to_owned(),
                McpTransport::Stdio {
                    command: "python3".to_owned(),
                    args: Vec::new(),
                    env_keys: vec!["PATH".to_owned()],
                },
            )]),
        ),
    ];
    for (label, options) in invalid_cases {
        let dir = fixture.run_dir("positive");
        let error = driver
            .open(&runtime, &registry, options.with_cwd(dir.clone()))
            .await
            .map(|_| ())
            .expect_err(label);
        assert_eq!(error.code, Refusal::InvalidInput, "{label}");
        assert!(!error.message.contains("bad token"), "{label}");
        assert!(!error.message.contains("PATH"), "{label}");
        assert!(!dir.join("fixture-args.json").exists(), "{label} spawned");
    }
    for (label, server) in [
        (
            "stdio",
            McpServer::new(
                "probe".to_owned(),
                McpTransport::Stdio {
                    command: "python3".to_owned(),
                    args: Vec::new(),
                    env_keys: Vec::new(),
                },
            ),
        ),
        (
            "http",
            McpServer::new(
                "remote".to_owned(),
                McpTransport::Http {
                    url: "https://example.test/mcp".to_owned(),
                    header_env_keys: Vec::new(),
                },
            ),
        ),
    ] {
        let dir = fixture.run_dir("positive");
        let error = driver
            .open(
                &runtime,
                &registry,
                SessionOptions::new(dir.clone()).with_mcp_servers(vec![server]),
            )
            .await
            .map(|_| ())
            .expect_err(label);
        assert_eq!(error.code, Refusal::Unsupported, "{label}: {error}");
        assert_error_chain_redacted(&error, &["example.test", "python3"]);
        assert!(!dir.join("fixture-args.json").exists(), "{label} spawned");
        assert!(!dir.join("fixture-pids").exists(), "{label} spawned");
    }
}

#[tokio::test]
async fn list_models_lists_default_destination_via_dsh_catalog_binding() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let witness = fixture.track_dump_attempts();
    let bindings = vec![agents_hub::ProfileBinding::new(
        "agentic".to_owned(),
        vec![SessionProfile::Agentic],
        Transport::NativeSdk {
            sdk: Sdk::Dsh,
            args: Vec::new(),
        },
    )];
    let verified = agents_hub::VerifiedRuntime::verify(
        "dsh".to_owned(),
        bindings,
        Some(agents_hub::CatalogBinding::new(
            "agentic".to_owned(),
            agents_hub::CatalogSource::DshDumpConfig,
        )),
        &fixture.home.join("bin/dsh"),
    )
    .expect("verified dsh catalog runtime");
    let hub = agents_hub::AgentsHub::new().with_cwd(fixture.home.clone());
    let runtime = hub.registry().issue(verified);
    let catalog = hub
        .list_models(&runtime)
        .await
        .expect("dsh default catalog");
    assert_eq!(catalog.source, agents_hub::CatalogSource::DshDumpConfig);
    assert_eq!(catalog.harness_id, "dsh");
    assert_eq!(
        catalog.default_provider.as_deref(),
        Some("deepseek-official")
    );
    assert_eq!(catalog.default_model.as_deref(), Some("deepseek-flash"));
    assert_eq!(
        catalog.providers,
        vec![
            agents_hub::ProviderInfo::new(
                "deepseek-official".to_owned(),
                vec![
                    agents_hub::ModelInfo::new("deepseek-flash".to_owned(), None, None)
                        .with_is_default(true)
                ],
            )
            .with_is_default(true)
            .with_can_edit(true)
        ]
    );
    fixture.assert_dump_attempts_removed(&witness);
}

#[tokio::test]
async fn pure_reasoning_and_missing_runtime_refuse_without_disturbing_session() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, _) = fixture.open(&registry, &runtime, "positive").await;
    assert_eq!(
        session.attest().await.expect_err("attestation").code,
        Refusal::Unsupported
    );
    let pure = agents_hub::PureReasoning::new(
        agents_hub::Destination::new(
            "p".to_owned(),
            "m".to_owned(),
            "openai-completions".to_owned(),
            "http://127.0.0.1/v1".to_owned(),
        ),
        "{}".into(),
        json!({"type": "object"}),
    )
    .expect("pure");
    let mut recorder = Recorder::default();
    assert_eq!(
        session
            .turn(TurnRequest::PureReasoning(pure), &mut recorder)
            .await
            .expect_err("pure")
            .code,
        Refusal::Unsupported
    );
    assert_eq!(
        session
            .turn(
                TurnRequest::Agentic {
                    prompt: "alive".into()
                },
                &mut recorder
            )
            .await
            .expect("alive")
            .stop,
        StopReason::EndTurn
    );
    session.close().await.expect("close");
    let error = match DshDriver::default()
        .open(
            &RuntimeHandle::mint(),
            &registry,
            SessionOptions::new(fixture.home.clone()).with_permission_mode(PermissionMode::DenyAll),
        )
        .await
    {
        Ok(_) => panic!("unknown runtime opened"),
        Err(error) => error,
    };
    assert_eq!(error.code, Refusal::UnknownRuntime);
}

#[tokio::test]
async fn prompt_dispatched_tracks_prompt_send_boundary() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, _dir) = fixture
        .open(&registry, &runtime, "wrong-prompt-shape")
        .await;
    let mut recorder = Recorder::default();
    let preflight = session
        .turn(
            TurnRequest::StructuredShot(agents_hub::StructuredShotTask::new(
                "unsupported".to_owned(),
                json!({"type": "object"}),
            )),
            &mut recorder,
        )
        .await
        .expect_err("structured shot is unsupported");
    assert_eq!(preflight.code, Refusal::Unsupported);
    assert!(!preflight.prompt_dispatched);
    let error = session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect_err("bad prompt receipt refuses");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert!(error.prompt_dispatched);
    let _ = session.close().await;
}

#[tokio::test]
async fn multimodal_turn_wires_dsh_inline_images_and_refuses_file_refs() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "positive").await;
    let png = dir.join("shot.png");
    fs::write(&png, b"\x89PNG\r\n\x1a\nfixture").expect("write png");
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::multimodal([
                ContentBlock::text("look"),
                ContentBlock::image_base64("image/png", "AAAA"),
                ContentBlock::image_path(png.to_string_lossy().into_owned()),
            ]),
            &mut recorder,
        )
        .await
        .expect("multimodal DSH turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let lines = prompt_lines(&dir);
    assert_eq!(lines.len(), 1);
    let value: Value = serde_json::from_str(&lines[0]).expect("prompt json");
    let blocks = value
        .pointer("/params/contentBlocks")
        .and_then(Value::as_array)
        .expect("contentBlocks array");
    assert_eq!(
        blocks,
        &vec![
            json!({"type": "text", "text": "look"}),
            json!({"type": "image", "data": "AAAA", "mimeType": "image/png"}),
            json!({"type": "image", "data": "iVBORw0KGgpmaXh0dXJl", "mimeType": "image/png"}),
        ]
    );

    let refused = session
        .turn(
            TurnRequest::multimodal([ContentBlock::file_ref("notes.txt", None)]),
            &mut recorder,
        )
        .await
        .expect_err("file references are refused before send");
    assert_eq!(refused.code, Refusal::Unsupported);
    assert!(!refused.prompt_dispatched);
    assert_eq!(prompt_lines(&dir).len(), 1);
    let _ = session.close().await;
}

#[tokio::test]
async fn steer_splices_inbox_mid_turn_on_dsh() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "steer-active").await;
    let session = Arc::new(session);
    let turn_session = Arc::clone(&session);
    let turn = tokio::spawn(async move {
        let mut recorder = Recorder::default();
        let outcome = turn_session
            .turn(TurnRequest::agentic("first"), &mut recorder)
            .await;
        (outcome, recorder.frames())
    });
    wait_for_file(&dir.join("fixture-prompt-received")).await;
    session
        .steer("redirect".to_owned())
        .await
        .expect("steer delivered");
    let (outcome, frames) = turn.await.expect("join turn");
    assert_eq!(
        outcome.expect("steered turn completes").stop,
        StopReason::EndTurn
    );
    assert!(frames.contains(&TurnFrame::Text {
        delta: "steered".to_owned()
    }));
    let prompts = prompt_lines(&dir);
    assert_eq!(prompts.len(), 2);
    let steer: Value = serde_json::from_str(&prompts[1]).expect("steer prompt json");
    assert_eq!(
        steer
            .pointer("/params/contentBlocks/0/text")
            .and_then(Value::as_str),
        Some("redirect")
    );
    let _ = session.close().await;
}

#[tokio::test]
async fn dropped_turn_after_prompt_dispatch_closes_handle_and_reclaims_tree() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture
        .open(&registry, &runtime, "silent-after-receipt")
        .await;
    let mut recorder = Recorder::default();
    let marker = dir.join("fixture-prompt-ack");
    {
        let turn = session.turn(
            TurnRequest::Agentic {
                prompt: "drop".to_owned(),
            },
            &mut recorder,
        );
        tokio::pin!(turn);
        tokio::select! {
            result = &mut turn => panic!("turn must stay pending until dropped: {result:?}"),
            () = wait_for_file(&marker) => {}
        }
    }
    assert!(session.prompt_dispatched());
    let error = session
        .turn(
            TurnRequest::Agentic {
                prompt: "again".to_owned(),
            },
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
    let pids = fixture_pids(&dir);
    let proof = session.close().await.expect("close");
    assert_clean_proof(&proof);
    assert_no_group_members(pids[0]).await;
}
