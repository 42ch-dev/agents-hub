#[cfg(any(feature = "acp", feature = "codex"))]
use agents_hub_core::Driver;
#[cfg(not(any(feature = "acp", feature = "codex")))]
use agents_hub_core::Refusal;
use agents_hub_core::{
    Capabilities, ProbeReport, Refused, RuntimeHandle, RuntimeRegistry, Session, SessionOptions,
};

/// Driver selected for a conformance run.
pub(crate) enum ActiveDriver {
    #[cfg(feature = "acp")]
    Acp(agents_hub_acp::AcpDriver),
    #[cfg(feature = "codex")]
    Codex(agents_hub_native::CodexDriver),
    #[cfg(not(any(feature = "acp", feature = "codex")))]
    Unavailable,
}

impl ActiveDriver {
    pub(crate) fn declared(&self) -> Capabilities {
        match self {
            #[cfg(feature = "acp")]
            Self::Acp(driver) => driver.declared(),
            #[cfg(feature = "codex")]
            Self::Codex(driver) => driver.declared(),
            #[cfg(not(any(feature = "acp", feature = "codex")))]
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
            #[cfg(not(any(feature = "acp", feature = "codex")))]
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
            #[cfg(not(any(feature = "acp", feature = "codex")))]
            Self::Unavailable => Err(Refusal::Unsupported.into()),
        }
    }
}
