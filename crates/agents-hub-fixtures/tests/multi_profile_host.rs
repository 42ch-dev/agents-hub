#![cfg(unix)]

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents_hub::discovery::{Discovered, Discovery, ProbeEnv};
use agents_hub::manifest::Manifest;
use agents_hub::{
    AcpDriver, AgentsHub, CapabilitySupport, CatalogSource, Driver, DriverId, FrameSink,
    HostAuthStatus, ModelInfo, PermissionMode, ProviderInfo, PureReasoningSupport, Refusal,
    SessionOptions, SessionProfile, StopReason, StructuredShotSupport, Transport, TurnFrame,
    TurnRequest,
};
use agents_hub_dev::OmpRpcCatalogDriver;
use agents_hub_dev::supervise::{Cleanup, TreeExit};
use tempfile::TempDir;

fn current_uid() -> u32 {
    ProbeEnv::current().uid
}

fn write_wrapper(path: &Path) {
    let acp = env!("CARGO_BIN_EXE_acp-peer-fixture");
    let omp = env!("CARGO_BIN_EXE_omp-rpc-fixture");
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = \"--mode\" ] && [ \"$2\" = \"acp\" ]; then\n  exec '{acp}' \"$@\"\nfi\nexec '{omp}' \"$@\"\n"
    );
    fs::write(path, script).expect("wrapper script");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("wrapper mode");
}

fn write_shell_rc(home: &Path) {
    let posix = "export PATH=\"$HOME/bin:/usr/bin:/bin\"\n";
    for name in [".zshrc", ".bashrc", ".bash_profile", ".profile"] {
        fs::write(home.join(name), posix).expect("rc file");
    }
    fs::create_dir_all(home.join(".config/fish")).expect("fish config dir");
    fs::write(
        home.join(".config/fish/config.fish"),
        "set -gx PATH \"$HOME/bin\" /usr/bin /bin $PATH\n",
    )
    .expect("fish config");
}

struct FixtureHost {
    _root: TempDir,
    _catalog_home: TempDir,
    cwd: PathBuf,
    hub: AgentsHub,
    handle: agents_hub::RuntimeHandle,
    acp_driver: AcpDriver,
    rpc_driver: OmpRpcCatalogDriver,
}

impl FixtureHost {
    async fn discover() -> Self {
        let root = tempfile::tempdir().expect("temp root");
        let cwd = root.path().to_path_buf();
        let home = root.path().join("home");
        let bin = home.join("bin");
        fs::create_dir_all(&bin).expect("bin dir");
        write_shell_rc(&home);
        let wrapper = bin.join("multi-profile-host");
        write_wrapper(&wrapper);
        let alias = bin.join("multi-profile-host-alias");
        fs::copy(&wrapper, &alias).expect("alias copy");
        fs::set_permissions(&alias, fs::Permissions::from_mode(0o755)).expect("alias mode");

        let catalog_home = tempfile::tempdir().expect("catalog home");
        fs::write(catalog_home.path().join("fixture-scenario"), "positive").expect("scenario");

        let acp_driver = AcpDriver::new();
        let rpc_driver = OmpRpcCatalogDriver::new(catalog_home.path().to_path_buf());
        let hub = AgentsHub::with_drivers(
            vec![Arc::new(acp_driver), Arc::new(rpc_driver.clone())],
            &cwd,
        );

        let manifest = Manifest::parse(
            r#"{"version":2,"entries":[{"id":"multi-profile-fixture","command":"multi-profile-host","aliases":["multi-profile-host-alias"],"bindings":[{"id":"acp","profiles":["agentic"],"transport":{"acp":{"args":["--mode","acp"]}}},{"id":"pure_reasoning","profiles":["pure_reasoning"],"transport":{"rpc":{"protocol":"omp-rpc","args":[]}}}],"catalog":{"binding":"pure_reasoning","source":"omp_rpc_available_models"}}]}"#,
        )
        .expect("v2 manifest");
        let env = ProbeEnv::new(
            PathBuf::from("/bin/zsh"),
            home,
            current_uid(),
            Duration::from_secs(5),
            HashMap::new(),
        );
        let report = Discovery::run(&manifest, &env, hub.registry()).await;
        assert_eq!(
            report.candidates.len(),
            2,
            "command and alias spellings must be reported: {report:?}"
        );
        let mut handles = Vec::new();
        for (command, verdict) in &report.candidates {
            match verdict {
                Discovered::Verified(handle) => {
                    handles.push((command.clone(), handle.clone()));
                }
                other => panic!("host candidate {command} was not verified: {other:?}"),
            }
        }
        assert_eq!(handles[0].0, "multi-profile-host");
        assert_eq!(handles[1].0, "multi-profile-host-alias");
        let handle = handles[0].1.clone();
        assert_eq!(
            handles[1].1, handle,
            "both spellings must share one runtime handle"
        );
        assert_eq!(hub.registry().list(), vec![handle.clone()]);

        Self {
            _root: root,
            _catalog_home: catalog_home,
            cwd,
            hub,
            handle,
            acp_driver,
            rpc_driver,
        }
    }
}

