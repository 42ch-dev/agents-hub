#![cfg(unix)]
// Tests serialize environment mutations with a process-wide lock held across awaits.
#![allow(clippy::await_holding_lock)]

mod common;

use common::{
    ApprovalReply, HostEnv, Recorder, ScriptedApprovalHandler, assert_clean_proof,
    assert_error_chain_redacted, assert_no_group_members, discover_verified, group_members,
    install_fixture, lock_env, probe_env_for, read_env_kv, setup_fixture_home, write_executable,
};

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use agents_hub::discovery::ProbeEnv;
use agents_hub::{
    AcpDriver, AgentsHub, ApprovalDecision, ApprovalKind, Capabilities, CapabilitySupport,
    CatalogBinding, CatalogSource, ClaudeDriver, CodexDriver, ContentBlock, Driver, DriverId,
    DshDriver, HostAuthStatus, McpServer, McpTransport, ModelInfo, ModelSelection, OmpRpcDriver,
    PermissionMode, PiRpcDriver, ProfileBinding, ProviderInfo, Refusal, Refused, RuntimeRegistry,
    SandboxPolicy, Session, SessionOptions, SessionProfile, StopReason, StructuredShotTask,
    Transport, TurnFrame, TurnRequest, readonly_reason,
};
use agents_hub_dev::CodexCatalogDriver;
use tempfile::TempDir;

fn codex_bindings() -> Vec<ProfileBinding> {
    vec![ProfileBinding::new(
        "agentic".to_owned(),
        vec![SessionProfile::Agentic, SessionProfile::StructuredShot],
        Transport::NativeSdk {
            sdk: agents_hub::Sdk::Codex,
            args: Vec::new(),
        },
    )]
}

fn codex_catalog() -> Option<CatalogBinding> {
    Some(CatalogBinding::new(
        "agentic".to_owned(),
        CatalogSource::CodexModelList,
    ))
}

struct Fixture {
    _root: TempDir,
    home: PathBuf,
}

impl Fixture {
    fn new(_plan: &str) -> Self {
        let (root, home) =
            setup_fixture_home("codex", env!("CARGO_BIN_EXE_codex-app-server-fixture"));
        Self { _root: root, home }
    }

    fn env(&self) -> ProbeEnv {
        probe_env_for(&self.home)
    }

    async fn discover(&self, registry: &RuntimeRegistry) -> agents_hub::RuntimeHandle {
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
        runtime: &agents_hub::RuntimeHandle,
        mode: Option<PermissionMode>,
    ) -> Box<dyn Session> {
        self.open_with(
            registry,
            runtime,
            SessionOptions::new(self.home.clone())
                .with_permission_mode(mode.unwrap_or(PermissionMode::DenyAll)),
        )
        .await
        .expect("open native session")
    }

    async fn open_with(
        &self,
        registry: &RuntimeRegistry,
        runtime: &agents_hub::RuntimeHandle,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        CodexDriver.open(runtime, registry, options).await
    }

    fn verified_runtime(&self, registry: &RuntimeRegistry) -> agents_hub::RuntimeHandle {
        let verified = agents_hub::VerifiedRuntime::verify(
            "codex".to_owned(),
            codex_bindings(),
            codex_catalog(),
            &self.home.join("bin/codex"),
        )
        .expect("verified fixture runtime");
        registry.issue(verified)
    }
}

fn stdio_server(name: &str, command: &str, args: &[&str], env_keys: &[&str]) -> McpServer {
    McpServer::new(
        name.to_owned(),
        McpTransport::Stdio {
            command: command.to_owned(),
            args: args.iter().map(|value| (*value).to_owned()).collect(),
            env_keys: env_keys.iter().map(|value| (*value).to_owned()).collect(),
        },
    )
}

async fn open_hub_session(fixture: &Fixture, options: SessionOptions) -> Box<dyn Session> {
    let executable = fixture.home.join("bin/codex");
    let verified = agents_hub::VerifiedRuntime::verify(
        "codex".to_owned(),
        codex_bindings(),
        codex_catalog(),
        &executable,
    )
    .expect("verified fixture runtime");
    let hub = AgentsHub::with_drivers(
        vec![Arc::new(CodexDriver) as Arc<dyn Driver>],
        fixture.home.clone(),
    );
    let handle = hub.registry().issue(verified);
    hub.open_session(&handle, options)
        .await
        .expect("open hub session")
}

struct FixtureEnv;

impl FixtureEnv {
    fn set(fixture: &Fixture, plan: &str) -> Self {
        unsafe {
            std::env::set_var("FIXTURE_PLAN", plan);
            std::env::set_var("FIXTURE_PLAN_FILE", fixture.home.join("turn-started"));
            std::env::set_var("FIXTURE_PID_FILE", fixture.home.join("pids"));
            std::env::set_var("FIXTURE_REQUESTS_FILE", fixture.home.join("requests"));
        }
        Self
    }
}

impl Drop for FixtureEnv {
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

const SECRET_ENV: [(&str, &str); 5] = [
    ("OPENAI_API_KEY", "sentinel-openai-key"),
    ("ANTHROPIC_API_KEY", "sentinel-anthropic-key"),
    ("TEST_TOKEN", "sentinel-test-token"),
    ("SOME_SECRET", "sentinel-some-secret"),
    ("GOOGLE_API_KEY", "sentinel-google-key"),
];

fn catalog_home_for(plan: &str) -> TempDir {
    let home = tempfile::tempdir().expect("catalog home");
    fs::write(home.path().join("fixture-plan"), plan).expect("catalog fixture plan");
    home
}

fn assert_catalog_home_witness(home: &Path) {
    assert_eq!(
        fs::read_to_string(home.join("fixture-home")).expect("fixture HOME witness"),
        home.to_string_lossy().as_ref()
    );
}

fn catalog_request_methods(home: &Path) -> Vec<String> {
    fs::read_to_string(home.join("fixture-requests"))
        .expect("fixture requests")
        .lines()
        .map(|line| line.split_whitespace().next().expect("method").to_owned())
        .collect()
}

fn catalog_model_list_params(home: &Path) -> Vec<Option<String>> {
    fs::read_to_string(home.join("fixture-requests.model-list"))
        .expect("fixture model/list params")
        .lines()
        .map(|line| {
            let params: serde_json::Value = serde_json::from_str(line).expect("model/list params");
            params
                .get("modelProvider")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
        .collect()
}

fn fixture_model(id: &str, display_name: Option<&str>) -> ModelInfo {
    let model = ModelInfo::new(id.to_owned(), None, None)
        .with_description(Some("fixture".to_owned()))
        .with_default_reasoning_effort(Some("medium".to_owned()));
    match display_name {
        Some(name) => model.with_display_name(Some(name.to_owned())),
        None => model,
    }
}

fn fixture_provider(
    id: &str,
    display_name: Option<&str>,
    is_default: bool,
    models: Vec<ModelInfo>,
) -> ProviderInfo {
    let provider = ProviderInfo::new(id.to_owned(), models).with_is_default(is_default);
    match display_name {
        Some(name) => provider.with_display_name(Some(name.to_owned())),
        None => provider,
    }
}

fn catalog_pid(home: &Path) -> u32 {
    fs::read_to_string(home.join("fixture-pids"))
        .expect("fixture pid")
        .split_whitespace()
        .next()
        .and_then(|value| value.parse().ok())
        .expect("fixture pid")
}

fn env_capture_wrapper(fixture: &Fixture, capture: &Path, name: &str) -> PathBuf {
    let executable = fixture.home.join("bin").join(name);
    let fixture_binary = fixture.home.join("bin/codex");
    write_executable(
        &executable,
        &format!(
            "#!/bin/sh\n/usr/bin/env > '{}'\nexec '{}' \"$@\"\n",
            capture.display(),
            fixture_binary.display()
        ),
    );
    executable
}

fn read_env_capture(path: &Path) -> std::collections::BTreeMap<String, String> {
    read_env_kv(path)
}

async fn wait_turn_started(fixture: &Fixture) {
    let path = fixture.home.join("turn-started");
    for _ in 0..500 {
        if path.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("fixture never started a turn");
}

// A streamed frame proves the driver passed turn/start and entered the active
// drain path; the fixture's turn-started file is written before that response.
async fn wait_for_text(recorder: &Recorder, expected: &str) {
    for _ in 0..500 {
        if recorder
            .frames()
            .iter()
            .any(|frame| matches!(frame, TurnFrame::Text { delta } if delta == expected))
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("fixture never emitted {expected:?}");
}

async fn wait_pids(path: &Path, count: usize) -> Vec<u32> {
    for _ in 0..500 {
        if let Ok(contents) = fs::read_to_string(path) {
            let pids: Vec<u32> = contents
                .split_whitespace()
                .filter_map(|value| value.parse().ok())
                .collect();
            if pids.len() >= count {
                return pids;
            }
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("fixture pid file incomplete");
}

async fn open_handshake(fixture: &Fixture) -> Result<Box<dyn Session>, Refused> {
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    CodexDriver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(fixture.home.clone()).with_permission_mode(PermissionMode::DenyAll),
        )
        .await
}

fn fixture_pid(fixture: &Fixture) -> u32 {
    let contents = fs::read_to_string(fixture.home.join("pids")).expect("read fixture pid");
    contents
        .split_whitespace()
        .next()
        .and_then(|value| value.parse().ok())
        .expect("fixture pid")
}

#[tokio::test]
async fn delayed_thread_start_completes_handshake_without_model_list() {
    let _lock = lock_env();
    for plan in ["delayed-handshake", "delayed-thread-start"] {
        let fixture = Fixture::new(plan);
        let _env = FixtureEnv::set(&fixture, plan);
        let started = std::time::Instant::now();
        let session = open_handshake(&fixture).await.expect("delayed handshake");
        assert!(started.elapsed() < Duration::from_secs(10), "plan {plan}");
        let requests = fs::read_to_string(fixture.home.join("requests")).expect("fixture requests");
        assert_eq!(requests.matches("model/list").count(), 0, "plan {plan}");
        assert_eq!(requests.matches("thread/start").count(), 1, "plan {plan}");
        session.close().await.expect("close");
        assert_no_group_members(fixture_pid(&fixture)).await;
    }
}

#[tokio::test]
async fn catalog_model_list_reads_models_without_thread_start_or_prompt() {
    let _lock = lock_env();
    let fixture = Fixture::new("models");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let catalog_home = catalog_home_for("models");
    let started = std::time::Instant::now();
    let catalog = CodexCatalogDriver::new(catalog_home.path())
        .list_models(&runtime, &registry)
        .await
        .expect("codex catalog");
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(catalog.source, CatalogSource::CodexModelList);
    assert!(!catalog.customizable);
    assert_eq!(
        catalog.readonly_reason.as_deref(),
        Some(readonly_reason::RUNTIME_MANAGED_DESTINATION)
    );
    assert_eq!(catalog.default_provider.as_deref(), Some("openai"));
    assert_eq!(catalog.default_model.as_deref(), Some("fixture-visible"));
    assert_eq!(
        catalog.providers,
        vec![fixture_provider(
            "openai",
            Some("openai"),
            true,
            vec![fixture_model("fixture-visible", Some("Fixture Visible")).with_is_default(true)]
        )]
    );
    let model = &catalog.providers[0].models[0];
    assert_eq!(model.context_window, None);
    assert_eq!(model.max_output_tokens, None);
    assert!(model.capabilities.is_empty());
    assert!(model.input_modalities.is_empty());
    assert!(model.reasoning_efforts.is_empty());
    assert!(model.service_tiers.is_empty());
    assert_eq!(model.upgrade, None);
    assert_catalog_home_witness(catalog_home.path());
    let requests =
        fs::read_to_string(catalog_home.path().join("fixture-requests")).expect("fixture requests");
    assert_eq!(
        catalog_request_methods(catalog_home.path()),
        vec![
            "initialize".to_owned(),
            "initialized".to_owned(),
            "modelProvider/list".to_owned(),
            "model/list".to_owned()
        ]
    );
    assert!(!requests.contains("thread/start"));
    assert!(!requests.contains("turn/start"));
    assert!(!catalog_home.path().join("fixture-turn-started").exists());
    assert_no_group_members(catalog_pid(catalog_home.path())).await;
}

#[tokio::test]
async fn catalog_model_list_handshake_failure_reclaims_without_thread_start() {
    let _lock = lock_env();
    let fixture = Fixture::new("model-list-error");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let catalog_home = catalog_home_for("model-list-error");
    let error = CodexCatalogDriver::new(catalog_home.path())
        .list_models(&runtime, &registry)
        .await
        .expect_err("model/list failure");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert_catalog_home_witness(catalog_home.path());
    let requests =
        fs::read_to_string(catalog_home.path().join("fixture-requests")).expect("fixture requests");
    assert_eq!(
        catalog_request_methods(catalog_home.path()),
        vec![
            "initialize".to_owned(),
            "initialized".to_owned(),
            "modelProvider/list".to_owned(),
            "model/list".to_owned()
        ]
    );
    assert!(!requests.contains("thread/start"));
    assert_no_group_members(catalog_pid(catalog_home.path())).await;
}

#[tokio::test]
async fn catalog_model_list_follows_next_cursor_pages() {
    let _lock = lock_env();
    let fixture = Fixture::new("models-paginated");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let catalog_home = catalog_home_for("models-paginated");
    let catalog = CodexCatalogDriver::new(catalog_home.path())
        .list_models(&runtime, &registry)
        .await
        .expect("paginated codex catalog");
    assert_eq!(
        catalog.providers,
        vec![fixture_provider(
            "openai",
            Some("openai"),
            true,
            vec![
                fixture_model("fixture-page-1", Some("fixture-page-1")),
                fixture_model("fixture-page-2", Some("fixture-page-2")),
            ]
        )]
    );
    assert_catalog_home_witness(catalog_home.path());
    assert_eq!(
        catalog_request_methods(catalog_home.path()),
        vec![
            "initialize".to_owned(),
            "initialized".to_owned(),
            "modelProvider/list".to_owned(),
            "model/list".to_owned(),
            "model/list".to_owned()
        ]
    );
    let requests =
        fs::read_to_string(catalog_home.path().join("fixture-requests")).expect("fixture requests");
    assert!(!requests.contains("thread/start"));
    assert!(!requests.contains("turn/start"));
    assert!(!catalog_home.path().join("fixture-turn-started").exists());
    assert_no_group_members(catalog_pid(catalog_home.path())).await;
}

#[tokio::test]
async fn catalog_model_list_skips_unsafe_model_ids() {
    let _lock = lock_env();
    let fixture = Fixture::new("models-unsafe");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let catalog_home = catalog_home_for("models-unsafe");
    let catalog = CodexCatalogDriver::new(catalog_home.path())
        .list_models(&runtime, &registry)
        .await
        .expect("sanitized codex catalog");
    assert_eq!(
        catalog.providers,
        vec![fixture_provider(
            "openai",
            Some("openai"),
            true,
            vec![
                fixture_model("fixture-visible", Some("fixture-visible")),
                fixture_model("openai/gpt-5", Some("openai/gpt-5")),
                fixture_model(
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUV",
                    Some("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUV")
                ),
            ]
        )]
    );
    let text = serde_json::to_string(&catalog).expect("catalog json");
    for marker in [
        "alice",
        "api_key",
        "secret",
        "file://",
        "user:pass",
        "gateway.example",
        "private-model",
        "sk-proj-",
        "eyJ",
    ] {
        assert!(
            !text.contains(marker),
            "unsafe catalog value leaked: {marker}"
        );
    }
    assert_catalog_home_witness(catalog_home.path());
    assert_no_group_members(catalog_pid(catalog_home.path())).await;
}

#[tokio::test]
async fn catalog_model_selection_round_trips_to_agentic_and_structured_shot() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let catalog_home = catalog_home_for("models");
    let catalog = CodexCatalogDriver::new(catalog_home.path())
        .list_models(&runtime, &registry)
        .await
        .expect("codex catalog");
    let provider = catalog.providers[0].id.clone();
    assert_eq!(provider, "openai");
    let selection = ModelSelection::new(catalog.providers[0].models[0].model_id.clone())
        .with_provider(Some(provider));

    for profile in [SessionProfile::Agentic, SessionProfile::StructuredShot] {
        let session = fixture
            .open_with(
                &registry,
                &runtime,
                SessionOptions::new(fixture.home.clone())
                    .with_profile(profile)
                    .with_model(Some(selection.clone())),
            )
            .await
            .expect("catalog selection opens session");
        let params = params_witness(&fixture.home.join("requests.thread-start"));
        assert_eq!(params["modelProvider"], "openai");
        assert_eq!(params["model"], "fixture-visible");
        let mut recorder = Recorder::default();
        let request = match profile {
            SessionProfile::Agentic => TurnRequest::Agentic {
                prompt: "catalog selection".to_owned(),
            },
            SessionProfile::StructuredShot => TurnRequest::StructuredShot(StructuredShotTask::new(
                "catalog selection".to_owned(),
                serde_json::json!({
                    "type": "object",
                    "properties": {"answer": {"type": "string"}},
                    "required": ["answer"]
                }),
            )),
            _ => unreachable!("profile loop is bounded"),
        };
        let outcome = session
            .turn(request, &mut recorder)
            .await
            .expect("catalog turn");
        assert_eq!(outcome.stop, StopReason::EndTurn);
        session.close().await.expect("close");
        assert_no_group_members(fixture_pid(&fixture)).await;
    }
}

#[tokio::test]
async fn catalog_lists_custom_default_and_secondary_providers_in_order() {
    let _lock = lock_env();
    let fixture = Fixture::new("models-multi-provider");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let catalog_home = catalog_home_for("models-multi-provider");
    let catalog = CodexCatalogDriver::new(catalog_home.path())
        .list_models(&runtime, &registry)
        .await
        .expect("multi-provider catalog");
    assert_eq!(catalog.default_provider.as_deref(), Some("custom-gw"));
    assert_eq!(
        catalog.providers,
        vec![
            fixture_provider(
                "custom-gw",
                Some("custom-gw"),
                true,
                vec![fixture_model(
                    "custom-default-model",
                    Some("custom-default-model")
                )],
            ),
            fixture_provider(
                "openai",
                Some("openai"),
                false,
                vec![fixture_model("openai-model", Some("openai-model"))],
            ),
        ]
    );
    assert_eq!(
        catalog_model_list_params(catalog_home.path()),
        vec![
            None,
            Some("openai".to_owned()),
            Some("empty-provider".to_owned()),
            Some("bad-provider".to_owned()),
        ]
    );
    assert_eq!(
        catalog_request_methods(catalog_home.path()),
        vec![
            "initialize".to_owned(),
            "initialized".to_owned(),
            "modelProvider/list".to_owned(),
            "model/list".to_owned(),
            "model/list".to_owned(),
            "model/list".to_owned(),
            "model/list".to_owned(),
        ]
    );
    assert_no_group_members(catalog_pid(catalog_home.path())).await;
}

#[tokio::test]
async fn catalog_legacy_provider_list_falls_back_once_to_safe_config_provider() {
    let _lock = lock_env();
    for (plan, expected_provider) in [
        ("models-legacy-custom", "custom-gw"),
        ("models-legacy-default", "openai"),
        ("models-legacy-unsafe", "openai"),
    ] {
        let fixture = Fixture::new(plan);
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let catalog_home = catalog_home_for(plan);
        let catalog = CodexCatalogDriver::new(catalog_home.path())
            .list_models(&runtime, &registry)
            .await
            .expect("legacy catalog fallback");
        assert_eq!(
            catalog.providers,
            vec![fixture_provider(
                expected_provider,
                None,
                true,
                vec![fixture_model("fixture-visible", Some("fixture-visible"))],
            )],
            "plan {plan}"
        );
        assert_eq!(
            catalog_request_methods(catalog_home.path()),
            vec![
                "initialize".to_owned(),
                "initialized".to_owned(),
                "modelProvider/list".to_owned(),
                "config/read".to_owned(),
                "model/list".to_owned(),
            ],
            "plan {plan}"
        );
        assert_eq!(catalog_model_list_params(catalog_home.path()), vec![None]);
        assert_no_group_members(catalog_pid(catalog_home.path())).await;
    }
}

#[tokio::test]
async fn catalog_provider_and_fallback_failures_reclaim_without_unapproved_fallback() {
    let _lock = lock_env();
    for (plan, expected) in [
        ("provider-list-error", Refusal::ProtocolError),
        ("config-read-error", Refusal::ProtocolError),
        ("provider-list-timeout", Refusal::Timeout),
        ("config-read-timeout", Refusal::Timeout),
    ] {
        let fixture = Fixture::new(plan);
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let catalog_home = catalog_home_for(plan);
        let error = CodexCatalogDriver::new(catalog_home.path())
            .list_models(&runtime, &registry)
            .await
            .expect_err("provider/fallback failure");
        assert_eq!(error.code, expected, "plan {plan}");
        let methods = catalog_request_methods(catalog_home.path());
        assert_eq!(
            methods.contains(&"config/read".to_owned()),
            plan.starts_with("config-read"),
            "plan {plan}: {methods:?}"
        );
        assert!(!methods.contains(&"model/list".to_owned()), "plan {plan}");
        assert_no_group_members(catalog_pid(catalog_home.path())).await;
    }
}

#[tokio::test]
async fn catalog_secondary_jsonrpc_errors_skip_but_timeouts_and_transport_failures_propagate() {
    let _lock = lock_env();
    for plan in [
        "models-secondary-error",
        "models-secondary-timeout",
        "models-secondary-io",
    ] {
        let fixture = Fixture::new(plan);
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let catalog_home = catalog_home_for(plan);
        let result = CodexCatalogDriver::new(catalog_home.path())
            .list_models(&runtime, &registry)
            .await;
        match plan {
            "models-secondary-error" => {
                let catalog = result.expect("secondary JSON-RPC error is isolated");
                assert_eq!(
                    catalog.providers,
                    vec![
                        fixture_provider(
                            "openai",
                            None,
                            true,
                            vec![fixture_model("fixture-visible", Some("fixture-visible"))],
                        ),
                        fixture_provider(
                            "secondary-provider",
                            Some("secondary-provider"),
                            false,
                            vec![fixture_model("secondary-model", Some("secondary-model"))],
                        ),
                    ]
                );
            }
            "models-secondary-timeout" => {
                assert_eq!(
                    result.expect_err("secondary timeout").code,
                    Refusal::Timeout
                );
            }
            "models-secondary-io" => {
                assert_eq!(
                    result.expect_err("secondary transport failure").code,
                    Refusal::ProtocolError
                );
            }
            _ => unreachable!("plan loop is bounded"),
        }
        assert_no_group_members(catalog_pid(catalog_home.path())).await;
    }
}

#[tokio::test]
async fn catalog_omits_empty_providers_and_refuses_an_empty_safe_provider_list() {
    let _lock = lock_env();
    for plan in ["models-empty-provider", "models-no-providers"] {
        let fixture = Fixture::new(plan);
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let catalog_home = catalog_home_for(plan);
        let result = CodexCatalogDriver::new(catalog_home.path())
            .list_models(&runtime, &registry)
            .await;
        if plan == "models-empty-provider" {
            assert!(
                result
                    .expect("empty provider is omitted")
                    .providers
                    .is_empty()
            );
        } else {
            assert_eq!(
                result.expect_err("empty safe provider list").code,
                Refusal::ProtocolError
            );
        }
        assert_no_group_members(catalog_pid(catalog_home.path())).await;
    }
}

#[tokio::test]
async fn catalog_provider_ids_are_deduplicated_and_bounded() {
    let _lock = lock_env();
    let fixture = Fixture::new("models-many-providers");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let catalog_home = catalog_home_for("models-many-providers");
    let catalog = CodexCatalogDriver::new(catalog_home.path())
        .list_models(&runtime, &registry)
        .await
        .expect("bounded provider catalog");
    let ids: Vec<&str> = catalog
        .providers
        .iter()
        .map(|provider| provider.id.as_str())
        .collect();
    assert_eq!(ids.len(), 16);
    assert_eq!(ids[0], "provider-0");
    assert_eq!(ids[15], "provider-15");
    let params = catalog_model_list_params(catalog_home.path());
    assert_eq!(params.len(), 16);
    assert_eq!(params[0], None);
    assert_eq!(params[15], Some("provider-15".to_owned()));
    assert_no_group_members(catalog_pid(catalog_home.path())).await;
}

#[tokio::test]
async fn catalog_model_page_budget_is_shared_across_providers() {
    let _lock = lock_env();
    let fixture = Fixture::new("models-shared-page-budget");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let catalog_home = catalog_home_for("models-shared-page-budget");
    let error = CodexCatalogDriver::new(catalog_home.path())
        .list_models(&runtime, &registry)
        .await
        .expect_err("shared page budget must refuse");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert!(error.message.contains("page bound"), "{}", error.message);
    let params = catalog_model_list_params(catalog_home.path());
    assert_eq!(params.len(), 16);
    assert!(!params.contains(&Some("third".to_owned())));
    assert_no_group_members(catalog_pid(catalog_home.path())).await;
}

async fn codex_catalog_from_script(script: &str) -> Result<agents_hub::ModelCatalog, Refused> {
    let fixture = Fixture::new("script");
    let executable = fixture.home.join("bin/codex");
    fs::remove_file(&executable).expect("remove fixture binary");
    fs::write(&executable, script).expect("install codex script");
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).expect("script mode");
    let verified = agents_hub::VerifiedRuntime::verify(
        "codex".to_owned(),
        codex_bindings(),
        codex_catalog(),
        &executable,
    )
    .expect("verified codex script");
    let registry = RuntimeRegistry::new();
    let runtime = registry.issue(verified);
    let catalog_home = catalog_home_for("script");
    CodexCatalogDriver::new(catalog_home.path())
        .list_models(&runtime, &registry)
        .await
}

#[tokio::test]
async fn catalog_model_list_paginates_sixteen_pages_within_catalog_budget() {
    let script = r#"#!/bin/sh
page=0
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":([^,}]+).*/\1/')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"codexHome":"/fixture","platformFamily":"unix","platformOs":"macos","userAgent":"codex-fixture"}}\n' "$id"
      ;;
    *'"method":"modelProvider/list"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":([^,}]+).*/\1/')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"data":[{"id":"openai","name":"OpenAI","canEdit":false,"baseUrl":null,"settings":{"type":"openai"}}],"defaultProviderId":"openai","canChangeDefault":true}}\n' "$id"
      ;;
    *'"method":"model/list"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":([^,}]+).*/\1/')
      page=$((page+1))
      /bin/sleep 0.65
      if [ "$page" -lt 16 ]; then
        next="page-$((page+1))"
        printf '{"jsonrpc":"2.0","id":%s,"result":{"data":[{"id":"page-%d","model":"page-%d","displayName":"page-%d","description":"fixture","defaultReasoningEffort":"medium","hidden":false}],"nextCursor":"%s"}}\n' "$id" "$page" "$page" "$page" "$next"
      else
        printf '{"jsonrpc":"2.0","id":%s,"result":{"data":[{"id":"page-%d","model":"page-%d","displayName":"page-%d","description":"fixture","defaultReasoningEffort":"medium","hidden":false}],"nextCursor":null}}\n' "$id" "$page" "$page" "$page"
      fi
      ;;
  esac
done
"#;
    let started = std::time::Instant::now();
    let catalog = codex_catalog_from_script(script)
        .await
        .expect("16 pages must fit the 60s catalog budget");
    let elapsed = started.elapsed();
    assert!(elapsed >= Duration::from_secs(10), "elapsed {elapsed:?}");
    assert!(elapsed < Duration::from_secs(60), "elapsed {elapsed:?}");
    assert_eq!(catalog.providers.len(), 1);
    assert_eq!(catalog.providers[0].models.len(), 16);
    assert_eq!(catalog.providers[0].models[0].model_id, "page-1");
    assert_eq!(catalog.providers[0].models[15].model_id, "page-16");
}

