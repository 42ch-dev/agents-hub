#![cfg(unix)]

mod common;

use common::{Recorder, read_env_kv, write_executable};

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use agents_hub::discovery::Discovery;
use agents_hub::{
    Driver, OmpStructuredShotDriver, Refusal, RuntimeHandle, RuntimeRegistry, Session,
    SessionOptions, SessionProfile, StopReason, StructuredShotTask, TurnRequest, VerifiedRuntime,
};
use serde_json::json;
use tempfile::TempDir;

const SPAWN_SCRIPT: &str = r#"#!/bin/sh
printf spawned > spawned
exit 0
"#;
const ENV_SCRIPT: &str = r#"#!/bin/sh
case " $* " in
    *" --version "*) env > "$0.probe-env"; exit 0 ;;
esac
env > "$0.turn-env"
cat >/dev/null
printf '%s\n' '{"type":"tool_execution_end","toolName":"yield","isError":false,"result":{"details":{"status":"success","data":{"answer":42}}}}' '{"type":"agent_end"}'
"#;
const ENV_CHILD_TEST: &str = "probe_and_turn_environment_child";
const SESSION_ENV_KEY: &str = "OMP_SHOT_SESSION_ENV_CANARY";
const SESSION_ENV_VALUE: &str = "structured-shot-env-canary-value";
const HOST_HOME: &str = "/host/home-canary";
const PRESERVED_ENV_KEYS: &[&str] = &[
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "XDG_RUNTIME_DIR",
    "OMP_AGENT_DIR",
    "PI_CODING_AGENT_DIR",
    "OMP_PROFILE",
    "PI_CONFIG_DIR",
];
const CALLER_ENV_KEYS: &[&str] = &[
    "OPENAI_API_KEY",
    "STEPFUN_CN_API_KEY",
    "DEEPSEEK_API_KEY",
    "MINIMAX_API_KEY",
    "UNRELATED_TOKEN",
    "GITHUB_PAT",
];

struct Fixture {
    _root: TempDir,
    executable: PathBuf,
    caller: PathBuf,
    runtime: RuntimeHandle,
    registry: RuntimeRegistry,
}

impl Fixture {
    fn new(script: &str) -> Self {
        let root = tempfile::tempdir().expect("fixture root");
        let bin = root.path().join("bin");
        fs::create_dir_all(&bin).expect("fixture bin");
        let executable = bin.join("omp");
        write_executable(&executable, script);

        let manifest = Discovery::builtin_manifest().expect("builtin manifest");
        let entry = manifest
            .entries
            .iter()
            .find(|entry| entry.id == "omp")
            .expect("omp manifest entry")
            .clone();
        let verified =
            VerifiedRuntime::verify(entry.id, entry.bindings, entry.catalog, &executable)
                .expect("verify fixture runtime");
        let registry = RuntimeRegistry::new();
        let runtime = registry.issue(verified);
        let caller = root.path().join("caller");
        fs::create_dir_all(&caller).expect("fixture caller");
        Self {
            _root: root,
            executable,
            caller,
            runtime,
            registry,
        }
    }

    async fn open(&self) -> Box<dyn Session> {
        OmpStructuredShotDriver::new()
            .open(
                &self.runtime,
                &self.registry,
                SessionOptions::new(self.caller.clone())
                    .with_profile(SessionProfile::StructuredShot),
            )
            .await
            .expect("open direct StructuredShot session")
    }
}

fn request(_deadline: Option<Duration>) -> TurnRequest {
    TurnRequest::StructuredShot(StructuredShotTask::new(
        "deterministic prompt".to_owned(),
        json!({"type": "object"}),
    ))
}

fn sidecar(executable: &Path, suffix: &str) -> PathBuf {
    let mut path = executable.as_os_str().to_owned();
    path.push(suffix);
    PathBuf::from(path)
}

fn assert_host_auth_environment(path: &Path) {
    let env = read_env_kv(path);
    for key in PRESERVED_ENV_KEYS {
        let expected = format!("/host/{key}-canary");
        assert_eq!(
            env.get(*key).map(String::as_str),
            Some(expected.as_str()),
            "host-auth child dropped {key}: {env:?}"
        );
    }
    for key in CALLER_ENV_KEYS {
        assert_eq!(
            env.get(*key).map(String::as_str),
            Some(format!("secret-{key}-canary").as_str()),
            "host-auth child rewrote unrelated caller variable {key}: {env:?}"
        );
    }
    assert_eq!(
        env.get("HOME").map(String::as_str),
        Some(HOST_HOME),
        "host-auth child must preserve ambient HOME"
    );
}

