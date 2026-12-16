#[cfg(feature = "codex")]
use agents_hub_core::{Attestation, Refusal, Refused};

#[cfg(feature = "dsh")]
pub(crate) mod dsh;
#[cfg(feature = "omp-rpc")]
pub(crate) mod omp_rpc;

#[cfg(feature = "codex")]
pub(crate) async fn attest() -> Result<Attestation, Refused> {
    Err(Refusal::Unsupported.into())
}

#[cfg(feature = "codex")]
pub(crate) fn unsupported_turn() -> Refused {
    Refusal::Unsupported.into()
}