#[tokio::test]
async fn catalog_model_list_page_cap_guard_still_refused() {
    let script = r#"#!/bin/sh
page=0
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":([^,}]+).*/\1/')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"codexHome":"/fixture","platformFamily":"unix","platformOs":"macos","userAgent":"codex-fixture"}}\n' "$id"
      ;;
    *'"method":"modelProvider/list"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":([^,}]+).*/\1/')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"data":[{"id":"openai","name":"OpenAI","canEdit":false,"baseUrl":null,"settings":{"type":"openai"}}],"defaultProviderId":"openai","canChangeDefault":true}}\n' "$id"
      ;;
    *'"method":"model/list"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":([^,}]+).*/\1/')
      page=$((page+1))
      next="page-$((page+1))"
      printf '{"jsonrpc":"2.0","id":%s,"result":{"data":[{"id":"page-%d","model":"page-%d","displayName":"page-%d","description":"fixture","defaultReasoningEffort":"medium","hidden":false}],"nextCursor":"%s"}}\n' "$id" "$page" "$page" "$page" "$next"
      ;;
  esac
done
"#;
    let error = codex_catalog_from_script(script)
        .await
        .expect_err("page cap must refuse");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert!(error.message.contains("page bound"), "{}", error.message);
}

#[tokio::test]
async fn catalog_model_list_repeated_cursor_guard_still_refused() {
    let script = r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":([^,}]+).*/\1/')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"codexHome":"/fixture","platformFamily":"unix","platformOs":"macos","userAgent":"codex-fixture"}}\n' "$id"
      ;;
    *'"method":"modelProvider/list"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":([^,}]+).*/\1/')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"data":[{"id":"openai","name":"OpenAI","canEdit":false,"baseUrl":null,"settings":{"type":"openai"}}],"defaultProviderId":"openai","canChangeDefault":true}}\n' "$id"
      ;;
    *'"method":"model/list"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":([^,}]+).*/\1/')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"data":[{"id":"same-page","model":"same-page","displayName":"same-page","description":"fixture","defaultReasoningEffort":"medium","hidden":false}],"nextCursor":"same-page"}}\n' "$id"
      ;;
  esac
done
"#;
    let error = codex_catalog_from_script(script)
        .await
        .expect_err("repeated cursor must refuse");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert!(
        error.message.contains("repeated its cursor"),
        "{}",
        error.message
    );
}

async fn probe_failure_peer(
    fixture: &Fixture,
    script: &str,
    name: &str,
) -> (RuntimeRegistry, agents_hub::RuntimeHandle, PathBuf) {
    let registry = RuntimeRegistry::new();
    let _runtime = fixture.discover(&registry).await;
    let peer_path = fixture.home.join("bin").join(name);
    let peer_pid_file = fixture.home.join(format!("{name}.pid"));
    fs::write(
        &peer_path,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$$\" > '{}'\n/bin/sleep 30 &\n{script}\nwhile :; do /bin/sleep 1; done\n",
            peer_pid_file.display()
        ),
    )
    .expect("install failure peer");
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&peer_path, fs::Permissions::from_mode(0o755)).expect("failure peer mode");
    let runtime = registry.issue(
        agents_hub::VerifiedRuntime::verify(
            "codex".to_owned(),
            codex_bindings(),
            codex_catalog(),
            &peer_path,
        )
        .expect("failure peer"),
    );
    (registry, runtime, peer_pid_file)
}

async fn assert_probe_failure_reclaims(
    fixture: &Fixture,
    script: &str,
    name: &str,
    expected: Refusal,
    probe_budget: Duration,
) {
    let (registry, runtime, peer_pid_file) = probe_failure_peer(fixture, script, name).await;
    let started = std::time::Instant::now();
    let result = tokio::time::timeout(
        probe_budget,
        CodexDriver.probe(&runtime, &registry, SessionProfile::Agentic),
    )
    .await
    .expect("probe deadline");
    let peer = fs::read_to_string(peer_pid_file)
        .expect("peer pid file")
        .trim()
        .parse::<u32>()
        .expect("peer pid");
    let members = group_members(peer);
    assert!(members.is_empty(), "probe survivors: {members:?}");
    assert!(
        started.elapsed() < probe_budget,
        "probe exceeded its deadline"
    );
    let error = result.expect_err("probe must fail");
    assert_eq!(error.code, expected);
    if expected == Refusal::DescendantsAlive || expected == Refusal::ReclaimUnverified {
        assert!(
            error.source.is_some(),
            "original handshake cause was discarded"
        );
    }
}

#[tokio::test]
async fn handshake_request_timeouts_reclaim_and_do_not_retry_thread_start() {
    let _lock = lock_env();
    let plan = "thread-start-timeout";
    let fixture = Fixture::new(plan);
    let _env = FixtureEnv::set(&fixture, plan);
    let started = std::time::Instant::now();
    let error = tokio::time::timeout(Duration::from_secs(12), open_handshake(&fixture))
        .await
        .expect("handshake stayed within combined budget")
        .err()
        .expect("handshake must time out");
    assert_eq!(error.code, Refusal::Timeout, "plan {plan}");
    assert!(
        started.elapsed() >= Duration::from_secs(5),
        "request timed out before its bound: {plan}"
    );
    assert!(started.elapsed() < Duration::from_secs(10), "plan {plan}");
    let requests = fs::read_to_string(fixture.home.join("requests")).expect("fixture requests");
    assert_eq!(requests.matches("model/list").count(), 0, "plan {plan}");
    assert_eq!(
        requests.matches("thread/start").count(),
        1,
        "ambiguous start must not be retried: {plan}"
    );
    assert_no_group_members(fixture_pid(&fixture)).await;
}

#[tokio::test]
async fn invalid_thread_start_replies_are_protocol_errors_and_reclaim() {
    for plan in ["empty-thread-id", "malformed-thread-start"] {
        let _lock = lock_env();
        let fixture = Fixture::new("echo 1 1");
        let _env = FixtureEnv::set(&fixture, plan);
        let error = open_handshake(&fixture).await.err().expect(plan);
        assert_eq!(error.code, Refusal::ProtocolError, "{plan}");
        let requests = fs::read_to_string(fixture.home.join("requests")).expect("fixture requests");
        assert_eq!(requests.matches("thread/start").count(), 1, "{plan}");
        assert_no_group_members(fixture_pid(&fixture)).await;
    }
}

#[tokio::test]
async fn probe_failures_reclaim_before_client_drop_without_orphans() {
    for (script, name, expected, budget) in [
        (
            "IFS= read -r request\nprintf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":1,\"error\":{\"code\":-32603,\"message\":\"fixture initialize failure\"}}'",
            "rejecting-peer",
            Refusal::ProtocolError,
            Duration::from_secs(5),
        ),
        (
            "trap '' TERM",
            "stalled-codex",
            Refusal::Timeout,
            Duration::from_secs(13),
        ),
    ] {
        let _lock = lock_env();
        let fixture = Fixture::new("hang");
        let _env = FixtureEnv::set(&fixture, "hang");
        assert_probe_failure_reclaims(&fixture, script, name, expected, budget).await;
    }
}

#[tokio::test]
async fn probe_and_session_capabilities_are_honest() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let report = CodexDriver
        .probe(&runtime, &registry, SessionProfile::Agentic)
        .await
        .expect("probe");
    assert_eq!(report.driver, DriverId::Codex);
    assert_eq!(report.host_auth, HostAuthStatus::Unobserved);
    let probe_requests =
        fs::read_to_string(fixture.home.join("requests")).expect("fixture requests");
    let probe_methods: Vec<&str> = probe_requests
        .lines()
        .map(|line| line.split_whitespace().next().expect("request method"))
        .collect();
    assert_eq!(probe_methods.first().copied(), Some("initialize"));
    assert!(
        probe_methods
            .iter()
            .all(|method| matches!(*method, "initialize" | "initialized" | "account/read")),
        "probe issued unexpected requests: {probe_methods:?}"
    );
    assert!(probe_methods.contains(&"account/read"));
    assert!(!probe_requests.contains("model/list"));
    assert!(!probe_requests.contains("thread/start"));
    assert_eq!(
        report.negotiated,
        Capabilities {
            streaming: true,
            cancel: true,
            permission_policy: true,
            mcp_injection: false,
            resume: false,
        }
    );
    // Initialize proves the handshake only; resume and MCP are declared by the
    // driver but unobserved until a session exercises them.
    assert_eq!(report.support.streaming, CapabilitySupport::Supported);
    assert_eq!(report.support.cancel, CapabilitySupport::Supported);
    assert_eq!(
        report.support.permission_policy,
        CapabilitySupport::Supported
    );
    assert_eq!(report.support.mcp_injection, CapabilitySupport::Unobserved);
    assert_eq!(report.support.resume, CapabilitySupport::Unobserved);
    assert_eq!(report.negotiated, report.support.to_capabilities());
    assert!(!report.negotiated.resume && !report.negotiated.mcp_injection);
    assert!(matches!(
        CodexDriver.transport(),
        Transport::NativeSdk { .. }
    ));
    let session = fixture.open(&registry, &runtime, None).await;
    assert_eq!(
        session.capabilities(),
        Capabilities {
            streaming: true,
            cancel: true,
            permission_policy: true,
            mcp_injection: false,
            resume: false,
        }
    );
    assert!(
        session
            .resume_token()
            .is_some_and(|token| token.starts_with("thread-"))
    );
    assert_eq!(
        session
            .attest()
            .await
            .expect_err("attestation unsupported")
            .code,
        Refusal::Unsupported
    );
    session.close().await.expect("close");
}

const ACCOUNT_SENTINELS: [&str; 5] = [
    "sentinel-email-value",
    "sentinel-user-id-7f3a",
    "sentinel-account-id-91c2",
    "sentinel-codex-token",
    "/Users/sentinel-private/.codex/auth.json",
];
const HOST_AUTH_UNAVAILABLE_MESSAGE: &str = "Codex host authentication is unavailable; run codex login or configure credentials in Codex's own host configuration or the caller environment";

fn assert_no_account_sentinels(text: &str, context: &str) {
    for sentinel in ACCOUNT_SENTINELS {
        assert!(
            !text.contains(sentinel),
            "{context} leaked {sentinel}: {text}"
        );
    }
}

