#![cfg(unix)]
// Tests serialize fixture processes with a process-wide lock held across awaits.
#![allow(clippy::await_holding_lock)]

mod common;

use common::{current_uid, fixture_lock, install_fixture, write_rc};

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::MutexGuard;
use std::time::{Duration, Instant};

use agents_hub::discovery::{Discovered, Discovery, ProbeEnv};
use agents_hub::manifest::Manifest;
use agents_hub::{AcpDriver, AcpTimeouts};
use agents_hub::{
    CatalogBinding, Driver, PermissionMode, ProfileBinding, Refusal, RuntimeHandle,
    RuntimeRegistry, SessionOptions, SessionProfile, VerifiedRuntime,
};
use tempfile::TempDir;

struct Harness {
    _root: TempDir,
    _guard: MutexGuard<'static, ()>,
    cwd: PathBuf,
    _pid_file: PathBuf,
    registry: RuntimeRegistry,
    runtime: RuntimeHandle,
    driver: AcpDriver,
}

impl Harness {
    async fn new(plan: &str) -> Self {
        Self::new_with_timeouts(plan, AcpTimeouts::new()).await
    }

    async fn new_with_timeouts(plan: &str, timeouts: AcpTimeouts) -> Self {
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
        // SAFETY: every test holds FIXTURE_LOCK while the fixture variables are read.
        unsafe {
            std::env::set_var("FIXTURE_PLAN", plan);
            std::env::set_var("FIXTURE_PID_FILE", &pid_file);
        }
        let manifest = Manifest::parse(
            r#"{"version":2,"entries":[{"id":"acp-fixture","command":"acp-peer-fixture","bindings":[{"id":"acp","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]}]}"#,
        )
        .expect("manifest");
        let registry = RuntimeRegistry::new();
        let path = format!("{}/bin:/usr/bin:/bin", home.display());
        let env = ProbeEnv::new(
            PathBuf::from("/bin/zsh"),
            home,
            current_uid(),
            Duration::from_secs(5),
            HashMap::from([("PATH".to_owned(), path)]),
        );
        let report = Discovery::run(&manifest, &env, &registry).await;
        let discovered = report
            .candidates
            .iter()
            .find_map(|(command, verdict)| match (command.as_str(), verdict) {
                ("acp-peer-fixture", Discovered::Verified(handle)) => Some(handle.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("fixture not discovered: {:?}", report.candidates));
        let verified = registry
            .resolve(&discovered)
            .expect("discovered fixture runtime");
        let bindings = verified
            .bindings
            .iter()
            .map(|binding| {
                ProfileBinding::new(
                    binding.id.clone(),
                    binding.profiles.clone(),
                    binding.transport.clone(),
                )
            })
            .collect();
        let catalog = verified
            .catalog
            .as_ref()
            .map(|catalog| CatalogBinding::new(catalog.binding.clone(), catalog.source));
        let runtime = registry.issue(
            VerifiedRuntime::verify(
                verified.entry_id.clone(),
                bindings,
                catalog,
                &verified.canonical,
            )
            .expect("re-verify fixture runtime"),
        );
        Self {
            _root: root,
            _guard: guard,
            cwd,
            _pid_file: pid_file,
            registry,
            runtime,
            driver: AcpDriver::with_timeouts(timeouts),
        }
    }

    fn options(&self) -> SessionOptions {
        SessionOptions::new(self.cwd.clone()).with_permission_mode(PermissionMode::DenyAll)
    }
}

#[tokio::test]
async fn no_first_byte_times_out_at_startup_stage() {
    let harness = Harness::new("silent").await;
    let started = Instant::now();
    let refusal = harness
        .driver
        .probe(&harness.runtime, &harness.registry, SessionProfile::Agentic)
        .await
        .expect_err("silent probe must time out");
    let elapsed = started.elapsed();
    assert_eq!(refusal.code, Refusal::Timeout);
    assert!(
        refusal.message.contains("startup"),
        "unexpected message: {}",
        refusal.message
    );
    assert!(
        elapsed >= Duration::from_millis(9900) && elapsed < Duration::from_secs(12),
        "startup timeout elapsed {elapsed:?}"
    );

    let started = Instant::now();
    let refusal = harness
        .driver
        .open(&harness.runtime, &harness.registry, harness.options())
        .await
        .err()
        .expect("silent session must time out");
    let elapsed = started.elapsed();
    assert_eq!(refusal.code, Refusal::Timeout);
    assert!(
        refusal.message.contains("startup"),
        "unexpected message: {}",
        refusal.message
    );
    assert!(
        elapsed >= Duration::from_millis(9900) && elapsed < Duration::from_secs(12),
        "startup timeout elapsed {elapsed:?}"
    );
}

#[tokio::test]
async fn delayed_initialize_past_first_byte_bound_times_out_at_startup_stage() {
    let harness = Harness::new("delay-init 20000").await;
    let started = Instant::now();
    let refusal = harness
        .driver
        .probe(&harness.runtime, &harness.registry, SessionProfile::Agentic)
        .await
        .expect_err("delayed initialize must time out");
    let elapsed = started.elapsed();
    assert_eq!(refusal.code, Refusal::Timeout);
    assert!(
        refusal.message.contains("startup"),
        "unexpected message: {}",
        refusal.message
    );
    assert!(
        elapsed >= Duration::from_millis(9900) && elapsed < Duration::from_secs(16),
        "first-byte timeout elapsed {elapsed:?}"
    );
}

#[tokio::test]
async fn delayed_first_byte_near_three_seconds_succeeds_for_probe_and_open() {
    let harness = Harness::new("delay-init 3000").await;
    let started = Instant::now();
    let report = harness
        .driver
        .probe(&harness.runtime, &harness.registry, SessionProfile::Agentic)
        .await
        .expect("delayed first byte near 3s must succeed under startup bound");
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(2800) && elapsed < Duration::from_secs(9),
        "probe first-byte latency outside expected range: {elapsed:?}"
    );
    assert!(report.handshake >= Duration::from_millis(2800));

    let started = Instant::now();
    let session = harness
        .driver
        .open(&harness.runtime, &harness.registry, harness.options())
        .await
        .expect("delayed first byte near 3s must succeed for open");
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(2800) && elapsed < Duration::from_secs(9),
        "open first-byte latency outside expected range: {elapsed:?}"
    );
    session.close().await.expect("close");
}