#[derive(Default)]
struct Collector {
    frames: Mutex<Vec<TurnFrame>>,
}

impl FrameSink for Collector {
    fn push(&mut self, frame: TurnFrame) -> Result<(), agents_hub::Refused> {
        self.frames.lock().expect("frames lock").push(frame);
        Ok(())
    }
}

impl Collector {
    fn take(&self) -> Vec<TurnFrame> {
        std::mem::take(&mut *self.frames.lock().expect("frames lock"))
    }
}

#[tokio::test]
async fn one_wrapper_executable_serves_two_profiles_and_host_catalog() {
    let host = FixtureHost::discover().await;
    let verified = host
        .hub
        .registry()
        .resolve(&host.handle)
        .expect("verified runtime");
    assert_eq!(verified.entry_id, "multi-profile-fixture");
    assert_eq!(verified.bindings.len(), 2);
    assert_eq!(verified.bindings[0].id, "acp");
    assert_eq!(verified.bindings[0].profiles, vec![SessionProfile::Agentic]);
    assert_eq!(
        verified.bindings[0].transport,
        Transport::Acp {
            args: vec!["--mode".to_owned(), "acp".to_owned()],
        }
    );
    assert_eq!(verified.bindings[1].id, "pure_reasoning");
    assert_eq!(
        verified.bindings[1].profiles,
        vec![SessionProfile::PureReasoning]
    );
    assert_eq!(
        verified.bindings[1].transport,
        Transport::Rpc {
            protocol: "omp-rpc".to_owned(),
            args: Vec::new(),
        }
    );
    let catalog_binding = verified.catalog_binding().expect("catalog binding");
    assert_eq!(catalog_binding.binding, "pure_reasoning");
    assert_eq!(catalog_binding.source, CatalogSource::OmpRpcAvailableModels);
    assert_eq!(
        catalog_binding.transport, verified.bindings[1].transport,
        "catalog transport resolves from the named host binding"
    );

    assert_eq!(
        host.hub.supported_profiles(&host.handle).expect("profiles"),
        vec![SessionProfile::Agentic, SessionProfile::PureReasoning]
    );
    assert_eq!(
        host.hub
            .capabilities_for(&host.handle, SessionProfile::Agentic)
            .expect("agentic capabilities"),
        host.acp_driver.declared()
    );
    assert_eq!(
        host.hub
            .capabilities_for(&host.handle, SessionProfile::PureReasoning)
            .expect("pure capabilities"),
        host.rpc_driver.declared()
    );
    assert_eq!(
        host.hub
            .capability_support_for(&host.handle, SessionProfile::Agentic)
            .expect("agentic support"),
        host.acp_driver.support()
    );
    assert_eq!(
        host.hub
            .capability_support_for(&host.handle, SessionProfile::PureReasoning)
            .expect("pure support"),
        host.rpc_driver.support()
    );
    assert_eq!(
        host.hub
            .pure_reasoning_support_for(&host.handle, SessionProfile::Agentic)
            .expect("agentic pure reasoning support"),
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported)
    );
    assert_eq!(
        host.hub
            .pure_reasoning_support_for(&host.handle, SessionProfile::PureReasoning)
            .expect("pure reasoning support"),
        PureReasoningSupport::all(CapabilitySupport::Supported)
    );
    assert_eq!(
        host.hub
            .structured_shot_support_for(&host.handle, SessionProfile::Agentic)
            .expect("agentic one shot support"),
        StructuredShotSupport::all(CapabilitySupport::ProtocolUnsupported)
    );
    assert_eq!(
        host.hub
            .structured_shot_support_for(&host.handle, SessionProfile::PureReasoning)
            .expect("pure one shot support"),
        host.rpc_driver.structured_shot_support()
    );
    assert_eq!(
        host.hub
            .capabilities_for(&host.handle, SessionProfile::StructuredShot)
            .expect_err("structured_shot has no binding")
            .code,
        Refusal::Unsupported
    );

    let agentic_probe = host
        .hub
        .probe_for(&host.handle, SessionProfile::Agentic)
        .await
        .expect("agentic probe");
    assert_eq!(agentic_probe.profile, SessionProfile::Agentic);
    assert_eq!(agentic_probe.driver, DriverId::Acp);
    assert_eq!(agentic_probe.runtime, host.handle);
    assert!(agentic_probe.negotiated.streaming);
    assert_eq!(
        agentic_probe.structured_shot_support,
        StructuredShotSupport::all(CapabilitySupport::ProtocolUnsupported)
    );
    let pure_probe = host
        .hub
        .probe_for(&host.handle, SessionProfile::PureReasoning)
        .await
        .expect("prompt-free omp RPC probe");
    assert_eq!(pure_probe.profile, SessionProfile::PureReasoning);
    assert_eq!(pure_probe.driver, DriverId::OmpRpc);
    assert_eq!(pure_probe.host_auth, HostAuthStatus::Ready);

    let catalog = host
        .hub
        .list_models(&host.handle)
        .await
        .expect("host catalog");
    assert_eq!(catalog.source, CatalogSource::OmpRpcAvailableModels);
    assert!(catalog.customizable);
    assert_eq!(catalog.readonly_reason, None);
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
    let args: Vec<String> = serde_json::from_str(
        &fs::read_to_string(host._catalog_home.path().join("fixture-args.json"))
            .expect("omp-rpc fixture args"),
    )
    .expect("args json");
    assert!(
        args.windows(2).any(|pair| pair == ["--mode", "rpc"]),
        "catalog must dispatch through the wrapper to the omp-rpc fixture: {args:?}"
    );

    let session = host
        .hub
        .open_session(&host.handle, SessionOptions::new(&host.cwd))
        .await
        .expect("open agentic ACP session");
    let mut sink = Collector::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "multi-profile".to_owned(),
            },
            &mut sink,
        )
        .await
        .expect("agentic turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let frames = sink.take();
    assert!(
        frames
            .iter()
            .any(|frame| matches!(frame, TurnFrame::Text { .. })),
        "expected ACP text frames: {frames:?}"
    );
    let proof = session.close().await.expect("close ACP session");
    assert!(
        matches!(proof.tree_exit, TreeExit::Gone | TreeExit::ZombiesOnly),
        "{proof:?}"
    );
    assert!(matches!(proof.cleanup, Cleanup::Done { .. }), "{proof:?}");

    let refusal = host
        .hub
        .open_session(
            &host.handle,
            SessionOptions::new(&host.cwd)
                .with_profile(SessionProfile::PureReasoning)
                .with_resume(Some("resume-token".to_owned())),
        )
        .await
        .map(|_| ())
        .expect_err("pure reasoning open refuses agentic-only options");
    assert_eq!(refusal.code, Refusal::InvalidInput);
    let refusal = host
        .hub
        .open_session(
            &host.handle,
            SessionOptions::new(&host.cwd)
                .with_profile(SessionProfile::PureReasoning)
                .with_permission_mode(PermissionMode::AllowAll),
        )
        .await
        .map(|_| ())
        .expect_err("pure reasoning open refuses AllowAll");
    assert_eq!(refusal.code, Refusal::InvalidInput);
    let pure = host
        .hub
        .open_session(
            &host.handle,
            SessionOptions::new(&host.cwd).with_profile(SessionProfile::PureReasoning),
        )
        .await
        .expect("open pure_reasoning session");
    assert_eq!(pure.capabilities(), host.rpc_driver.declared());
    assert_eq!(
        pure.pure_reasoning_support(),
        PureReasoningSupport::all(CapabilitySupport::Supported)
    );
    let refusal = pure
        .attest()
        .await
        .expect_err("attest without a consent-bound process must stay honest");
    assert_eq!(refusal.code, Refusal::ConsentMissing);
    let proof = pure.close().await.expect("close pure session");
    assert!(matches!(proof.cleanup, Cleanup::NotNeeded), "{proof:?}");
    assert_eq!(proof.class(), agents_hub::ReclaimClass::Reclaimed);
}