fn assert_account_refusal_sanitized(refusal: &Refused, context: &str) {
    assert_eq!(refusal.code, Refusal::HostAuthUnavailable, "{context}");
    assert_eq!(refusal.message, HOST_AUTH_UNAVAILABLE_MESSAGE, "{context}");
    assert!(
        refusal.source.is_none() || refusal.diagnostic().is_some(),
        "{context}"
    );
    assert_no_account_sentinels(&format!("{refusal}"), context);
    assert_no_account_sentinels(&format!("{refusal:?}"), context);
    assert_error_chain_redacted(refusal, &ACCOUNT_SENTINELS);
}

fn recorded_request_methods(fixture: &Fixture) -> Vec<String> {
    fs::read_to_string(fixture.home.join("requests"))
        .expect("fixture requests")
        .lines()
        .map(|line| {
            line.split_whitespace()
                .next()
                .expect("request method")
                .to_owned()
        })
        .collect()
}

#[tokio::test]
async fn codex_account_read_branches_are_honest_through_probe() {
    let _lock = lock_env();
    for (plan, expected) in [
        ("account-ready", Ok(HostAuthStatus::Ready)),
        ("account-unavailable", Err(Refusal::HostAuthUnavailable)),
        ("account-custom", Ok(HostAuthStatus::Unobserved)),
        ("account-unsupported", Ok(HostAuthStatus::Unobserved)),
    ] {
        let fixture = Fixture::new(plan);
        let _env = FixtureEnv::set(&fixture, plan);
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let result = CodexDriver
            .probe(&runtime, &registry, SessionProfile::Agentic)
            .await;
        let methods = recorded_request_methods(&fixture);
        assert!(
            methods.iter().any(|method| method == "account/read"),
            "{plan}: probe did not issue account/read: {methods:?}"
        );
        match expected {
            Ok(status) => {
                let report = result.expect(plan);
                assert_eq!(report.host_auth, status, "{plan}");
                assert_no_account_sentinels(&format!("{report:?}"), plan);
            }
            Err(code) => {
                let refusal = result.expect_err(plan);
                assert_eq!(refusal.code, code, "{plan}");
                assert_account_refusal_sanitized(&refusal, plan);
            }
        }
    }
}

#[tokio::test]
async fn codex_account_read_branches_are_honest_through_open() {
    let _lock = lock_env();
    for (plan, expected) in [
        ("account-ready", Ok(())),
        ("account-unavailable", Err(Refusal::HostAuthUnavailable)),
        ("account-custom", Ok(())),
        ("account-unsupported", Ok(())),
    ] {
        let fixture = Fixture::new(plan);
        let _env = FixtureEnv::set(&fixture, plan);
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let result = fixture
            .open_with(
                &registry,
                &runtime,
                SessionOptions::new(fixture.home.clone()),
            )
            .await;
        let methods = recorded_request_methods(&fixture);
        assert!(
            methods.iter().any(|method| method == "account/read"),
            "{plan}: open did not issue account/read: {methods:?}"
        );
        match expected {
            Ok(()) => {
                let session = result.expect(plan);
                assert!(
                    methods.iter().any(|method| method == "thread/start"),
                    "{plan}: open skipped thread/start: {methods:?}"
                );
                session.close().await.expect("close");
            }
            Err(code) => {
                let refusal = match result {
                    Ok(_) => panic!("{plan}: expected refusal"),
                    Err(refusal) => refusal,
                };
                assert_eq!(refusal.code, code, "{plan}");
                assert_account_refusal_sanitized(&refusal, plan);
                assert!(
                    !methods.iter().any(|method| method == "model/list"),
                    "{plan}: open listed models after auth refusal: {methods:?}"
                );
                assert!(
                    !methods.iter().any(|method| method == "thread/start"),
                    "{plan}: open started a thread after auth refusal: {methods:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn catalog_driver_isolates_ambient_environment() {
    let _lock = lock_env();
    let fixture = Fixture::new("models");
    let catalog_home = catalog_home_for("models");
    let capture = fixture.home.join("catalog-env.txt");
    let wrapper = env_capture_wrapper(&fixture, &capture, "codex-catalog-env-capture");
    let registry = RuntimeRegistry::new();
    let runtime = registry.issue(
        agents_hub::VerifiedRuntime::verify(
            "codex".to_owned(),
            codex_bindings(),
            codex_catalog(),
            &wrapper,
        )
        .expect("verified wrapper"),
    );
    let mut vars = SECRET_ENV.to_vec();
    vars.extend([
        ("CODEX_HOME", "/tmp/agents-hub-ambient-codex"),
        ("HTTPS_PROXY", "http://127.0.0.1:9"),
        ("XDG_CONFIG_HOME", "/tmp/agents-hub-xdg"),
        ("SSL_CERT_FILE", "/tmp/agents-hub-cert.pem"),
        ("AGENTS_HUB_ENV_INHERIT_CANARY", "arbitrary-caller-value"),
    ]);
    let _host_env = HostEnv::set(&vars);
    let catalog = CodexCatalogDriver::new(catalog_home.path())
        .list_models(&runtime, &registry)
        .await
        .expect("codex catalog with ambient CODEX_HOME");
    assert_eq!(catalog.source, CatalogSource::CodexModelList);
    assert_catalog_home_witness(catalog_home.path());
    let env = read_env_capture(&capture);
    assert_eq!(
        env.get("HOME").map(String::as_str),
        Some(catalog_home.path().to_string_lossy().as_ref())
    );
    assert!(
        !env.contains_key("CODEX_HOME"),
        "ambient CODEX_HOME leaked to catalog child"
    );
    for (name, value) in SECRET_ENV {
        assert!(!env.contains_key(name), "isolated catalog inherited {name}");
        assert!(
            !env.values().any(|candidate| candidate == value),
            "isolated catalog inherited value for {name}"
        );
    }
    assert!(!env.contains_key("AGENTS_HUB_ENV_INHERIT_CANARY"));
    assert!(!env.contains_key("HTTPS_PROXY"));
    assert!(!env.contains_key("XDG_CONFIG_HOME"));
    assert!(!env.contains_key("SSL_CERT_FILE"));
}

#[tokio::test]
async fn open_inherits_caller_environment() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let capture = fixture.home.join("open-env.txt");
    let wrapper = env_capture_wrapper(&fixture, &capture, "codex-open-env-capture");
    let registry = RuntimeRegistry::new();
    let runtime = registry.issue(
        agents_hub::VerifiedRuntime::verify(
            "codex".to_owned(),
            codex_bindings(),
            codex_catalog(),
            &wrapper,
        )
        .expect("verified wrapper"),
    );
    let _fixture_env = FixtureEnv::set(&fixture, "echo 1 1");
    let mut vars = SECRET_ENV.to_vec();
    vars.extend([
        ("HTTPS_PROXY", "http://127.0.0.1:9"),
        ("XDG_CONFIG_HOME", "/tmp/agents-hub-xdg"),
        ("SSL_CERT_FILE", "/tmp/agents-hub-cert.pem"),
        ("AGENTS_HUB_ENV_INHERIT_CANARY", "arbitrary-caller-value"),
    ]);
    let _host_env = HostEnv::set(&vars);
    let session = CodexDriver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(fixture.home.clone()).with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .expect("open codex wrapper session");
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("wrapper turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    session.close().await.expect("close");
    let env = read_env_capture(&capture);
    assert_eq!(
        env.get("AGENTS_HUB_ENV_INHERIT_CANARY").map(String::as_str),
        Some("arbitrary-caller-value")
    );
    for (name, value) in SECRET_ENV {
        assert_eq!(
            env.get(name).map(String::as_str),
            Some(value),
            "caller env {name} was not inherited"
        );
    }
    assert_eq!(
        env.get("HTTPS_PROXY").map(String::as_str),
        Some("http://127.0.0.1:9")
    );
    assert_eq!(
        env.get("XDG_CONFIG_HOME").map(String::as_str),
        Some("/tmp/agents-hub-xdg")
    );
    assert_eq!(
        env.get("SSL_CERT_FILE").map(String::as_str),
        Some("/tmp/agents-hub-cert.pem")
    );
    assert_eq!(
        env.get("FIXTURE_PLAN").map(String::as_str),
        Some("echo 1 1")
    );
}

#[tokio::test]
async fn codex_validates_transport_before_spawning() {
    use std::os::unix::fs::PermissionsExt;
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let marker = fixture.home.join("wrong-transport-spawned");
    let peer = fixture.home.join("bin/wrong-transport");
    fs::write(
        &peer,
        format!("#!/bin/sh\ntouch '{}'\n/bin/sleep 30\n", marker.display()),
    )
    .expect("wrong transport peer");
    fs::set_permissions(&peer, fs::Permissions::from_mode(0o755)).expect("peer mode");
    let registry = RuntimeRegistry::new();
    let wrong_bindings = vec![ProfileBinding::new(
        "agentic".to_owned(),
        vec![SessionProfile::Agentic, SessionProfile::StructuredShot],
        Transport::NativeSdk {
            sdk: agents_hub::Sdk::Claude,
            args: Vec::new(),
        },
    )];
    let wrong_catalog = Some(CatalogBinding::new(
        "agentic".to_owned(),
        CatalogSource::CodexModelList,
    ));
    let runtime = registry.issue(
        agents_hub::VerifiedRuntime::verify(
            "codex".to_owned(),
            wrong_bindings,
            wrong_catalog,
            &peer,
        )
        .expect("verified wrong transport"),
    );
    let probe = CodexDriver
        .probe(&runtime, &registry, SessionProfile::Agentic)
        .await
        .expect_err("probe wrong transport");
    assert_eq!(probe.code, Refusal::Unsupported);
    let open = CodexDriver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(fixture.home.clone()),
        )
        .await
        .map(|_| ())
        .expect_err("open wrong transport");
    assert_eq!(open.code, Refusal::Unsupported);
    let catalog_home = catalog_home_for("models");
    let models = CodexCatalogDriver::new(catalog_home.path())
        .list_models(&runtime, &registry)
        .await
        .expect_err("list wrong transport");
    assert_eq!(models.code, Refusal::Unsupported);
    assert!(!marker.exists(), "wrong transport spawned a child process");
}

#[tokio::test]
async fn claude_binding_extras_and_sealed_collisions_are_refused_before_spawn() {
    let _lock = lock_env();
    let root = tempfile::tempdir().expect("temp root");
    let fixture_exe = copy_fixture_bin(
        root.path(),
        "claude-fixture",
        env!("CARGO_BIN_EXE_claude-fixture"),
    );
    let registry = RuntimeRegistry::new();
    let bindings = |args: Vec<String>| {
        vec![ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            Transport::NativeSdk {
                sdk: agents_hub::Sdk::Claude,
                args,
            },
        )]
    };
    for (args, expected) in [
        (vec!["--extra".to_owned()], Refusal::Unsupported),
        (vec!["--model=sonnet".to_owned()], Refusal::InvalidInput),
    ] {
        let marker = root
            .path()
            .join(format!("claude-spawned-{}", expected.as_str()));
        let wrapper = root
            .path()
            .join(format!("claude-wrapper-{}", expected.as_str()));
        use std::os::unix::fs::PermissionsExt;
        fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\nprintf spawned > '{}'\nexec '{}' \"$@\"\n",
                marker.display(),
                fixture_exe.display()
            ),
        )
        .expect("claude wrapper");
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).expect("chmod wrapper");
        let verified = agents_hub::VerifiedRuntime::verify(
            "claude".to_owned(),
            bindings(args),
            None,
            &wrapper,
        )
        .expect("verified claude fixture");
        let handle = registry.issue(verified);
        let run_dir = root.path().join(format!("run-{}", expected.as_str()));
        fs::create_dir_all(&run_dir).expect("run dir");
        for result in [
            ClaudeDriver
                .probe(&handle, &registry, SessionProfile::Agentic)
                .await
                .map(|_| ()),
            ClaudeDriver
                .open(&handle, &registry, SessionOptions::new(&run_dir))
                .await
                .map(|_| ()),
        ] {
            let error = result.expect_err("claude extras must be refused or invalid");
            assert_eq!(error.code, expected);
        }
        assert!(!marker.exists(), "claude probe/open spawned a child");
    }
}

#[tokio::test]
async fn codex_binding_extras_append_after_sealed_args_and_collisions_refuse() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let registry = RuntimeRegistry::new();
    let executable = fixture.home.join("bin/codex");
    let bindings = |args: Vec<String>| {
        vec![ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            Transport::NativeSdk {
                sdk: agents_hub::Sdk::Codex,
                args,
            },
        )]
    };
    let argv_record = fixture.home.join("codex-argv.txt");
    use std::os::unix::fs::PermissionsExt;
    let argv_wrapper = fixture.home.join("bin/codex-argv-wrapper");
    fs::write(
        &argv_wrapper,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nexec '{}' \"$@\"\n",
            argv_record.display(),
            executable.display()
        ),
    )
    .expect("argv wrapper");
    fs::set_permissions(&argv_wrapper, fs::Permissions::from_mode(0o755))
        .expect("argv wrapper mode");
    let verified = agents_hub::VerifiedRuntime::verify(
        "codex".to_owned(),
        bindings(vec!["--extra".to_owned(), "value".to_owned()]),
        None,
        &argv_wrapper,
    )
    .expect("verified codex extras");
    let runtime = registry.issue(verified);
    let session = CodexDriver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(fixture.home.clone()),
        )
        .await
        .expect("open codex with extras");
    session.close().await.expect("close");
    let argv = fs::read_to_string(&argv_record).expect("codex child argv");
    assert!(
        argv.ends_with("app-server\n--listen\nstdio://\n--extra\nvalue\n"),
        "unexpected codex child argv: {argv:?}"
    );

    let collision_marker = fixture.home.join("codex-collision-spawned");
    let collision_wrapper = fixture.home.join("bin/codex-collision-wrapper");
    fs::write(
        &collision_wrapper,
        format!(
            "#!/bin/sh\nprintf spawned > '{}'\nexec '{}' \"$@\"\n",
            collision_marker.display(),
            executable.display()
        ),
    )
    .expect("collision wrapper");
    fs::set_permissions(&collision_wrapper, fs::Permissions::from_mode(0o755))
        .expect("collision wrapper mode");
    let collision = agents_hub::VerifiedRuntime::verify(
        "codex".to_owned(),
        bindings(vec!["--listen=stdio://".to_owned()]),
        None,
        &collision_wrapper,
    )
    .expect("verified codex collision");
    let collision_runtime = registry.issue(collision);
    let error = CodexDriver
        .open(
            &collision_runtime,
            &registry,
            SessionOptions::new(fixture.home.clone()),
        )
        .await
        .map(|_| ())
        .expect_err("sealed option collision must refuse");
    assert_eq!(error.code, Refusal::InvalidInput);
    assert!(
        !collision_marker.exists(),
        "codex collision spawned a child"
    );
}

#[tokio::test]
async fn echo_streams_text_thoughts_tools_and_usage() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 4 3");
    let _env = FixtureEnv::set(&fixture, "echo 4 3");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let session = fixture.open(&registry, &runtime, None).await;
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("echo turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_eq!(outcome.usage, Some(agents_hub::Usage::new(2, 4)));
    let frames = recorder.frames();
    assert_eq!(
        frames
            .iter()
            .filter(|frame| matches!(frame, TurnFrame::Text { delta } if delta == "xxx"))
            .count(),
        2
    );
    assert_eq!(
        frames
            .iter()
            .filter(|frame| matches!(frame, TurnFrame::Thought { delta } if delta == "rrr"))
            .count(),
        2
    );
    assert!(frames.iter().any(
        |frame| matches!(frame, TurnFrame::ToolCall { name, .. } if name == "commandExecution")
    ));
    assert!(frames.iter().any(
        |frame| matches!(frame, TurnFrame::ToolCallUpdate { output, .. } if output == "done")
    ));
    session.close().await.expect("close");
}

#[tokio::test]
async fn permission_mode_controls_approval_answer() {
    let _lock = lock_env();
    for (mode, expected) in [
        (PermissionMode::AllowAll, "approved"),
        (PermissionMode::DenyAll, "declined"),
    ] {
        let fixture = Fixture::new("permission");
        let _env = FixtureEnv::set(&fixture, "permission");
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let session = fixture.open(&registry, &runtime, Some(mode)).await;
        let mut recorder = Recorder::default();
        session
            .turn(
                TurnRequest::Agentic {
                    prompt: "run".to_owned(),
                },
                &mut recorder,
            )
            .await
            .expect("permission turn");
        let frames = recorder.frames();
        assert!(frames.iter().any(
            |frame| matches!(frame, TurnFrame::ToolCall { name, .. } if name == "commandExecution")
        ));
        assert!(frames.iter().any(
            |frame| matches!(frame, TurnFrame::ToolCallUpdate { output, .. } if output == expected)
        ));
        session.close().await.expect("close");
    }
}