async fn assert_environment_inherited_unchanged() {
    let fixture = Fixture::new(ENV_SCRIPT);
    let driver = OmpStructuredShotDriver::new();
    driver
        .probe(
            &fixture.runtime,
            &fixture.registry,
            SessionProfile::StructuredShot,
        )
        .await
        .expect("probe host-auth environment");
    assert_host_auth_environment(&sidecar(&fixture.executable, ".probe-env"));

    let session = fixture.open().await;
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(request(None), &mut recorder)
        .await
        .expect("host-auth turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_host_auth_environment(&sidecar(&fixture.executable, ".turn-env"));
    session.close().await.expect("close host-auth session");
}

#[test]
fn probe_and_turn_preserve_host_auth_env_and_inherit_unrelated_caller_env() {
    let mut command = Command::new(std::env::current_exe().expect("current test executable"));
    command
        .args(["--exact", ENV_CHILD_TEST, "--nocapture"])
        .env("OMP_STRUCTURED_SHOT_ENV_CHILD", "1")
        .env("HOME", HOST_HOME);
    for key in PRESERVED_ENV_KEYS {
        command.env(key, format!("/host/{key}-canary"));
    }
    for key in CALLER_ENV_KEYS {
        command.env(key, format!("secret-{key}-canary"));
    }
    let output = command
        .output()
        .expect("run host-auth environment child test");
    assert!(
        output.status.success(),
        "environment child failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn probe_and_turn_environment_child() {
    if std::env::var_os("OMP_STRUCTURED_SHOT_ENV_CHILD").is_none() {
        return;
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("environment child runtime")
        .block_on(assert_environment_inherited_unchanged());
}

#[tokio::test]
async fn session_env_overlay_reaches_every_turn_child_and_stays_redacted() {
    let fixture = Fixture::new(ENV_SCRIPT);
    let options = SessionOptions::new(fixture.caller.clone())
        .with_profile(SessionProfile::StructuredShot)
        .with_env(vec![(
            SESSION_ENV_KEY.to_owned(),
            SESSION_ENV_VALUE.to_owned(),
        )]);
    assert!(!format!("{options:?}").contains(SESSION_ENV_VALUE));
    let session = OmpStructuredShotDriver::new()
        .open(&fixture.runtime, &fixture.registry, options)
        .await
        .expect("open StructuredShot session with session env");
    let turn_env = sidecar(&fixture.executable, ".turn-env");
    for turn in 1..=2 {
        let _ = fs::remove_file(&turn_env);
        let mut recorder = Recorder::default();
        let outcome = session
            .turn(request(None), &mut recorder)
            .await
            .expect("session env turn");
        assert_eq!(outcome.stop, StopReason::EndTurn);
        let env = read_env_kv(&turn_env);
        assert_eq!(
            env.get(SESSION_ENV_KEY).map(String::as_str),
            Some(SESSION_ENV_VALUE),
            "turn {turn} child missing session env overlay"
        );
    }
    session.close().await.expect("close session env session");

    let error = OmpStructuredShotDriver::new()
        .open(
            &fixture.runtime,
            &fixture.registry,
            SessionOptions::new(fixture.caller.clone())
                .with_profile(SessionProfile::StructuredShot)
                .with_env(vec![(
                    SESSION_ENV_KEY.to_owned(),
                    format!("{SESSION_ENV_VALUE}\0"),
                )]),
        )
        .await
        .err()
        .expect("invalid env overlay must be refused");
    assert_eq!(error.code, Refusal::InvalidInput);
    assert!(!format!("{error:?}").contains(SESSION_ENV_VALUE));
}

#[tokio::test]
async fn direct_sessions_reject_zero_session_timeout_before_spawn() {
    let fixture = Fixture::new(SPAWN_SCRIPT);
    let error = OmpStructuredShotDriver::new()
        .open(
            &fixture.runtime,
            &fixture.registry,
            SessionOptions::new(fixture.caller.clone())
                .with_profile(SessionProfile::StructuredShot)
                .with_timeout(Some(Duration::ZERO)),
        )
        .await
        .err()
        .expect("zero session timeout must be refused");
    assert_eq!(error.code, Refusal::InvalidInput);
    assert!(!fixture.caller.join("spawned").exists());
}

#[tokio::test]
async fn large_prompt_and_stdout_do_not_deadlock() {
    // Emit >128 KiB of NDJSON noise before reading stdin; sequential write-then-read
    // deadlocks once both OS pipe buffers fill.
    let noise_script = r#"#!/bin/sh
pad=$(printf '%0*d' 2048 0)
i=0
while [ "$i" -lt 80 ]; do
  printf '{"type":"message_update","pad":"%s"}\n' "$pad"
  i=$((i + 1))
done
cat >/dev/null
printf '%s\n' '{"type":"tool_execution_end","toolName":"yield","isError":false,"result":{"details":{"status":"success","data":{"ok":true}}}}' '{"type":"agent_end"}'
"#;
    let fixture = Fixture::new(noise_script);
    let session = fixture.open().await;
    let mut recorder = Recorder::default();
    let large_prompt = "x".repeat(160 * 1024);
    let outcome = tokio::time::timeout(
        Duration::from_secs(10),
        session.turn(
            TurnRequest::StructuredShot(StructuredShotTask::new(
                large_prompt,
                json!({"type": "object"}),
            )),
            &mut recorder,
        ),
    )
    .await
    .expect("large bidirectional prompt/stdout must not deadlock")
    .expect("turn outcome");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    session.close().await.expect("close");
}
