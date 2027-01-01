#![cfg(unix)]
// Tests serialize fixture processes and environment mutations with process-wide locks.
#![allow(clippy::await_holding_lock)]

mod common;

use common::{
    ApprovalReply, Recorder, ScriptedApprovalHandler, assert_clean_proof, current_uid,
    discover_verified, fixture_lock, group_members, install_fixture, lock_env, probe_env_for,
    read_pids_in, setup_fixture_home, write_rc,
};

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use agents_hub::discovery::{Discovered, Discovery, ProbeEnv};
use agents_hub::manifest::Manifest;
use agents_hub::{
    AcpDriver, AgentsHub, ApprovalDecision, ApprovalHandler, ClaudeDriver, CodexDriver,
    ContentBlock, Driver, ModelSelection, PermissionMode, PiRpcDriver, PiRpcSession, Refusal,
    Refused, RuntimeHandle, RuntimeRegistry, Session, SessionOptions, SessionProfile, StopReason,
    StructuredShotTask, TurnRequest, VerifiedRuntime,
};
use agents_hub_dev::supervise::{AbortObservation, Cleanup, ReclaimReason, TreeExit};
use serde_json::json;
use tempfile::TempDir;

/// Kills a leaked fixture process group when an assertion fails before reclaim.
struct KillGroup(u32);

impl Drop for KillGroup {
    fn drop(&mut self) {
        let _ = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(format!("kill -KILL -- -{} 2>/dev/null || true", self.0))
            .status();
    }
}

