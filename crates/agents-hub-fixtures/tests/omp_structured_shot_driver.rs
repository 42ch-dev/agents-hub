#![cfg(unix)]

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents_hub::discovery::{Discovered, Discovery};
use agents_hub::manifest::CatalogBinding;
use agents_hub::{
    AgentsHub, Capabilities, CapabilitySupport, CatalogReason, CatalogSource, CatalogTier,
    Destination, Driver, DriverId, FrameSink, HostAuthStatus, ModelSelection,
    OmpStructuredShotDriver, ProfileBinding, PureReasoning, PureReasoningSupport, Refusal, Refused,
    RuntimeHandle, Session, SessionOptions, SessionProfile, StopReason, StructuredShotSupport,
    StructuredShotTask, Transport, TurnFrame, TurnRequest, VerifiedRuntime, classify,
    same_transport,
};
use agents_hub_dev::supervise::{Cleanup, ReclaimProof, TreeExit};
use serde::Deserialize;
use serde_json::{Value, json};
use tempfile::TempDir;

const HEADLESS_ARGS: &[&str] = &[
    "-p",
    "--mode",
    "json",
    "--output-schema-mode",
    "strict",
    "--no-session",
    "--no-tools",
    "--no-extensions",
    "--no-skills",
    "--no-rules",
    "--no-context-files",
    "--no-lsp",
    "--no-title",
];
const WAIT_BUDGET: Duration = Duration::from_secs(10);
// Full-workspace parallelism can delay fixture fork/exec well beyond the
// operational wait budget. Keep a separate firm readiness deadline so scheduler
// latency is not misreported as a driver timeout or reclaim failure.
const READY_BUDGET: Duration = Duration::from_secs(15);
// The session deadline includes fixture process startup. Keep enough margin
// that this test exercises the hung-turn timeout rather than scheduler latency.
const TURN_DEADLINE: Duration = Duration::from_secs(10);
const PROMPT: &str = "stdin-prompt-canary: keep this out of argv and frames";
const RAW_ENV_CANARY: &str = "raw-env-canary";
const RAW_STDERR_CANARY: &str = "raw-stderr-canary";
const RAW_TEXT_CANARY: &str = "raw-host-text-canary";

struct Fixture {
    _root: TempDir,
    hub: AgentsHub,
    runtime: RuntimeHandle,
    counter: Mutex<usize>,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("fixture root");
        let bin = root.path().join("bin");
        fs::create_dir_all(&bin).expect("fixture bin");
        let executable = bin.join("omp");
        if fs::hard_link(
            env!("CARGO_BIN_EXE_omp-structured-shot-fixture"),
            &executable,
        )
        .is_err()
        {
            fs::copy(
                env!("CARGO_BIN_EXE_omp-structured-shot-fixture"),
                &executable,
            )
            .expect("copy fixture executable");
        }
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755))
            .expect("fixture executable mode");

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
            counter: Mutex::new(0),
        }
    }

    fn caller(&self, scenario: &str) -> PathBuf {
        let index = {
            let mut counter = self.counter.lock().expect("fixture counter");
            *counter += 1;
            *counter
        };
        let dir = self._root.path().join(format!("caller-{index}-{scenario}"));
        fs::create_dir_all(&dir).expect("fixture caller");
        fs::write(dir.join("fixture-scenario"), scenario).expect("fixture scenario");
        fs::canonicalize(dir).expect("canonical fixture caller")
    }

    async fn open(&self, caller: &Path, timeout: Option<Duration>) -> Box<dyn Session> {
        let mut options =
            SessionOptions::new(caller.to_path_buf()).with_profile(SessionProfile::StructuredShot);
        options.timeout = timeout;
        self.hub
            .open_session(&self.runtime, options)
            .await
            .expect("open StructuredShot session")
    }
}

#[derive(Default, Clone)]
struct Recorder(std::sync::Arc<Mutex<Vec<TurnFrame>>>);

impl Recorder {
    fn frames(&self) -> Vec<TurnFrame> {
        self.0.lock().expect("recorder lock").clone()
    }
}

impl FrameSink for Recorder {
    fn push(&mut self, frame: TurnFrame) -> Result<(), Refused> {
        self.0.lock().expect("recorder lock").push(frame);
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
struct SchemaObservation {
    cwd: PathBuf,
    schema_path: PathBuf,
    schema: Value,
    file_mode: u32,
    directory_mode: u32,
    overlay_path: Option<PathBuf>,
    overlay_mode: Option<u32>,
    overlay_content: Option<String>,
    overlay_in_guard: bool,
    model_arg: Option<String>,
    home: PathBuf,
    home_in_guard: bool,
}

fn output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {"answer": {"type": "integer"}},
        "required": ["answer"],
    })
}

fn yielded() -> Value {
    json!({
        "answer": 42,
        "nested": {"ok": true},
        "items": ["alpha", 3, true],
    })
}

