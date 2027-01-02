#![cfg(unix)]

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents_hub::discovery::ProbeEnv;
use agents_hub::{
    AcpAgentSpec, AgentsHub, Capabilities, CapabilitySupport, ClientInfo, Driver, DriverId,
    FailureStage, HostAuthStatus, ProbeReport, Refusal, Refused, RuntimeHandle, RuntimeRegistry,
    Session, SessionOptions, SessionProfile, Transport, VerifiedBinding, VerifiedRuntime,
};

fn current_uid() -> u32 {
    ProbeEnv::current().uid
}

struct Fixture {
    _root: tempfile::TempDir,
    home: PathBuf,
    cwd: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("temporary root");
        let home = root.path().join("home");
        fs::create_dir_all(home.join("bin")).expect("bin directory");
        let cwd = root.path().join("work");
        fs::create_dir_all(&cwd).expect("working directory");
        Self {
            _root: root,
            home,
            cwd,
        }
    }

    fn write_program(&self, name: &str, body: &str, mode: u32) -> PathBuf {
        let path = self.home.join("bin").join(name);
        fs::write(&path, body).expect("write program");
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).expect("program mode");
        path
    }

    fn env(&self) -> ProbeEnv {
        ProbeEnv::new(
            PathBuf::from("/bin/zsh"),
            self.home.clone(),
            current_uid(),
            Duration::from_secs(5),
            HashMap::new(),
        )
    }

    fn root_path(&self) -> String {
        self.home
            .parent()
            .expect("fixture root")
            .display()
            .to_string()
    }
}

fn baseline_spec(program: &str) -> AcpAgentSpec {
    AcpAgentSpec::new("custom-agent".to_owned(), program.to_owned())
        .with_argv(vec!["acp".to_owned()])
        .with_client_info(Some(ClientInfo::new(
            "test-client".to_owned(),
            "0.0.0-fixture".to_owned(),
        )))
}

struct RecordingDriver {
    declared: Capabilities,
    open_calls: Arc<AtomicUsize>,
    probe_calls: Arc<AtomicUsize>,
    open_runtime: Arc<Mutex<Option<RuntimeHandle>>>,
}

#[async_trait::async_trait]
impl Driver for RecordingDriver {
    fn id(&self) -> DriverId {
        DriverId::Acp
    }

    fn transport(&self) -> Transport {
        Transport::Acp { args: Vec::new() }
    }

    fn declared(&self) -> Capabilities {
        self.declared
    }

    async fn probe(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        profile: SessionProfile,
    ) -> Result<ProbeReport, Refused> {
        self.probe_calls.fetch_add(1, Ordering::SeqCst);
        registry.resolve(runtime)?;
        let support = self.support();
        Ok(ProbeReport::new(
            runtime.clone(),
            DriverId::Acp,
            profile,
            support.to_capabilities(),
            support,
            self.supported_profiles(),
            self.pure_reasoning_support(),
            self.structured_shot_support(),
            HostAuthStatus::Unobserved,
            Duration::ZERO,
        ))
    }

    async fn open(
        &self,
        runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
        _options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        self.open_calls.fetch_add(1, Ordering::SeqCst);
        *self.open_runtime.lock().expect("open runtime lock") = Some(runtime.clone());
        Err(Refusal::Unsupported.into())
    }
}

type RecordingHub = (
    AgentsHub,
    Arc<AtomicUsize>,
    Arc<AtomicUsize>,
    Arc<Mutex<Option<RuntimeHandle>>>,
);

fn recording_hub(cwd: &Path) -> RecordingHub {
    let open_calls = Arc::new(AtomicUsize::new(0));
    let probe_calls = Arc::new(AtomicUsize::new(0));
    let open_runtime = Arc::new(Mutex::new(None));
    let declared = Capabilities {
        streaming: true,
        cancel: true,
        permission_policy: true,
        ..Capabilities::default()
    };
    let driver = RecordingDriver {
        declared,
        open_calls: Arc::clone(&open_calls),
        probe_calls: Arc::clone(&probe_calls),
        open_runtime: Arc::clone(&open_runtime),
    };
    let hub = AgentsHub::with_drivers(vec![Arc::new(driver)], cwd);
    (hub, open_calls, probe_calls, open_runtime)
}

