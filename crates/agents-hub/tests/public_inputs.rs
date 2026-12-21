//! External-crate constructibility of core requests, manifests and drivers.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use agents_hub::discovery::ProbeEnv;
use agents_hub::manifest::{Entry, Manifest};
use agents_hub::{
    AcpAgentSpec, Capabilities, CapabilitySupport, CapabilitySupportSet, CatalogBinding,
    CatalogSource, ClientInfo, Destination, Driver, DriverId, McpServer, McpTransport, ModelSelection,
    PermissionMode, ProbeReport, ProfileBinding, PureReasoningSupport, Refusal, Refused,
    RuntimeHandle, RuntimeRegistry, Session, SessionOptions, SessionProfile, StructuredShotSupport,
    StructuredShotTask, Transport,
};

fn fixture_report(runtime: &RuntimeHandle) -> ProbeReport {
    ProbeReport {
        runtime: runtime.clone(),
        driver: DriverId::Acp,
        profile: SessionProfile::Agentic,
        negotiated: Capabilities::default(),
        support: CapabilitySupportSet::all(CapabilitySupport::Unobserved),
        supported_profiles: vec![SessionProfile::Agentic],
        pure_reasoning_support: PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported),
        structured_shot_support: StructuredShotSupport::all(CapabilitySupport::ProtocolUnsupported),
        host_auth: CapabilitySupport::Unobserved,
        handshake: Duration::ZERO,
    }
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
    let destination = Destination {
        provider: "external".to_owned(),
        model_id: "external-model".to_owned(),
        api: "responses".to_owned(),
        base_url: "https://external.invalid/v1".to_owned(),
    };
    let model = ModelSelection {
        provider: Some("external".to_owned()),
        model_id: "external-model".to_owned(),
    };
    let mcp = McpServer {
        name: "external-mcp".to_owned(),
        transport: McpTransport::Stdio {
            command: "external-mcp".to_owned(),
            args: vec!["--stdio".to_owned()],
            env_keys: vec!["EXTERNAL_TOKEN".to_owned()],
        },
    };
    let task = StructuredShotTask {
        prompt: "external task".to_owned(),
        output_schema: serde_json::json!({"type": "object"}),
    };
    let client = ClientInfo {
        name: "external-client".to_owned(),
        version: "1.0.0".to_owned(),
    };
    let spec = AcpAgentSpec {
        id: "external-agent".to_owned(),
        program: "external-agent".to_owned(),
        argv: vec!["--acp".to_owned()],
        client_info: Some(client),
    };
    let binding = ProfileBinding {
        id: "acp".to_owned(),
        profiles: vec![SessionProfile::Agentic],
        transport: Transport::Acp { args: Vec::new() },
    };
    let catalog = CatalogBinding {
        binding: "acp".to_owned(),
        source: CatalogSource::CodexModelList,
    };
    let entry = Entry {
        id: spec.id.clone(),
        display_name: Some("External agent".to_owned()),
        command: Some(spec.program.clone()),
        aliases: vec!["external".to_owned()],
        bindings: vec![binding],
        catalog: Some(catalog),
        probe: None,
    };
    let manifest = Manifest {
        version: 2,
        entries: vec![entry],
    };
    let encoded = serde_json::to_string(&manifest).expect("serialize external manifest");
    assert_eq!(Manifest::parse(&encoded).expect("parse external manifest"), manifest);

    let options = SessionOptions::new(".")
        .with_profile(SessionProfile::Agentic)
        .with_resume(Some("external-resume".to_owned()))
        .with_mcp_servers(vec![mcp]);
    assert_eq!(options.permission_mode, PermissionMode::DenyAll);
    let env = ProbeEnv {
        shell: PathBuf::from("/bin/sh"),
        home: PathBuf::from("."),
        uid: 0,
        deadline: Duration::from_secs(1),
        env: HashMap::new(),
    };
    let runtime = RuntimeHandle::mint();
    let report = fixture_report(&runtime);

    assert!(destination.is_readable());
    assert_eq!(model.model_id, destination.model_id);
    assert_eq!(task.output_schema, serde_json::json!({"type": "object"}));
    assert_eq!(report.runtime, runtime);
    assert_eq!(env.uid, 0);
    assert_eq!(ExternalDriver.id(), DriverId::Acp);
}