#[tokio::test]
async fn interactive_permission_policy_routes_codex_approvals_to_handler() {
    let _lock = lock_env();
    for (label, reply, expected) in [
        (
            "allow once",
            ApprovalReply::Decision(ApprovalDecision::AllowOnce),
            "approved",
        ),
        (
            "deny once",
            ApprovalReply::Decision(ApprovalDecision::DenyOnce),
            "declined",
        ),
        (
            "cancel",
            ApprovalReply::Decision(ApprovalDecision::Cancel),
            "declined",
        ),
        ("handler error", ApprovalReply::Error, "declined"),
    ] {
        let fixture = Fixture::new("permission");
        let _env = FixtureEnv::set(&fixture, "permission");
        let registry = RuntimeRegistry::new();
        let runtime = fixture.verified_runtime(&registry);
        let handler = Arc::new(ScriptedApprovalHandler::new(vec![reply]));
        let session = fixture
            .open_with(
                &registry,
                &runtime,
                SessionOptions::new(fixture.home.clone())
                    .with_permission_mode(PermissionMode::Interactive)
                    .with_approval_handler(Some(handler.clone())),
            )
            .await
            .expect("open interactive codex session");
        let mut recorder = Recorder::default();
        session
            .turn(
                TurnRequest::Agentic {
                    prompt: "run".to_owned(),
                },
                &mut recorder,
            )
            .await
            .expect("permission turn");
        let frames = recorder.frames();
        assert!(
            frames.iter().any(
                |frame| matches!(frame, TurnFrame::ToolCallUpdate { output, .. } if output == expected)
            ),
            "{label}: {frames:?}"
        );
        let requests = handler.requests();
        assert_eq!(requests.len(), 1, "{label}");
        assert_eq!(requests[0].kind, ApprovalKind::CommandExecution, "{label}");
        assert_eq!(requests[0].title, "fixture-command", "{label}");
        session.close().await.expect("close");
    }

    let fixture = Fixture::new("permission");
    let _env = FixtureEnv::set(&fixture, "permission");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.verified_runtime(&registry);
    let session = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone())
                .with_permission_mode(PermissionMode::Interactive),
        )
        .await
        .expect("open interactive codex session without handler");
    let mut recorder = Recorder::default();
    session
        .turn(
            TurnRequest::Agentic {
                prompt: "run".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("permission turn");
    let frames = recorder.frames();
    assert!(
        frames
            .iter()
            .any(|frame| matches!(frame, TurnFrame::ToolCallUpdate { output, .. } if output == "declined")),
        "missing handler must fail closed: {frames:?}"
    );
    session.close().await.expect("close");
}

#[tokio::test]
async fn interactive_codex_routes_all_approval_kinds_and_user_input() {
    let _lock = lock_env();
    let fixture = Fixture::new("approval-kinds");
    let _env = FixtureEnv::set(&fixture, "approval-kinds");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.verified_runtime(&registry);
    let handler = Arc::new(ScriptedApprovalHandler::new(vec![
        ApprovalReply::Decision(ApprovalDecision::AllowOnce),
        ApprovalReply::Decision(ApprovalDecision::AllowAlways),
        ApprovalReply::Decision(ApprovalDecision::DenyOnce),
    ]));
    let session = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone())
                .with_permission_mode(PermissionMode::Interactive)
                .with_approval_handler(Some(handler.clone())),
        )
        .await
        .expect("open interactive codex session");
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "approvals".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("approval-kinds turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let witness =
        fs::read_to_string(fixture.home.join("requests.approvals")).expect("approval witness");
    let lines: Vec<serde_json::Value> = witness
        .lines()
        .map(|line| serde_json::from_str(line).expect("approval witness json"))
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["kind"], "file-change");
    assert_eq!(lines[0]["response"]["decision"], "accept");
    assert_eq!(lines[1]["kind"], "apply-patch");
    assert_eq!(lines[1]["response"]["decision"], "approved_for_session");
    assert_eq!(lines[2]["kind"], "exec-command");
    assert!(lines[2]["decision"]["denied"].is_object());
    let requests = handler.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(
        requests
            .iter()
            .map(|request| request.kind)
            .collect::<Vec<_>>(),
        vec![
            ApprovalKind::FileChange,
            ApprovalKind::FileChange,
            ApprovalKind::CommandExecution
        ]
    );
    assert_eq!(requests[0].title, "write file");
    assert_eq!(requests[1].title, "patch files");
    assert_eq!(requests[2].title, "echo hi");
    session.close().await.expect("close");

    let fixture = Fixture::new("user-input");
    let _env = FixtureEnv::set(&fixture, "user-input");
    let runtime = fixture.verified_runtime(&registry);
    let handler = Arc::new(ScriptedApprovalHandler::new(vec![ApprovalReply::Decision(
        ApprovalDecision::UserInput {
            text: "hello".to_owned(),
        },
    )]));
    let session = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone())
                .with_permission_mode(PermissionMode::Interactive)
                .with_approval_handler(Some(handler.clone())),
        )
        .await
        .expect("open interactive codex session for user input");
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "ask".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("user-input turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let witness: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(fixture.home.join("requests.user-input-response"))
            .expect("user input witness"),
    )
    .expect("user input witness json");
    assert_eq!(
        witness["answers"]["q1"]["answers"][0].as_str(),
        Some("hello")
    );
    let requests = handler.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].kind, ApprovalKind::UserInput);
    assert_eq!(requests[0].title, "What value?");
    session.close().await.expect("close");

    let fixture = Fixture::new("user-input");
    let _env = FixtureEnv::set(&fixture, "user-input");
    let runtime = fixture.verified_runtime(&registry);
    let session = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone())
                .with_permission_mode(PermissionMode::Interactive),
        )
        .await
        .expect("open interactive codex session without user-input handler");
    let mut recorder = Recorder::default();
    session
        .turn(
            TurnRequest::Agentic {
                prompt: "ask".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("user-input turn");
    let witness: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(fixture.home.join("requests.user-input-response"))
            .expect("user input witness"),
    )
    .expect("user input witness json");
    assert_eq!(
        witness["answers"].as_object().map(|answers| answers.len()),
        Some(0),
        "missing handler must fail closed with no answers"
    );
    session.close().await.expect("close");
}

#[tokio::test]
async fn interactive_codex_permissions_approval_exposes_detail_and_grants_profile() {
    let _lock = lock_env();
    for (label, reply, expected_scope) in [
        ("allow once", ApprovalDecision::AllowOnce, "turn"),
        ("allow always", ApprovalDecision::AllowAlways, "session"),
    ] {
        let fixture = Fixture::new("permissions-approval");
        let _env = FixtureEnv::set(&fixture, "permissions-approval");
        let registry = RuntimeRegistry::new();
        let runtime = fixture.verified_runtime(&registry);
        let handler = Arc::new(ScriptedApprovalHandler::new(vec![ApprovalReply::Decision(
            reply,
        )]));
        let session = fixture
            .open_with(
                &registry,
                &runtime,
                SessionOptions::new(fixture.home.clone())
                    .with_permission_mode(PermissionMode::Interactive)
                    .with_approval_handler(Some(handler.clone())),
            )
            .await
            .expect("open interactive codex session");
        let mut recorder = Recorder::default();
        let outcome = session
            .turn(TurnRequest::agentic("permissions"), &mut recorder)
            .await
            .expect("permissions turn");
        assert_eq!(outcome.stop, StopReason::EndTurn, "{label}");
        let requests = handler.requests();
        assert_eq!(requests.len(), 1, "{label}");
        assert_eq!(requests[0].kind, ApprovalKind::Permissions, "{label}");
        assert_eq!(requests[0].title, "grant fixture permissions", "{label}");
        let detail = requests[0].detail.as_ref().expect("permissions detail");
        assert_eq!(
            detail["permissions"]["fileSystem"]["read"],
            serde_json::json!(["/fixture/read"]),
            "{label}"
        );
        assert_eq!(
            detail["permissions"]["fileSystem"]["write"],
            serde_json::json!(["/fixture/write"]),
            "{label}"
        );
        assert_eq!(detail["permissions"]["network"]["enabled"], true, "{label}");
        assert_eq!(detail["cwd"], "/fixture", "{label}");
        let witness: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(fixture.home.join("requests.permissions-response"))
                .expect("permissions response witness"),
        )
        .expect("permissions response json");
        assert_eq!(
            witness["permissions"]["fileSystem"]["read"],
            serde_json::json!(["/fixture/read"]),
            "{label}"
        );
        assert_eq!(
            witness["permissions"]["fileSystem"]["write"],
            serde_json::json!(["/fixture/write"]),
            "{label}"
        );
        assert_eq!(
            witness["permissions"]["network"]["enabled"], true,
            "{label}"
        );
        assert_eq!(witness["scope"], expected_scope, "{label}");
        assert!(witness.get("strictAutoReview").is_none(), "{label}");
        session.close().await.expect("close");
    }

    let fixture = Fixture::new("permissions-approval");
    let _env = FixtureEnv::set(&fixture, "permissions-approval");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.verified_runtime(&registry);
    let handler = Arc::new(ScriptedApprovalHandler::new(vec![ApprovalReply::Decision(
        ApprovalDecision::DenyOnce,
    )]));
    let session = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone())
                .with_permission_mode(PermissionMode::Interactive)
                .with_approval_handler(Some(handler.clone())),
        )
        .await
        .expect("open interactive codex session");
    let mut recorder = Recorder::default();
    session
        .turn(TurnRequest::agentic("permissions"), &mut recorder)
        .await
        .expect("denied permissions turn");
    let witness: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(fixture.home.join("requests.permissions-response"))
            .expect("permissions response witness"),
    )
    .expect("permissions response json");
    assert!(witness.get("error").is_some(), "denial must fail closed");
    assert!(witness.get("permissions").is_none());
    session.close().await.expect("close");
}

#[tokio::test]
async fn interactive_codex_multi_question_user_input_maps_json_and_refuses_non_object_input() {
    let _lock = lock_env();
    for (label, text, expected_answers) in [
        (
            "structured mapping",
            r#"{"q1":"alpha","q2":["beta","gamma"]}"#,
            Some((vec!["alpha"], vec!["beta", "gamma"])),
        ),
        ("plain text refused", "ambiguous", None),
        ("malformed JSON refused", r#"{"q1":"#, None),
        ("non-object JSON refused", "42", None),
    ] {
        let fixture = Fixture::new("user-input-multi");
        let _env = FixtureEnv::set(&fixture, "user-input-multi");
        let registry = RuntimeRegistry::new();
        let runtime = fixture.verified_runtime(&registry);
        let handler = Arc::new(ScriptedApprovalHandler::new(vec![ApprovalReply::Decision(
            ApprovalDecision::UserInput {
                text: text.to_owned(),
            },
        )]));
        let session = fixture
            .open_with(
                &registry,
                &runtime,
                SessionOptions::new(fixture.home.clone())
                    .with_permission_mode(PermissionMode::Interactive)
                    .with_approval_handler(Some(handler.clone())),
            )
            .await
            .expect("open interactive codex session");
        let mut recorder = Recorder::default();
        let result = session
            .turn(TurnRequest::agentic("ask"), &mut recorder)
            .await;
        let witness: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(fixture.home.join("requests.user-input-multi-response"))
                .expect("multi input witness"),
        )
        .expect("multi input json");
        match expected_answers {
            Some((q1, q2)) => {
                let outcome = result.expect("structured multi-question turn");
                assert_eq!(outcome.stop, StopReason::EndTurn, "{label}");
                assert_eq!(
                    witness["answers"]["q1"]["answers"],
                    serde_json::json!(q1),
                    "{label}"
                );
                assert_eq!(
                    witness["answers"]["q2"]["answers"],
                    serde_json::json!(q2),
                    "{label}"
                );
            }
            None => {
                let error = result.expect_err("non-object multi-question input must be refused");
                assert_eq!(error.code, Refusal::InvalidInput, "{label}");
                assert_eq!(witness["error"]["code"], -32602, "{label}");
                assert!(witness.get("result").is_none(), "{label}");
                assert!(witness.get("answers").is_none(), "{label}");
            }
        }
        session.close().await.expect("close");
    }
}

#[tokio::test]
async fn interactive_codex_multi_question_refusal_answers_rpc_and_session_stays_clean() {
    let _lock = lock_env();
    let fixture = Fixture::new("user-input-multi");
    let _env = FixtureEnv::set(&fixture, "user-input-multi");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.verified_runtime(&registry);
    let handler = Arc::new(ScriptedApprovalHandler::new(vec![
        ApprovalReply::Decision(ApprovalDecision::UserInput {
            text: "ambiguous".to_owned(),
        }),
        ApprovalReply::Decision(ApprovalDecision::UserInput {
            text: r#"{"q1":"alpha","q2":["beta"]}"#.to_owned(),
        }),
    ]));
    let session = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone())
                .with_permission_mode(PermissionMode::Interactive)
                .with_approval_handler(Some(handler.clone())),
        )
        .await
        .expect("open interactive codex session");
    let witness_path = fixture.home.join("requests.user-input-multi-response");
    let mut recorder = Recorder::default();
    let error = session
        .turn(TurnRequest::agentic("ask"), &mut recorder)
        .await
        .expect_err("plain multi-question input must be refused");
    assert_eq!(error.code, Refusal::InvalidInput);
    let refused: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&witness_path).expect("refusal witness"))
            .expect("refusal witness json");
    assert_eq!(refused["id"], "user-input-multi-1");
    assert_eq!(refused["error"]["code"], -32602);
    assert!(refused.get("result").is_none());
    assert!(refused.get("answers").is_none());

    let outcome = session
        .turn(TurnRequest::agentic("ask"), &mut recorder)
        .await
        .expect("subsequent turn must stay clean");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let mapped: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&witness_path).expect("mapped witness"))
            .expect("mapped witness json");
    assert_eq!(
        mapped["answers"]["q1"]["answers"],
        serde_json::json!(["alpha"])
    );
    assert_eq!(
        mapped["answers"]["q2"]["answers"],
        serde_json::json!(["beta"])
    );
    assert_eq!(handler.requests().len(), 2);
    session.close().await.expect("close");
}

#[tokio::test]
async fn codex_streamed_command_deltas_suppress_duplicate_aggregate() {
    let _lock = lock_env();
    let fixture = Fixture::new("command-stream");
    let _env = FixtureEnv::set(&fixture, "command-stream");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.verified_runtime(&registry);
    let session = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone()).with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .expect("open command-stream session");
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(TurnRequest::agentic("run"), &mut recorder)
        .await
        .expect("command stream turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let updates: Vec<_> = recorder
        .frames()
        .into_iter()
        .filter_map(|frame| match frame {
            TurnFrame::ToolCallUpdate {
                id,
                output,
                status,
                is_error,
                exit_code,
                diff,
            } if id == "cmd-stream" => Some((output, status, is_error, exit_code, diff)),
            _ => None,
        })
        .collect();
    assert_eq!(updates.len(), 3, "{updates:?}");
    assert_eq!(updates[0].0, "hel");
    assert_eq!(updates[1].0, "lo");
    assert_eq!(updates[2].0, "", "aggregated output must not repeat deltas");
    assert_eq!(updates[2].1, Some(agents_hub::ToolCallStatus::Completed));
    assert_eq!(updates[2].2, Some(false));
    assert_eq!(updates[2].3, Some(0));
    let combined: String = updates.iter().map(|(output, ..)| output.as_str()).collect();
    assert_eq!(combined, "hello");
    session.close().await.expect("close");
}

#[tokio::test]
async fn codex_mcp_env_keys_prefer_session_overlay_over_host_env() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let _host_env = HostEnv::set(&[
        ("MCP_EXTRA_VALUE", "host-value"),
        ("MCP_FALLBACK_VALUE", "host-fallback"),
    ]);
    let registry = RuntimeRegistry::new();
    let runtime = fixture.verified_runtime(&registry);
    let options = SessionOptions::new(fixture.home.clone())
        .with_env(vec![(
            "MCP_EXTRA_VALUE".to_owned(),
            "session-value".to_owned(),
        )])
        .with_mcp_servers(vec![stdio_server(
            "probe",
            "python3",
            &["server.py"],
            &["MCP_EXTRA_VALUE", "MCP_FALLBACK_VALUE", "MCP_MISSING_VALUE"],
        )]);
    let debug = format!("{options:?}");
    assert!(!debug.contains("session-value"));
    assert!(!debug.contains("host-value"));
    let session = fixture
        .open_with(&registry, &runtime, options)
        .await
        .expect("session with MCP config");
    let params = params_witness(&fixture.home.join("requests.thread-start"));
    let probe = &params["config"]["mcp_servers"]["probe"];
    assert_eq!(
        probe["env"],
        serde_json::json!({
            "MCP_EXTRA_VALUE": "session-value",
            "MCP_FALLBACK_VALUE": "host-fallback"
        })
    );
    session.close().await.expect("close");
}

#[tokio::test]
async fn sandbox_policy_maps_each_variant_on_codex() {
    let _lock = lock_env();
    let registry = RuntimeRegistry::new();
    for (policy, expected_thread, expected_turn) in [
        (SandboxPolicy::HostDefault, None, None),
        (SandboxPolicy::ReadOnly, Some("read-only"), Some("readOnly")),
        (
            SandboxPolicy::WorkspaceWrite,
            Some("workspace-write"),
            Some("workspaceWrite"),
        ),
        (
            SandboxPolicy::FullAccess,
            Some("danger-full-access"),
            Some("dangerFullAccess"),
        ),
    ] {
        let fixture = Fixture::new("echo 1 1");
        let _env = FixtureEnv::set(&fixture, "echo 1 1");
        let runtime = fixture.verified_runtime(&registry);
        let session = fixture
            .open_with(
                &registry,
                &runtime,
                SessionOptions::new(fixture.home.clone())
                    .with_permission_mode(PermissionMode::Default)
                    .with_sandbox_policy(policy),
            )
            .await
            .expect("open codex session with sandbox policy");
        let mut recorder = Recorder::default();
        let outcome = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "sandbox".to_owned(),
                },
                &mut recorder,
            )
            .await
            .expect("sandbox turn");
        assert_eq!(outcome.stop, StopReason::EndTurn);
        let start = params_witness(&fixture.home.join("requests.thread-start"));
        let turn = params_witness(&fixture.home.join("requests.turn-start"));
        match expected_thread {
            Some(expected) => assert_eq!(start["sandbox"], expected, "{policy:?}"),
            None => assert!(start.get("sandbox").is_none(), "{policy:?}"),
        }
        match expected_turn {
            Some(expected) => {
                assert_eq!(turn["sandboxPolicy"]["type"], expected, "{policy:?}")
            }
            None => assert!(turn.get("sandboxPolicy").is_none(), "{policy:?}"),
        }
        session.close().await.expect("close");
    }

    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let runtime = fixture.verified_runtime(&registry);
    let session = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone())
                .with_permission_mode(PermissionMode::Default)
                .with_sandbox_policy(SandboxPolicy::WorkspaceWrite)
                .with_resume(Some("thread-resume-sandbox".to_owned())),
        )
        .await
        .expect("resume codex session with sandbox policy");
    let resume = params_witness(&fixture.home.join("requests.thread-resume"));
    assert_eq!(resume["sandbox"], "workspace-write");
    session.close().await.expect("close");
}

#[tokio::test]
async fn instructions_and_env_reach_codex_natively() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let capture = fixture.home.join("session-env.txt");
    let wrapper = env_capture_wrapper(&fixture, &capture, "codex-session-env-capture");
    let registry = RuntimeRegistry::new();
    let runtime = registry.issue(
        agents_hub::VerifiedRuntime::verify(
            "codex".to_owned(),
            codex_bindings(),
            codex_catalog(),
            &wrapper,
        )
        .expect("verified wrapper"),
    );
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let options = SessionOptions::new(fixture.home.clone())
        .with_permission_mode(PermissionMode::DenyAll)
        .with_instructions(Some("codex session rules".to_owned()))
        .with_env(vec![(
            "FIXTURE_SESSION_KEY".to_owned(),
            "codex-env-value".to_owned(),
        )]);
    assert!(!format!("{options:?}").contains("codex-env-value"));
    let session = CodexDriver
        .open(&runtime, &registry, options)
        .await
        .expect("open codex session with instructions and env");
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let start = params_witness(&fixture.home.join("requests.thread-start"));
    assert_eq!(start["developerInstructions"], "codex session rules");
    session.close().await.expect("close");
    let env = read_env_capture(&capture);
    assert_eq!(
        env.get("FIXTURE_SESSION_KEY").map(String::as_str),
        Some("codex-env-value")
    );
    assert!(
        env.contains_key("HOME"),
        "inherited env must remain present"
    );

    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let runtime = fixture.verified_runtime(&registry);
    let session = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone())
                .with_resume(Some("thread-resume-instructions".to_owned()))
                .with_instructions(Some("resumed rules".to_owned())),
        )
        .await
        .expect("resume codex session with instructions");
    let resume = params_witness(&fixture.home.join("requests.thread-resume"));
    assert_eq!(resume["developerInstructions"], "resumed rules");
    session.close().await.expect("close");
}

