#[cfg(feature = "codex")]
use crate::{Attestation, FailureStage, Refusal, Refused};

#[cfg(feature = "omp-rpc")]
pub(crate) mod omp_rpc;

#[cfg(feature = "codex")]
pub(crate) async fn attest() -> Result<Attestation, Refused> {
    Err(Refused::from(Refusal::Unsupported).with_stage(FailureStage::PreludeSeal))
}

#[cfg(feature = "codex")]
pub(crate) fn unsupported_turn() -> Refused {
    Refused::from(Refusal::Unsupported).with_stage(FailureStage::PromptDispatch)
}
