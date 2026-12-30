use crate::{Attestation, FailureStage, PureReasoning, Refusal, Refused};

pub(crate) async fn attest() -> Result<Attestation, Refused> {
    Err(Refused::from(Refusal::Unsupported).with_stage(FailureStage::PreludeSeal))
}

pub(crate) async fn prepare_pure(pure: PureReasoning) -> Result<String, Refused> {
    let attestation = attest().await?;
    attestation.check_prelude(&pure.destination)?;
    Ok(pure.prompt)
}
