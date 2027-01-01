use agents_hub::{
    Attestation, Capabilities, FrameSink, ModelInfo, ModelSelection, ReclaimProof, Refusal,
    Refused, Session, SessionHandle, TurnOutcome, TurnRequest,
};
use async_trait::async_trait;

use super::GuardedSession;

struct StubSession;

#[async_trait]
impl Session for StubSession {
    fn id(&self) -> SessionHandle {
        SessionHandle::mint()
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }

    fn resume_token(&self) -> Option<String> {
        Some("tok".to_owned())
    }

    fn prompt_dispatched(&self) -> bool {
        true
    }

    async fn advertised_models(&self) -> Result<Vec<ModelInfo>, Refused> {
        Ok(vec![ModelInfo::new("advertised-model", None, None)])
    }

    async fn current_model(&self) -> Result<Option<ModelInfo>, Refused> {
        Ok(Some(ModelInfo::new("current-model", None, None)))
    }

    async fn set_model(&self, selection: ModelSelection) -> Result<(), Refused> {
        if selection.model_id == "switch-me" {
            Ok(())
        } else {
            Err(Refusal::InvalidInput.into())
        }
    }

    async fn steer(&self, prompt: String) -> Result<(), Refused> {
        if prompt == "steer-me" {
            Ok(())
        } else {
            Err(Refusal::InvalidInput.into())
        }
    }

    async fn attest(&self) -> Result<Attestation, Refused> {
        Err(Refusal::Unsupported.into())
    }

    async fn turn(
        &self,
        _request: TurnRequest,
        _sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        Err(Refusal::Unsupported.into())
    }

    async fn cancel(&self) -> Result<(), Refused> {
        Ok(())
    }

    async fn close(&self) -> Result<ReclaimProof, Refused> {
        Err(Refusal::Unsupported.into())
    }
}

#[tokio::test]
async fn guarded_session_forwards_optional_session_methods() {
    let guard = tempfile::tempdir().expect("tempdir");
    let session = GuardedSession::new(Box::new(StubSession), guard);

    assert_eq!(session.resume_token().as_deref(), Some("tok"));
    assert!(session.prompt_dispatched());
    assert_eq!(
        session.advertised_models().await.expect("advertised"),
        vec![ModelInfo::new("advertised-model", None, None)]
    );
    assert_eq!(
        session.current_model().await.expect("current"),
        Some(ModelInfo::new("current-model", None, None))
    );
    session
        .set_model(ModelSelection::new("switch-me"))
        .await
        .expect("set_model forwards to inner");
    session
        .steer("steer-me".to_owned())
        .await
        .expect("steer forwards to inner");
}
