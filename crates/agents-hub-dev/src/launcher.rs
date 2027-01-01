use std::any::Any;
use std::fs;
use std::path::Path;

use agents_hub::ReclaimProof;
use agents_hub::{
    Attestation, Capabilities, CatalogBinding, FrameSink, ModelInfo, ModelSelection,
    ProfileBinding, PureReasoningSupport, Refusal, Refused, RuntimeHandle, RuntimeRegistry,
    Session, SessionHandle, TurnOutcome, TurnRequest, VerifiedRuntime,
};
use async_trait::async_trait;
use tempfile::TempDir;

pub(crate) fn refused(message: &str) -> Refused {
    Refused {
        code: Refusal::SpawnFailed,
        message: message.to_owned(),
        source: None,
        prompt_dispatched: false,
    }
}

pub(crate) fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub(crate) fn write_wrapper(dir: &Path, body: &str) -> Result<std::path::PathBuf, Refused> {
    let path = dir.join("program");
    fs::write(&path, body).map_err(|_| refused("dev wrapper script cannot be written"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
            .map_err(|_| refused("dev wrapper script cannot be made executable"))?;
    }
    Ok(path)
}

pub(crate) fn wrapper_registry(
    original: &VerifiedRuntime,
    program: &Path,
) -> Result<(RuntimeRegistry, RuntimeHandle), Refused> {
    let bindings = original
        .bindings
        .iter()
        .map(|binding| {
            ProfileBinding::new(
                binding.id.clone(),
                binding.profiles.clone(),
                binding.transport.clone(),
            )
        })
        .collect();
    wrapper_registry_with_bindings(original, program, bindings)
}

pub(crate) fn wrapper_registry_with_bindings(
    original: &VerifiedRuntime,
    program: &Path,
    bindings: Vec<ProfileBinding>,
) -> Result<(RuntimeRegistry, RuntimeHandle), Refused> {
    let catalog = original
        .catalog
        .as_ref()
        .map(|catalog| CatalogBinding::new(catalog.binding.clone(), catalog.source));
    let verified = VerifiedRuntime::verify(original.entry_id.clone(), bindings, catalog, program)?;
    let registry = RuntimeRegistry::new();
    let handle = registry.issue(verified);
    Ok((registry, handle))
}

type TurnHook = Box<dyn Fn(&TurnRequest) -> Result<(), Refused> + Send + Sync>;

/// Keeps the generated wrapper script alive for the lifetime of the session.
pub(crate) struct GuardedSession {
    inner: Box<dyn Session>,
    _guard: TempDir,
    hook: Option<TurnHook>,
}

impl GuardedSession {
    pub(crate) fn new(inner: Box<dyn Session>, guard: TempDir) -> Self {
        Self {
            inner,
            _guard: guard,
            hook: None,
        }
    }

    pub(crate) fn with_turn_hook(
        mut self,
        hook: impl Fn(&TurnRequest) -> Result<(), Refused> + Send + Sync + 'static,
    ) -> Self {
        self.hook = Some(Box::new(hook));
        self
    }
}

#[async_trait]
impl Session for GuardedSession {
    fn as_any(&self) -> &dyn Any {
        self.inner.as_any()
    }

    fn id(&self) -> SessionHandle {
        self.inner.id()
    }

    fn capabilities(&self) -> Capabilities {
        self.inner.capabilities()
    }

    fn resume_token(&self) -> Option<String> {
        self.inner.resume_token()
    }

    fn prompt_dispatched(&self) -> bool {
        self.inner.prompt_dispatched()
    }

    async fn advertised_models(&self) -> Result<Vec<ModelInfo>, Refused> {
        self.inner.advertised_models().await
    }

    async fn current_model(&self) -> Result<Option<ModelInfo>, Refused> {
        self.inner.current_model().await
    }

    async fn set_model(&self, selection: ModelSelection) -> Result<(), Refused> {
        self.inner.set_model(selection).await
    }

    async fn steer(&self, prompt: String) -> Result<(), Refused> {
        self.inner.steer(prompt).await
    }

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        self.inner.pure_reasoning_support()
    }

    async fn attest(&self) -> Result<Attestation, Refused> {
        self.inner.attest().await
    }

    async fn turn(
        &self,
        request: TurnRequest,
        sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        if let Some(hook) = &self.hook {
            hook(&request)?;
        }
        self.inner.turn(request, sink).await
    }

    async fn cancel(&self) -> Result<(), Refused> {
        self.inner.cancel().await
    }

    async fn close(&self) -> Result<ReclaimProof, Refused> {
        self.inner.close().await
    }
}

#[cfg(test)]
#[path = "guarded_forwarding_tests.rs"]
mod guarded_forwarding_tests;