fn request(prompt: &str, schema: Value, _deadline: Option<Duration>) -> TurnRequest {
    TurnRequest::StructuredShot(StructuredShotTask::new(prompt.to_owned(), schema))
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> T {
    let bytes = fs::read(path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    serde_json::from_slice(&bytes)
        .unwrap_or_else(|error| panic!("parse {}: {error}", path.display()))
}

fn read_args(caller: &Path) -> Vec<String> {
    read_json(&caller.join("fixture-args.json"))
}

fn read_env(caller: &Path) -> BTreeMap<String, String> {
    read_json(&caller.join("fixture-env.json"))
}

fn read_observation(caller: &Path) -> SchemaObservation {
    read_json(&caller.join("fixture-schema-observation.json"))
}

fn read_pids(caller: &Path) -> Vec<u32> {
    fs::read_to_string(caller.join("fixture-pids"))
        .expect("fixture pids")
        .split_whitespace()
        .map(|value| value.parse().expect("fixture pid"))
        .collect()
}

fn read_exit_code(caller: &Path) -> i32 {
    fs::read_to_string(caller.join("fixture-exit-code"))
        .expect("fixture exit code")
        .trim()
        .parse()
        .expect("numeric fixture exit code")
}

fn read_transcript(caller: &Path) -> Vec<Value> {
    fs::read_to_string(caller.join("fixture-stdout.ndjson"))
        .expect("fixture transcript")
        .lines()
        .map(|line| serde_json::from_str(line).expect("fixture NDJSON frame"))
        .collect()
}

fn assert_schema_observation(
    caller: &Path,
    prompt: &str,
    expected_schema: &Value,
) -> SchemaObservation {
    let observation = read_observation(caller);
    assert_eq!(observation.cwd, caller, "fixture cwd");
    assert_eq!(&observation.schema, expected_schema, "schema file content");
    assert!(observation.schema_path.is_absolute(), "schema path");
    assert_eq!(observation.file_mode, 0o600, "schema file mode");
    assert_eq!(observation.directory_mode, 0o700, "guard directory mode");
    assert!(
        !observation.home_in_guard,
        "HOME must not be replaced by guard"
    );
    if let Some(real_home) = std::env::var_os("HOME") {
        assert_eq!(
            observation.home,
            PathBuf::from(real_home),
            "fixture must preserve ambient host HOME"
        );
    }

    let overlay_path = observation
        .overlay_path
        .as_ref()
        .expect("overlay path must be passed via --config");
    assert!(overlay_path.is_absolute(), "overlay path");
    assert!(observation.overlay_in_guard, "overlay must stay in guard");
    assert_eq!(observation.overlay_mode, Some(0o600), "overlay file mode");
    let overlay_content = observation
        .overlay_content
        .as_deref()
        .expect("overlay content");
    assert!(overlay_content.contains("update:\n  auto: false\n"));
    assert!(overlay_content.contains("telemetry:\n  otlpExportEnabled: false\n"));

    let args = read_args(caller);
    assert!(
        args.len() >= HEADLESS_ARGS.len() + 5,
        "fixture argv is incomplete: {args:?}"
    );
    let expected_prefix = HEADLESS_ARGS
        .iter()
        .map(|arg| (*arg).to_owned())
        .collect::<Vec<_>>();
    assert_eq!(
        &args[1..=HEADLESS_ARGS.len()],
        expected_prefix.as_slice(),
        "locked headless argv"
    );
    let config_flag = HEADLESS_ARGS.len() + 1;
    assert_eq!(args[config_flag], "--config", "overlay config flag");
    assert_eq!(
        PathBuf::from(&args[config_flag + 1]),
        *overlay_path,
        "overlay config path"
    );
    let schema_flag = args.len() - 2;
    assert_eq!(args[schema_flag], "--output-schema", "schema flag suffix");
    assert_eq!(
        PathBuf::from(&args[schema_flag + 1]),
        observation.schema_path,
        "schema path suffix"
    );
    assert!(
        !args.iter().any(|arg| arg.contains(prompt)),
        "prompt leaked into argv"
    );
    assert!(
        !args.iter().any(|arg| arg == &expected_schema.to_string()),
        "schema was passed inline instead of by private file"
    );

    let stdin = fs::read(caller.join("fixture-stdin.bin")).expect("fixture stdin");
    assert_eq!(stdin, prompt.as_bytes(), "stdin prompt");
    assert!(caller.join("fixture-stdin-eof").exists(), "stdin EOF");
    let env = read_env(caller);
    assert_eq!(
        Path::new(env.get("HOME").expect("fixture HOME")),
        observation.home,
        "fixture HOME"
    );
    observation
}

fn assert_private_cleanup(observation: &SchemaObservation) {
    assert!(
        !observation.schema_path.exists(),
        "schema file survived: {}",
        observation.schema_path.display()
    );
    if let Some(overlay_path) = &observation.overlay_path {
        assert!(
            !overlay_path.exists(),
            "overlay file survived: {}",
            overlay_path.display()
        );
    }
    let guard = observation.schema_path.parent().expect("schema guard");
    assert!(
        !guard.exists(),
        "schema guard survived: {}",
        guard.display()
    );
}

fn host_detail_tokens(
    caller: &Path,
    observation: Option<&SchemaObservation>,
    pids: &[u32],
) -> Vec<String> {
    let mut forbidden = vec![
        caller.as_os_str().to_string_lossy().into_owned(),
        RAW_ENV_CANARY.to_owned(),
        RAW_STDERR_CANARY.to_owned(),
        RAW_TEXT_CANARY.to_owned(),
        "fixture-session".to_owned(),
        PROMPT.to_owned(),
    ];
    if let Some(observation) = observation {
        forbidden.push(observation.schema_path.to_string_lossy().into_owned());
        forbidden.push(observation.home.to_string_lossy().into_owned());
    }
    if caller.join("fixture-args.json").exists() {
        forbidden.extend(read_args(caller));
    }
    forbidden.extend(pids.iter().map(|pid| pid.to_string()));
    forbidden.retain(|value| !value.is_empty());
    forbidden
}

fn assert_text_redacted(text: &str, forbidden: &[String]) {
    for value in forbidden {
        assert!(
            !text.contains(value.as_str()),
            "host detail leaked: {value:?}"
        );
    }
}

fn assert_error_chain_redacted(error: &Refused, forbidden: &[String]) {
    let mut current: Option<&(dyn std::error::Error + 'static)> = Some(error);
    for _ in 0..16 {
        let Some(error) = current else {
            return;
        };
        for text in [format!("{error}"), format!("{error:?}")] {
            assert_text_redacted(&text, forbidden);
        }
        current = error.source();
    }
    panic!("error chain exceeded depth bound");
}

fn assert_no_host_leaks(text: &str, caller: &Path, observation: &SchemaObservation, pids: &[u32]) {
    let forbidden = host_detail_tokens(caller, Some(observation), pids);
    assert_text_redacted(text, &forbidden);
}

fn assert_refused_redacted(
    error: &Refused,
    caller: &Path,
    observation: Option<&SchemaObservation>,
    pids: &[u32],
) {
    let forbidden = host_detail_tokens(caller, observation, pids);
    assert_error_chain_redacted(error, &forbidden);
}

fn group_members(pgid: u32) -> Vec<u32> {
    let output = Command::new("/bin/ps")
        .args(["-axo", "pgid=,stat=,pid="])
        .output()
        .expect("ps");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let group: u32 = fields.next()?.parse().ok()?;
            let stat = fields.next()?;
            let pid: u32 = fields.next()?.parse().ok()?;
            (group == pgid && !stat.starts_with('Z')).then_some(pid)
        })
        .collect()
}

async fn wait_for_file(path: &Path) {
    tokio::time::timeout(READY_BUDGET, async {
        while !path.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|error| {
        let entries = path
            .parent()
            .map(|parent| {
                fs::read_dir(parent)
                    .map(|entries| {
                        entries
                            .map(|entry| entry.map(|entry| entry.path()).unwrap_or_default())
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default()
            })
            .unwrap_or_default();
        panic!(
            "fixture never wrote {} within {READY_BUDGET:?}: {error}; entries={entries:?}",
            path.display()
        );
    });
}

async fn wait_for_group_member(pgid: u32, member: u32) {
    tokio::time::timeout(WAIT_BUDGET, async {
        while !group_members(pgid).contains(&member) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|error| {
        panic!("fixture descendant {member} never joined group {pgid}: {error}");
    });
}

fn assert_clean_proof(proof: &ReclaimProof) {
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

struct HangTeardown {
    session: Arc<dyn Session>,
    caller: PathBuf,
    armed: bool,
}

impl HangTeardown {
    fn new(session: Arc<dyn Session>, caller: PathBuf) -> Self {
        Self {
            session,
            caller,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for HangTeardown {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if let Ok(contents) = fs::read_to_string(self.caller.join("fixture-pids"))
            && let Some(pgid) = contents
                .split_whitespace()
                .next()
                .and_then(|value| value.parse::<u32>().ok())
            && pgid > 1
            && pgid != std::process::id()
        {
            let _ = Command::new("/bin/kill")
                .arg("-KILL")
                .arg(format!("-{pgid}"))
                .status();
        }

        // During unwinding the original Tokio runtime is already gone. The
        // process group is killed above; do not mask the primary failure with
        // a secondary reactor panic from best-effort async close.
        if std::thread::panicking() {
            return;
        }

        // Drop cannot await on the test runtime, so close on a separately bounded runtime.
        let session = Arc::clone(&self.session);
        let (sender, receiver) = std::sync::mpsc::channel();
        let _ = std::thread::spawn(move || {
            if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                let _ = runtime.block_on(tokio::time::timeout(WAIT_BUDGET, session.close()));
            }
            let _ = sender.send(());
        });
        let _ = receiver.recv_timeout(WAIT_BUDGET + Duration::from_secs(1));
    }
}

#[tokio::test]
async fn omp_third_binding_routes_structured_shot_to_isolated_headless_driver() {
    let manifest = Discovery::builtin_manifest().expect("built-in manifest");
    let entry = manifest
        .entries
        .iter()
        .find(|entry| entry.id == "omp")
        .expect("omp manifest entry");
    assert_eq!(
        entry
            .bindings
            .iter()
            .map(|binding| binding.id.as_str())
            .collect::<Vec<_>>(),
        vec!["acp", "pure_reasoning", "structured_shot"],
        "omp binding order"
    );
    assert_eq!(
        entry.bindings[0].transport,
        Transport::Acp {
            args: vec!["--mode".to_owned(), "acp".to_owned()],
        }
    );
    assert_eq!(
        entry.bindings[1].transport,
        Transport::Rpc {
            protocol: "omp-rpc".to_owned(),
            args: Vec::new(),
        }
    );
    assert_eq!(
        entry.catalog,
        Some(CatalogBinding::new(
            "pure_reasoning".to_owned(),
            CatalogSource::OmpRpcAvailableModels
        ))
    );

    let headless = Transport::Headless {
        protocol: "omp-headless".to_owned(),
        args: Vec::new(),
    };
    assert_eq!(entry.bindings[2].transport, headless);
    assert!(headless.args().is_empty());
    assert!(same_transport(
        &headless,
        &Transport::Headless {
            protocol: "omp-headless".to_owned(),
            args: vec!["different".to_owned()],
        }
    ));
    assert!(!same_transport(
        &headless,
        &Transport::Rpc {
            protocol: "omp-headless".to_owned(),
            args: Vec::new(),
        }
    ));
    assert!(!same_transport(
        &headless,
        &Transport::Headless {
            protocol: "other-headless".to_owned(),
            args: Vec::new(),
        }
    ));

    let driver = OmpStructuredShotDriver::new();
    assert_eq!(driver.id(), DriverId::OmpStructuredShot);
    assert_eq!(driver.transport(), headless);
    assert_eq!(
        driver.declared(),
        Capabilities {
            streaming: true,
            cancel: true,
            ..Capabilities::default()
        }
    );
    assert_eq!(
        driver.supported_profiles(),
        vec![SessionProfile::StructuredShot]
    );
    assert_eq!(
        driver.structured_shot_support(),
        StructuredShotSupport::all(CapabilitySupport::Supported)
    );
    assert_eq!(
        driver.pure_reasoning_support(),
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported)
    );
    assert!(!driver.supports_catalog(CatalogSource::OmpRpcAvailableModels));
    assert!(!driver.advertises_session_models());
    assert!(driver.protocol_has_no_listing());
    assert!(driver.supports_model_selection());

    let fixture = Fixture::new();
    assert_eq!(
        fixture.hub.driver(&headless).expect("headless driver").id(),
        DriverId::OmpStructuredShot
    );
    assert_eq!(
        fixture
            .hub
            .driver(&Transport::Acp {
                args: vec!["--mode".to_owned(), "acp".to_owned()],
            })
            .expect("ACP driver")
            .id(),
        DriverId::Acp
    );
    assert_eq!(
        fixture
            .hub
            .driver(&Transport::Rpc {
                protocol: "omp-rpc".to_owned(),
                args: Vec::new(),
            })
            .expect("RPC driver")
            .id(),
        DriverId::OmpRpc
    );
    assert_eq!(
        fixture
            .hub
            .supported_profiles(&fixture.runtime)
            .expect("profiles"),
        vec![
            SessionProfile::Agentic,
            SessionProfile::PureReasoning,
            SessionProfile::StructuredShot,
        ]
    );
    assert_eq!(
        fixture
            .hub
            .structured_shot_support_for(&fixture.runtime, SessionProfile::StructuredShot)
            .expect("StructuredShot support")
            .output_schema,
        CapabilitySupport::Supported
    );
}

#[tokio::test]
async fn catalog_strategy_reuses_omp_rpc_or_reports_protocol_has_no_listing() {
    let fixture = Fixture::new();
    let manifest = Discovery::builtin_manifest().expect("builtin manifest");
    let entry = manifest
        .entries
        .into_iter()
        .find(|entry| entry.id == "omp")
        .expect("omp entry");
    let adaptation = classify(
        &entry,
        &Discovered::Verified(fixture.runtime.clone()),
        &fixture.hub,
    );
    assert_eq!(adaptation.catalog_tier, CatalogTier::Catalog);
    assert_eq!(adaptation.catalog_reason, None);
    assert_eq!(
        adaptation.catalog_source,
        Some(CatalogSource::OmpRpcAvailableModels)
    );

    let no_rpc = AgentsHub::with_drivers(Vec::new(), fixture._root.path());
    let unregistered = classify(
        &entry,
        &Discovered::Verified(fixture.runtime.clone()),
        &no_rpc,
    );
    assert_eq!(unregistered.catalog_tier, CatalogTier::Unavailable);
    assert_eq!(
        unregistered.catalog_reason,
        Some(CatalogReason::DriverNotRegistered)
    );
    assert_eq!(unregistered.catalog_source, None);

    let executable = fixture._root.path().join("bin/omp");
    let verified = VerifiedRuntime::verify(
        "omp-structured-only".to_owned(),
        vec![ProfileBinding::new(
            "structured_shot".to_owned(),
            vec![SessionProfile::StructuredShot],
            Transport::Headless {
                protocol: "omp-headless".to_owned(),
                args: Vec::new(),
            },
        )],
        None,
        &executable,
    )
    .expect("verified structured-shot-only runtime");
    let runtime = fixture.hub.registry().issue(verified);
    let error = fixture
        .hub
        .list_models(&runtime)
        .await
        .expect_err("headless protocol has no listing");
    assert_eq!(error.code, Refusal::Unsupported);
    assert_eq!(
        error.message,
        "model catalog is unavailable (protocol_has_no_listing)"
    );
}

#[tokio::test]
async fn reasoning_effort_passes_thinking_flag_and_service_tier_refuses() {
    let fixture = Fixture::new();
    let driver = OmpStructuredShotDriver::new();
    assert!(driver.supports_reasoning_effort());
    assert!(!driver.supports_service_tier());

    let caller = fixture.caller("success");
    let mut options =
        SessionOptions::new(caller.clone()).with_profile(SessionProfile::StructuredShot);
    options.model = Some(
        ModelSelection::new("step-2-16k")
            .with_provider(Some("stepfun-cn".to_owned()))
            .with_reasoning_effort(Some("high".to_owned())),
    );
    let session = fixture
        .hub
        .open_session(&fixture.runtime, options)
        .await
        .expect("open structured-shot session with reasoning effort");
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(request(PROMPT, output_schema(), None), &mut recorder)
        .await
        .expect("reasoning-effort turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let proof = session.close().await.expect("close");
    let args = read_args(&caller);
    let position = args
        .iter()
        .position(|arg| arg == "--thinking")
        .expect("--thinking flag passed to omp fixture");
    assert_eq!(args.get(position + 1).map(String::as_str), Some("high"));
    assert_clean_proof(&proof);

    let caller = fixture.caller("success");
    let mut options =
        SessionOptions::new(caller.clone()).with_profile(SessionProfile::StructuredShot);
    options.model =
        Some(ModelSelection::new("step-2-16k").with_service_tier(Some("priority".to_owned())));
    let error = fixture
        .hub
        .open_session(&fixture.runtime, options)
        .await
        .err()
        .expect("service tier must refuse");
    assert_eq!(error.code, Refusal::Unsupported);
    assert!(!caller.join("fixture-args.json").exists());
}

#[tokio::test]
async fn binding_extras_append_after_sealed_args_and_collisions_refuse() {
    let fixture = Fixture::new();
    let manifest = Discovery::builtin_manifest().expect("built-in manifest");
    let entry = manifest
        .entries
        .iter()
        .find(|entry| entry.id == "omp")
        .expect("omp manifest entry")
        .clone();
    let executable = fixture._root.path().join("bin/omp");

    let mut bindings = entry.bindings.clone();
    bindings[2].transport = Transport::Headless {
        protocol: "omp-headless".to_owned(),
        args: vec!["--extra".to_owned(), "value".to_owned()],
    };
    let verified = VerifiedRuntime::verify(
        entry.id.clone(),
        bindings,
        entry.catalog.clone(),
        &executable,
    )
    .expect("verified runtime with extras");
    let runtime = fixture.hub.registry().issue(verified);
    let caller = fixture.caller("success");
    let session = OmpStructuredShotDriver::new()
        .open(
            &runtime,
            fixture.hub.registry(),
            SessionOptions::new(caller.clone()).with_profile(SessionProfile::StructuredShot),
        )
        .await
        .expect("open structured-shot session");
    let mut recorder = Recorder::default();
    session
        .turn(request(PROMPT, output_schema(), None), &mut recorder)
        .await
        .expect("turn with extras");
    let proof = session.close().await.expect("close");
    assert_clean_proof(&proof);
    let args = read_args(&caller);
    let expected_prefix = HEADLESS_ARGS
        .iter()
        .map(|arg| (*arg).to_owned())
        .collect::<Vec<_>>();
    assert_eq!(&args[1..=HEADLESS_ARGS.len()], expected_prefix.as_slice());
    assert_eq!(
        &args[args.len() - 2..],
        &["--extra".to_owned(), "value".to_owned()],
        "binding extras must be appended after sealed args"
    );

    let mut collision_bindings = entry.bindings.clone();
    collision_bindings[2].transport = Transport::Headless {
        protocol: "omp-headless".to_owned(),
        args: vec!["--mode=json".to_owned()],
    };
    let collision =
        VerifiedRuntime::verify(entry.id, collision_bindings, entry.catalog, &executable)
            .expect("verified runtime with collision");
    let collision_runtime = fixture.hub.registry().issue(collision);
    let collision_caller = fixture.caller("success");
    let error = OmpStructuredShotDriver::new()
        .open(
            &collision_runtime,
            fixture.hub.registry(),
            SessionOptions::new(collision_caller.clone())
                .with_profile(SessionProfile::StructuredShot),
        )
        .await
        .err()
        .expect("sealed option collision must refuse");
    assert_eq!(error.code, Refusal::InvalidInput);
    assert!(!collision_caller.join("fixture-args.json").exists());
}

#[tokio::test]
async fn probe_appends_binding_extras_after_sealed_args() {
    let fixture = Fixture::new();
    let manifest = Discovery::builtin_manifest().expect("built-in manifest");
    let entry = manifest
        .entries
        .iter()
        .find(|entry| entry.id == "omp")
        .expect("omp manifest entry")
        .clone();
    let executable = fixture._root.path().join("bin/omp");
    let probe_record = fixture._root.path().join("probe-argv.txt");
    let probe_wrapper = fixture._root.path().join("bin/omp-probe-wrapper");
    fs::write(
        &probe_wrapper,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nexit 0\n",
            probe_record.display()
        ),
    )
    .expect("probe wrapper");
    fs::set_permissions(&probe_wrapper, fs::Permissions::from_mode(0o755))
        .expect("probe wrapper mode");
    let mut bindings = entry.bindings.clone();
    bindings[2].transport = Transport::Headless {
        protocol: "omp-headless".to_owned(),
        args: vec!["--extra".to_owned(), "value".to_owned()],
    };
    let verified = VerifiedRuntime::verify(
        entry.id.clone(),
        bindings,
        entry.catalog.clone(),
        &probe_wrapper,
    )
    .expect("verified runtime with extras");
    let runtime = fixture.hub.registry().issue(verified);
    let report = OmpStructuredShotDriver::new()
        .probe(
            &runtime,
            fixture.hub.registry(),
            SessionProfile::StructuredShot,
        )
        .await
        .expect("probe with extras");
    assert_eq!(report.host_auth, HostAuthStatus::Unobserved);
    let _ = executable;
    let expected_prefix = HEADLESS_ARGS
        .iter()
        .map(|arg| (*arg).to_owned())
        .collect::<Vec<_>>();
    let args: Vec<String> = fs::read_to_string(&probe_record)
        .expect("probe argv")
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(&args[..HEADLESS_ARGS.len()], expected_prefix.as_slice());
    assert_eq!(
        &args[HEADLESS_ARGS.len()..],
        &[
            "--extra".to_owned(),
            "value".to_owned(),
            "--version".to_owned()
        ],
        "probe extras must be appended before the trailing --version"
    );
}

#[tokio::test]
async fn success_emits_only_the_last_yield_and_cleans_private_files() {
    let fixture = Fixture::new();
    let caller = fixture.caller("success");
    let session = fixture.open(&caller, None).await;
    let mut recorder = Recorder::default();
    let schema = output_schema();
    let result = session
        .turn(request(PROMPT, schema.clone(), None), &mut recorder)
        .await;
    let proof = session.close().await.expect("close successful session");
    let outcome = result.expect("successful StructuredShot turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);

    let frames = recorder.frames();
    assert_eq!(frames.len(), 1, "only the yielded JSON may be framed");
    let delta = match &frames[0] {
        TurnFrame::Text { delta } => delta,
        other => panic!("expected one Text frame, got {other:?}"),
    };
    let emitted: Value = serde_json::from_str(delta).expect("yielded JSON text frame");
    assert_eq!(emitted, yielded(), "last non-error yield payload");

    let observation = assert_schema_observation(&caller, PROMPT, &schema);
    let pids = read_pids(&caller);
    assert_no_host_leaks(delta, &caller, &observation, &pids);
    assert_no_host_leaks(&format!("{outcome:?}"), &caller, &observation, &pids);
    let transcript = read_transcript(&caller);
    assert_eq!(transcript[0]["type"].as_str(), Some("session"));
    assert_eq!(transcript[0]["cwd"].as_str(), caller.to_str());
    assert!(
        transcript
            .iter()
            .any(|frame| frame["type"].as_str() == Some("host_raw"))
    );
    let yields = transcript
        .iter()
        .filter(|frame| frame["toolName"].as_str() == Some("yield"))
        .count();
    assert_eq!(yields, 3, "error, decoy, and final yield frames");
    let last_yield = transcript
        .iter()
        .rev()
        .find(|frame| {
            frame["toolName"].as_str() == Some("yield") && frame["isError"] == Value::Bool(false)
        })
        .expect("final yield frame");
    assert_eq!(
        last_yield["result"]["details"],
        json!({"status": "success", "data": yielded()})
    );
    assert_eq!(
        transcript.last().and_then(|frame| frame["type"].as_str()),
        Some("agent_end")
    );

    assert_clean_proof(&proof);
    assert_private_cleanup(&observation);
}

#[tokio::test]
async fn envelope_multi_agent_end_and_sanitized_stderr_diagnostics() {
    let fixture = Fixture::new();

    for (scenario, expected) in [
        ("envelope-success", yielded()),
        ("multi-agent-end", yielded()),
        ("envelope-approved", json!({"status": "approved"})),
        (
            "envelope-nested-success",
            json!({"status": "success", "data": 1}),
        ),
        ("envelope-extra-sibling", yielded()),
    ] {
        let caller = fixture.caller(scenario);
        let session = fixture.open(&caller, None).await;
        let mut recorder = Recorder::default();
        let schema = output_schema();
        let outcome = session
            .turn(request(PROMPT, schema.clone(), None), &mut recorder)
            .await
            .unwrap_or_else(|error| panic!("{scenario} failed: {error:?}"));
        let proof = session.close().await.expect("close session");
        assert_eq!(outcome.stop, StopReason::EndTurn, "{scenario}");
        let frames = recorder.frames();
        assert_eq!(frames.len(), 1, "{scenario}: {frames:?}");
        let TurnFrame::Text { delta } = &frames[0] else {
            panic!("{scenario}: expected Text frame, got {:?}", frames[0]);
        };
        assert_eq!(
            serde_json::from_str::<Value>(delta).expect("yield JSON"),
            expected,
            "{scenario}"
        );
        let observation = assert_schema_observation(&caller, PROMPT, &schema);
        assert_clean_proof(&proof);
        assert_private_cleanup(&observation);
    }

    let caller = fixture.caller("envelope-aborted");
    let session = fixture.open(&caller, None).await;
    let mut recorder = Recorder::default();
    let schema = output_schema();
    let error = session
        .turn(request(PROMPT, schema.clone(), None), &mut recorder)
        .await
        .expect_err("aborted envelope must fail closed");
    let proof = session.close().await.expect("close session");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert!(recorder.frames().is_empty());
    let observation = assert_schema_observation(&caller, PROMPT, &schema);
    assert_clean_proof(&proof);
    assert_private_cleanup(&observation);
}

#[tokio::test]
async fn host_auth_refusal_is_stable_and_sanitized() {
    let fixture = Fixture::new();
    let caller = fixture.caller("auth-error-stderr");
    let session = fixture.open(&caller, None).await;
    let mut recorder = Recorder::default();
    let schema = output_schema();
    let error = session
        .turn(request(PROMPT, schema.clone(), None), &mut recorder)
        .await
        .expect_err("auth error stderr scenario must fail");
    let proof = session.close().await.expect("close session");
    assert_eq!(error.code, Refusal::HostAuthUnavailable);
    assert_eq!(
        error.message,
        "omp StructuredShot host authentication is unavailable; run omp /login or configure credentials in omp's own host configuration or the caller environment"
    );
    assert!(!error.message.contains("stderr:"));
    for forbidden in [
        "test-bearer-token-0000",
        "sk-test-not-real-0000",
        "OPENAI_API_KEY",
        ".omp/logs",
        ".log",
    ] {
        assert!(
            !error.message.contains(forbidden),
            "stderr secret leaked {forbidden:?} in {:?}",
            error.message
        );
    }
    let observation = assert_schema_observation(&caller, PROMPT, &schema);
    let pids = read_pids(&caller);
    assert_refused_redacted(&error, &caller, Some(&observation), &pids);
    assert_clean_proof(&proof);
    assert_private_cleanup(&observation);
}

#[tokio::test]
async fn upstream_rate_limit_stderr_is_classified_and_sanitized() {
    let fixture = Fixture::new();
    let caller = fixture.caller("rate-limit-stderr");
    let session = fixture.open(&caller, None).await;
    let mut recorder = Recorder::default();
    let schema = output_schema();
    let error = session
        .turn(request(PROMPT, schema.clone(), None), &mut recorder)
        .await
        .expect_err("rate-limit stderr scenario must fail");
    let proof = session.close().await.expect("close session");
    assert_eq!(error.code, Refusal::RateLimited);
    for forbidden in [
        "sk-test-not-real-0000",
        "OPENAI_API_KEY",
        "raw-stderr-canary",
        "stderr:",
    ] {
        assert!(
            !error.message.contains(forbidden),
            "stderr secret leaked {forbidden:?} in {:?}",
            error.message
        );
    }
    let observation = assert_schema_observation(&caller, PROMPT, &schema);
    let pids = read_pids(&caller);
    assert_refused_redacted(&error, &caller, Some(&observation), &pids);
    assert_clean_proof(&proof);
    assert_private_cleanup(&observation);
}

#[tokio::test]
async fn host_auth_cache_tracks_successful_turn() {
    let fixture = Fixture::new();
    let caller = fixture.caller("success");
    let entry = Discovery::builtin_manifest()
        .expect("builtin manifest")
        .entries
        .into_iter()
        .find(|entry| entry.id == "omp")
        .expect("omp entry");
    let host_auth = || {
        classify(
            &entry,
            &Discovered::Verified(fixture.runtime.clone()),
            &fixture.hub,
        )
        .profile_bindings
        .into_iter()
        .find(|row| row.profile == SessionProfile::StructuredShot)
        .expect("StructuredShot binding")
        .host_auth
    };
    assert_eq!(host_auth(), HostAuthStatus::Unobserved);

    let session = fixture.open(&caller, None).await;
    assert_eq!(host_auth(), HostAuthStatus::Unobserved);

    let mut recorder = Recorder::default();
    let outcome = session
        .turn(request(PROMPT, output_schema(), None), &mut recorder)
        .await
        .expect("successful StructuredShot turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_eq!(host_auth(), HostAuthStatus::Ready);
    assert_clean_proof(&session.close().await.expect("close StructuredShot session"));
}

#[tokio::test]
async fn preserves_host_auth_and_inherits_caller_env() {
    if std::env::var_os("OMP_SHOT_ENV_CHILD").is_none() {
        let temp = tempfile::tempdir().expect("env temp root");
        let home = temp.path().join("home");
        let xdg = temp.path().join("xdg");
        let omp_agent = temp.path().join("omp-agent");
        let pi_agent = temp.path().join("pi-agent");
        let pi_config = temp.path().join("pi-config");
        for dir in [&home, &xdg, &omp_agent, &pi_agent, &pi_config] {
            fs::create_dir_all(dir).expect("create env dir");
        }
        let status = Command::new(std::env::current_exe().expect("current test exe"))
            .args([
                "--exact",
                "preserves_host_auth_and_inherits_caller_env",
                "--nocapture",
            ])
            .env("OMP_SHOT_ENV_CHILD", "1")
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", &xdg)
            .env("OMP_AGENT_DIR", &omp_agent)
            .env("OMP_PROFILE", "work-profile")
            .env("PI_CODING_AGENT_DIR", &pi_agent)
            .env("PI_CONFIG_DIR", &pi_config)
            .env("STEPFUN_CN_API_KEY", "stepfun-test-canary")
            .env("DEEPSEEK_API_KEY", "deepseek-test-canary")
            .env("MINIMAX_API_KEY", "minimax-test-canary")
            .env("OPENAI_API_KEY", "openai-unrelated-canary")
            .env("AGENTS_HUB_ENV_INHERIT_CANARY", "arbitrary-caller-value")
            .status()
            .expect("spawn env isolation child test");
        assert!(status.success(), "env child test failed: {status}");
        return;
    }

    let fixture = Fixture::new();
    let caller = fixture.caller("success");
    let mut options =
        SessionOptions::new(caller.clone()).with_profile(SessionProfile::StructuredShot);
    options.model = Some(
        ModelSelection::new("step-2-16k".to_owned()).with_provider(Some("stepfun-cn".to_owned())),
    );
    let session = fixture
        .hub
        .open_session(&fixture.runtime, options)
        .await
        .expect("open model-selected StructuredShot session");
    let mut recorder = Recorder::default();
    let schema = output_schema();
    let outcome = session
        .turn(request(PROMPT, schema.clone(), None), &mut recorder)
        .await
        .expect("model-selected turn");
    let proof = session.close().await.expect("close session");
    assert_eq!(outcome.stop, StopReason::EndTurn);

    let observation = assert_schema_observation(&caller, PROMPT, &schema);
    assert_eq!(
        observation.model_arg.as_deref(),
        Some("stepfun-cn/step-2-16k")
    );
    let overlay = observation
        .overlay_content
        .as_deref()
        .expect("overlay content");
    assert!(overlay.contains("retry:\n  modelFallback: false\n"));
    assert!(overlay.contains("providers:\n  \"stepfun-cn\":\n    serverSideFallback: false\n"));

    let env = read_env(&caller);
    for key in [
        "HOME",
        "XDG_CONFIG_HOME",
        "OMP_AGENT_DIR",
        "OMP_PROFILE",
        "PI_CODING_AGENT_DIR",
        "PI_CONFIG_DIR",
    ] {
        assert_eq!(
            env.get(key).map(String::as_str),
            std::env::var(key).ok().as_deref(),
            "host auth env {key} must be preserved"
        );
    }
    for key in [
        "STEPFUN_CN_API_KEY",
        "DEEPSEEK_API_KEY",
        "MINIMAX_API_KEY",
        "OPENAI_API_KEY",
        "AGENTS_HUB_ENV_INHERIT_CANARY",
    ] {
        assert_eq!(
            env.get(key).map(String::as_str),
            std::env::var(key).ok().as_deref(),
            "caller env {key} was not inherited"
        );
    }
    assert_clean_proof(&proof);
    assert_private_cleanup(&observation);
}

#[tokio::test]
async fn exit_codes_map_to_refusals_without_host_detail_leaks() {
    // The stable refusal vocabulary has no schema or cost-cap variants, so
    // output-schema, request/runtime, and cost-cap exits are protocol refusals.
    let cases = [
        ("missing-yield", 4, Refusal::ProtocolError, output_schema()),
        (
            "exit-four-with-valid-yield",
            4,
            Refusal::ProtocolError,
            output_schema(),
        ),
        (
            "invalid-schema",
            2,
            Refusal::InvalidInput,
            json!({"type": "not_a_real_type"}),
        ),
        ("request-error", 1, Refusal::ProtocolError, output_schema()),
        ("cost-cap", 3, Refusal::ProtocolError, output_schema()),
    ];
    for (scenario, exit_code, expected_refusal, schema) in cases {
        let fixture = Fixture::new();
        let caller = fixture.caller(scenario);
        let session = fixture.open(&caller, None).await;
        let mut recorder = Recorder::default();
        let result = session
            .turn(request(PROMPT, schema.clone(), None), &mut recorder)
            .await;
        let proof = session.close().await.expect("close refused session");
        let error = result.expect_err("fixture failure must refuse");
        assert_eq!(error.code, expected_refusal, "scenario {scenario}");
        assert!(recorder.frames().is_empty(), "scenario {scenario}");
        assert_eq!(read_exit_code(&caller), exit_code, "scenario {scenario}");

        let observation = assert_schema_observation(&caller, PROMPT, &schema);
        let pids = read_pids(&caller);
        assert_refused_redacted(&error, &caller, Some(&observation), &pids);
        assert_clean_proof(&proof);
        assert_private_cleanup(&observation);
    }
}

#[tokio::test]
async fn structured_shot_driver_refuses_other_profiles_without_spawning() {
    let fixture = Fixture::new();
    let driver = OmpStructuredShotDriver::new();
    for profile in [SessionProfile::Agentic, SessionProfile::PureReasoning] {
        let caller = fixture.caller("success");
        let result = driver
            .open(
                &fixture.runtime,
                fixture.hub.registry(),
                SessionOptions::new(caller.clone()).with_profile(profile),
            )
            .await;
        match result {
            Ok(session) => {
                let _ = session.close().await;
                panic!("{profile} open unexpectedly succeeded");
            }
            Err(error) => {
                assert_eq!(error.code, Refusal::Unsupported, "{profile}");
                assert_refused_redacted(&error, &caller, None, &[]);
            }
        }
        assert!(!caller.join("fixture-args.json").exists(), "{profile}");
        assert!(!caller.join("fixture-pids").exists(), "{profile}");
    }

    let caller = fixture.caller("success");
    let session = fixture.open(&caller, None).await;
    let mut recorder = Recorder::default();
    let pure = PureReasoning::new(
        Destination::new(
            "loopback".to_owned(),
            "synthetic-model".to_owned(),
            "openai-completions".to_owned(),
            "http://127.0.0.1:43117/v1".to_owned(),
        ),
        "{}".to_owned(),
        json!({}),
    )
    .expect("fixture PureReasoning request");
    let requests = [
        TurnRequest::Agentic {
            prompt: PROMPT.to_owned(),
        },
        TurnRequest::PureReasoning(pure),
    ];
    let mut results = Vec::new();
    for request in requests {
        results.push(session.turn(request, &mut recorder).await);
    }
    let proof = session.close().await.expect("close unspawned session");
    for result in results {
        let error = result.expect_err("non-StructuredShot turn");
        assert_eq!(error.code, Refusal::Unsupported);
        assert_refused_redacted(&error, &caller, None, &[]);
    }
    assert!(recorder.frames().is_empty());
    assert!(!caller.join("fixture-args.json").exists());
    assert!(!caller.join("fixture-stdin.bin").exists());
    assert_eq!(proof.pgid, None);
    assert_eq!(proof.cleanup, Cleanup::NotNeeded);
}

#[tokio::test]
async fn cancel_reclaims_the_hung_fixture_process_tree() {
    let fixture = Fixture::new();
    let caller = fixture.caller("hang");
    let session: Arc<dyn Session> = Arc::from(fixture.open(&caller, None).await);
    let mut teardown = HangTeardown::new(Arc::clone(&session), caller.clone());
    let recorder = Recorder::default();
    let turn_session = Arc::clone(&session);
    let mut turn_recorder = recorder.clone();
    let turn = tokio::spawn(async move {
        turn_session
            .turn(request(PROMPT, output_schema(), None), &mut turn_recorder)
            .await
    });

    wait_for_file(&caller.join("fixture-ready")).await;
    let pids = read_pids(&caller);
    assert_eq!(pids.len(), 2, "leader and descendant pids: {pids:?}");
    assert_ne!(pids[0], pids[1], "leader and descendant must differ");
    wait_for_group_member(pids[0], pids[1]).await;

    let cancel_result = tokio::time::timeout(WAIT_BUDGET, session.cancel())
        .await
        .expect("cancel settle budget");
    let proof = tokio::time::timeout(WAIT_BUDGET, session.close())
        .await
        .expect("close cancelled session settle budget")
        .expect("close cancelled session");
    teardown.disarm();
    let outcome = tokio::time::timeout(WAIT_BUDGET, turn)
        .await
        .expect("cancelled turn settle budget")
        .expect("cancelled turn join")
        .expect("cancelled turn outcome");
    cancel_result.expect("cancel");
    assert_eq!(outcome.stop, StopReason::Cancelled);
    assert!(recorder.frames().is_empty());

    let observation = assert_schema_observation(&caller, PROMPT, &output_schema());
    assert_no_host_leaks(&format!("{outcome:?}"), &caller, &observation, &pids);
    assert_clean_proof(&proof);
    assert!(group_members(proof.pgid.unwrap_or(pids[0])).is_empty());
    assert_private_cleanup(&observation);
}

#[tokio::test]
async fn deadline_timeout_reclaims_the_hung_fixture_process_tree() {
    let fixture = Fixture::new();
    let caller = fixture.caller("hang");
    let session: Arc<dyn Session> = Arc::from(fixture.open(&caller, Some(TURN_DEADLINE)).await);
    let mut teardown = HangTeardown::new(Arc::clone(&session), caller.clone());
    let recorder = Recorder::default();
    let turn_session = Arc::clone(&session);
    let mut turn_recorder = recorder.clone();
    let turn = tokio::spawn(async move {
        turn_session
            .turn(request(PROMPT, output_schema(), None), &mut turn_recorder)
            .await
    });

    wait_for_file(&caller.join("fixture-ready")).await;
    let pids = read_pids(&caller);
    assert_eq!(pids.len(), 2, "leader and descendant pids: {pids:?}");
    assert_ne!(pids[0], pids[1], "leader and descendant must differ");
    wait_for_group_member(pids[0], pids[1]).await;

    let result = tokio::time::timeout(TURN_DEADLINE + WAIT_BUDGET, turn)
        .await
        .expect("timed turn settle budget")
        .expect("timed turn join");
    let proof = tokio::time::timeout(WAIT_BUDGET, session.close())
        .await
        .expect("close timed session settle budget")
        .expect("close timed session");
    teardown.disarm();
    let error = result.expect_err("hung fixture must time out");
    assert_eq!(error.code, Refusal::Timeout);
    assert!(error.prompt_dispatched);
    assert!(recorder.frames().is_empty());

    let observation = assert_schema_observation(&caller, PROMPT, &output_schema());
    assert_refused_redacted(&error, &caller, Some(&observation), &pids);
    assert_clean_proof(&proof);
    assert!(group_members(proof.pgid.unwrap_or(pids[0])).is_empty());
    assert_private_cleanup(&observation);
}