async fn wait_for_frames(recorder: &Recorder, count: usize) {
    for _ in 0..1000 {
        if recorder.frames().len() >= count {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("recorder never saw {count} frame(s)");
}

// ---------------------------------------------------------------------------
// Pi RPC
// ---------------------------------------------------------------------------

struct PiFixture {
    _root: TempDir,
    home: PathBuf,
    run_counter: Mutex<u32>,
}

impl PiFixture {
    fn new() -> Self {
        let (root, home) = setup_fixture_home("pi", env!("CARGO_BIN_EXE_pi-rpc-fixture"));
        Self {
            _root: root,
            home,
            run_counter: Mutex::new(0),
        }
    }

    fn env(&self) -> ProbeEnv {
        probe_env_for(&self.home)
    }

    async fn discover(&self, registry: &RuntimeRegistry) -> RuntimeHandle {
        discover_verified(
            r#"{"version":2,"entries":[{"id":"pi","command":"pi","bindings":[{"id":"agentic","profiles":["agentic"],"transport":{"rpc":{"protocol":"pi-rpc"}}}],"catalog":{"binding":"agentic","source":"pi_rpc_available_models"}}]}"#,
            &self.env(),
            registry,
        )
        .await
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
        dir
    }

    async fn open_in(
        &self,
        driver: PiRpcDriver,
        registry: &RuntimeRegistry,
        runtime: &RuntimeHandle,
        dir: PathBuf,
    ) -> Result<Box<dyn Session>, Refused> {
        driver
            .open(
                runtime,
                registry,
                SessionOptions::new(dir).with_permission_mode(PermissionMode::DenyAll),
            )
            .await
    }

    async fn open(
        &self,
        registry: &RuntimeRegistry,
        runtime: &RuntimeHandle,
        scenario: &str,
    ) -> (Box<dyn Session>, PathBuf) {
        let dir = self.run_dir(scenario);
        let session = self
            .open_in(PiRpcDriver::new(), registry, runtime, dir.clone())
            .await
            .expect("open pi RPC session");
        (session, dir)
    }
}

fn install_pi_script(fixture: &PiFixture, script: &str) {
    let program = fixture.home.join("bin/pi");
    let _ = fs::remove_file(&program);
    fs::write(&program, script).expect("write pi script");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("script mode");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pi_rpc_fast_exit_close_returns_within_budget() {
    let fixture = PiFixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    for attempt in 0..128 {
        let dir = fixture.run_dir("fast-exit");
        let session = fixture
            .open_in(PiRpcDriver::new(), &registry, &runtime, dir)
            .await
            .unwrap_or_else(|error| panic!("open fast-exit session {attempt}: {error:?}"));
        let proof = tokio::time::timeout(Duration::from_secs(2), session.close())
            .await
            .unwrap_or_else(|_| panic!("fast-exit close hung on attempt {attempt}"))
            .expect("fast-exit close proof");
        assert_clean_proof(&proof);
    }
}

#[tokio::test]
async fn pi_rpc_late_abort_response_does_not_poison_next_rpc() {
    let fixture = PiFixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, _dir) = fixture
        .open(&registry, &runtime, "stale-abort-after-turn")
        .await;
    let session_arc: Arc<dyn Session> = Arc::from(session);
    let recorder = Recorder::default();
    let turn_task = tokio::spawn({
        let session = Arc::clone(&session_arc);
        let mut recorder = recorder.clone();
        async move {
            session
                .turn(
                    TurnRequest::Agentic {
                        prompt: "cancel me".to_owned(),
                    },
                    &mut recorder,
                )
                .await
        }
    });
    wait_for_frames(&recorder, 1).await;
    session_arc.cancel().await.expect("cancel turn");
    let outcome = tokio::time::timeout(Duration::from_secs(3), turn_task)
        .await
        .expect("turn joins")
        .expect("turn task")
        .expect("cancelled turn");
    assert_eq!(outcome.stop, StopReason::Cancelled);
    let pi = session_arc
        .as_any()
        .downcast_ref::<PiRpcSession>()
        .expect("pi rpc session");
    let model = pi
        .set_model(&ModelSelection::new("next-model").with_provider(Some("other".to_owned())))
        .await;
    let _ = session_arc.close().await;
    model.expect("late abort response must not poison the next RPC");
}

#[tokio::test]
async fn pi_rpc_late_steer_response_does_not_poison_next_rpc() {
    let fixture = PiFixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "late-steer-reply").await;
    let session_arc: Arc<dyn Session> = Arc::from(session);
    let recorder = Recorder::default();
    let turn_task = tokio::spawn({
        let session = Arc::clone(&session_arc);
        let mut recorder = recorder.clone();
        async move {
            session
                .turn(
                    TurnRequest::Agentic {
                        prompt: "steer me".to_owned(),
                    },
                    &mut recorder,
                )
                .await
        }
    });
    wait_for_frames(&recorder, 1).await;
    let steer_task = tokio::spawn({
        let session = Arc::clone(&session_arc);
        async move { session.steer("redirect".to_owned()).await }
    });
    common::wait_for_file(&dir.join("fixture-steers.log")).await;
    session_arc.cancel().await.expect("cancel turn 1");
    let outcome = tokio::time::timeout(Duration::from_secs(3), turn_task)
        .await
        .expect("turn joins")
        .expect("turn task")
        .expect("cancelled turn");
    assert_eq!(outcome.stop, StopReason::Cancelled);
    let _ = tokio::time::timeout(Duration::from_secs(3), steer_task).await;
    let pi = session_arc
        .as_any()
        .downcast_ref::<PiRpcSession>()
        .expect("pi rpc session");
    let model = pi
        .set_model(&ModelSelection::new("next-model").with_provider(Some("other".to_owned())))
        .await;
    let _ = session_arc.close().await;
    model.expect("late steer response must not poison the next RPC");
}

#[tokio::test]
async fn pi_rpc_switch_session_updates_resume_token() {
    let fixture = PiFixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("positive");
    let session = fixture
        .open_in(
            PiRpcDriver::new().with_persistent_sessions(true),
            &registry,
            &runtime,
            dir,
        )
        .await
        .expect("open persistent pi session");
    assert_eq!(session.resume_token(), Some("fixture".to_owned()));
    let pi = session
        .as_any()
        .downcast_ref::<PiRpcSession>()
        .expect("pi rpc session");
    pi.switch_session("switched-session-2")
        .await
        .expect("switch_session");
    let token = session.resume_token();
    let _ = session.close().await;
    assert_eq!(token, Some("switched-session-2".to_owned()));
}

#[tokio::test]
async fn pi_rpc_stderr_auth_vocabulary_maps_to_host_auth_unavailable() {
    let _lock = lock_env();
    let markers = [
        ("unauthorized", "Unauthorized: API key rejected"),
        ("invalid api key", "provider returned invalid api key"),
        ("missing api key", "missing api key for model"),
        ("authentication failed", "authentication failed"),
        ("/login", "run pi /login to authenticate"),
    ];
    let fixture = PiFixture::new();
    for (label, text) in markers {
        install_pi_script(
            &fixture,
            &format!("#!/bin/sh\nprintf '{text}\\n' >&2\nexit 1\n"),
        );
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let dir = fixture.run_dir("positive");
        let error = fixture
            .open_in(PiRpcDriver::new(), &registry, &runtime, dir)
            .await
            .err()
            .unwrap_or_else(|| panic!("stderr marker `{label}` must refuse open"));
        assert_eq!(error.code, Refusal::HostAuthUnavailable, "stderr `{label}`");
    }
}

#[tokio::test]
async fn pi_rpc_rpc_frame_auth_vocabulary_maps_to_host_auth_unavailable() {
    let fixture = PiFixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    for (scenario, label) in [
        ("auth-frame-unauthorized", "unauthorized"),
        ("auth-frame-invalid-api-key", "invalid api key"),
        ("auth-frame-missing-api-key", "missing api key"),
        ("auth-frame-authentication-failed", "authentication failed"),
        ("auth-frame-login", "/login"),
    ] {
        let dir = fixture.run_dir(scenario);
        let error = fixture
            .open_in(PiRpcDriver::new(), &registry, &runtime, dir)
            .await
            .err()
            .unwrap_or_else(|| panic!("RPC marker `{label}` must refuse open"));
        assert_eq!(
            error.code,
            Refusal::HostAuthUnavailable,
            "RPC frame `{label}`"
        );
    }
}

// ---------------------------------------------------------------------------
// Claude
// ---------------------------------------------------------------------------

struct ClaudeFixture {
    _root: TempDir,
    home: PathBuf,
    run_counter: Mutex<u32>,
}

impl ClaudeFixture {
    fn new() -> Self {
        let (root, home) = setup_fixture_home("claude", env!("CARGO_BIN_EXE_claude-fixture"));
        Self {
            _root: root,
            home,
            run_counter: Mutex::new(0),
        }
    }

    fn env(&self) -> ProbeEnv {
        probe_env_for(&self.home)
    }

    async fn discover(&self, registry: &RuntimeRegistry) -> RuntimeHandle {
        discover_verified(
            r#"{"version":2,"entries":[{"id":"claude","command":"claude","bindings":[{"id":"main","profiles":["agentic","structured_shot"],"transport":{"native_sdk":{"sdk":"claude"}}}]}]}"#,
            &self.env(),
            registry,
        )
        .await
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
        dir
    }

    async fn open_structured_shot(
        &self,
        registry: &RuntimeRegistry,
        runtime: &RuntimeHandle,
        dir: PathBuf,
    ) -> Box<dyn Session> {
        ClaudeDriver
            .open(
                runtime,
                registry,
                SessionOptions::new(dir)
                    .with_profile(SessionProfile::StructuredShot)
                    .with_permission_mode(PermissionMode::DenyAll),
            )
            .await
            .expect("open claude structured shot session")
    }
}

fn structured_task() -> TurnRequest {
    TurnRequest::StructuredShot(StructuredShotTask::new(
        "compute answer".to_owned(),
        json!({"type": "object"}),
    ))
}

fn claude_pids(dir: &Path) -> Vec<u32> {
    read_pids_in(&dir.join("fixture-pids"))
}

#[tokio::test]
async fn claude_structured_shot_two_turns_reclaim_independently() {
    let _lock = lock_env();
    let fixture = ClaudeFixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("structured-shot");
    let session = fixture
        .open_structured_shot(&registry, &runtime, dir.clone())
        .await;
    let mut recorder = Recorder::default();
    let first = session
        .turn(structured_task(), &mut recorder)
        .await
        .expect("structured shot turn 1");
    assert_eq!(first.stop, StopReason::EndTurn);
    let leader_one = claude_pids(&dir)[0];
    assert!(
        group_members(leader_one).is_empty(),
        "round 1 fixture process survived turn reclaim"
    );

    let second = session
        .turn(structured_task(), &mut recorder)
        .await
        .expect("structured shot turn 2");
    assert_eq!(second.stop, StopReason::EndTurn);
    let pids = claude_pids(&dir);
    let leader_two = pids[0];
    assert_ne!(leader_one, leader_two, "round 2 must spawn a fresh fixture");
    let _kill_guard = KillGroup(leader_two);
    let round_two_alive = group_members(leader_two);
    let proof = session.close().await.expect("close after round 2");
    assert!(
        round_two_alive.is_empty(),
        "round 2 fixture process was not reclaimed at turn end: {round_two_alive:?}"
    );
    assert_eq!(
        proof.pgid,
        Some(leader_two),
        "close must return the second round's real reclaim proof"
    );
    assert_clean_proof(&proof);
    assert!(group_members(leader_two).is_empty());
}

#[tokio::test]
async fn claude_structured_shot_revalidates_runtime_each_round() {
    let _lock = lock_env();
    let fixture = ClaudeFixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("structured-shot");
    let session = fixture
        .open_structured_shot(&registry, &runtime, dir.clone())
        .await;
    let mut recorder = Recorder::default();
    session
        .turn(structured_task(), &mut recorder)
        .await
        .expect("structured shot turn 1");
    let leader_one = claude_pids(&dir)[0];
    registry.invalidate(&runtime);
    let second = session.turn(structured_task(), &mut recorder).await;
    let kill_guard = if second.is_ok() {
        let pids = claude_pids(&dir);
        (pids.first().copied() != Some(leader_one)).then(|| KillGroup(pids[0]))
    } else {
        None
    };
    let _ = session.close().await;
    let _ = &kill_guard;
    let error = second.expect_err("round 2 spawn after invalidation must be refused");
    assert_eq!(
        error.code,
        Refusal::UnknownRuntime,
        "invalidated runtime must be revalidated before round 2 spawn"
    );
}

#[tokio::test]
async fn claude_structured_shot_max_turns_without_output_is_protocol_error() {
    let _lock = lock_env();
    let fixture = ClaudeFixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("structured-shot-max-turns");
    let session = fixture.open_structured_shot(&registry, &runtime, dir).await;
    let mut recorder = Recorder::default();
    let result = session.turn(structured_task(), &mut recorder).await;
    let proof = session.close().await.expect("close max turns session");
    assert_clean_proof(&proof);
    let error = result.expect_err("max turns without structured_output must refuse");
    assert_eq!(error.code, Refusal::ProtocolError);
}

// ---------------------------------------------------------------------------
// OMP StructuredShot
// ---------------------------------------------------------------------------

struct OmpShotFixture {
    _root: TempDir,
    hub: AgentsHub,
    runtime: RuntimeHandle,
    run_counter: Mutex<u32>,
}

impl OmpShotFixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("fixture root");
        let bin = root.path().join("bin");
        fs::create_dir_all(&bin).expect("fixture bin");
        let executable = bin.join("omp");
        install_fixture(
            env!("CARGO_BIN_EXE_omp-structured-shot-fixture"),
            &executable,
        );
        let manifest = Discovery::builtin_manifest().expect("built-in manifest");
        let entry = manifest
            .entries
            .iter()
            .find(|entry| entry.id == "omp")
            .expect("omp manifest entry")
            .clone();
        let verified = VerifiedRuntime::verify(
            entry.id.clone(),
            entry.bindings.clone(),
            entry.catalog.clone(),
            &executable,
        )
        .expect("verify fixture runtime");
        let hub = AgentsHub::new().with_cwd(root.path());
        let runtime = hub.registry().issue(verified);
        Self {
            _root: root,
            hub,
            runtime,
            run_counter: Mutex::new(0),
        }
    }

    fn caller(&self, scenario: &str) -> PathBuf {
        let index = {
            let mut counter = self.run_counter.lock().expect("fixture counter");
            *counter += 1;
            *counter
        };
        let dir = self._root.path().join(format!("caller-{index}-{scenario}"));
        fs::create_dir_all(&dir).expect("fixture caller");
        fs::write(dir.join("fixture-scenario"), scenario).expect("fixture scenario");
        fs::canonicalize(dir).expect("canonical caller")
    }

    async fn open(&self, caller: &Path) -> Box<dyn Session> {
        self.hub
            .open_session(
                &self.runtime,
                SessionOptions::new(caller.to_path_buf())
                    .with_profile(SessionProfile::StructuredShot),
            )
            .await
            .expect("open StructuredShot session")
    }
}