fn invalid_specs(valid_program: &str) -> Vec<(&'static str, AcpAgentSpec)> {
    let base = baseline_spec(valid_program);
    let mut cases = Vec::new();
    let mut push = |label: &'static str, mutate: fn(&mut AcpAgentSpec)| {
        let mut spec = base.clone();
        mutate(&mut spec);
        cases.push((label, spec));
    };
    push("empty id", |spec| spec.id.clear());
    push("long id", |spec| spec.id = "a".repeat(65));
    push("uppercase id", |spec| spec.id = "Custom".to_owned());
    push("leading dash id", |spec| spec.id = "-custom".to_owned());
    push("space in id", |spec| spec.id = "custom agent".to_owned());
    push("slash in id", |spec| spec.id = "custom/agent".to_owned());
    push("built-in id", |spec| spec.id = "claude".to_owned());
    push("built-in command", |spec| spec.id = "codex".to_owned());
    push("built-in alias", |spec| spec.id = "claude-code".to_owned());
    push("built-in alias spelling", |spec| {
        spec.id = "oh-my-pi".to_owned();
    });
    push("empty program", |spec| spec.program.clear());
    push("dot program", |spec| spec.program = ".".to_owned());
    push("dotdot program", |spec| spec.program = "..".to_owned());
    push("relative program", |spec| {
        spec.program = "bin/tool".to_owned()
    });
    push("absolute traversal program", |spec| {
        spec.program = "/usr/bin/../bin/env".to_owned()
    });
    push("windows traversal program", |spec| {
        spec.program = "..\\..\\bin\\tool".to_owned()
    });
    push("windows absolute program", |spec| {
        spec.program = "C:\\bin\\tool".to_owned()
    });
    push("backslash bare program", |spec| {
        spec.program = "bin\\tool".to_owned()
    });
    push("long program", |spec| spec.program = "p".repeat(1025));
    push("nul in argv", |spec| {
        spec.argv = vec!["bad\0argv-marker".to_owned()]
    });
    push("empty client name", |spec| {
        spec.client_info = Some(ClientInfo::new(String::new(), "1".to_owned()));
    });
    push("long client name", |spec| {
        spec.client_info = Some(ClientInfo::new("n".repeat(129), "1".to_owned()));
    });
    push("control client name", |spec| {
        spec.client_info = Some(ClientInfo::new("bad\nname".to_owned(), "1".to_owned()));
    });
    push("empty client version", |spec| {
        spec.client_info = Some(ClientInfo::new("client".to_owned(), String::new()));
    });
    push("long client version", |spec| {
        spec.client_info = Some(ClientInfo::new("client".to_owned(), "v".repeat(129)));
    });
    push("control client version", |spec| {
        spec.client_info = Some(ClientInfo::new("client".to_owned(), "1\u{7}".to_owned()));
    });
    cases
}

#[tokio::test]
async fn spec_validation_rejects_bad_id_program_argv_and_client_info() {
    let fixture = Fixture::new();
    fixture.write_program("valid-custom-acp", "#!/bin/sh\nexit 0\n", 0o755);
    let (hub, open_calls, probe_calls, _) = recording_hub(&fixture.cwd);
    let root = fixture.root_path();
    for (label, spec) in invalid_specs("valid-custom-acp") {
        let error = hub
            .register_acp_agent(spec, &fixture.env())
            .await
            .expect_err(label);
        assert_eq!(error.code, Refusal::InvalidInput, "{label}: {error}");
        assert_eq!(error.stage(), Some(FailureStage::Discovery), "{label}");
        assert!(
            error.message.starts_with("entry `") || error.message.starts_with("entry id: "),
            "{label}: {}",
            error.message
        );
        assert!(
            !error.message.contains(&root),
            "{label} leaked a host path: {}",
            error.message
        );
        assert_eq!(open_calls.load(Ordering::SeqCst), 0, "{label}");
        assert_eq!(probe_calls.load(Ordering::SeqCst), 0, "{label}");
        assert!(hub.registry().list().is_empty(), "{label}");
    }
}