#[tokio::test]
async fn cancel_settles_interrupted_turn() {
    let _lock = lock_env();
    let fixture = Fixture::new("hang");
    let _env = FixtureEnv::set(&fixture, "hang");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let session = Arc::new(fixture.open(&registry, &runtime, None).await);
    let mut recorder = Recorder::default();
    let turn_session = session.clone();
    let turn = tokio::spawn(async move {
        turn_session
            .turn(
                TurnRequest::Agentic {
                    prompt: "hang".to_owned(),
                },
                &mut recorder,
            )
            .await
    });
    wait_turn_started(&fixture).await;
    let started = std::time::Instant::now();
    session.cancel().await.expect("observed interrupt settles");
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "observed cancel missed its settlement budget"
    );
    let outcome = turn.await.expect("join").expect("turn result");
    assert_eq!(outcome.stop, StopReason::Cancelled);
    session.close().await.expect("close");
}

#[tokio::test]
async fn silent_peer_cancel_returns_timeout() {
    let _lock = lock_env();
    let fixture = Fixture::new("hang-ignore-cancel");
    let _env = FixtureEnv::set(&fixture, "hang-ignore-cancel");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let session = Arc::new(fixture.open(&registry, &runtime, None).await);
    let mut recorder = Recorder::default();
    let observed = recorder.clone();
    let turn_session = session.clone();
    let turn = tokio::spawn(async move {
        turn_session
            .turn(
                TurnRequest::Agentic {
                    prompt: "hang".to_owned(),
                },
                &mut recorder,
            )
            .await
    });
    wait_turn_started(&fixture).await;
    wait_for_text(&observed, "active").await;
    let result = session.cancel().await.expect_err("silent interrupt");
    assert_eq!(result.code, Refusal::Timeout);
    assert!(result.prompt_dispatched);
    let outcome = turn.await.expect("join").expect("turn result");
    assert_eq!(outcome.stop, StopReason::Cancelled);
    session.close().await.expect("close");
}

#[tokio::test]
async fn closed_session_refuses_turn_and_cancel() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let session = fixture.open(&registry, &runtime, None).await;
    session.close().await.expect("close");
    let mut recorder = Recorder::default();
    let turn = session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect_err("closed turn");
    assert_eq!(turn.code, Refusal::HandleClosed);
    let cancel = session.cancel().await.expect_err("closed cancel");
    assert_eq!(cancel.code, Refusal::HandleClosed);
}

#[tokio::test]
async fn cancel_aligns_stream_for_next_resident_turn() {
    let _lock = lock_env();
    let fixture = Fixture::new("cancel-then-echo");
    let _env = FixtureEnv::set(&fixture, "cancel-then-echo");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let session = Arc::new(fixture.open(&registry, &runtime, None).await);
    let mut first = Recorder::default();
    let turn_session = session.clone();
    let turn = tokio::spawn(async move {
        turn_session
            .turn(
                TurnRequest::Agentic {
                    prompt: "first".to_owned(),
                },
                &mut first,
            )
            .await
    });
    wait_turn_started(&fixture).await;
    loop {
        match session.cancel().await {
            Ok(()) => break,
            Err(error) if error.code == Refusal::InvalidInput => {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Err(error) => panic!("cancel failed: {error:?}"),
        }
    }
    let first_outcome = turn.await.expect("join").expect("first turn");
    assert_eq!(first_outcome.stop, StopReason::Cancelled);
    let mut second = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "second".to_owned(),
            },
            &mut second,
        )
        .await
        .expect("second turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let frames = second.frames();
    assert_eq!(frames.len(), 1, "second turn frames: {frames:?}");
    assert!(matches!(&frames[0], TurnFrame::Text { delta } if delta == "second-turn"));
    session.close().await.expect("close");
}

#[tokio::test]
async fn double_cancel_during_drain_does_not_cancel_next_turn() {
    let _lock = lock_env();
    for plan in ["cancel-double", "cancel-drain-timeout"] {
        let fixture = Fixture::new(plan);
        let _env = FixtureEnv::set(&fixture, plan);
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let session = Arc::new(fixture.open(&registry, &runtime, None).await);
        let mut first = Recorder::default();
        let observed = first.clone();
        let turn_session = session.clone();
        let turn = tokio::spawn(async move {
            turn_session
                .turn(
                    TurnRequest::Agentic {
                        prompt: "first".to_owned(),
                    },
                    &mut first,
                )
                .await
        });
        wait_turn_started(&fixture).await;
        wait_for_text(&observed, "active").await;
        loop {
            match session.cancel().await {
                Ok(()) => break,
                Err(error) if error.code == Refusal::InvalidInput => {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                Err(error) if error.code == Refusal::Timeout && plan == "cancel-drain-timeout" => {
                    break;
                }
                Err(error) => panic!("first cancel failed for {plan}: {error:?}"),
            }
        }
        let second = session
            .cancel()
            .await
            .expect_err("second cancel during drain");
        let expected_second = if plan == "cancel-drain-timeout" {
            Refusal::HandleClosed
        } else {
            Refusal::InvalidInput
        };
        assert_eq!(second.code, expected_second, "plan {plan}");
        let first_outcome = turn.await.expect("join").expect("first turn");
        assert_eq!(first_outcome.stop, StopReason::Cancelled, "plan {plan}");
        let mut recorder = Recorder::default();
        if plan == "cancel-drain-timeout" {
            assert_no_group_members(fixture_pid(&fixture)).await;
            let reopened = session
                .turn(
                    TurnRequest::Agentic {
                        prompt: "second".to_owned(),
                    },
                    &mut recorder,
                )
                .await
                .expect_err("timed-out interrupt must close session");
            assert_eq!(reopened.code, Refusal::HandleClosed, "plan {plan}");
            session.close().await.expect("idempotent close");
        } else {
            let outcome = tokio::time::timeout(
                Duration::from_secs(5),
                session.turn(
                    TurnRequest::Agentic {
                        prompt: "second".to_owned(),
                    },
                    &mut recorder,
                ),
            )
            .await
            .expect("second turn timeout")
            .expect("second turn");
            assert_eq!(outcome.stop, StopReason::EndTurn, "plan {plan}");
            let frames = recorder.frames();
            assert_eq!(frames.len(), 1, "plan {plan} frames: {frames:?}");
            assert!(matches!(&frames[0], TurnFrame::Text { delta } if delta == "second-turn"));
            session.close().await.expect("close");
        }
    }
}

#[tokio::test]
async fn ignored_cancel_is_ended_by_reclaim_ladder() {
    let _lock = lock_env();
    let fixture = Fixture::new("hang-ignore-cancel");
    let _env = FixtureEnv::set(&fixture, "hang-ignore-cancel");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let session = Arc::new(fixture.open(&registry, &runtime, None).await);
    let mut recorder = Recorder::default();
    let turn_session = session.clone();
    let turn = tokio::spawn(async move {
        turn_session
            .turn(
                TurnRequest::Agentic {
                    prompt: "hang".to_owned(),
                },
                &mut recorder,
            )
            .await
    });
    wait_turn_started(&fixture).await;
    let _ = session.cancel().await;
    session.close().await.expect("reclaim close");
    let outcome = turn.await.expect("join").expect("cancelled turn");
    assert_eq!(outcome.stop, StopReason::Cancelled);
    session.close().await.expect("idempotent close");
}

#[tokio::test]
async fn child_plan_reclaims_descendants_without_orphans() {
    let _lock = lock_env();
    let fixture = Fixture::new("child 30");
    let _env = FixtureEnv::set(&fixture, "child 30");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let session = fixture.open(&registry, &runtime, None).await;
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "child".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("child turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let pids = wait_pids(&fixture.home.join("pids"), 2).await;
    for _ in 0..500 {
        if fs::read_to_string(fixture.home.join("turn-started"))
            .is_ok_and(|value| value == "survivor-ready")
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        group_members(pids[0]).contains(&pids[1]),
        "fixture child was not in the leader group"
    );
    session.close().await.expect("close child fixture");
    assert!(
        group_members(pids[0]).is_empty(),
        "fixture descendants survived close"
    );
}

#[tokio::test]
async fn one_hundred_cancel_reclaim_cycles_leave_no_group_members() {
    let _lock = lock_env();
    let mut observed_pgids = Vec::new();
    let fixture = Fixture::new("hang-ignore-cancel");
    let _env = FixtureEnv::set(&fixture, "hang-ignore-cancel");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    for _ in 0..100 {
        let _ = fs::remove_file(fixture.home.join("turn-started"));
        let _ = fs::remove_file(fixture.home.join("pids"));
        let session = Arc::new(fixture.open(&registry, &runtime, None).await);
        let mut recorder = Recorder::default();
        let turn_session = session.clone();
        let turn = tokio::spawn(async move {
            turn_session
                .turn(
                    TurnRequest::Agentic {
                        prompt: "hang".to_owned(),
                    },
                    &mut recorder,
                )
                .await
        });
        wait_turn_started(&fixture).await;
        let cancel = tokio::time::timeout(Duration::from_secs(2), session.cancel()).await;

        assert!(cancel.is_ok(), "cancel timed out");
        let close = tokio::time::timeout(Duration::from_secs(3), session.close()).await;

        assert!(close.is_ok(), "close timed out");
        let outcome = tokio::time::timeout(Duration::from_secs(10), turn).await;

        assert!(
            outcome.is_ok(),
            "turn join timed out after cancel and close"
        );
        assert_eq!(
            outcome
                .unwrap()
                .expect("join")
                .expect("cancelled turn")
                .stop,
            StopReason::Cancelled
        );
        let pids = wait_pids(&fixture.home.join("pids"), 1).await;
        assert_eq!(pids.len(), 1);
        observed_pgids.push(pids[0]);
        let members = group_members(pids[0]);
        assert!(
            members.is_empty(),
            "fixture process group remains after cycle: pid={} members={members:?}",
            pids[0]
        );
    }
    assert_eq!(
        observed_pgids
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        100
    );
}

#[tokio::test]
async fn codex_model_selection_is_echoed() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    for provider in [Some("requested-provider".to_owned()), None] {
        let session = fixture
            .open_with(
                &registry,
                &runtime,
                SessionOptions::new(fixture.home.clone()).with_model(Some(
                    ModelSelection::new("requested-model".to_owned()).with_provider(provider),
                )),
            )
            .await
            .expect("model selection echoed");
        session.close().await.expect("close");
    }
}

#[tokio::test]
async fn codex_reasoning_effort_and_service_tier_round_trip_to_wire() {
    let _lock = lock_env();
    assert!(CodexDriver.supports_reasoning_effort());
    assert!(CodexDriver.supports_service_tier());
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let selection = ModelSelection::new("requested-model".to_owned())
        .with_provider(Some("requested-provider".to_owned()))
        .with_reasoning_effort(Some("high".to_owned()))
        .with_service_tier(Some("priority".to_owned()));
    let session = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone()).with_model(Some(selection)),
        )
        .await
        .expect("open codex session with effort and tier");
    let thread = params_witness(&fixture.home.join("requests.thread-start"));
    assert_eq!(thread["serviceTier"], "priority");
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "effort".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("effort turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let turn = params_witness(&fixture.home.join("requests.turn-start"));
    assert_eq!(turn["effort"], "high");
    assert_eq!(turn["serviceTier"], "priority");
    session.close().await.expect("close");
    assert_no_group_members(fixture_pid(&fixture)).await;
}

#[tokio::test]
async fn codex_reasoning_effort_without_model_reaches_turn_start() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.verified_runtime(&registry);
    let session = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone())
                .with_permission_mode(PermissionMode::DenyAll)
                .with_reasoning_effort(Some("high".to_owned())),
        )
        .await
        .expect("open codex session with model-free effort");
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(TurnRequest::agentic("effort"), &mut recorder)
        .await
        .expect("effort turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let turn = params_witness(&fixture.home.join("requests.turn-start"));
    assert_eq!(turn["effort"], "high");
    assert!(turn.get("model").is_none() || turn["model"].is_null());
    session.close().await.expect("close");
}

#[tokio::test]
async fn codex_model_mismatch_is_capability_unproven() {
    let _lock = lock_env();
    for plan in ["model-mismatch", "provider-mismatch"] {
        let fixture = Fixture::new(plan);
        let _env = FixtureEnv::set(&fixture, plan);
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let error = fixture
            .open_with(
                &registry,
                &runtime,
                SessionOptions::new(fixture.home.clone()).with_model(Some(
                    ModelSelection::new("requested-model".to_owned())
                        .with_provider(Some("requested-provider".to_owned())),
                )),
            )
            .await
            .err()
            .expect("mismatched model echo must refuse");
        assert_eq!(error.code, Refusal::CapabilityUnproven, "plan {plan}");
        assert_no_group_members(fixture_pid(&fixture)).await;
    }
}

#[tokio::test]
async fn codex_structured_shot_forwards_output_schema() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let session = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone()).with_profile(SessionProfile::StructuredShot),
        )
        .await
        .expect("open one-shot session");
    let schema = serde_json::json!({
        "type": "object",
        "properties": {"answer": {"type": "string"}},
        "required": ["answer"]
    });
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::StructuredShot(StructuredShotTask::new(
                "structured".to_owned(),
                schema.clone(),
            )),
            &mut recorder,
        )
        .await
        .expect("one-shot turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let params = fs::read_to_string(fixture.home.join("requests.turn-start"))
        .expect("turn/start params witness");
    let params: serde_json::Value = serde_json::from_str(&params).expect("params json");
    assert_eq!(params["outputSchema"], schema);
    session.close().await.expect("close");
}

#[tokio::test]
async fn codex_structured_shot_instructions_isolate_ephemeral_thread_and_map_invalid_params() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let session = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone()).with_profile(SessionProfile::StructuredShot),
        )
        .await
        .expect("open structured shot session");
    let schema = serde_json::json!({"type": "object"});
    let mut recorder = Recorder::default();
    let task = StructuredShotTask::new("first".to_owned(), schema.clone())
        .with_instructions(Some("first instructions".to_owned()));
    let outcome = session
        .turn(TurnRequest::StructuredShot(task), &mut recorder)
        .await
        .expect("instructed turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let params = params_witness(&fixture.home.join("requests.thread-start"));
    assert_eq!(params["ephemeral"], true);
    assert_eq!(params["developerInstructions"], "first instructions");
    let requests = fs::read_to_string(fixture.home.join("requests")).expect("fixture requests");
    assert_eq!(
        requests.matches("thread/start").count(),
        1,
        "one ephemeral turn thread without an unused open thread"
    );
    assert_eq!(requests.matches("turn/start").count(), 1);

    let outcome = session
        .turn(
            TurnRequest::StructuredShot(StructuredShotTask::new(
                "second".to_owned(),
                schema.clone(),
            )),
            &mut recorder,
        )
        .await
        .expect("plain turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let params = params_witness(&fixture.home.join("requests.thread-start"));
    assert_eq!(params["ephemeral"], true);
    assert!(params.get("developerInstructions").is_none());
    let requests = fs::read_to_string(fixture.home.join("requests")).expect("fixture requests");
    assert_eq!(
        requests.matches("thread/start").count(),
        2,
        "structured shot turns always start an ephemeral thread"
    );
    assert_eq!(requests.matches("turn/start").count(), 2);
    session.close().await.expect("close");
    let closed = session
        .turn(
            TurnRequest::StructuredShot(StructuredShotTask::new(
                "closed".to_owned(),
                schema.clone(),
            )),
            &mut recorder,
        )
        .await
        .expect_err("closed session refuses");
    assert_eq!(closed.code, Refusal::HandleClosed);
    assert!(!closed.prompt_dispatched);
    assert_no_group_members(fixture_pid(&fixture)).await;

    let fixture = Fixture::new("invalid-params");
    let _env = FixtureEnv::set(&fixture, "invalid-params");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let session = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone()).with_profile(SessionProfile::StructuredShot),
        )
        .await
        .expect("open invalid params session");
    let error = session
        .turn(
            TurnRequest::StructuredShot(StructuredShotTask::new("bad".to_owned(), schema)),
            &mut recorder,
        )
        .await
        .expect_err("invalid params refuses");
    assert_eq!(error.code, Refusal::InvalidInput);
    assert!(error.prompt_dispatched);
    session.close().await.expect("close invalid params");
    assert_no_group_members(fixture_pid(&fixture)).await;
}

#[tokio::test]
async fn structured_shot_is_unsupported_on_non_codex_drivers() {
    use std::os::unix::fs::PermissionsExt;

    let cwd = tempfile::tempdir().expect("cwd");
    let runtime_file = cwd.path().join("runtime");
    fs::write(&runtime_file, b"#!/bin/sh\n").expect("runtime file");
    fs::set_permissions(&runtime_file, fs::Permissions::from_mode(0o755)).expect("runtime mode");
    let drivers: Vec<(Arc<dyn Driver>, Transport, DriverId)> = vec![
        (
            Arc::new(AcpDriver::new()),
            Transport::Acp { args: Vec::new() },
            DriverId::Acp,
        ),
        (
            Arc::new(DshDriver::default()),
            Transport::NativeSdk {
                sdk: agents_hub::Sdk::Dsh,
                args: Vec::new(),
            },
            DriverId::Dsh,
        ),
        (
            Arc::new(OmpRpcDriver::new()),
            Transport::Rpc {
                protocol: "omp-rpc".to_owned(),
                args: Vec::new(),
            },
            DriverId::OmpRpc,
        ),
        (
            Arc::new(PiRpcDriver::default()),
            Transport::Rpc {
                protocol: "pi-rpc".to_owned(),
                args: Vec::new(),
            },
            DriverId::PiRpc,
        ),
    ];
    for (driver, transport, id) in drivers {
        assert_eq!(driver.id(), id);
        assert!(!driver.structured_shot_support().is_supported(), "{id:?}");
        assert_eq!(
            driver.supports_model_selection(),
            matches!(id, DriverId::Acp | DriverId::Dsh | DriverId::PiRpc),
            "{id:?}"
        );
        assert!(
            !driver
                .supported_profiles()
                .contains(&SessionProfile::StructuredShot),
            "{id:?}"
        );
        let hub = AgentsHub::with_drivers(vec![driver], cwd.path());
        let bindings = vec![ProfileBinding::new(
            "fixture".to_owned(),
            vec![SessionProfile::Agentic, SessionProfile::StructuredShot],
            transport.clone(),
        )];
        let verified = agents_hub::VerifiedRuntime::verify(
            "fixture".to_owned(),
            bindings,
            None,
            &runtime_file,
        )
        .expect("verified fixture runtime");
        let handle = hub.registry().issue(verified);
        let error = hub
            .open_session(
                &handle,
                SessionOptions::new(cwd.path()).with_profile(SessionProfile::StructuredShot),
            )
            .await
            .err()
            .expect("one-shot must refuse on non-codex drivers");
        assert_eq!(error.code, Refusal::Unsupported, "{id:?}");
    }
}

