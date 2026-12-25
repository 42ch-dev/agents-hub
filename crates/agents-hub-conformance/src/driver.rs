#[cfg(any(
    feature = "acp",
    feature = "claude",
    feature = "codex",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "omp-structured-shot",
    feature = "pi-rpc"
))]
use agents_hub::Driver;
#[cfg(not(any(
    feature = "acp",
    feature = "claude",
    feature = "codex",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "omp-structured-shot",
    feature = "pi-rpc"
)))]
use agents_hub::Refusal;
use agents_hub::{
    Capabilities, ProbeReport, PureReasoningSupport, Refused, RuntimeHandle, RuntimeRegistry,
    Session, SessionOptions, SessionProfile, StructuredShotSupport,
};

/// Driver selected for a conformance run.
#[derive(Clone)]
pub(crate) enum ActiveDriver {
    #[cfg(feature = "acp")]
    Acp(agents_hub::AcpDriver),
    #[cfg(feature = "claude")]
    Claude(agents_hub::ClaudeDriver),
    #[cfg(feature = "codex")]
    Codex(agents_hub::CodexDriver),
    #[cfg(feature = "dsh")]
    Dsh(agents_hub::DshDriver),
    #[cfg(feature = "omp-rpc")]
    OmpRpc(agents_hub::OmpRpcDriver),
    #[cfg(feature = "omp-structured-shot")]
    #[allow(dead_code)]
    OmpStructuredShot(agents_hub::OmpStructuredShotDriver),
    #[cfg(feature = "pi-rpc")]
    #[allow(dead_code)]
    PiRpc(agents_hub::PiRpcDriver),
    #[cfg(not(any(
        feature = "acp",
        feature = "claude",
        feature = "codex",
        feature = "dsh",
        feature = "omp-rpc",
        feature = "omp-structured-shot",
        feature = "pi-rpc"
    )))]
    Unavailable,
}