#[tokio::test]
async fn registration_accepts_a_trusted_absolute_program_path() {
    let fixture = Fixture::new();
    let program = fixture.write_program("absolute-custom-acp", "#!/bin/sh\nexit 0\n", 0o775);
    let (hub, open_calls, probe_calls, _) = recording_hub(&fixture.cwd);
    let mut spec = baseline_spec(program.to_str().expect("utf8 program path"));
    spec.program = program.to_string_lossy().into_owned();
    spec.id = "absolute-custom-acp".to_owned();
    let handle = hub
        .register_acp_agent(spec, &fixture.env())
        .await
        .expect("trusted absolute program registers");
    let verified = hub.registry().resolve(&handle).expect("resolve");
    assert_eq!(
        verified.canonical,
        std::fs::canonicalize(&program).expect("canonical program")
    );
    assert_eq!(open_calls.load(Ordering::SeqCst), 0);
    assert_eq!(probe_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn registration_preserves_trust_failure_reason_for_untrusted_absolute_program() {
    let fixture = Fixture::new();
    let program = fixture.write_program("non-exec-custom-acp", "#!/bin/sh\nexit 0\n", 0o644);
    let (hub, open_calls, probe_calls, _) = recording_hub(&fixture.cwd);
    let mut spec = baseline_spec(program.to_str().expect("utf8 program path"));
    spec.program = program.to_string_lossy().into_owned();
    spec.id = "non-exec-custom-acp".to_owned();
    let error = hub
        .register_acp_agent(spec, &fixture.env())
        .await
        .expect_err("non-executable absolute program must refuse");
    assert_eq!(error.code, Refusal::UntrustedFile);
    assert_eq!(error.stage(), Some(FailureStage::Trust));
    assert!(
        error.message.contains("not executable"),
        "expected concrete trust failure reason in message: {}",
        error.message
    );
    assert!(
        !error.message.contains(&fixture.root_path()),
        "error message leaked a host path: {}",
        error.message
    );
    assert_eq!(open_calls.load(Ordering::SeqCst), 0);
    assert_eq!(probe_calls.load(Ordering::SeqCst), 0);

    let mcp_server = agents_hub::McpServer::new(
        "untrusted-mcp",
        agents_hub::McpTransport::Stdio {
            command: program.to_string_lossy().into_owned(),
            args: Vec::new(),
            env_keys: Vec::new(),
        },
    );
    let mcp_error = agents_hub::validate_mcp_server(&mcp_server)
        .expect_err("non-executable MCP stdio absolute program must refuse");
    assert_eq!(mcp_error.code, Refusal::UntrustedFile);
    assert_eq!(mcp_error.stage(), Some(FailureStage::Trust));
    assert!(
        mcp_error.message.contains("not executable"),
        "expected concrete trust failure reason in MCP message: {}",
        mcp_error.message
    );
    assert!(
        !mcp_error.message.contains(&fixture.root_path()),
        "MCP error message leaked a host path: {}",
        mcp_error.message
    );
}

#[tokio::test]
async fn registration_is_idempotent_for_an_identical_spec() {
    let fixture = Fixture::new();
    fixture.write_program("custom-acp-bin", "#!/bin/sh\nexit 0\n", 0o755);
    let (hub, open_calls, probe_calls, _) = recording_hub(&fixture.cwd);
    let spec = baseline_spec("custom-acp-bin");
    let first = hub
        .register_acp_agent(spec.clone(), &fixture.env())
        .await
        .expect("first registration");
    let second = hub
        .register_acp_agent(spec.clone(), &fixture.env())
        .await
        .expect("identical re-registration");
    assert_eq!(first, second);
    assert_eq!(hub.registry().list(), vec![first.clone()]);
    assert!(first.as_str().starts_with("rt_"));
    assert_eq!(first.as_str().len(), 35);
    let verified = hub
        .registry()
        .resolve(&first)
        .expect("registered runtime resolves");
    assert_eq!(verified.entry_id, "custom-agent");
    assert_eq!(
        verified.bindings,
        vec![VerifiedBinding::new(
            "acp".to_owned(),
            vec![SessionProfile::Agentic],
            Transport::Acp {
                args: vec!["acp".to_owned()]
            }
        )]
    );
    assert_eq!(verified.client_info, spec.client_info);
    assert_eq!(
        hub.runtime_handle(first.as_str()).expect("issued runtime"),
        first
    );
    assert_eq!(open_calls.load(Ordering::SeqCst), 0);
    assert_eq!(probe_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn conflicting_spec_for_a_registered_id_is_invalid_input() {
    let fixture = Fixture::new();
    fixture.write_program("custom-acp-bin", "#!/bin/sh\nexit 0\n", 0o755);
    let (hub, open_calls, probe_calls, _) = recording_hub(&fixture.cwd);
    let spec = baseline_spec("custom-acp-bin");
    let handle = hub
        .register_acp_agent(spec.clone(), &fixture.env())
        .await
        .expect("registration");

    let mut changed_argv = spec.clone();
    changed_argv.argv.push("--verbose".to_owned());
    let mut changed_program = spec.clone();
    changed_program.program = "other-custom-acp".to_owned();
    let mut changed_client = spec.clone();
    changed_client.client_info = None;
    for (label, conflict) in [
        ("argv", changed_argv),
        ("program", changed_program),
        ("client_info", changed_client),
    ] {
        let error = hub
            .register_acp_agent(conflict, &fixture.env())
            .await
            .expect_err(label);
        assert_eq!(error.code, Refusal::InvalidInput, "{label}: {error}");
        assert_eq!(error.stage(), Some(FailureStage::Discovery), "{label}");
        assert!(
            error.message.contains("entry `custom-agent`"),
            "{label}: {}",
            error.message
        );
    }
    assert_eq!(hub.registry().list(), vec![handle.clone()]);
    assert_eq!(open_calls.load(Ordering::SeqCst), 0);
    assert_eq!(probe_calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        hub.register_acp_agent(spec, &fixture.env())
            .await
            .expect("identical re-registration"),
        handle
    );
}

#[tokio::test]
async fn registration_reports_missing_and_untrusted_programs_without_host_paths() {
    let fixture = Fixture::new();
    fixture.write_program("absolute-custom-acp", "#!/bin/sh\nexit 0\n", 0o777);
    let (hub, open_calls, probe_calls, _) = recording_hub(&fixture.cwd);
    let absolute_untrusted = fixture.home.join("bin").join("absolute-custom-acp");
    let error = hub
        .register_acp_agent(
            baseline_spec(&absolute_untrusted.to_string_lossy()),
            &fixture.env(),
        )
        .await
        .expect_err("world-writable absolute program");
    assert_eq!(error.code, Refusal::UntrustedFile, "{error}");
    assert_eq!(error.stage(), Some(FailureStage::Trust), "{error}");
    assert_eq!(open_calls.load(Ordering::SeqCst), 0);
    assert_eq!(probe_calls.load(Ordering::SeqCst), 0);
    let root = fixture.root_path();

    let missing = baseline_spec("missing-custom-acp-program");
    let error = hub
        .register_acp_agent(missing, &fixture.env())
        .await
        .expect_err("missing program");
    assert_eq!(error.code, Refusal::NotInstalled, "{error}");
    assert_eq!(error.stage(), Some(FailureStage::Discovery), "{error}");
    assert!(
        error.message.contains("entry `custom-agent`")
            && !error.message.contains(&root)
            && !error.message.contains("missing-custom-acp-program"),
        "{}",
        error.message
    );

    fixture.write_program("untrusted-custom-acp", "#!/bin/sh\nexit 0\n", 0o777);
    let error = hub
        .register_acp_agent(baseline_spec("untrusted-custom-acp"), &fixture.env())
        .await
        .expect_err("group-writable program");
    assert_eq!(error.code, Refusal::UntrustedFile, "{error}");
    assert_eq!(error.stage(), Some(FailureStage::Trust), "{error}");
    assert!(
        error.message.contains("entry `custom-agent`")
            && !error.message.contains(&root)
            && !error.message.contains("untrusted-custom-acp"),
        "{}",
        error.message
    );

    let interpreter = fixture.home.join("untrusted-interpreter");
    fs::write(&interpreter, "#!/bin/sh\nexit 0\n").expect("write interpreter");
    fs::set_permissions(&interpreter, fs::Permissions::from_mode(0o777)).expect("interpreter mode");
    fixture.write_program(
        "chain-custom-acp",
        &format!("#!{}\nexit 0\n", interpreter.display()),
        0o755,
    );
    let error = hub
        .register_acp_agent(baseline_spec("chain-custom-acp"), &fixture.env())
        .await
        .expect_err("group-writable interpreter");
    assert_eq!(error.code, Refusal::UntrustedFile, "{error}");
    assert_eq!(error.stage(), Some(FailureStage::Trust), "{error}");
    assert!(
        error.message.contains("entry `custom-agent`")
            && !error.message.contains(&root)
            && !error.message.contains("chain-custom-acp"),
        "{}",
        error.message
    );

    assert!(hub.registry().list().is_empty());
    assert_eq!(open_calls.load(Ordering::SeqCst), 0);
    assert_eq!(probe_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn profile_queries_report_discovery_not_session_new_stages() {
    let fixture = Fixture::new();
    let (hub, _, _, _) = recording_hub(&fixture.cwd);
    let bindings = vec![agents_hub::ProfileBinding::new(
        "acp".to_owned(),
        vec![SessionProfile::Agentic],
        Transport::Acp { args: Vec::new() },
    )];
    let runtime = hub.registry().issue(
        VerifiedRuntime::verify(
            "query-fixture".to_owned(),
            bindings,
            None,
            Path::new("/bin/sh"),
        )
        .expect("verify runtime"),
    );
    let unsupported = hub
        .capabilities_for(&runtime, SessionProfile::PureReasoning)
        .expect_err("unsupported profile");
    assert_eq!(unsupported.code, Refusal::Unsupported);
    assert_eq!(unsupported.stage(), Some(FailureStage::Discovery));
    let support = hub
        .capability_support_for(&runtime, SessionProfile::PureReasoning)
        .expect_err("unsupported support");
    assert_eq!(support.stage(), Some(FailureStage::Discovery));
    let probe = hub
        .probe_for(&runtime, SessionProfile::PureReasoning)
        .await
        .expect_err("unsupported probe");
    assert_eq!(probe.stage(), Some(FailureStage::Discovery));
    let blank_binding = hub
        .host_auth_status_for_binding(&runtime, "  ", SessionProfile::Agentic)
        .expect_err("blank binding");
    assert_eq!(blank_binding.code, Refusal::InvalidInput);
    assert_eq!(blank_binding.stage(), Some(FailureStage::Discovery));
    let blank_probe = hub
        .probe_for_binding(&runtime, "  ", SessionProfile::Agentic)
        .await
        .expect_err("blank binding probe");
    assert_eq!(blank_probe.stage(), Some(FailureStage::Discovery));
}

#[tokio::test]
async fn nul_program_is_invalid_input_without_host_paths() {
    let fixture = Fixture::new();
    let (hub, _, _, _) = recording_hub(&fixture.cwd);
    let error = hub
        .register_acp_agent(baseline_spec("\0"), &fixture.env())
        .await
        .expect_err("nul program is invalid input");
    assert_eq!(error.code, Refusal::InvalidInput, "{error}");
    assert!(
        !error.message.contains(&fixture.root_path()),
        "{}",
        error.message
    );
    assert!(hub.registry().list().is_empty());
}

#[tokio::test]
async fn registered_runtime_is_usable_through_hub_probe_and_open() {
    let fixture = Fixture::new();
    fixture.write_program("custom-acp-bin", "#!/bin/sh\nexit 0\n", 0o755);
    let (hub, open_calls, probe_calls, open_runtime) = recording_hub(&fixture.cwd);
    let spec = baseline_spec("custom-acp-bin");
    let handle = hub
        .register_acp_agent(spec, &fixture.env())
        .await
        .expect("registration");

    assert!(
        hub.capabilities_for(&handle, SessionProfile::Agentic)
            .expect("capabilities resolve")
            .streaming
    );
    let support = hub
        .capability_support_for(&handle, SessionProfile::Agentic)
        .expect("support resolves");
    assert_eq!(support.streaming, CapabilitySupport::Supported);
    assert_eq!(support.cancel, CapabilitySupport::Supported);
    assert_eq!(support.permission_policy, CapabilitySupport::Supported);
    assert_eq!(support.resume, CapabilitySupport::NotImplemented);
    assert_eq!(
        support.to_capabilities(),
        hub.capabilities_for(&handle, SessionProfile::Agentic)
            .expect("capabilities")
    );
    let report = hub
        .probe_for(&handle, SessionProfile::Agentic)
        .await
        .expect("probe reaches driver");
    assert_eq!(report.runtime, handle);
    assert_eq!(report.profile, SessionProfile::Agentic);
    assert_eq!(
        report.structured_shot_support,
        agents_hub::StructuredShotSupport::all(CapabilitySupport::ProtocolUnsupported)
    );
    assert_eq!(probe_calls.load(Ordering::SeqCst), 1);

    let error = hub
        .open_session(&handle, SessionOptions::new(fixture.cwd.clone()))
        .await
        .err()
        .expect("stub driver records and refuses open");
    assert_eq!(error.code, Refusal::Unsupported);
    assert_eq!(open_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        *open_runtime.lock().expect("open runtime lock"),
        Some(handle.clone())
    );

    let unknown = RuntimeHandle::mint();
    assert_eq!(
        hub.capabilities_for(&unknown, SessionProfile::Agentic)
            .expect_err("unknown runtime")
            .code,
        Refusal::UnknownRuntime
    );
    assert_eq!(
        hub.capability_support_for(&unknown, SessionProfile::Agentic)
            .expect_err("unknown runtime")
            .code,
        Refusal::UnknownRuntime
    );
    assert_eq!(
        hub.probe_for(&unknown, SessionProfile::Agentic)
            .await
            .expect_err("unknown runtime")
            .code,
        Refusal::UnknownRuntime
    );
    assert_eq!(
        hub.open_session(&unknown, SessionOptions::new(fixture.cwd.clone()))
            .await
            .err()
            .expect("unknown runtime")
            .code,
        Refusal::UnknownRuntime
    );

    hub.registry().invalidate(&handle);
    assert_eq!(
        hub.runtime_handle(handle.as_str())
            .expect_err("closed handle")
            .code,
        Refusal::UnknownRuntime
    );
    let closed = hub
        .probe_for(&handle, SessionProfile::Agentic)
        .await
        .expect_err("closed handle");
    assert_eq!(closed.code, Refusal::UnknownRuntime);
    assert_eq!(closed.stage(), Some(FailureStage::Discovery));
    let reissued = hub
        .register_acp_agent(baseline_spec("custom-acp-bin"), &fixture.env())
        .await
        .expect("re-register after invalidation");
    assert_ne!(reissued, handle);
    assert!(hub.registry().resolve(&reissued).is_ok());
    hub.probe_for(&reissued, SessionProfile::Agentic)
        .await
        .expect("re-verified runtime probes");
}

#[tokio::test]
async fn invalid_id_refusal_does_not_echo_the_supplied_value() {
    let fixture = Fixture::new();
    fixture.write_program("custom-acp-bin", "#!/bin/sh\nexit 0\n", 0o755);
    let (hub, _, _, _) = recording_hub(&fixture.cwd);
    for id in [
        "custom/agent",
        "custom\nagent",
        "custom agent",
        "custom\u{7}agent",
    ] {
        let mut spec = baseline_spec("custom-acp-bin");
        spec.id = id.to_owned();
        let error = hub
            .register_acp_agent(spec, &fixture.env())
            .await
            .expect_err(id);
        assert_eq!(error.code, Refusal::InvalidInput, "{id}");
        assert!(error.message.starts_with("entry id: "), "{id}: {error}");
        assert!(!error.message.contains(id), "{id} echoed: {error}");
        assert!(
            !error.message.contains(&fixture.root_path()),
            "{id}: {error}"
        );
    }
    assert!(hub.registry().list().is_empty());
}

#[tokio::test]
async fn argv_with_nul_is_invalid_input_without_echo_and_allows_retry() {
    let fixture = Fixture::new();
    fixture.write_program("custom-acp-bin", "#!/bin/sh\nexit 0\n", 0o755);
    let (hub, _, _, _) = recording_hub(&fixture.cwd);
    let mut spec = baseline_spec("custom-acp-bin");
    spec.argv = vec!["safe-arg".to_owned(), "bad\0argv-marker".to_owned()];
    let error = hub
        .register_acp_agent(spec.clone(), &fixture.env())
        .await
        .expect_err("NUL argv");
    assert_eq!(error.code, Refusal::InvalidInput, "{error}");
    assert!(error.message.contains("entry `custom-agent`"), "{error}");
    assert!(
        !error.message.contains("argv-marker") && !error.message.contains('\0'),
        "{}",
        error.message
    );
    assert!(hub.registry().list().is_empty());
    let fixed = spec.with_argv(vec![String::new(), "with space".to_owned()]);
    let handle = hub
        .register_acp_agent(fixed, &fixture.env())
        .await
        .expect("corrected retry");
    let verified = hub.registry().resolve(&handle).expect("resolves");
    assert_eq!(verified.bindings.len(), 1);
    assert_eq!(verified.bindings[0].id, "acp");
    assert_eq!(verified.bindings[0].transport.args(), ["", "with space"]);
}

#[tokio::test]
async fn invalidated_registration_is_reverified_before_succeeding() {
    let fixture = Fixture::new();
    let program = fixture.write_program("custom-acp-bin", "#!/bin/sh\nexit 0\n", 0o755);
    let (hub, _, _, _) = recording_hub(&fixture.cwd);
    let spec = baseline_spec("custom-acp-bin");
    let handle = hub
        .register_acp_agent(spec.clone(), &fixture.env())
        .await
        .expect("registration");
    hub.registry().invalidate(&handle);
    fs::set_permissions(&program, fs::Permissions::from_mode(0o777)).expect("program mode");
    let error = hub
        .register_acp_agent(spec, &fixture.env())
        .await
        .expect_err("re-verification refuses an untrusted program");
    assert_eq!(error.code, Refusal::UntrustedFile, "{error}");
    assert_eq!(error.stage(), Some(FailureStage::Trust), "{error}");
    assert!(hub.registry().list().is_empty());
}

#[cfg(feature = "acp")]
static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg(feature = "acp")]
#[tokio::test]
async fn registered_runtime_forwards_client_info_and_inherits_caller_env() {
    use agents_hub::AcpDriver;

    let _guard = ENV_LOCK.lock().await;
    let fixture = Fixture::new();
    let capture = fixture.cwd.join("child-env.txt");
    let capture_path = capture.to_string_lossy().into_owned();
    fixture.write_program(
        "capture-acp",
        "#!/bin/sh\n/usr/bin/env > \"$1\" || exit 1\nexit 1\n",
        0o755,
    );
    // SAFETY: the static lock serializes process-environment mutation in this test binary.
    unsafe {
        std::env::set_var("AGENTS_HUB_CALLER_CANARY", "forwarded");
        std::env::set_var("AGENTS_HUB_TEST_HIDDEN", "hidden");
        std::env::set_var("FIXTURE_PLAN", "fixture-plan");
    }
    let spec = AcpAgentSpec::new("env-custom-agent".to_owned(), "capture-acp".to_owned())
        .with_argv(vec![capture_path.clone()])
        .with_client_info(Some(ClientInfo::new(
            "capture-client".to_owned(),
            "0.0.0-fixture".to_owned(),
        )));
    let hub = AgentsHub::with_drivers(vec![Arc::new(AcpDriver::new())], fixture.cwd.clone());
    let registered = hub
        .register_acp_agent(spec, &fixture.env())
        .await
        .expect("register capture agent");
    let mut probe_result = hub.probe_for(&registered, SessionProfile::Agentic).await;
    for _ in 0..2 {
        if capture.exists() {
            break;
        }
        probe_result = hub.probe_for(&registered, SessionProfile::Agentic).await;
    }
    // SAFETY: the static lock serializes process-environment mutation in this test binary.
    unsafe {
        std::env::remove_var("AGENTS_HUB_CALLER_CANARY");
        std::env::remove_var("AGENTS_HUB_TEST_HIDDEN");
        std::env::remove_var("FIXTURE_PLAN");
    }
    let captured = fs::read_to_string(&capture).unwrap_or_else(|error| {
        panic!("child environment capture: {error}; probe={probe_result:?}")
    });
    let child: HashMap<&str, &str> = captured
        .lines()
        .filter_map(|line| line.split_once('='))
        .collect();
    for (name, expected) in [
        ("AGENTS_HUB_CALLER_CANARY", "forwarded"),
        ("AGENTS_HUB_TEST_HIDDEN", "hidden"),
        ("FIXTURE_PLAN", "fixture-plan"),
    ] {
        assert_eq!(child.get(name).copied(), Some(expected), "{name}");
    }
    if let Ok(path) = std::env::var("PATH") {
        assert_eq!(child.get("PATH").copied(), Some(path.as_str()));
    }
    let verified = hub
        .registry()
        .resolve(&registered)
        .expect("registered runtime resolves");
    assert_eq!(
        verified.client_info,
        Some(ClientInfo::new(
            "capture-client".to_owned(),
            "0.0.0-fixture".to_owned(),
        ))
    );
}