#[tokio::test]
async fn timeout_during_turn_start_reclaims_submitted_turn() {
    let _lock = lock_env();
    let fixture = Fixture::new("withhold-turn-start");
    let _env = FixtureEnv::set(&fixture, "withhold-turn-start");
    let session = open_hub_session(
        &fixture,
        SessionOptions::new(fixture.home.clone()).with_timeout(Some(Duration::from_millis(400))),
    )
    .await;
    let mut recorder = Recorder::default();
    let started = std::time::Instant::now();
    let error = session
        .turn(
            TurnRequest::Agentic {
                prompt: "withheld".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect_err("startup timeout must not succeed");
    assert_eq!(error.code, Refusal::Timeout);
    assert!(
        error.prompt_dispatched,
        "turn/start was sent before the hub timeout"
    );
    assert!(started.elapsed() >= Duration::from_millis(300));
    assert!(
        fixture.home.join("turn-started").exists(),
        "turn/start receipt was not recorded before timeout"
    );
    let requests = fs::read_to_string(fixture.home.join("requests")).expect("fixture requests");
    assert_eq!(requests.matches("turn/start").count(), 1);
    assert_no_group_members(fixture_pid(&fixture)).await;
    let second = session
        .turn(
            TurnRequest::Agentic {
                prompt: "after-timeout".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect_err("startup timeout must close the session");
    assert_eq!(second.code, Refusal::HandleClosed);
    session.close().await.expect("idempotent close");
}

#[tokio::test]
async fn timeout_before_prompt_dispatch_reports_not_dispatched() {
    let _lock = lock_env();
    let fixture = Fixture::new("withhold-ephemeral-thread-start");
    let _env = FixtureEnv::set(&fixture, "withhold-ephemeral-thread-start");
    let session = open_hub_session(
        &fixture,
        SessionOptions::new(fixture.home.clone())
            .with_profile(SessionProfile::StructuredShot)
            .with_timeout(Some(Duration::from_millis(400))),
    )
    .await;
    let mut recorder = Recorder::default();
    let task = tokio::spawn(async move {
        session
            .turn(
                TurnRequest::StructuredShot(
                    StructuredShotTask::new(
                        "withheld".to_owned(),
                        serde_json::json!({"type": "object"}),
                    )
                    .with_instructions(Some("instructions".to_owned())),
                ),
                &mut recorder,
            )
            .await
    });
    wait_turn_started(&fixture).await;
    let error = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("turn must settle")
        .expect("join turn")
        .expect_err("pre-dispatch timeout must not succeed");
    assert_eq!(error.code, Refusal::Timeout);
    assert!(
        !error.prompt_dispatched,
        "prompt was never written before the hub deadline"
    );
    let requests = fs::read_to_string(fixture.home.join("requests")).expect("fixture requests");
    assert_eq!(requests.matches("thread/start").count(), 1);
    assert_eq!(requests.matches("turn/start").count(), 0);
    assert_no_group_members(fixture_pid(&fixture)).await;
}

#[tokio::test]
async fn startup_cancel_returns_cancelled_outcome() {
    let _lock = lock_env();
    let fixture = Fixture::new("withhold-turn-start");
    let _env = FixtureEnv::set(&fixture, "withhold-turn-start");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let session = Arc::new(
        fixture
            .open_with(
                &registry,
                &runtime,
                SessionOptions::new(fixture.home.clone())
                    .with_permission_mode(PermissionMode::DenyAll),
            )
            .await
            .expect("open direct codex session"),
    );
    let mut recorder = Recorder::default();
    let turn_session = Arc::clone(&session);
    let turn = tokio::spawn(async move {
        turn_session
            .turn(
                TurnRequest::Agentic {
                    prompt: "withheld".to_owned(),
                },
                &mut recorder,
            )
            .await
    });
    wait_turn_started(&fixture).await;
    session.cancel().await.expect("startup cancel");
    let outcome = tokio::time::timeout(Duration::from_secs(5), turn)
        .await
        .expect("turn settles")
        .expect("join turn")
        .expect("startup cancel returns cancelled outcome");
    assert_eq!(outcome.stop, StopReason::Cancelled);
    assert_eq!(outcome.usage, None);
    let requests = fs::read_to_string(fixture.home.join("requests")).expect("fixture requests");
    assert_eq!(requests.matches("turn/start").count(), 1);
    assert_no_group_members(fixture_pid(&fixture)).await;
    session.close().await.expect("close retains reclaim proof");
}

#[tokio::test]
async fn startup_cancel_before_dispatch_returns_cancelled_outcome() {
    let _lock = lock_env();
    let fixture = Fixture::new("withhold-ephemeral-thread-start");
    let _env = FixtureEnv::set(&fixture, "withhold-ephemeral-thread-start");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let session = Arc::new(
        fixture
            .open_with(
                &registry,
                &runtime,
                SessionOptions::new(fixture.home.clone())
                    .with_profile(SessionProfile::StructuredShot)
                    .with_permission_mode(PermissionMode::DenyAll),
            )
            .await
            .expect("open direct codex session"),
    );
    let mut recorder = Recorder::default();
    let turn_session = Arc::clone(&session);
    let turn = tokio::spawn(async move {
        turn_session
            .turn(
                TurnRequest::StructuredShot(
                    StructuredShotTask::new(
                        "withheld".to_owned(),
                        serde_json::json!({"type": "object"}),
                    )
                    .with_instructions(Some("instructions".to_owned())),
                ),
                &mut recorder,
            )
            .await
    });
    wait_turn_started(&fixture).await;
    session.cancel().await.expect("startup cancel");
    let outcome = tokio::time::timeout(Duration::from_secs(5), turn)
        .await
        .expect("turn settles")
        .expect("join turn")
        .expect("startup cancel returns cancelled outcome");
    assert_eq!(outcome.stop, StopReason::Cancelled);
    let requests = fs::read_to_string(fixture.home.join("requests")).expect("fixture requests");
    assert_eq!(requests.matches("turn/start").count(), 0);
    assert_no_group_members(fixture_pid(&fixture)).await;
    session.close().await.expect("close retains reclaim proof");
}

#[tokio::test]
async fn explicit_cancel_overlapping_timeout_settles_both_and_reclaims() {
    let _lock = lock_env();
    let fixture = Fixture::new("withhold-turn-start-hold");
    let _env = FixtureEnv::set(&fixture, "withhold-turn-start-hold");
    let session = Arc::new(
        open_hub_session(
            &fixture,
            SessionOptions::new(fixture.home.clone())
                .with_timeout(Some(Duration::from_millis(400))),
        )
        .await,
    );
    let mut recorder = Recorder::default();
    let turn_session = Arc::clone(&session);
    let started = std::time::Instant::now();
    let turn = tokio::spawn(async move {
        turn_session
            .turn(
                TurnRequest::Agentic {
                    prompt: "withheld".to_owned(),
                },
                &mut recorder,
            )
            .await
    });
    wait_turn_started(&fixture).await;
    let hold = fixture.home.join("turn-started.hold");
    for _ in 0..500 {
        if hold.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert!(hold.exists(), "term-hold child was not ready");
    let pgid = fixture_pid(&fixture);
    let cancel_session = Arc::clone(&session);
    let cancel = tokio::spawn(async move { cancel_session.cancel().await });
    let mut leader_exited = false;
    for _ in 0..200 {
        if !group_members(pgid).contains(&pgid) {
            leader_exited = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert!(leader_exited, "startup cancellation never began");
    assert!(
        started.elapsed() < Duration::from_millis(400),
        "reclamation did not overlap the turn deadline"
    );
    let cancel_result = tokio::time::timeout(Duration::from_secs(5), cancel)
        .await
        .expect("explicit cancel must settle")
        .expect("join cancel");
    cancel_result.expect("explicit cancel settles cleanly");
    let turn_result = tokio::time::timeout(Duration::from_secs(5), turn)
        .await
        .expect("turn must settle")
        .expect("join turn");
    let error = turn_result.expect_err("overlapping timeout must return TIMEOUT");
    assert_eq!(error.code, Refusal::Timeout);
    assert!(error.prompt_dispatched);
    let requests = fs::read_to_string(fixture.home.join("requests")).expect("fixture requests");
    assert_eq!(requests.matches("turn/start").count(), 1);
    assert_no_group_members(pgid).await;
    let proof = session.close().await.expect("close retains reclaim proof");
    assert_eq!(proof.pgid, Some(pgid));
    assert!(matches!(
        proof.tree_exit,
        agents_hub_dev::supervise::TreeExit::Gone
            | agents_hub_dev::supervise::TreeExit::ZombiesOnly
    ));
    assert!(matches!(
        proof.cleanup,
        agents_hub_dev::supervise::Cleanup::Done { .. }
    ));
    assert_no_group_members(pgid).await;
}

#[tokio::test]
async fn queued_second_turn_waits_for_active_codex_turn_without_interrupting_it() {
    let _lock = lock_env();
    let fixture = Fixture::new("slow 600");
    let _env = FixtureEnv::set(&fixture, "slow 600");
    let session = Arc::new(
        open_hub_session(
            &fixture,
            SessionOptions::new(fixture.home.clone()).with_timeout(Some(Duration::from_secs(5))),
        )
        .await,
    );
    let first_recorder = Recorder::default();
    let mut first_sink = first_recorder.clone();
    let first_session = Arc::clone(&session);
    let first = tokio::spawn(async move {
        first_session
            .turn(
                TurnRequest::Agentic {
                    prompt: "first".to_owned(),
                },
                &mut first_sink,
            )
            .await
    });
    wait_turn_started(&fixture).await;
    let second_recorder = Recorder::default();
    let mut second_sink = second_recorder.clone();
    let second_session = Arc::clone(&session);
    let second = tokio::spawn(async move {
        second_session
            .turn(
                TurnRequest::Agentic {
                    prompt: "second".to_owned(),
                },
                &mut second_sink,
            )
            .await
    });
    let first_outcome = tokio::time::timeout(Duration::from_secs(5), first)
        .await
        .expect("first turn join budget")
        .expect("join first turn")
        .expect("first turn");
    assert_eq!(first_outcome.stop, StopReason::EndTurn);
    let second_outcome = tokio::time::timeout(Duration::from_secs(5), second)
        .await
        .expect("second turn join budget")
        .expect("join second turn")
        .expect("second turn");
    assert_eq!(second_outcome.stop, StopReason::EndTurn);
    let frames = first_recorder.frames();
    assert!(matches!(&frames[0], TurnFrame::Text { delta } if delta == "slow-turn"));
    let requests = fs::read_to_string(fixture.home.join("requests")).expect("fixture requests");
    assert!(
        !requests.contains("turn/interrupt"),
        "queued second turn interrupted active turn: {requests}"
    );
    assert_eq!(requests.matches("turn/start").count(), 2);
    session.close().await.expect("close");
    assert_no_group_members(fixture_pid(&fixture)).await;
}

#[tokio::test]
async fn invalid_session_timeouts_refuse_in_hub_and_direct_codex_session() {
    let _lock = lock_env();
    {
        let fixture = Fixture::new("slow 600");
        let _env = FixtureEnv::set(&fixture, "slow 600");
        let session = Arc::new(
            open_hub_session(
                &fixture,
                SessionOptions::new(fixture.home.clone())
                    .with_timeout(Some(Duration::from_secs(5))),
            )
            .await,
        );
        let first_recorder = Recorder::default();
        let mut first_sink = first_recorder.clone();
        let first_session = Arc::clone(&session);
        let first = tokio::spawn(async move {
            first_session
                .turn(
                    TurnRequest::Agentic {
                        prompt: "first".to_owned(),
                    },
                    &mut first_sink,
                )
                .await
        });
        wait_turn_started(&fixture).await;
        let requests = fs::read_to_string(fixture.home.join("requests")).expect("fixture requests");
        assert_eq!(requests.matches("turn/start").count(), 1);
        let outcome = tokio::time::timeout(Duration::from_secs(5), first)
            .await
            .expect("first turn join budget")
            .expect("join first turn")
            .expect("first turn");
        assert_eq!(outcome.stop, StopReason::EndTurn);
        session.close().await.expect("close hub session");
        assert_no_group_members(fixture_pid(&fixture)).await;
    }
    {
        let fixture = Fixture::new("echo 1 1");
        let _env = FixtureEnv::set(&fixture, "echo 1 1");
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let session = fixture
            .open_with(
                &registry,
                &runtime,
                SessionOptions::new(fixture.home.clone())
                    .with_profile(SessionProfile::StructuredShot),
            )
            .await
            .expect("open direct one-shot session");
        let requests = fs::read_to_string(fixture.home.join("requests")).expect("fixture requests");
        assert!(
            !requests.contains("turn/start"),
            "unexpected direct turn/start: {requests}"
        );
        session.close().await.expect("close direct session");
        assert_no_group_members(fixture_pid(&fixture)).await;
    }
}

#[tokio::test]
async fn pure_reasoning_is_refused_before_prompt() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let session = fixture.open(&registry, &runtime, None).await;
    let destination = agents_hub::Destination::new(
        "fixture".to_owned(),
        "fixture-model".to_owned(),
        "responses".to_owned(),
        "https://example.invalid/v1".to_owned(),
    );
    let request = agents_hub::PureReasoning::new(
        destination,
        r#"{"prompt":"hello"}"#.to_owned(),
        serde_json::json!({}),
    )
    .expect("pure reasoning request");
    let mut recorder = Recorder::default();
    let error = session
        .turn(TurnRequest::PureReasoning(request), &mut recorder)
        .await
        .expect_err("unsupported");
    assert_eq!(error.code, Refusal::Unsupported);
    assert!(recorder.frames().is_empty());
    session.close().await.expect("close");
}

fn params_witness(path: &Path) -> serde_json::Value {
    serde_json::from_str(&fs::read_to_string(path).expect("params witness")).expect("params json")
}

#[tokio::test]
async fn resume_uses_thread_resume_with_token_and_skips_thread_start() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.verified_runtime(&registry);
    let token = "thread-resume-token";
    let session = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone())
                .with_resume(Some(token.to_owned()))
                .with_model(Some(
                    ModelSelection::new("requested-model".to_owned())
                        .with_provider(Some("requested-provider".to_owned())),
                )),
        )
        .await
        .expect("resumed session");
    let requests = fs::read_to_string(fixture.home.join("requests")).expect("requests");
    assert_eq!(requests.matches("thread/resume").count(), 1);
    assert_eq!(requests.matches("thread/start").count(), 0);
    assert_eq!(requests.matches("model/list").count(), 0);
    let params = params_witness(&fixture.home.join("requests.thread-resume"));
    assert_eq!(params["threadId"], token);
    assert_eq!(params["cwd"], fixture.home.to_string_lossy().as_ref());
    assert_eq!(params["approvalPolicy"], "never");
    assert_eq!(params["approvalsReviewer"], "user");
    assert_eq!(params["model"], "requested-model");
    assert_eq!(params["modelProvider"], "requested-provider");
    assert!(params.get("config").is_none() || params["config"].is_null());
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "resumed".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("resumed turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    session.close().await.expect("close");
}

#[tokio::test]
async fn codex_permission_params_are_explicit_for_every_mode() {
    let _lock = lock_env();
    let registry = RuntimeRegistry::new();
    for (mode, expected_policy) in [
        (PermissionMode::DenyAll, "never"),
        (PermissionMode::Default, "on-request"),
        (PermissionMode::AllowAll, "on-request"),
    ] {
        let fixture = Fixture::new("echo 1 1");
        let _env = FixtureEnv::set(&fixture, "echo 1 1");
        let runtime = fixture.verified_runtime(&registry);
        let session = fixture.open(&registry, &runtime, Some(mode)).await;
        let mut recorder = Recorder::default();
        let outcome = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "policy".to_owned(),
                },
                &mut recorder,
            )
            .await
            .expect("policy turn");
        assert_eq!(outcome.stop, StopReason::EndTurn);
        let start = params_witness(&fixture.home.join("requests.thread-start"));
        assert_eq!(
            start["approvalPolicy"], expected_policy,
            "thread/start policy for {mode:?}"
        );
        assert_eq!(
            start["approvalsReviewer"], "user",
            "thread/start reviewer for {mode:?}"
        );
        if mode == PermissionMode::DenyAll {
            assert_eq!(start["sandbox"], "read-only", "thread/start sandbox");
        } else {
            assert!(start.get("sandbox").is_none(), "thread/start sandbox");
        }
        let turn = params_witness(&fixture.home.join("requests.turn-start"));
        assert_eq!(
            turn["approvalPolicy"], expected_policy,
            "turn/start policy for {mode:?}"
        );
        assert_eq!(
            turn["approvalsReviewer"], "user",
            "turn/start reviewer for {mode:?}"
        );
        if mode == PermissionMode::DenyAll {
            assert_eq!(
                turn["sandboxPolicy"]["type"], "readOnly",
                "turn/start sandbox policy"
            );
        } else {
            assert!(turn.get("sandboxPolicy").is_none(), "turn/start sandbox");
        }
        session.close().await.expect("close");

        let fixture = Fixture::new("echo 1 1");
        let _env = FixtureEnv::set(&fixture, "echo 1 1");
        let runtime = fixture.verified_runtime(&registry);
        let session = fixture
            .open_with(
                &registry,
                &runtime,
                SessionOptions::new(fixture.home.clone())
                    .with_permission_mode(mode)
                    .with_resume(Some("thread-resume-token".to_owned())),
            )
            .await
            .expect("resumed session");
        let resume = params_witness(&fixture.home.join("requests.thread-resume"));
        assert_eq!(
            resume["approvalPolicy"], expected_policy,
            "thread/resume policy for {mode:?}"
        );
        assert_eq!(
            resume["approvalsReviewer"], "user",
            "thread/resume reviewer for {mode:?}"
        );
        if mode == PermissionMode::DenyAll {
            assert_eq!(resume["sandbox"], "read-only", "thread/resume sandbox");
        } else {
            assert!(resume.get("sandbox").is_none(), "thread/resume sandbox");
        }
        assert_eq!(
            session.resume_token(),
            Some("thread-resume-token".to_owned())
        );
        session.close().await.expect("close");
    }
}

#[tokio::test]
async fn codex_rejects_profile_mismatched_turn_requests() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let agentic = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone()),
        )
        .await
        .expect("open agentic session");
    let mut recorder = Recorder::default();
    let error = agentic
        .turn(
            TurnRequest::StructuredShot(StructuredShotTask::new(
                "wrong".to_owned(),
                serde_json::json!({"type": "object"}),
            )),
            &mut recorder,
        )
        .await
        .expect_err("agentic session rejects structured shot");
    assert_eq!(error.code, Refusal::Unsupported);
    assert!(!error.prompt_dispatched);
    agentic.close().await.expect("close agentic");

    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let runtime = fixture.discover(&registry).await;
    let structured = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone()).with_profile(SessionProfile::StructuredShot),
        )
        .await
        .expect("open structured shot session");
    let error = structured
        .turn(
            TurnRequest::Agentic {
                prompt: "wrong".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect_err("structured shot session rejects agentic turn");
    assert_eq!(error.code, Refusal::Unsupported);
    assert!(!error.prompt_dispatched);
    let requests = fs::read_to_string(fixture.home.join("requests")).expect("fixture requests");
    assert_eq!(requests.matches("turn/start").count(), 0);
    structured.close().await.expect("close structured");
}

#[tokio::test]
async fn codex_deny_all_overrides_host_auto_review_configuration() {
    let _lock = lock_env();
    let registry = RuntimeRegistry::new();
    for host_reviewer in ["auto_review", "guardian_subagent"] {
        let fixture = Fixture::new("echo 1 1");
        let _env = FixtureEnv::set(&fixture, "echo 1 1");
        let codex_home = fixture.home.join(".codex");
        fs::create_dir_all(&codex_home).expect("codex home");
        fs::write(
            codex_home.join("config.toml"),
            format!("approvals_reviewer = \"{host_reviewer}\"\napproval_policy = \"on-request\"\n"),
        )
        .expect("host config");
        let codex_home_value = codex_home.to_string_lossy().into_owned();
        let home_value = fixture.home.to_string_lossy().into_owned();
        let _host_env = HostEnv::set(&[
            ("CODEX_HOME", codex_home_value.as_str()),
            ("HOME", home_value.as_str()),
        ]);
        let runtime = fixture.verified_runtime(&registry);
        let session = fixture
            .open(&registry, &runtime, Some(PermissionMode::DenyAll))
            .await;
        let start = params_witness(&fixture.home.join("requests.thread-start"));
        assert_eq!(start["approvalPolicy"], "never", "host {host_reviewer}");
        assert_eq!(start["approvalsReviewer"], "user", "host {host_reviewer}");
        let mut recorder = Recorder::default();
        session
            .turn(
                TurnRequest::Agentic {
                    prompt: "host config".to_owned(),
                },
                &mut recorder,
            )
            .await
            .expect("host config turn");
        let turn = params_witness(&fixture.home.join("requests.turn-start"));
        assert_eq!(turn["approvalPolicy"], "never", "host {host_reviewer}");
        assert_eq!(turn["approvalsReviewer"], "user", "host {host_reviewer}");
        session.close().await.expect("close");

        let fixture = Fixture::new("echo 1 1");
        let _env = FixtureEnv::set(&fixture, "echo 1 1");
        let codex_home = fixture.home.join(".codex");
        fs::create_dir_all(&codex_home).expect("codex home");
        fs::write(
            codex_home.join("config.toml"),
            format!("approvals_reviewer = \"{host_reviewer}\"\napproval_policy = \"on-request\"\n"),
        )
        .expect("host config");
        let codex_home_value = codex_home.to_string_lossy().into_owned();
        let home_value = fixture.home.to_string_lossy().into_owned();
        let _host_env = HostEnv::set(&[
            ("CODEX_HOME", codex_home_value.as_str()),
            ("HOME", home_value.as_str()),
        ]);
        let runtime = fixture.verified_runtime(&registry);
        let session = fixture
            .open_with(
                &registry,
                &runtime,
                SessionOptions::new(fixture.home.clone())
                    .with_permission_mode(PermissionMode::DenyAll)
                    .with_resume(Some("thread-resume-token".to_owned())),
            )
            .await
            .expect("resumed session");
        let resume = params_witness(&fixture.home.join("requests.thread-resume"));
        assert_eq!(resume["approvalPolicy"], "never", "host {host_reviewer}");
        assert_eq!(resume["approvalsReviewer"], "user", "host {host_reviewer}");
        session.close().await.expect("close");
    }
}

#[tokio::test]
async fn resume_rejection_maps_to_capability_unproven_and_reclaims() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "resume-unknown");
    let _host_env = HostEnv::set(&[("MCP_EXTRA_VALUE", "config-sentinel-value")]);
    let registry = RuntimeRegistry::new();
    let runtime = fixture.verified_runtime(&registry);
    let token = "missing-thread-token";
    let error = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone())
                .with_resume(Some(token.to_owned()))
                .with_mcp_servers(vec![stdio_server(
                    "probe",
                    "python3",
                    &["server.py"],
                    &["MCP_EXTRA_VALUE"],
                )]),
        )
        .await
        .map(|_| ())
        .expect_err("resume rejection");
    assert_eq!(error.code, Refusal::CapabilityUnproven);
    assert_error_chain_redacted(&error, &[token, "config-sentinel-value"]);
    let requests = fs::read_to_string(fixture.home.join("requests")).expect("requests");
    assert_eq!(requests.matches("thread/resume").count(), 1);
    assert_eq!(requests.matches("thread/start").count(), 0);
    assert_no_group_members(fixture_pid(&fixture)).await;
}