impl ActiveDriver {
    pub(crate) fn declared(&self) -> Capabilities {
        match self {
            #[cfg(feature = "acp")]
            Self::Acp(driver) => driver.declared(),
            #[cfg(feature = "claude")]
            Self::Claude(driver) => driver.declared(),
            #[cfg(feature = "codex")]
            Self::Codex(driver) => driver.declared(),
            #[cfg(feature = "dsh")]
            Self::Dsh(driver) => driver.declared(),
            #[cfg(feature = "omp-rpc")]
            Self::OmpRpc(driver) => driver.declared(),
            #[cfg(feature = "omp-structured-shot")]
            Self::OmpStructuredShot(driver) => driver.declared(),
            #[cfg(feature = "pi-rpc")]
            Self::PiRpc(driver) => driver.declared(),
            #[cfg(not(any(
                feature = "acp",
                feature = "claude",
                feature = "codex",
                feature = "dsh",
                feature = "omp-rpc",
                feature = "omp-structured-shot",
                feature = "pi-rpc"
            )))]
            Self::Unavailable => Capabilities::default(),
        }
    }

    pub(crate) fn pure_reasoning_support(&self) -> PureReasoningSupport {
        match self {
            #[cfg(feature = "acp")]
            Self::Acp(driver) => driver.pure_reasoning_support(),
            #[cfg(feature = "claude")]
            Self::Claude(driver) => driver.pure_reasoning_support(),
            #[cfg(feature = "codex")]
            Self::Codex(driver) => driver.pure_reasoning_support(),
            #[cfg(feature = "dsh")]
            Self::Dsh(driver) => driver.pure_reasoning_support(),
            #[cfg(feature = "omp-rpc")]
            Self::OmpRpc(driver) => driver.pure_reasoning_support(),
            #[cfg(feature = "omp-structured-shot")]
            Self::OmpStructuredShot(driver) => driver.pure_reasoning_support(),
            #[cfg(feature = "pi-rpc")]
            Self::PiRpc(driver) => driver.pure_reasoning_support(),
            #[cfg(not(any(
                feature = "acp",
                feature = "claude",
                feature = "codex",
                feature = "dsh",
                feature = "omp-rpc",
                feature = "omp-structured-shot",
                feature = "pi-rpc"
            )))]
            Self::Unavailable => {
                PureReasoningSupport::all(agents_hub::CapabilitySupport::ProtocolUnsupported)
            }
        }
    }

    pub(crate) fn structured_shot_support(&self) -> StructuredShotSupport {
        match self {
            #[cfg(feature = "acp")]
            Self::Acp(driver) => driver.structured_shot_support(),
            #[cfg(feature = "claude")]
            Self::Claude(driver) => driver.structured_shot_support(),
            #[cfg(feature = "codex")]
            Self::Codex(driver) => driver.structured_shot_support(),
            #[cfg(feature = "dsh")]
            Self::Dsh(driver) => driver.structured_shot_support(),
            #[cfg(feature = "omp-rpc")]
            Self::OmpRpc(driver) => driver.structured_shot_support(),
            #[cfg(feature = "omp-structured-shot")]
            Self::OmpStructuredShot(driver) => driver.structured_shot_support(),
            #[cfg(feature = "pi-rpc")]
            Self::PiRpc(driver) => driver.structured_shot_support(),
            #[cfg(not(any(
                feature = "acp",
                feature = "claude",
                feature = "codex",
                feature = "dsh",
                feature = "omp-rpc",
                feature = "omp-structured-shot",
                feature = "pi-rpc"
            )))]
            Self::Unavailable => {
                StructuredShotSupport::all(agents_hub::CapabilitySupport::ProtocolUnsupported)
            }
        }
    }

    pub(crate) async fn probe_binding(
        &self,
        _runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
        _profile: SessionProfile,
        _binding_id: Option<&str>,
    ) -> Result<ProbeReport, Refused> {
        match self {
            #[cfg(feature = "acp")]
            Self::Acp(driver) => {
                driver
                    .probe_binding(_runtime, _registry, _profile, _binding_id)
                    .await
            }
            #[cfg(feature = "claude")]
            Self::Claude(driver) => {
                driver
                    .probe_binding(_runtime, _registry, _profile, _binding_id)
                    .await
            }
            #[cfg(feature = "codex")]
            Self::Codex(driver) => {
                driver
                    .probe_binding(_runtime, _registry, _profile, _binding_id)
                    .await
            }
            #[cfg(feature = "dsh")]
            Self::Dsh(driver) => {
                driver
                    .probe_binding(_runtime, _registry, _profile, _binding_id)
                    .await
            }
            #[cfg(feature = "omp-rpc")]
            Self::OmpRpc(driver) => {
                driver
                    .probe_binding(_runtime, _registry, _profile, _binding_id)
                    .await
            }
            #[cfg(feature = "omp-structured-shot")]
            Self::OmpStructuredShot(driver) => {
                driver
                    .probe_binding(_runtime, _registry, _profile, _binding_id)
                    .await
            }
            #[cfg(feature = "pi-rpc")]
            Self::PiRpc(driver) => {
                driver
                    .probe_binding(_runtime, _registry, _profile, _binding_id)
                    .await
            }
            #[cfg(not(any(
                feature = "acp",
                feature = "claude",
                feature = "codex",
                feature = "dsh",
                feature = "omp-rpc",
                feature = "omp-structured-shot",
                feature = "pi-rpc"
            )))]
            Self::Unavailable => Err(Refusal::Unsupported.into()),
        }
    }

    pub(crate) async fn open(
        &self,
        _runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
        _options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        match self {
            #[cfg(feature = "acp")]
            Self::Acp(driver) => driver.open(_runtime, _registry, _options).await,
            #[cfg(feature = "claude")]
            Self::Claude(driver) => driver.open(_runtime, _registry, _options).await,
            #[cfg(feature = "codex")]
            Self::Codex(driver) => driver.open(_runtime, _registry, _options).await,
            #[cfg(feature = "dsh")]
            Self::Dsh(driver) => driver.open(_runtime, _registry, _options).await,
            #[cfg(feature = "omp-rpc")]
            Self::OmpRpc(driver) => driver.open(_runtime, _registry, _options).await,
            #[cfg(feature = "omp-structured-shot")]
            Self::OmpStructuredShot(driver) => driver.open(_runtime, _registry, _options).await,
            #[cfg(feature = "pi-rpc")]
            Self::PiRpc(driver) => driver.open(_runtime, _registry, _options).await,
            #[cfg(not(any(
                feature = "acp",
                feature = "claude",
                feature = "codex",
                feature = "dsh",
                feature = "omp-rpc",
                feature = "omp-structured-shot",
                feature = "pi-rpc"
            )))]
            Self::Unavailable => Err(Refusal::Unsupported.into()),
        }
    }
}
