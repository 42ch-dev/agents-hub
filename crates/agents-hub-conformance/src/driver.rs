#[cfg(any(
    feature = "acp",
    feature = "codex",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "pi-rpc"
))]
use agents_hub::Driver;
#[cfg(not(any(
    feature = "acp",
    feature = "codex",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "pi-rpc"
)))]
use agents_hub::Refusal;
use agents_hub::{
    Capabilities, OneShotSupport, ProbeReport, PureReasoningSupport, Refused, RuntimeHandle,
    RuntimeRegistry, Session, SessionOptions, SessionProfile,
};

/// Driver selected for a conformance run.
#[derive(Clone)]
pub(crate) enum ActiveDriver {
    #[cfg(feature = "acp")]
    Acp(agents_hub::AcpDriver),
    #[cfg(feature = "codex")]
    Codex(agents_hub::CodexDriver),
    #[cfg(feature = "dsh")]
    Dsh(agents_hub::DshDriver),
    #[cfg(feature = "omp-rpc")]
    OmpRpc(agents_hub::OmpRpcDriver),
    #[cfg(feature = "pi-rpc")]
    #[allow(dead_code)]
    PiRpc(agents_hub::PiRpcDriver),
    #[cfg(not(any(
        feature = "acp",
        feature = "codex",
        feature = "dsh",
        feature = "omp-rpc",
        feature = "pi-rpc"
    )))]
    Unavailable,
}

impl ActiveDriver {
    pub(crate) fn declared(&self) -> Capabilities {
        match self {
            #[cfg(feature = "acp")]
            Self::Acp(driver) => driver.declared(),
            #[cfg(feature = "codex")]
            Self::Codex(driver) => driver.declared(),
            #[cfg(feature = "dsh")]
            Self::Dsh(driver) => driver.declared(),
            #[cfg(feature = "omp-rpc")]
            Self::OmpRpc(driver) => driver.declared(),
            #[cfg(feature = "pi-rpc")]
            Self::PiRpc(driver) => driver.declared(),
            #[cfg(not(any(
                feature = "acp",
                feature = "codex",
                feature = "dsh",
                feature = "omp-rpc",
                feature = "pi-rpc"
            )))]
            Self::Unavailable => Capabilities::default(),
        }
    }

    pub(crate) fn pure_reasoning_support(&self) -> PureReasoningSupport {
        match self {
            #[cfg(feature = "acp")]
            Self::Acp(driver) => driver.pure_reasoning_support(),
            #[cfg(feature = "codex")]
            Self::Codex(driver) => driver.pure_reasoning_support(),
            #[cfg(feature = "dsh")]
            Self::Dsh(driver) => driver.pure_reasoning_support(),
            #[cfg(feature = "omp-rpc")]
            Self::OmpRpc(driver) => driver.pure_reasoning_support(),
            #[cfg(feature = "pi-rpc")]
            Self::PiRpc(driver) => driver.pure_reasoning_support(),
            #[cfg(not(any(
                feature = "acp",
                feature = "codex",
                feature = "dsh",
                feature = "omp-rpc",
                feature = "pi-rpc"
            )))]
            Self::Unavailable => {
                PureReasoningSupport::all(agents_hub::CapabilitySupport::ProtocolUnsupported)
            }
        }
    }

    pub(crate) fn one_shot_support(&self) -> OneShotSupport {
        match self {
            #[cfg(feature = "acp")]
            Self::Acp(driver) => driver.one_shot_support(),
            #[cfg(feature = "codex")]
            Self::Codex(driver) => driver.one_shot_support(),
            #[cfg(feature = "dsh")]
            Self::Dsh(driver) => driver.one_shot_support(),
            #[cfg(feature = "omp-rpc")]
            Self::OmpRpc(driver) => driver.one_shot_support(),
            #[cfg(feature = "pi-rpc")]
            Self::PiRpc(driver) => driver.one_shot_support(),
            #[cfg(not(any(
                feature = "acp",
                feature = "codex",
                feature = "dsh",
                feature = "omp-rpc",
                feature = "pi-rpc"
            )))]
            Self::Unavailable => {
                OneShotSupport::all(agents_hub::CapabilitySupport::ProtocolUnsupported)
            }
        }
    }

    pub(crate) async fn probe(
        &self,
        _runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
        _profile: SessionProfile,
    ) -> Result<ProbeReport, Refused> {
        match self {
            #[cfg(feature = "acp")]
            Self::Acp(driver) => driver.probe(_runtime, _registry, _profile).await,
            #[cfg(feature = "codex")]
            Self::Codex(driver) => driver.probe(_runtime, _registry, _profile).await,
            #[cfg(feature = "dsh")]
            Self::Dsh(driver) => driver.probe(_runtime, _registry, _profile).await,
            #[cfg(feature = "omp-rpc")]
            Self::OmpRpc(driver) => driver.probe(_runtime, _registry, _profile).await,
            #[cfg(feature = "pi-rpc")]
            Self::PiRpc(driver) => driver.probe(_runtime, _registry, _profile).await,
            #[cfg(not(any(
                feature = "acp",
                feature = "codex",
                feature = "dsh",
                feature = "omp-rpc",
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
            #[cfg(feature = "codex")]
            Self::Codex(driver) => driver.open(_runtime, _registry, _options).await,
            #[cfg(feature = "dsh")]
            Self::Dsh(driver) => driver.open(_runtime, _registry, _options).await,
            #[cfg(feature = "omp-rpc")]
            Self::OmpRpc(driver) => driver.open(_runtime, _registry, _options).await,
            #[cfg(feature = "pi-rpc")]
            Self::PiRpc(driver) => driver.open(_runtime, _registry, _options).await,
            #[cfg(not(any(
                feature = "acp",
                feature = "codex",
                feature = "dsh",
                feature = "omp-rpc",
                feature = "pi-rpc"
            )))]
            Self::Unavailable => Err(Refusal::Unsupported.into()),
        }
    }
}