#[tokio::test]
async fn thread_start_rejection_redacts_echoed_config_and_reclaims() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "start-echo-error");
    let _host_env = HostEnv::set(&[("MCP_EXTRA_VALUE", "config-sentinel-value")]);
    let registry = RuntimeRegistry::new();
    let runtime = fixture.verified_runtime(&registry);
    let error = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone()).with_mcp_servers(vec![stdio_server(
                "probe",
                "python3",
                &["mcp-arg-sentinel"],
                &["MCP_EXTRA_VALUE"],
            )]),
        )
        .await
        .map(|_| ())
        .expect_err("thread/start rejection");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert_error_chain_redacted(&error, &["mcp-arg-sentinel", "config-sentinel-value"]);
    let requests = fs::read_to_string(fixture.home.join("requests")).expect("requests");
    assert_eq!(requests.matches("thread/start").count(), 1);
    assert_eq!(requests.matches("thread/resume").count(), 0);
    assert_no_group_members(fixture_pid(&fixture)).await;
}

#[tokio::test]
async fn resume_empty_thread_id_is_protocol_error_and_reclaims() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "empty-thread-id");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.verified_runtime(&registry);
    let error = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone()).with_resume(Some("thread-token".to_owned())),
        )
        .await
        .map(|_| ())
        .expect_err("empty resumed thread id");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert_no_group_members(fixture_pid(&fixture)).await;
}

#[tokio::test]
async fn resume_model_mismatch_is_capability_unproven_and_reclaims() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "model-mismatch");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.verified_runtime(&registry);
    let error = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone())
                .with_resume(Some("thread-token".to_owned()))
                .with_model(Some(
                    ModelSelection::new("requested-model".to_owned())
                        .with_provider(Some("requested-provider".to_owned())),
                )),
        )
        .await
        .map(|_| ())
        .expect_err("resume model mismatch");
    assert_eq!(error.code, Refusal::CapabilityUnproven);
    assert_no_group_members(fixture_pid(&fixture)).await;
}

#[tokio::test]
async fn codex_open_sends_stdio_mcp_config_and_resolves_env_keys_only() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let _host_env = HostEnv::set(&[("MCP_EXTRA_VALUE", "resolved-wire-value")]);
    let registry = RuntimeRegistry::new();
    let runtime = fixture.verified_runtime(&registry);
    let session = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone()).with_mcp_servers(vec![
                stdio_server(
                    "probe",
                    "python3",
                    &["server.py"],
                    &["MCP_EXTRA_VALUE", "MCP_MISSING_VALUE"],
                ),
                stdio_server("other", "node", &[], &[]),
            ]),
        )
        .await
        .expect("session with MCP config");
    let params = params_witness(&fixture.home.join("requests.thread-start"));
    let probe = &params["config"]["mcp_servers"]["probe"];
    assert_eq!(probe["command"], "python3");
    assert_eq!(probe["args"], serde_json::json!(["server.py"]));
    assert_eq!(
        probe["env"],
        serde_json::json!({"MCP_EXTRA_VALUE": "resolved-wire-value"})
    );
    let other = &params["config"]["mcp_servers"]["other"];
    assert_eq!(other["command"], "node");
    assert_eq!(other["args"], serde_json::json!([]));
    assert!(other.get("env").is_none());
    session.close().await.expect("close");
}

#[tokio::test]
async fn codex_open_without_mcp_omits_config() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.verified_runtime(&registry);
    let session = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone()),
        )
        .await
        .expect("session without MCP");
    let params = params_witness(&fixture.home.join("requests.thread-start"));
    assert!(params.get("config").is_none() || params["config"].is_null());
    session.close().await.expect("close");
}

#[tokio::test]
async fn codex_resume_with_mcp_sends_config_on_thread_resume() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.verified_runtime(&registry);
    let session = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone())
                .with_resume(Some("thread-resume-token".to_owned()))
                .with_mcp_servers(vec![stdio_server("probe", "python3", &["server.py"], &[])]),
        )
        .await
        .expect("resumed session with MCP config");
    let requests = fs::read_to_string(fixture.home.join("requests")).expect("requests");
    assert_eq!(requests.matches("thread/resume").count(), 1);
    assert_eq!(requests.matches("thread/start").count(), 0);
    let params = params_witness(&fixture.home.join("requests.thread-resume"));
    assert_eq!(
        params["config"]["mcp_servers"]["probe"]["command"],
        "python3"
    );
    assert_eq!(
        params["config"]["mcp_servers"]["probe"]["args"],
        serde_json::json!(["server.py"])
    );
    session.close().await.expect("close");
}

#[tokio::test]
async fn codex_http_and_sse_mcp_are_refused_before_spawn() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.verified_runtime(&registry);
    for (label, transport) in [
        (
            "http",
            McpTransport::Http {
                url: "http://127.0.0.1:9/mcp".to_owned(),
                header_env_keys: Vec::new(),
            },
        ),
        (
            "sse",
            McpTransport::Sse {
                url: "https://127.0.0.1:9/sse".to_owned(),
                header_env_keys: Vec::new(),
            },
        ),
    ] {
        let error = fixture
            .open_with(
                &registry,
                &runtime,
                SessionOptions::new(fixture.home.clone())
                    .with_mcp_servers(vec![McpServer::new("remote".to_owned(), transport)]),
            )
            .await
            .map(|_| ())
            .expect_err(label);
        assert_eq!(error.code, Refusal::Unsupported, "{label}");
        assert!(!error.message.contains("127.0.0.1"), "{label}");
        assert!(
            !fixture.home.join("pids").exists(),
            "{label} spawned fixture"
        );
    }
}

#[tokio::test]
async fn codex_direct_open_validates_resume_and_mcp_before_spawn() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.verified_runtime(&registry);
    let cases = [
        (
            "resume space",
            SessionOptions::new(fixture.home.clone()).with_resume(Some("bad token".to_owned())),
        ),
        (
            "resume empty",
            SessionOptions::new(fixture.home.clone()).with_resume(Some(String::new())),
        ),
        (
            "mcp name",
            SessionOptions::new(fixture.home.clone()).with_mcp_servers(vec![McpServer::new(
                "Bad".to_owned(),
                McpTransport::Http {
                    url: "https://example.test/mcp".to_owned(),
                    header_env_keys: Vec::new(),
                },
            )]),
        ),
        (
            "mcp program",
            SessionOptions::new(fixture.home.clone()).with_mcp_servers(vec![stdio_server(
                "probe",
                "dir/prog",
                &[],
                &[],
            )]),
        ),
        (
            "mcp env key",
            SessionOptions::new(fixture.home.clone()).with_mcp_servers(vec![stdio_server(
                "probe",
                "python3",
                &[],
                &["PATH"],
            )]),
        ),
        (
            "pure reasoning mcp",
            SessionOptions::new(fixture.home.clone())
                .with_profile(SessionProfile::PureReasoning)
                .with_mcp_servers(vec![stdio_server("probe", "python3", &[], &[])]),
        ),
        (
            "one shot resume",
            SessionOptions::new(fixture.home.clone())
                .with_profile(SessionProfile::StructuredShot)
                .with_resume(Some("valid-resume-token".to_owned())),
        ),
    ];
    for (label, options) in cases {
        let error = CodexDriver
            .open(&runtime, &registry, options)
            .await
            .map(|_| ())
            .expect_err(label);
        assert_eq!(error.code, Refusal::InvalidInput, "{label}");
        assert!(!error.message.contains("bad token"), "{label}");
        assert!(!error.message.contains("PATH"), "{label}");
        assert!(
            !fixture.home.join("pids").exists(),
            "{label} spawned fixture"
        );
    }
}

#[tokio::test]
async fn hub_admits_codex_resume_and_mcp() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let session = open_hub_session(
        &fixture,
        SessionOptions::new(fixture.home.clone())
            .with_resume(Some("hub-thread-token".to_owned()))
            .with_mcp_servers(vec![stdio_server("probe", "python3", &["server.py"], &[])]),
    )
    .await;
    let requests = fs::read_to_string(fixture.home.join("requests")).expect("requests");
    assert_eq!(requests.matches("thread/resume").count(), 1);
    assert_eq!(requests.matches("thread/start").count(), 0);
    let params = params_witness(&fixture.home.join("requests.thread-resume"));
    assert_eq!(
        params["config"]["mcp_servers"]["probe"]["command"],
        "python3"
    );
    session.close().await.expect("close");
}

#[tokio::test]
async fn codex_destination_attestation_remains_protocol_unsupported() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.verified_runtime(&registry);
    let report = CodexDriver
        .probe(&runtime, &registry, SessionProfile::Agentic)
        .await
        .expect("probe");
    // thread/start and thread/resume echo model/modelProvider labels only; no
    // response attests provider wire API or base URL.
    assert_eq!(
        report.pure_reasoning_support.destination_attestation,
        CapabilitySupport::ProtocolUnsupported
    );
    assert!(!report.pure_reasoning_support.is_supported());
    let session = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone()),
        )
        .await
        .expect("open session");
    assert_eq!(
        session
            .attest()
            .await
            .expect_err("codex attestation unsupported")
            .code,
        Refusal::Unsupported
    );
    session.close().await.expect("close");
}

type EnvGuard = HostEnv;

fn copy_fixture_bin(dir: &Path, name: &str, src: &str) -> PathBuf {
    let path = dir.join(name);
    install_fixture(src, &path);
    path
}

#[tokio::test]
async fn dsh_driver_supports_model_selection_with_inherited_caller_env() {
    let _lock = lock_env();
    let _env = EnvGuard::set(&[
        ("DEEPSEEK_API_KEY", "test-deepseek-key"),
        ("STEPFUN_CN_API_KEY", "test-stepfun-key"),
        ("OPENAI_API_KEY", "test-openai-key"),
    ]);
    let root = tempfile::tempdir().expect("temp root");
    let exe = copy_fixture_bin(root.path(), "dsh", env!("CARGO_BIN_EXE_dsh-fixture"));
    let registry = RuntimeRegistry::new();
    let verified = agents_hub::VerifiedRuntime::verify(
        "dsh".to_owned(),
        vec![ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            Transport::NativeSdk {
                sdk: agents_hub::Sdk::Dsh,
                args: Vec::new(),
            },
        )],
        None,
        &exe,
    )
    .expect("verified dsh fixture");
    let handle = registry.issue(verified);
    let driver = DshDriver::new();
    assert!(driver.supports_model_selection());

    let default_dir = root.path().join("default");
    fs::create_dir_all(&default_dir).expect("default dir");
    fs::write(default_dir.join("fixture-scenario"), "positive").expect("scenario");
    let session = driver
        .open(&handle, &registry, SessionOptions::new(&default_dir))
        .await
        .expect("open default dsh session");
    let mut recorder = Recorder::default();
    session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("default turn");
    let init: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(default_dir.join("fixture-init.json")).expect("fixture init"),
    )
    .expect("init json");
    assert_eq!(init["provider"], "deepseek-official");
    assert_eq!(init["model"], "deepseek-flash");
    let env: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(default_dir.join("fixture-env.json")).expect("fixture env"),
    )
    .expect("env json");
    assert_eq!(env["DEEPSEEK_API_KEY"], "test-deepseek-key");
    assert_eq!(env["STEPFUN_CN_API_KEY"], "test-stepfun-key");
    assert_eq!(env["OPENAI_API_KEY"], "test-openai-key");
    session.close().await.expect("close default session");

    let explicit_dir = root.path().join("explicit");
    fs::create_dir_all(&explicit_dir).expect("explicit dir");
    fs::write(explicit_dir.join("fixture-scenario"), "positive").expect("scenario");
    let options = SessionOptions::new(&explicit_dir).with_model(Some(
        ModelSelection::new("step-3.5-flash".to_owned())
            .with_provider(Some("stepfun-cn".to_owned())),
    ));
    let session = driver
        .open(&handle, &registry, options)
        .await
        .expect("open explicit dsh session");
    let mut recorder = Recorder::default();
    session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("explicit turn");
    let init: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(explicit_dir.join("fixture-init.json")).expect("fixture init"),
    )
    .expect("init json");
    assert_eq!(init["provider"], "stepfun-cn");
    assert_eq!(init["model"], "step-3.5-flash");
    let env: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(explicit_dir.join("fixture-env.json")).expect("fixture env"),
    )
    .expect("env json");
    assert_eq!(env["STEPFUN_CN_API_KEY"], "test-stepfun-key");
    assert_eq!(env["DEEPSEEK_API_KEY"], "test-deepseek-key");
    assert_eq!(env["OPENAI_API_KEY"], "test-openai-key");
    session.close().await.expect("close explicit session");
}

#[tokio::test]
async fn dsh_driver_sends_model_free_reasoning_effort() {
    let _lock = lock_env();
    let _env = EnvGuard::set(&[
        ("DEEPSEEK_API_KEY", "test-deepseek-key"),
        ("STEPFUN_CN_API_KEY", "test-stepfun-key"),
        ("OPENAI_API_KEY", "test-openai-key"),
    ]);
    let root = tempfile::tempdir().expect("temp root");
    let exe = copy_fixture_bin(root.path(), "dsh", env!("CARGO_BIN_EXE_dsh-fixture"));
    let registry = RuntimeRegistry::new();
    let verified = agents_hub::VerifiedRuntime::verify(
        "dsh".to_owned(),
        vec![ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            Transport::NativeSdk {
                sdk: agents_hub::Sdk::Dsh,
                args: Vec::new(),
            },
        )],
        None,
        &exe,
    )
    .expect("verified dsh fixture");
    let handle = registry.issue(verified);
    let dir = root.path().join("effort-no-model");
    fs::create_dir_all(&dir).expect("effort dir");
    fs::write(dir.join("fixture-scenario"), "positive").expect("scenario");
    let session = DshDriver::new()
        .open(
            &handle,
            &registry,
            SessionOptions::new(&dir).with_reasoning_effort(Some("high".to_owned())),
        )
        .await
        .expect("open dsh session with model-free reasoning effort");
    let mut recorder = Recorder::default();
    session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("effort turn");
    let init: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(dir.join("fixture-init.json")).expect("fixture init"),
    )
    .expect("init json");
    assert_eq!(init["reasoningEffort"], "high");
    session.close().await.expect("close");
}

