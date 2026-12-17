#[cfg(any(
    feature = "acp",
    feature = "codex",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "pi-rpc"
))]
use agents_hub_core::Driver;
#[cfg(not(any(
    feature = "acp",
    feature = "codex",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "pi-rpc"
)))]
use agents_hub_core::Refusal;
use agents_hub_core::{
    Capabilities, ProbeReport, Refused, RuntimeHandle, RuntimeRegistry, Session, SessionOptions,
};

/// Driver selected for a conformance run.
#[derive(Clone, Copy)]
pub(crate) enum ActiveDriver {
    #[cfg(feature = "acp")]
    Acp(agents_hub_acp::AcpDriver),
    #[cfg(feature = "codex")]
    Codex(agents_hub_native::CodexDriver),
    #[cfg(feature = "dsh")]
    Dsh(agents_hub_native::DshDriver),
    #[cfg(feature = "omp-rpc")]
    OmpRpc(agents_hub_native::OmpRpcDriver),
    #[cfg(feature = "pi-rpc")]
    #[allow(dead_code)]
    PiRpc(agents_hub_native::PiRpcDriver),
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

    pub(crate) async fn probe(
        &self,
        _runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
    ) -> Result<ProbeReport, Refused> {
        match self {
            #[cfg(feature = "acp")]
            Self::Acp(driver) => driver.probe(_runtime, _registry).await,
            #[cfg(feature = "codex")]
            Self::Codex(driver) => driver.probe(_runtime, _registry).await,
            #[cfg(feature = "dsh")]
            Self::Dsh(driver) => driver.probe(_runtime, _registry).await,
            #[cfg(feature = "omp-rpc")]
            Self::OmpRpc(driver) => driver.probe(_runtime, _registry).await,
            #[cfg(feature = "pi-rpc")]
            Self::PiRpc(driver) => driver.probe(_runtime, _registry).await,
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
