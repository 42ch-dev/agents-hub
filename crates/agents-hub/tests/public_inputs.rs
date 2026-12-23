//! External-crate constructibility of core requests, manifests and drivers.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use agents_hub::discovery::ProbeEnv;
use agents_hub::manifest::{Entry, Manifest};
use agents_hub::{
    AcpAgentSpec, Capabilities, CapabilitySupport, CapabilitySupportSet, CatalogBinding,
    CatalogSource, ClientInfo, Destination, Driver, DriverId, HostAuthStatus, McpServer,
    McpTransport, ModelSelection, PermissionMode, ProbeReport, ProfileBinding,
    PureReasoningSupport, Refusal, Refused, RuntimeHandle, RuntimeRegistry, Session,
    SessionOptions, SessionProfile, StructuredShotSupport, StructuredShotTask, Transport,
};

#[test]
fn host_auth_status_is_public_and_stable() {
    assert_eq!(HostAuthStatus::default(), HostAuthStatus::Unobserved);
    let literals: Vec<&str> = HostAuthStatus::ALL
        .iter()
        .map(HostAuthStatus::as_str)
        .collect();
    assert_eq!(literals, ["unobserved", "ready", "unavailable"]);
    for status in HostAuthStatus::ALL {
        let json = serde_json::to_value(status).expect("serialize host auth status");
        assert_eq!(json, serde_json::Value::String(status.as_str().to_owned()));
        assert_eq!(
            serde_json::from_value::<HostAuthStatus>(json).expect("deserialize host auth status"),
            *status
        );
    }
    let report = fixture_report(&RuntimeHandle::mint());
    assert_eq!(report.host_auth, HostAuthStatus::Unobserved);
    assert_eq!(
        report.with_host_auth(HostAuthStatus::Ready).host_auth,
        HostAuthStatus::Ready
    );
}

fn fixture_report(runtime: &RuntimeHandle) -> ProbeReport {
    ProbeReport::new(
        runtime.clone(),
        DriverId::Acp,
        SessionProfile::Agentic,
        Capabilities::default(),
        CapabilitySupportSet::all(CapabilitySupport::Unobserved),
        vec![SessionProfile::Agentic],
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported),
        StructuredShotSupport::all(CapabilitySupport::ProtocolUnsupported),
        HostAuthStatus::Unobserved,
        Duration::ZERO,
    )
}

struct ExternalDriver;

#[async_trait::async_trait]
impl Driver for ExternalDriver {
    fn id(&self) -> DriverId {
        DriverId::Acp
    }

    fn transport(&self) -> Transport {
        Transport::Acp { args: Vec::new() }
    }

    fn declared(&self) -> Capabilities {
        Capabilities::default()
    }

    async fn probe(
        &self,
        runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
        _profile: SessionProfile,
    ) -> Result<ProbeReport, Refused> {
        Ok(fixture_report(runtime))
    }

    async fn open(
        &self,
        _runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
        _options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        Err(Refusal::Unsupported.into())
    }
}

#[test]
fn external_crates_construct_public_inputs_manifests_and_drivers() {
    let destination = Destination::new(
        "external".to_owned(),
        "external-model".to_owned(),
        "responses".to_owned(),
        "https://external.invalid/v1".to_owned(),
    );
    let model =
        ModelSelection::new("external-model".to_owned()).with_provider(Some("external".to_owned()));
    let mcp = McpServer::new(
        "external-mcp".to_owned(),
        McpTransport::Stdio {
            command: "external-mcp".to_owned(),
            args: vec!["--stdio".to_owned()],
            env_keys: vec!["EXTERNAL_TOKEN".to_owned()],
        },
    );
    let task = StructuredShotTask::new(
        "external task".to_owned(),
        serde_json::json!({"type": "object"}),
    );
    let client = ClientInfo::new("external-client".to_owned(), "0.0.0-fixture".to_owned());
    let spec = AcpAgentSpec::new("external-agent".to_owned(), "external-agent".to_owned())
        .with_argv(vec!["--acp".to_owned()])
        .with_client_info(Some(client));
    let binding = ProfileBinding::new(
        "acp".to_owned(),
        vec![SessionProfile::Agentic],
        Transport::Acp { args: Vec::new() },
    );
    let catalog = CatalogBinding::new("acp".to_owned(), CatalogSource::CodexModelList);
    let entry = Entry::new(
        spec.id.clone(),
        Some("External agent".to_owned()),
        Some(spec.program.clone()),
        vec!["external".to_owned()],
        vec![binding],
        Some(catalog),
        None,
    );
    let manifest = Manifest::new(2, vec![entry]);
    let encoded = serde_json::to_string(&manifest).expect("serialize external manifest");
    assert_eq!(
        Manifest::parse(&encoded).expect("parse external manifest"),
        manifest
    );

    let options = SessionOptions::new(".")
        .with_profile(SessionProfile::Agentic)
        .with_resume(Some("external-resume".to_owned()))
        .with_mcp_servers(vec![mcp]);
    assert_eq!(options.permission_mode, PermissionMode::DenyAll);
    let env = ProbeEnv::new(
        PathBuf::from("/bin/sh"),
        PathBuf::from("."),
        0,
        Duration::from_secs(1),
        HashMap::new(),
    );
    let runtime = RuntimeHandle::mint();
    let report = fixture_report(&runtime);

    assert!(destination.is_readable());
    assert_eq!(model.model_id, destination.model_id);
    assert_eq!(task.output_schema, serde_json::json!({"type": "object"}));
    assert_eq!(report.runtime, runtime);
    assert_eq!(env.uid, 0);
    assert_eq!(ExternalDriver.id(), DriverId::Acp);
}