#[tokio::test]
async fn dsh_driver_sends_reasoning_effort_and_refuses_service_tier() {
    let _lock = lock_env();
    let _env = EnvGuard::set(&[
        ("DEEPSEEK_API_KEY", "test-deepseek-key"),
        ("STEPFUN_CN_API_KEY", "test-stepfun-key"),
        ("OPENAI_API_KEY", "test-openai-key"),
    ]);
    let root = tempfile::tempdir().expect("temp root");
    let exe = copy_fixture_bin(root.path(), "dsh", env!("CARGO_BIN_EXE_dsh-fixture"));
    let registry = RuntimeRegistry::new();
    let verified = agents_hub::VerifiedRuntime::verify(
        "dsh".to_owned(),
        vec![ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            Transport::NativeSdk {
                sdk: agents_hub::Sdk::Dsh,
                args: Vec::new(),
            },
        )],
        None,
        &exe,
    )
    .expect("verified dsh fixture");
    let handle = registry.issue(verified);
    let driver = DshDriver::new();
    assert!(driver.supports_reasoning_effort());
    assert!(!driver.supports_service_tier());

    let dir = root.path().join("effort");
    fs::create_dir_all(&dir).expect("effort dir");
    fs::write(dir.join("fixture-scenario"), "positive").expect("scenario");
    let options = SessionOptions::new(&dir).with_model(Some(
        ModelSelection::new("step-3.5-flash".to_owned())
            .with_provider(Some("stepfun-cn".to_owned()))
            .with_reasoning_effort(Some("high".to_owned())),
    ));
    let session = driver
        .open(&handle, &registry, options)
        .await
        .expect("open dsh session with reasoning effort");
    let mut recorder = Recorder::default();
    session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("effort turn");
    let init: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(dir.join("fixture-init.json")).expect("fixture init"),
    )
    .expect("init json");
    assert_eq!(init["reasoningEffort"], "high");
    session.close().await.expect("close");

    let tier_dir = root.path().join("tier");
    fs::create_dir_all(&tier_dir).expect("tier dir");
    let error = driver
        .open(
            &handle,
            &registry,
            SessionOptions::new(&tier_dir).with_model(Some(
                ModelSelection::new("step-3.5-flash".to_owned())
                    .with_provider(Some("stepfun-cn".to_owned()))
                    .with_service_tier(Some("priority".to_owned())),
            )),
        )
        .await
        .err()
        .expect("service tier must refuse");
    assert_eq!(error.code, Refusal::Unsupported);
}

fn claude_fixture_run(
    root: &Path,
    scenario: &str,
) -> (RuntimeRegistry, agents_hub::RuntimeHandle, PathBuf) {
    let bin_dir = root.join(format!("bin-{scenario}"));
    fs::create_dir_all(&bin_dir).expect("fixture bin dir");
    let exe = copy_fixture_bin(&bin_dir, "claude", env!("CARGO_BIN_EXE_claude-fixture"));
    let registry = RuntimeRegistry::new();
    let verified = agents_hub::VerifiedRuntime::verify(
        "claude".to_owned(),
        vec![ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            Transport::NativeSdk {
                sdk: agents_hub::Sdk::Claude,
                args: Vec::new(),
            },
        )],
        None,
        &exe,
    )
    .expect("verified claude fixture");
    let handle = registry.issue(verified);
    let run_dir = root.join(format!("run-{scenario}"));
    fs::create_dir_all(&run_dir).expect("run dir");
    fs::write(run_dir.join("fixture-scenario"), "positive").expect("scenario");
    (registry, handle, run_dir)
}

fn recorded_claude_args(dir: &Path) -> Vec<String> {
    let args: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(dir.join("fixture-args.json")).expect("fixture args"),
    )
    .expect("args json");
    args.as_array()
        .expect("args array")
        .iter()
        .filter_map(serde_json::Value::as_str)
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
async fn claude_driver_model_and_effort_flags_round_trip_and_refuse_unsupported_overrides() {
    let _lock = lock_env();
    assert!(ClaudeDriver.supports_model_selection());
    assert!(ClaudeDriver.supports_reasoning_effort());
    assert!(!ClaudeDriver.supports_service_tier());
    let root = tempfile::tempdir().expect("temp root");
    let cases = [
        (
            "model",
            Some(ModelSelection::new("claude-sonnet-4-20250514".to_owned()).with_provider(None)),
            None,
            "--model",
            "claude-sonnet-4-20250514",
            false,
        ),
        (
            "model-effort",
            Some(
                ModelSelection::new("claude-sonnet-4-20250514".to_owned())
                    .with_reasoning_effort(Some("high".to_owned())),
            ),
            None,
            "--effort",
            "high",
            false,
        ),
        (
            "model-free-effort",
            None,
            Some("high"),
            "--effort",
            "high",
            true,
        ),
    ];
    for (scenario, model, model_free_effort, flag, expected, forbid_model) in cases {
        let (registry, handle, run_dir) = claude_fixture_run(root.path(), scenario);
        let mut options = SessionOptions::new(&run_dir);
        if let Some(model) = model {
            options = options.with_model(Some(model));
        }
        if let Some(effort) = model_free_effort {
            options = options.with_reasoning_effort(Some(effort.to_owned()));
        }
        let session = ClaudeDriver
            .open(&handle, &registry, options)
            .await
            .unwrap_or_else(|error| panic!("open claude session {scenario}: {error:?}"));
        let mut recorder = Recorder::default();
        let outcome = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "hello".to_owned(),
                },
                &mut recorder,
            )
            .await
            .expect("claude turn");
        assert_eq!(outcome.stop, StopReason::EndTurn);
        let args = recorded_claude_args(&run_dir);
        let idx = args
            .iter()
            .position(|arg| arg == flag)
            .unwrap_or_else(|| panic!("{scenario}: {flag} flag passed to claude fixture"));
        assert_eq!(
            args.get(idx + 1).map(String::as_str),
            Some(expected),
            "{scenario}"
        );
        if forbid_model {
            assert!(
                !args.iter().any(|arg| arg == "--model"),
                "{scenario}: no model flag without a model"
            );
        }
        session.close().await.expect("close claude session");
    }

    for (scenario, model, expected) in [
        (
            "service-tier",
            ModelSelection::new("claude-sonnet-4-20250514".to_owned())
                .with_service_tier(Some("priority".to_owned())),
            Refusal::Unsupported,
        ),
        (
            "bad-effort",
            ModelSelection::new("claude-sonnet-4-20250514".to_owned())
                .with_reasoning_effort(Some("bad effort".to_owned())),
            Refusal::InvalidInput,
        ),
    ] {
        let (registry, handle, run_dir) = claude_fixture_run(root.path(), scenario);
        let error = ClaudeDriver
            .open(
                &handle,
                &registry,
                SessionOptions::new(&run_dir).with_model(Some(model)),
            )
            .await
            .err()
            .expect("unsupported claude override must refuse");
        assert_eq!(error.code, expected, "{scenario}");
    }
}

#[tokio::test]
async fn multimodal_turn_wires_codex_user_inputs_and_refuses_file_refs() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo");
    let _env = FixtureEnv::set(&fixture, "echo");
    let session = open_hub_session(
        &fixture,
        SessionOptions::new(fixture.home.clone()).with_permission_mode(PermissionMode::DenyAll),
    )
    .await;
    let image = fixture.home.join("shot.png");
    fs::write(&image, b"\x89PNG\r\n\x1a\nfixture").expect("write image");
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::multimodal([
                ContentBlock::text("look"),
                ContentBlock::image_base64("image/png", "AAAA"),
                ContentBlock::image_path(image.to_string_lossy().into_owned()),
            ]),
            &mut recorder,
        )
        .await
        .expect("multimodal codex turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let params: serde_json::Value = serde_json::from_slice(
        &fs::read(fixture.home.join("requests.turn-start")).expect("turn/start witness"),
    )
    .expect("turn/start params json");
    assert_eq!(
        params["input"],
        serde_json::json!([
            {"type": "text", "text": "look"},
            {"type": "image", "url": "data:image/png;base64,AAAA"},
            {"type": "localImage", "path": image.to_string_lossy()},
        ])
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
    let requests = fs::read_to_string(fixture.home.join("requests")).expect("requests");
    assert_eq!(requests.matches("turn/start").count(), 1);
    session.close().await.expect("close");
}

#[tokio::test]
async fn steer_delivers_mid_turn_and_refuses_without_active_turn_on_codex() {
    let _lock = lock_env();
    let fixture = Fixture::new("steer");
    let _env = FixtureEnv::set(&fixture, "steer");
    let session = open_hub_session(
        &fixture,
        SessionOptions::new(fixture.home.clone()).with_permission_mode(PermissionMode::DenyAll),
    )
    .await;
    let refused = session
        .steer("too early".to_owned())
        .await
        .expect_err("steer without an active turn is invalid");
    assert_eq!(refused.code, Refusal::InvalidInput);
    let session = Arc::new(session);
    let recorder = Recorder::default();
    let mut turn_recorder = recorder.clone();
    let turn_session = Arc::clone(&session);
    let turn = tokio::spawn(async move {
        turn_session
            .turn(TurnRequest::agentic("first"), &mut turn_recorder)
            .await
    });
    wait_for_text(&recorder, "ready").await;
    session
        .steer("redirect".to_owned())
        .await
        .expect("steer delivered");
    let outcome = turn.await.expect("join turn").expect("steered turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    wait_for_text(&recorder, "steered").await;
    let steer: serde_json::Value = serde_json::from_slice(
        &fs::read(fixture.home.join("requests.turn-steer")).expect("turn/steer witness"),
    )
    .expect("turn/steer params json");
    assert_eq!(
        steer["input"],
        serde_json::json!([{"type": "text", "text": "redirect"}])
    );
    assert!(!steer["expectedTurnId"].as_str().unwrap_or("").is_empty());
    assert!(!steer["threadId"].as_str().unwrap_or("").is_empty());
    session.close().await.expect("close");
}

#[tokio::test]
async fn codex_rich_frames_and_usage_map_from_notifications() {
    let _lock = lock_env();
    let fixture = Fixture::new("rich");
    let _env = FixtureEnv::set(&fixture, "rich");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.verified_runtime(&registry);
    let session = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone()).with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .expect("open rich codex session");
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(TurnRequest::agentic("rich"), &mut recorder)
        .await
        .expect("rich turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let frames = recorder.frames();
    assert!(frames.iter().any(|frame| matches!(
        frame,
        TurnFrame::Plan { text } if text == "Plan\n[inProgress] step one"
    )));
    assert!(frames.iter().any(|frame| matches!(
        frame,
        TurnFrame::ToolCallUpdate { id, output, .. } if id == "cmd-1" && output == "out"
    )));
    assert!(frames.iter().any(|frame| matches!(
        frame,
        TurnFrame::ToolCallUpdate { id, output, diff: Some(diff), .. }
            if id == "fc-1" && output == "+new" && diff == "+new"
    )));
    assert!(frames.iter().any(|frame| matches!(
        frame,
        TurnFrame::ToolCallUpdate { diff: Some(diff), .. }
            if diff == "--- a\n+++ b\n+line"
    )));
    assert!(
        frames.iter().any(|frame| matches!(
            frame,
            TurnFrame::Usage { usage } if usage.to_usage().input_tokens == 100
                && usage.to_usage().context_window_size == Some(200_000)
        )),
        "live usage frame emitted mid-turn: {frames:?}"
    );
    assert_eq!(
        outcome.usage,
        Some(agents_hub::Usage {
            input_tokens: 100,
            output_tokens: 20,
            cache_read_tokens: Some(40),
            cache_write_tokens: Some(10),
            reasoning_tokens: Some(5),
            cost_usd: None,
            context_window_used: Some(120),
            context_window_size: Some(200_000),
        })
    );
    session.close().await.expect("close");
}

#[tokio::test]
async fn codex_rate_limit_turn_maps_to_sanitized_refusal_with_exact_dispatch_state() {
    let _lock = lock_env();
    let fixture = Fixture::new("rate-limit");
    let _env = FixtureEnv::set(&fixture, "rate-limit");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.verified_runtime(&registry);
    let session = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone()).with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .expect("open rate-limit session");
    let mut recorder = Recorder::default();
    let error = session
        .turn(TurnRequest::agentic("limited"), &mut recorder)
        .await
        .expect_err("rate limit turn must refuse");
    assert_eq!(error.code, Refusal::RateLimited);
    assert!(error.prompt_dispatched);
    assert!(error.message.contains("rate limit exceeded"));
    assert!(error.source.is_none() || error.diagnostic().is_some());
    for forbidden in ["sk-live-secret", "/Users/private", "API_KEY"] {
        assert!(!error.message.contains(forbidden), "leaked {forbidden}");
    }
    session.close().await.expect("close");
    drop(_env);
    drop(fixture);

    let fixture = Fixture::new("model-mismatch");
    let _env = FixtureEnv::set(&fixture, "model-mismatch");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.verified_runtime(&registry);
    let error = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone())
                .with_permission_mode(PermissionMode::DenyAll)
                .with_model(Some(ModelSelection::new("requested-model".to_owned()))),
        )
        .await
        .map(|_| ())
        .expect_err("model mismatch must refuse before dispatch");
    assert_eq!(error.code, Refusal::CapabilityUnproven);
    assert!(!error.prompt_dispatched);
}

#[tokio::test]
async fn codex_reasoning_effort_off_none_low_and_mid_session_set_model() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.verified_runtime(&registry);
    let session = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone())
                .with_permission_mode(PermissionMode::DenyAll)
                .with_model(Some(
                    ModelSelection::new("requested-model".to_owned())
                        .with_provider(Some("requested-provider".to_owned()))
                        .with_reasoning_effort(Some("off".to_owned())),
                )),
        )
        .await
        .expect("open codex session with off effort");
    for (model, effort) in [
        ("requested-model", "off"),
        ("requested-model-2", "none"),
        ("requested-model-3", "low"),
    ] {
        if model != "requested-model" {
            session
                .set_model(
                    ModelSelection::new(model.to_owned())
                        .with_provider(Some("requested-provider".to_owned()))
                        .with_reasoning_effort(Some(effort.to_owned())),
                )
                .await
                .unwrap_or_else(|error| panic!("set_model {model}/{effort}: {error:?}"));
        }
        let mut recorder = Recorder::default();
        session
            .turn(TurnRequest::agentic("effort"), &mut recorder)
            .await
            .unwrap_or_else(|error| panic!("turn {model}/{effort}: {error:?}"));
        let turn = params_witness(&fixture.home.join("requests.turn-start"));
        assert_eq!(turn["model"], model);
        assert_eq!(turn["effort"], effort);
    }
    assert_eq!(
        session
            .set_model(ModelSelection::new("bad model".to_owned()))
            .await
            .expect_err("invalid model id must refuse")
            .code,
        Refusal::InvalidInput
    );
    session.close().await.expect("close");
}

#[tokio::test]
async fn codex_set_model_effort_overrides_session_reasoning_effort() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.verified_runtime(&registry);
    let session = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone())
                .with_permission_mode(PermissionMode::DenyAll)
                .with_reasoning_effort(Some("high".to_owned())),
        )
        .await
        .expect("open codex session with session-level effort");
    let mut recorder = Recorder::default();
    session
        .turn(TurnRequest::agentic("before"), &mut recorder)
        .await
        .expect("turn before switch");
    assert_eq!(
        params_witness(&fixture.home.join("requests.turn-start"))["effort"],
        "high"
    );
    session
        .set_model(
            ModelSelection::new("requested-model".to_owned())
                .with_reasoning_effort(Some("low".to_owned())),
        )
        .await
        .expect("set_model with explicit effort");
    session
        .turn(TurnRequest::agentic("after"), &mut recorder)
        .await
        .expect("turn after switch");
    let turn = params_witness(&fixture.home.join("requests.turn-start"));
    assert_eq!(turn["model"], "requested-model");
    assert_eq!(turn["effort"], "low");
    session.close().await.expect("close");
}

#[tokio::test]
async fn dropped_turn_after_prompt_dispatch_closes_handle_and_reclaims_tree() {
    let _lock = lock_env();
    let fixture = Fixture::new("hang");
    let _env = FixtureEnv::set(&fixture, "hang");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let session = fixture.open(&registry, &runtime, None).await;
    let mut recorder = Recorder::default();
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
            () = wait_turn_started(&fixture) => {}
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
    let proof = session.close().await.expect("close");
    assert_clean_proof(&proof);
}

#[tokio::test]
async fn codex_structured_shot_open_skips_thread_start_and_has_no_resume_token() {
    let _lock = lock_env();
    let fixture = Fixture::new("echo 1 1");
    let _env = FixtureEnv::set(&fixture, "echo 1 1");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let session = fixture
        .open_with(
            &registry,
            &runtime,
            SessionOptions::new(fixture.home.clone()).with_profile(SessionProfile::StructuredShot),
        )
        .await
        .expect("open structured shot session");
    assert!(session.resume_token().is_none());
    let requests = fs::read_to_string(fixture.home.join("requests")).unwrap_or_default();
    assert_eq!(requests.matches("thread/start").count(), 0);
    session.close().await.expect("close");
}

#[tokio::test]
async fn codex_cancel_mid_steer_closes_and_reclaims_without_interrupt() {
    let _lock = lock_env();
    let fixture = Fixture::new("hang-steer");
    let _env = FixtureEnv::set(&fixture, "hang-steer");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let session = Arc::new(fixture.open(&registry, &runtime, None).await);
    let mut recorder = Recorder::default();
    let observed = recorder.clone();
    let turn_session = Arc::clone(&session);
    let turn = tokio::spawn(async move {
        turn_session
            .turn(
                TurnRequest::Agentic {
                    prompt: "first".to_owned(),
                },
                &mut recorder,
            )
            .await
    });
    wait_turn_started(&fixture).await;
    wait_for_text(&observed, "ready").await;
    let steer_session = Arc::clone(&session);
    let steer = tokio::spawn(async move { steer_session.steer("stuck".to_owned()).await });
    // Wait until turn/steer is recorded on the wire before cancelling mid-flight.
    let steer_witness = fixture.home.join("requests.turn-steer");
    tokio::time::timeout(Duration::from_secs(5), async {
        while !steer_witness.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("turn/steer witness");
    session.cancel().await.expect("cancel mid-steer reclaims");
    let turn_outcome = turn.await.expect("join turn").expect("cancelled turn");
    assert_eq!(turn_outcome.stop, StopReason::Cancelled);
    let steer_err = steer
        .await
        .expect("join steer")
        .expect_err("mid-flight steer must fail");
    assert!(matches!(
        steer_err.code,
        Refusal::InvalidInput | Refusal::Timeout | Refusal::HandleClosed
    ));
    let requests = fs::read_to_string(fixture.home.join("requests")).unwrap_or_default();
    assert_eq!(
        requests.matches("turn/interrupt").count(),
        0,
        "must not send turn/interrupt onto a possibly truncated steer frame"
    );
    assert_no_group_members(fixture_pid(&fixture)).await;
    let reopened = session
        .turn(
            TurnRequest::Agentic {
                prompt: "after".to_owned(),
            },
            &mut Recorder::default(),
        )
        .await
        .expect_err("poisoned session must be closed");
    assert_eq!(reopened.code, Refusal::HandleClosed);
    session.close().await.expect("idempotent close");
}

#[tokio::test]
async fn codex_stream_protocol_error_closes_and_reclaims() {
    let _lock = lock_env();
    let fixture = Fixture::new("malformed-mid-turn");
    let _env = FixtureEnv::set(&fixture, "malformed-mid-turn");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let session = fixture.open(&registry, &runtime, None).await;
    let mut recorder = Recorder::default();
    let error = session
        .turn(
            TurnRequest::Agentic {
                prompt: "corrupt".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect_err("malformed mid-turn frame must fail");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert_no_group_members(fixture_pid(&fixture)).await;
    let second = session
        .turn(
            TurnRequest::Agentic {
                prompt: "after".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect_err("broken client session must be closed");
    assert_eq!(second.code, Refusal::HandleClosed);
    session.close().await.expect("idempotent close");
}