#[tokio::test]
async fn omp_structured_shot_revalidates_runtime_each_round() {
    let fixture = OmpShotFixture::new();
    let caller = fixture.caller("success");
    let session = fixture.open(&caller).await;
    let mut recorder = Recorder::default();
    session
        .turn(structured_task(), &mut recorder)
        .await
        .expect("structured shot turn 1");
    fixture.hub.registry().invalidate(&fixture.runtime);
    let second = session.turn(structured_task(), &mut recorder).await;
    let _ = session.close().await;
    let error = second.expect_err("round 2 spawn after invalidation must be refused");
    assert_eq!(error.code, Refusal::UnknownRuntime);
}

// ---------------------------------------------------------------------------
// Codex
// ---------------------------------------------------------------------------

struct CodexFixture {
    _root: TempDir,
    home: PathBuf,
}

impl CodexFixture {
    fn new() -> Self {
        let (root, home) =
            setup_fixture_home("codex", env!("CARGO_BIN_EXE_codex-app-server-fixture"));
        Self { _root: root, home }
    }

    fn env(&self) -> ProbeEnv {
        probe_env_for(&self.home)
    }

    async fn discover(&self, registry: &RuntimeRegistry) -> RuntimeHandle {
        discover_verified(
            r#"{"version":2,"entries":[{"id":"codex","command":"codex","bindings":[{"id":"agentic","profiles":["agentic","structured_shot"],"transport":{"native_sdk":{"sdk":"codex"}}}],"catalog":{"binding":"agentic","source":"codex_model_list"}}]}"#,
            &self.env(),
            registry,
        )
        .await
    }

