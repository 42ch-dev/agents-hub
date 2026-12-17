use crate::{Attestation, PureReasoning, Refusal, Refused};

pub(crate) async fn attest() -> Result<Attestation, Refused> {
    Err(Refusal::Unsupported.into())
}

pub(crate) async fn prepare_pure(pure: PureReasoning) -> Result<String, Refused> {
    let attestation = attest().await?;
    attestation.check_prelude(&pure.destination)?;
    Ok(pure.prompt)
}
