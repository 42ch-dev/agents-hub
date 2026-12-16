use agents_hub_core::{Attestation, Refusal, Refused};

pub(crate) async fn attest() -> Result<Attestation, Refused> {
    Err(Refusal::Unsupported.into())
}

pub(crate) fn unsupported_turn() -> Refused {
    Refusal::Unsupported.into()
}