    async fn open(
        &self,
        registry: &RuntimeRegistry,
        runtime: &RuntimeHandle,
        model: Option<ModelSelection>,
    ) -> Box<dyn Session> {
        let mut options =
            SessionOptions::new(self.home.clone()).with_permission_mode(PermissionMode::DenyAll);
        if let Some(model) = model {
            options = options.with_model(Some(model));
        }
        CodexDriver
            .open(runtime, registry, options)
            .await
            .expect("open codex session")
    }
}

struct CodexEnv;

impl CodexEnv {
    fn set(fixture: &CodexFixture, plan: &str) -> Self {
        unsafe {
            std::env::set_var("FIXTURE_PLAN", plan);
            std::env::set_var("FIXTURE_PLAN_FILE", fixture.home.join("turn-started"));
            std::env::set_var("FIXTURE_PID_FILE", fixture.home.join("pids"));
            std::env::set_var("FIXTURE_REQUESTS_FILE", fixture.home.join("requests"));
        }
        Self
    }
}

impl Drop for CodexEnv {
    fn drop(&mut self) {
        for name in [
            "FIXTURE_PLAN",
            "FIXTURE_PLAN_FILE",
            "FIXTURE_PID_FILE",
            "FIXTURE_REQUESTS_FILE",
        ] {
            unsafe {
                std::env::remove_var(name);
            }
        }
    }
}