#[tokio::test]
async fn partial_initialize_frame_times_out_at_initialize_stage() {
    let timeouts = AcpTimeouts::new()
        .with_startup(Duration::from_secs(2))
        .with_initialize(Duration::from_millis(400))
        .with_session(Duration::from_secs(2));
    let harness = Harness::new_with_timeouts("stall-init", timeouts).await;
    let started = Instant::now();
    let refusal = harness
        .driver
        .probe(&harness.runtime, &harness.registry, SessionProfile::Agentic)
        .await
        .expect_err("stalled initialize must time out");
    let elapsed = started.elapsed();
    assert_eq!(refusal.code, Refusal::Timeout);
    assert!(
        refusal.message.contains("initialize"),
        "unexpected message: {}",
        refusal.message
    );
    assert!(
        refusal.message.contains("first_byte_ms=")
            && refusal.message.contains("initialize_ms=none"),
        "stage timings missing: {}",
        refusal.message
    );
    assert!(
        elapsed >= Duration::from_millis(350) && elapsed < Duration::from_secs(4),
        "initialize timeout elapsed {elapsed:?}"
    );
    assert!(
        !refusal.message.contains("reclaim") && !refusal.message.contains("TIMEOUT:shutdown"),
        "cleanup proof must succeed: {}",
        refusal.message
    );
}

#[tokio::test]
async fn delayed_session_new_times_out_at_session_new_stage() {
    let timeouts = AcpTimeouts::new()
        .with_startup(Duration::from_secs(2))
        .with_initialize(Duration::from_secs(2))
        .with_session(Duration::from_millis(400));
    let harness = Harness::new_with_timeouts("delay-new 2000", timeouts).await;
    let started = Instant::now();
    let refusal = harness
        .driver
        .open(&harness.runtime, &harness.registry, harness.options())
        .await
        .err()
        .expect("delayed session/new must time out");
    let elapsed = started.elapsed();
    assert_eq!(refusal.code, Refusal::Timeout);
    assert!(
        refusal.message.contains("session/new"),
        "unexpected message: {}",
        refusal.message
    );
    assert!(
        refusal.message.contains("initialize_ms=")
            && refusal.message.contains("session_new_ms=none"),
        "stage timings missing: {}",
        refusal.message
    );
    assert!(
        elapsed >= Duration::from_millis(350) && elapsed < Duration::from_secs(4),
        "session/new timeout elapsed {elapsed:?}"
    );
    assert!(
        !refusal.message.contains("reclaim") && !refusal.message.contains("TIMEOUT:shutdown"),
        "cleanup proof must succeed: {}",
        refusal.message
    );
}

#[tokio::test]
async fn delayed_initialize_inside_bound_succeeds() {
    let harness = Harness::new("delay-init 500").await;
    let report = harness
        .driver
        .probe(&harness.runtime, &harness.registry, SessionProfile::Agentic)
        .await
        .expect("delayed initialize within bound succeeds");
    assert!(report.handshake >= Duration::from_millis(450));
    assert!(report.handshake < Duration::from_secs(6));

    let session = harness
        .driver
        .open(&harness.runtime, &harness.registry, harness.options())
        .await
        .expect("session within bound succeeds");
    session.close().await.expect("session closes");
}

#[tokio::test]
async fn wrong_protocol_version_is_protocol_error() {
    let harness = Harness::new("version 2").await;
    let refusal = harness
        .driver
        .probe(&harness.runtime, &harness.registry, SessionProfile::Agentic)
        .await
        .expect_err("wrong version must fail");
    assert_eq!(refusal.code, Refusal::ProtocolError);

    let refusal = harness
        .driver
        .open(&harness.runtime, &harness.registry, harness.options())
        .await
        .err()
        .expect("wrong version must fail session open");
    assert_eq!(refusal.code, Refusal::ProtocolError);
}

#[tokio::test]
async fn malformed_json_and_immediate_eof_are_protocol_errors() {
    {
        let harness = Harness::new("malformed").await;
        let started = Instant::now();
        let refusal = harness
            .driver
            .probe(&harness.runtime, &harness.registry, SessionProfile::Agentic)
            .await
            .expect_err("malformed frame must fail");
        assert_eq!(refusal.code, Refusal::ProtocolError);
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    let harness = Harness::new("eof").await;
    let started = Instant::now();
    let refusal = harness
        .driver
        .probe(&harness.runtime, &harness.registry, SessionProfile::Agentic)
        .await
        .expect_err("immediate EOF must fail");
    assert_eq!(refusal.code, Refusal::ProtocolError);
    assert!(started.elapsed() < Duration::from_secs(4));
}