#[tokio::test]
async fn codex_set_model_rejects_a_different_provider_on_agentic_session() {
    let _lock = lock_env();
    let fixture = CodexFixture::new();
    let _env = CodexEnv::set(&fixture, "echo 1 1");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let session = fixture
        .open(
            &registry,
            &runtime,
            Some(ModelSelection::new("fixture-model").with_provider(Some("fixture".to_owned()))),
        )
        .await;
    let switched = session
        .set_model(
            ModelSelection::new("other-model").with_provider(Some("other-provider".to_owned())),
        )
        .await;
    let same_provider = session
        .set_model(ModelSelection::new("fixture-model").with_provider(Some("fixture".to_owned())))
        .await;
    let no_provider = session
        .set_model(ModelSelection::new("fixture-model"))
        .await;
    let _ = session.close().await;
    assert_eq!(
        switched
            .expect_err("switching provider on an agentic session must be refused")
            .code,
        Refusal::Unsupported
    );
    same_provider.expect("same provider must stay allowed");
    no_provider.expect("provider-less selection must stay allowed");
}

#[tokio::test]
async fn codex_concurrent_close_calls_share_one_reclaim_proof() {
    let _lock = lock_env();
    let fixture = CodexFixture::new();
    let _env = CodexEnv::set(&fixture, "stubborn-child");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let session = Arc::new(fixture.open(&registry, &runtime, None).await);
    let mut recorder = Recorder::default();
    session
        .turn(
            TurnRequest::Agentic {
                prompt: "spawn stubborn child".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("stubborn child turn");
    let pids = read_pids_in(&fixture.home.join("pids"));
    let leader = pids.first().copied().expect("codex fixture leader pid");
    let _kill_guard = KillGroup(leader);
    let first_task = tokio::spawn({
        let session = Arc::clone(&session);
        async move { session.close().await }
    });
    let second_task = tokio::spawn({
        let session = Arc::clone(&session);
        async move { session.close().await }
    });
    let first = first_task.await.expect("first close join");
    let second = second_task.await.expect("second close join");
    let first = first.expect("first concurrent close");
    let second = second.expect("second concurrent close");
    assert_clean_proof(&first);
    assert_eq!(first, second, "concurrent closes must share one proof");
    assert_eq!(first.pgid, Some(leader));
}

#[tokio::test]
async fn codex_cancelled_close_retains_proof_across_retry() {
    let _lock = lock_env();
    let fixture = CodexFixture::new();
    let _env = CodexEnv::set(&fixture, "stubborn-child");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let session = fixture.open(&registry, &runtime, None).await;
    let mut recorder = Recorder::default();
    session
        .turn(
            TurnRequest::Agentic {
                prompt: "spawn stubborn child".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("stubborn child turn");
    let pids = read_pids_in(&fixture.home.join("pids"));
    assert_eq!(
        pids.len(),
        2,
        "stubborn-child plan must spawn a descendant; turn-started={:?}",
        fs::read_to_string(fixture.home.join("turn-started")).unwrap_or_default()
    );
    let leader = pids[0];
    let _kill_guard = KillGroup(leader);
    let members = group_members(leader);
    assert!(
        members.contains(&pids[1]),
        "stubborn child must be alive in group {leader}: members={members:?} pids={pids:?}"
    );
    let interrupted = tokio::time::timeout(Duration::from_millis(50), session.close()).await;
    assert!(
        interrupted.is_err(),
        "close should still be reclaiming the stubborn child: {interrupted:?}"
    );
    let proof = session
        .close()
        .await
        .expect("retry close awaits the retained reclaim proof");
    assert_clean_proof(&proof);
    assert_eq!(proof.pgid, Some(leader));
}

// ---------------------------------------------------------------------------
// ACP
// ---------------------------------------------------------------------------

struct AcpHarness {
    _root: TempDir,
    _guard: MutexGuard<'static, ()>,
    cwd: PathBuf,
    prompts_file: PathBuf,
    permissions_file: PathBuf,
    registry: RuntimeRegistry,
    runtime: RuntimeHandle,
    driver: AcpDriver,
}

impl Drop for AcpHarness {
    fn drop(&mut self) {
        // SAFETY: the fixture lock guard is still held while this drop body runs.
        unsafe {
            std::env::remove_var("FIXTURE_PLAN");
            std::env::remove_var("FIXTURE_PERMISSIONS_FILE");
        }
    }
}

impl AcpHarness {
    async fn new(plan: &str) -> Self {
        let guard = fixture_lock();
        let root = tempfile::tempdir().expect("temp root");
        let cwd = root.path().to_path_buf();
        let home = root.path().join("home");
        let bin = home.join("bin");
        fs::create_dir_all(&bin).expect("bin dir");
        let target = bin.join("acp-peer-fixture");
        install_fixture(env!("CARGO_BIN_EXE_acp-peer-fixture"), &target);
        write_rc(&home);
        let pid_file = root.path().join("fixture-pids.txt");
        let requests_file = root.path().join("fixture-requests.jsonl");
        let prompts_file = root.path().join("fixture-prompts.jsonl");
        let permissions_file = root.path().join("fixture-permissions.log");
        // SAFETY: fixture_lock serializes fixture environment mutations in this binary.
        unsafe {
            std::env::set_var("FIXTURE_PLAN", plan);
            std::env::set_var("FIXTURE_PID_FILE", &pid_file);
            std::env::set_var("FIXTURE_REQUESTS_FILE", &requests_file);
            std::env::set_var("FIXTURE_PROMPTS_FILE", &prompts_file);
            std::env::set_var("FIXTURE_PERMISSIONS_FILE", &permissions_file);
        }
        let manifest = Manifest::parse(
            r#"{"version":2,"entries":[{"id":"acp-fixture","command":"acp-peer-fixture","bindings":[{"id":"acp","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]}]}"#,
        )
        .expect("manifest");
        let registry = RuntimeRegistry::new();
        let env = ProbeEnv::new(
            PathBuf::from("/bin/zsh"),
            home,
            current_uid(),
            Duration::from_secs(5),
            HashMap::new(),
        );
        let report = Discovery::run(&manifest, &env, &registry).await;
        let runtime = report
            .candidates
            .iter()
            .find_map(|(command, verdict)| match (command.as_str(), verdict) {
                ("acp-peer-fixture", Discovered::Verified(handle)) => Some(handle.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("fixture not discovered: {:?}", report.candidates));
        Self {
            _root: root,
            _guard: guard,
            cwd,
            prompts_file,
            permissions_file,
            registry,
            runtime,
            driver: AcpDriver::new(),
        }
    }

    async fn open(
        &self,
        mode: PermissionMode,
        approval_handler: Option<Arc<dyn ApprovalHandler>>,
    ) -> Box<dyn Session> {
        let mut options = SessionOptions::new(self.cwd.clone()).with_permission_mode(mode);
        if let Some(handler) = approval_handler {
            options = options.with_approval_handler(Some(handler));
        }
        self.driver
            .open(&self.runtime, &self.registry, options)
            .await
            .expect("open acp session")
    }

    fn read_prompts(&self) -> Vec<serde_json::Value> {
        fs::read_to_string(&self.prompts_file)
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_str(line).expect("fixture prompt JSON"))
            .collect()
    }

    fn read_permissions(&self) -> Vec<String> {
        fs::read_to_string(&self.permissions_file)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

#[tokio::test]
async fn acp_allow_once_does_not_escalate_to_allow_always() {
    let harness = AcpHarness::new("permission-allow-always-only").await;
    let handler = Arc::new(ScriptedApprovalHandler::new(vec![ApprovalReply::Decision(
        ApprovalDecision::AllowOnce,
    )]));
    let session = harness
        .open(PermissionMode::Interactive, Some(handler))
        .await;
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "needs permission".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("permission turn");
    let proof = session.close().await.expect("close");
    assert_clean_proof(&proof);
    let selections = harness.read_permissions();
    assert_eq!(outcome.stop, StopReason::Cancelled);
    assert!(
        selections
            .iter()
            .all(|line| line != "selected=allow-always"),
        "AllowOnce must never select AllowAlways: {selections:?}"
    );
    drop(harness);

    let harness = AcpHarness::new("permission-with-always").await;
    let handler = Arc::new(ScriptedApprovalHandler::new(vec![ApprovalReply::Decision(
        ApprovalDecision::AllowAlways,
    )]));
    let session = harness
        .open(PermissionMode::Interactive, Some(handler))
        .await;
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "needs permission".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("permission turn");
    let proof = session.close().await.expect("close");
    assert_clean_proof(&proof);
    let selections = harness.read_permissions();
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert!(
        selections
            .iter()
            .any(|line| line == "selected=allow-always"),
        "AllowAlways must still select the AllowAlways option: {selections:?}"
    );
}

#[tokio::test]
async fn acp_file_ref_uri_is_rfc8089_percent_encoded() {
    let harness = AcpHarness::new("echo 1 1").await;
    let session = harness.open(PermissionMode::DenyAll, None).await;
    let path = harness.cwd.join("notes file 笔记.txt");
    fs::write(&path, "notes").expect("write notes");
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::multimodal([ContentBlock::file_ref(
                path.to_string_lossy().into_owned(),
                Some("text/plain".to_owned()),
            )]),
            &mut recorder,
        )
        .await
        .expect("multimodal file ref turn");
    let proof = session.close().await.expect("close");
    assert_clean_proof(&proof);
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let prompts = harness.read_prompts();
    let blocks = prompts[0]["params"]["prompt"]
        .as_array()
        .expect("prompt blocks");
    let expected = format!(
        "file://{}/notes%20file%20%E7%AC%94%E8%AE%B0.txt",
        harness.cwd.display()
    );
    assert_eq!(blocks[0]["type"], "resource_link");
    assert_eq!(blocks[0]["uri"], expected);
}

#[tokio::test]
async fn acp_close_proof_carries_real_reason_and_abort() {
    let harness = AcpHarness::new("ignore-term").await;
    let session = harness.open(PermissionMode::DenyAll, None).await;
    let idle = session.close().await.expect("idle close");
    assert_clean_proof(&idle);
    assert_eq!(idle.reason, ReclaimReason::Shutdown);
    assert_eq!(idle.abort, AbortObservation::NotRequested);
    drop(harness);

    let harness = AcpHarness::new("hang").await;
    let session = Arc::new(harness.open(PermissionMode::DenyAll, None).await);
    let turn_task = tokio::spawn({
        let session = Arc::clone(&session);
        async move {
            session
                .turn(
                    TurnRequest::Agentic {
                        prompt: "hang".to_owned(),
                    },
                    &mut Recorder::default(),
                )
                .await
        }
    });
    for _ in 0..200 {
        if !harness.read_prompts().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!harness.read_prompts().is_empty(), "prompt was dispatched");
    let active = tokio::time::timeout(Duration::from_secs(5), session.close())
        .await
        .expect("active close returns")
        .expect("active close proof");
    let _ = tokio::time::timeout(Duration::from_secs(3), turn_task).await;
    assert_clean_proof(&active);
    assert_eq!(active.reason, ReclaimReason::Cancelled);
    assert_eq!(active.abort, AbortObservation::Requested);
}

#[tokio::test]
async fn acp_concurrent_close_calls_share_one_reclaim_proof() {
    let harness = AcpHarness::new("ignore-term").await;
    let session = harness.open(PermissionMode::DenyAll, None).await;
    let (first, second) = tokio::join!(session.close(), session.close());
    let first = first.expect("first concurrent close");
    let second = second.expect("second concurrent close");
    assert_clean_proof(&first);
    assert_eq!(first, second, "concurrent closes must share one proof");
    assert!(matches!(
        first.tree_exit,
        TreeExit::Gone | TreeExit::ZombiesOnly
    ));
    assert!(matches!(first.cleanup, Cleanup::Done { .. }));
}
