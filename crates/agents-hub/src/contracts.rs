//! Execution profiles and the asynchronous headless-driver boundary.

use std::collections::VecDeque;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Condvar, Mutex as StdMutex};
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use super::acp_agent::{validate_mcp_servers, validate_resume};
use super::capability::{
    CapabilitySupport, HostAuthStatus, PureReasoningSupport, StructuredShotSupport,
};
use super::handles::{RuntimeHandle, RuntimeRegistry, SessionHandle};
use super::refusal::{FailureStage, Refusal, Refused};

/// The consent-bound destination of a pure reasoning turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Destination {
    /// Provider identifier supplied by the caller.
    pub provider: String,
    /// Exact model identifier selected by the caller.
    pub model_id: String,
    /// API protocol used by the destination.
    pub api: String,
    /// Upstream base URL authorized by the caller.
    pub base_url: String,
}

impl Destination {
    /// Creates a consent-bound destination.
    #[must_use]
    pub fn new(
        provider: impl Into<String>,
        model_id: impl Into<String>,
        api: impl Into<String>,
        base_url: impl Into<String>,
    ) -> Self {
        Self {
            provider: provider.into(),
            model_id: model_id.into(),
            api: api.into(),
            base_url: base_url.into(),
        }
    }

    /// Replaces the provider identifier.
    #[must_use]
    pub fn with_provider(mut self, provider: impl Into<String>) -> Self {
        self.provider = provider.into();
        self
    }

    /// Replaces the exact model identifier.
    #[must_use]
    pub fn with_model_id(mut self, model_id: impl Into<String>) -> Self {
        self.model_id = model_id.into();
        self
    }

    /// Replaces the API protocol identifier.
    #[must_use]
    pub fn with_api(mut self, api: impl Into<String>) -> Self {
        self.api = api.into();
        self
    }

    /// Replaces the upstream base URL.
    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    /// Returns true when any field is blank after trimming.
    #[must_use]
    pub fn has_blank_field(&self) -> bool {
        [&self.provider, &self.model_id, &self.api, &self.base_url]
            .iter()
            .any(|field| field.trim().is_empty())
    }

    /// Builds a destination from a catalog provider id and model entry.
    ///
    /// Returns `None` when the catalog omits the API or base URL, or when a
    /// field is blank or the base URL is unreadable.
    #[must_use]
    pub fn from_model_info(provider: impl Into<String>, model: &ModelInfo) -> Option<Self> {
        let destination = Self {
            provider: provider.into(),
            model_id: model.model_id.clone(),
            api: model.api.clone()?,
            base_url: model.base_url.clone()?,
        };
        (!destination.has_blank_field() && destination.is_readable()).then_some(destination)
    }

    /// Checks for non-blank fields and a base URL shaped as `scheme://host`.
    #[must_use]
    pub fn is_readable(&self) -> bool {
        if self.has_blank_field() {
            return false;
        }
        match self.base_url.trim().split_once("://") {
            Some((scheme, rest)) => {
                !scheme.is_empty() && rest.split('/').next().is_some_and(|host| !host.is_empty())
            }
            None => false,
        }
    }
}

/// The session facts of the seal; an unreported value is `None`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSeal {
    /// Reported system-prompt length; only `Some(0)` passes.
    pub system_prompt_len: Option<usize>,
    /// Reported tool count; only `Some(0)` passes.
    pub tools_len: Option<usize>,
    /// Reported history length; only `Some(0)` passes.
    pub message_count: Option<u64>,
    /// Reported session model; it must be present and readable.
    pub model: Option<Destination>,
}

/// Pre-prompt evidence reported by a driver, with no assumed defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attestation {
    /// Reported session state, or `None` when the harness omitted it.
    pub session: Option<SessionSeal>,
    /// Reported model list, or `None` when the harness omitted it.
    pub models: Option<Vec<Destination>>,
}

impl Attestation {
    /// Checks consent and all eight seal steps, returning the first failing code.
    ///
    /// # Errors
    ///
    /// Returns `CONSENT_MISSING` or the seal code corresponding to the first
    /// missing, non-empty, unreadable or mismatched observation.
    pub fn check_prelude(&self, consent: &Destination) -> Result<(), Refused> {
        if consent.has_blank_field() {
            return Err(Refusal::ConsentMissing.into());
        }
        let seal = self.session.as_ref().ok_or(Refusal::PreludeStateMissing)?;
        if seal.system_prompt_len != Some(0) {
            return Err(Refusal::SealSystemPromptNotEmpty.into());
        }
        if seal.tools_len != Some(0) {
            return Err(Refusal::SealToolsNotEmpty.into());
        }
        if seal.message_count != Some(0) {
            return Err(Refusal::SealHistoryNotEmpty.into());
        }
        let model = seal
            .model
            .as_ref()
            .filter(|model| model.is_readable())
            .ok_or(Refusal::PreludeModelUnreadable)?;
        let models = self
            .models
            .as_ref()
            .ok_or(Refusal::PreludeModelListNotPinned)?;
        if models.len() != 1 || models[0] != *model {
            return Err(Refusal::PreludeModelListNotPinned.into());
        }
        if model.provider != consent.provider || model.model_id != consent.model_id {
            return Err(Refusal::DestinationChanged.into());
        }
        if model.api != consent.api || model.base_url != consent.base_url {
            return Err(Refusal::UpstreamChanged.into());
        }
        Ok(())
    }
}

/// A sealed zero-tool, zero-context reasoning turn.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PureReasoning {
    /// The destination explicitly authorized by the caller.
    pub destination: Destination,
    /// The prompt text sent to the destination.
    pub prompt: String,
    /// The JSON Schema required for the response.
    pub output_schema: serde_json::Value,
    /// Optional caller-supplied instructions for the pure-reasoning frame;
    /// `None` encodes as `""`.
    pub instructions: Option<String>,
}

impl PureReasoning {
    /// Validates consent and a non-empty prompt before constructing a turn.
    ///
    /// # Errors
    ///
    /// Returns `CONSENT_MISSING` for an empty destination field and `INVALID_INPUT`
    /// when the prompt is empty or whitespace-only.
    pub fn new(
        destination: Destination,
        prompt: String,
        output_schema: serde_json::Value,
    ) -> Result<Self, Refused> {
        if destination.has_blank_field() {
            return Err(Refused::from(Refusal::ConsentMissing));
        }
        if prompt.trim().is_empty() {
            return Err(Refused::from(Refusal::InvalidInput));
        }
        Ok(Self {
            destination,
            prompt,
            output_schema,
            instructions: None,
        })
    }

    /// Replaces the consent-bound destination.
    #[must_use]
    pub fn with_destination(mut self, destination: Destination) -> Self {
        self.destination = destination;
        self
    }

    /// Replaces the prompt text.
    #[must_use]
    pub fn with_prompt(mut self, prompt: String) -> Self {
        self.prompt = prompt;
        self
    }

    /// Replaces the required output schema.
    #[must_use]
    pub fn with_output_schema(mut self, output_schema: serde_json::Value) -> Self {
        self.output_schema = output_schema;
        self
    }

    /// Replaces the caller-supplied instructions.
    #[must_use]
    pub fn with_instructions(mut self, instructions: Option<String>) -> Self {
        self.instructions = instructions;
        self
    }

    /// Returns the core capabilities required to prove this contract.
    ///
    /// This is not a complete profile-admission check: PureReasoning session
    /// selection queries `Driver::supported_profiles()`, whose default
    /// derivation also requires `pure_reasoning_support().is_supported()`.
    #[must_use]
    pub const fn required_capabilities() -> super::Capabilities {
        super::Capabilities {
            streaming: true,
            cancel: false,
            permission_policy: false,
            mcp_injection: false,
            resume: false,
        }
    }
}

/// Sandbox policy requested for an agentic session.
///
/// Drivers map this honestly onto their native sandbox controls or refuse
/// when they cannot enforce it; `HostDefault` leaves the host configuration
/// untouched.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SandboxPolicy {
    /// Use the host's configured sandbox behavior.
    #[default]
    HostDefault,
    /// Restrict writes to the host's read-only surface.
    ReadOnly,
    /// Allow writes confined to the session workspace.
    WorkspaceWrite,
    /// Allow unrestricted filesystem and network access.
    FullAccess,
}

/// Semantic kind of an interactive approval request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ApprovalKind {
    /// A tool invocation request.
    ToolCall,
    /// A shell command execution request.
    CommandExecution,
    /// A file change or patch application request.
    FileChange,
    /// A permissions-profile grant request.
    Permissions,
    /// A request for free-form user input.
    UserInput,
    /// A protocol-specific approval request not covered above.
    Other,
}

/// The decision an [`ApprovalHandler`] returns for an approval request.
///
/// A missing handler, a handler error, or [`ApprovalDecision::Cancel`] is
/// fail-closed: drivers must deny or cancel the request rather than allow it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ApprovalDecision {
    /// Allow this single request.
    AllowOnce,
    /// Allow this and matching future requests.
    AllowAlways,
    /// Deny this single request.
    DenyOnce,
    /// Deny this and matching future requests.
    DenyAlways,
    /// Cancel the request or the active turn.
    Cancel,
    /// Supply human-entered input for a [`ApprovalKind::UserInput`] request.
    UserInput {
        /// Text entered by the operator.
        text: String,
    },
}

/// One selectable option offered for an approval request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ApprovalOption {
    /// Protocol option identifier echoed back to the harness when selected.
    pub id: String,
    /// Human-readable label presented to the operator.
    pub label: String,
    /// Decision semantics of this option; options carry an allow or deny
    /// decision, while `Cancel` and `UserInput` are handler-only responses.
    pub decision: ApprovalDecision,
}

impl ApprovalOption {
    /// Creates one selectable approval option.
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        label: impl Into<String>,
        decision: ApprovalDecision,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            decision,
        }
    }
}

/// One interactive approval request routed to an [`ApprovalHandler`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ApprovalRequest {
    /// Protocol or harness identifier for this request.
    pub id: String,
    /// Semantic kind of action being approved.
    pub kind: ApprovalKind,
    /// Human-readable summary of the requested action.
    pub title: String,
    /// Optional structured detail describing the action.
    #[serde(default)]
    pub detail: Option<serde_json::Value>,
    /// Selectable options offered by the harness; empty when the protocol
    /// offers no explicit choices.
    #[serde(default)]
    pub options: Vec<ApprovalOption>,
}

impl ApprovalRequest {
    /// Creates one interactive approval request with no detail or options.
    #[must_use]
    pub fn new(id: impl Into<String>, kind: ApprovalKind, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind,
            title: title.into(),
            detail: None,
            options: Vec::new(),
        }
    }

    /// Replaces the optional structured detail.
    #[must_use]
    pub fn with_detail(mut self, detail: Option<serde_json::Value>) -> Self {
        self.detail = detail;
        self
    }

    /// Replaces the selectable options.
    #[must_use]
    pub fn with_options(mut self, options: Vec<ApprovalOption>) -> Self {
        self.options = options;
        self
    }
}

/// Decides interactive approval requests for sessions opened with
/// [`PermissionMode::Interactive`].
///
/// Handlers are invoked from the driver turn loop. Returning an error or
/// [`ApprovalDecision::Cancel`] is fail-closed and must never allow the
/// requested action.
#[async_trait]
pub trait ApprovalHandler: Send + Sync {
    /// Decides one approval request.
    ///
    /// # Errors
    ///
    /// Returning a refusal fails closed: the driver denies or cancels the
    /// request instead of allowing it.
    async fn approve(&self, request: ApprovalRequest) -> Result<ApprovalDecision, Refused>;
}

/// Static permission mode for a driver session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PermissionMode {
    /// Reject every permission request the driver routes; never widens what the harness already allows.
    #[default]
    DenyAll,
    /// Accept every permission request the driver routes.
    AllowAll,
    /// Use the driver family's default permission behavior.
    ///
    /// ACP fails closed by selecting a reject option, or cancelling when no
    /// reject option is offered. Codex sends an explicit
    /// `approvals_reviewer: User` with `approval_policy: Never` under
    /// `DenyAll` and `approval_policy: OnRequest` under `Default` and
    /// `AllowAll`; only `AllowAll` accepts. Drivers without permission routing
    /// preserve their host/SDK default behavior.
    Default,
    /// Route every permission request to the session's [`ApprovalHandler`].
    ///
    /// Fail-closed: a missing handler, a handler error, or a cancel decision
    /// denies the request. Drivers without `permission_policy` refuse
    /// `Interactive` before spawn.
    Interactive,
}

/// The calling mode a session is admitted for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SessionProfile {
    /// A resident multi-turn agent session.
    Agentic,
    /// A sealed zero-tool, zero-context reasoning turn.
    PureReasoning,
    /// A bounded stateless structured-execution task.
    StructuredShot,
}

impl SessionProfile {
    /// Every session profile in declaration order.
    pub const ALL: &'static [Self] = &[Self::Agentic, Self::PureReasoning, Self::StructuredShot];

    pub(crate) const fn agentic_capabilities() -> super::Capabilities {
        super::Capabilities {
            streaming: true,
            cancel: true,
            permission_policy: false,
            mcp_injection: false,
            resume: false,
        }
    }

    /// Returns the stable snake_case literal for this profile.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Agentic => "agentic",
            Self::PureReasoning => "pure_reasoning",
            Self::StructuredShot => "structured_shot",
        }
    }

    /// Parses a profile literal; unknown names are `INVALID_INPUT`.
    ///
    /// # Errors
    ///
    /// Returns `INVALID_INPUT` when `value` is not a known profile literal.
    pub fn parse(value: &str) -> Result<Self, Refused> {
        match value {
            "agentic" => Ok(Self::Agentic),
            "pure_reasoning" => Ok(Self::PureReasoning),
            "structured_shot" => Ok(Self::StructuredShot),
            _ => Err(Refusal::InvalidInput.into()),
        }
    }
}

impl std::fmt::Display for SessionProfile {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl std::str::FromStr for SessionProfile {
    type Err = Refused;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl From<SessionProfile> for &'static str {
    fn from(profile: SessionProfile) -> Self {
        profile.as_str()
    }
}

impl From<SessionProfile> for String {
    fn from(profile: SessionProfile) -> Self {
        profile.as_str().to_owned()
    }
}

/// A model and optional provider override for an agentic or structured-shot session.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ModelSelection {
    /// Provider identifier; the runtime default applies when absent. Pi-RPC
    /// requires an explicit provider, while ACP accepts it as catalog-selection
    /// metadata and routes by the exact `model_id` value.
    pub provider: Option<String>,
    /// Exact model identifier.
    pub model_id: String,
    /// Optional exact reasoning effort override; the runtime default applies when absent.
    pub reasoning_effort: Option<String>,
    /// Optional exact service tier override; the runtime default applies when absent.
    pub service_tier: Option<String>,
}

impl ModelSelection {
    /// Creates an exact model selection using the runtime default provider.
    #[must_use]
    pub fn new(model_id: impl Into<String>) -> Self {
        Self {
            provider: None,
            model_id: model_id.into(),
            reasoning_effort: None,
            service_tier: None,
        }
    }

    /// Replaces the optional exact catalog provider identifier.
    #[must_use]
    pub fn with_provider(mut self, provider: Option<String>) -> Self {
        self.provider = provider;
        self
    }

    /// Replaces the exact model identifier.
    #[must_use]
    pub fn with_model_id(mut self, model_id: impl Into<String>) -> Self {
        self.model_id = model_id.into();
        self
    }

    /// Replaces the optional reasoning effort override.
    #[must_use]
    pub fn with_reasoning_effort(mut self, reasoning_effort: Option<String>) -> Self {
        self.reasoning_effort = reasoning_effort;
        self
    }

    /// Replaces the optional service tier override.
    #[must_use]
    pub fn with_service_tier(mut self, service_tier: Option<String>) -> Self {
        self.service_tier = service_tier;
        self
    }
}

/// Transport used to start an MCP server.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum McpTransport {
    /// A local MCP program, its arguments and environment variable names read from the hub process.
    Stdio {
        command: String,
        args: Vec<String>,
        env_keys: Vec<String>,
    },
    /// A remote MCP endpoint. `header_env_keys` names environment variables
    /// whose values are sent as HTTP headers at spawn. An entry is either
    /// `ENV_VAR_NAME` (the variable name becomes the header name with `_`
    /// replaced by `-`) or `Header-Name=ENV_VAR_NAME`. The transport carries
    /// only variable names, never plaintext values.
    Http {
        url: String,
        header_env_keys: Vec<String>,
    },
    /// A remote MCP endpoint over SSE.
    Sse {
        url: String,
        header_env_keys: Vec<String>,
    },
}

pub(crate) fn mcp_header_name(env_key: &str) -> String {
    env_key.replace('_', "-")
}

/// Splits one `header_env_keys` entry into its header name and environment key.
pub(crate) fn mcp_header_parts(entry: &str) -> (String, &str) {
    match entry.split_once('=') {
        Some((header, env_key)) => (header.to_owned(), env_key),
        None => (mcp_header_name(entry), entry),
    }
}

/// Reads an MCP environment value from the per-session overlay first, then
/// falls back to the hub process environment.
#[cfg(any(feature = "acp", feature = "claude", feature = "codex"))]
pub(crate) fn mcp_env_value(env: &[(String, String)], key: &str) -> Option<String> {
    env.iter()
        .rev()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.clone())
        .or_else(|| std::env::var(key).ok())
}

#[cfg(any(feature = "acp", feature = "claude"))]
pub(crate) fn resolve_mcp_headers(
    env_keys: &[String],
    env: &[(String, String)],
) -> Result<Vec<(String, String)>, Refused> {
    let mut headers = Vec::new();
    for entry in env_keys {
        let (header, key) = mcp_header_parts(entry);
        let Some(value) = mcp_env_value(env, key) else {
            continue;
        };
        if value.is_empty() || !value.bytes().all(|byte| (0x20..=0x7e).contains(&byte)) {
            return Err(Refused::new(
                Refusal::InvalidInput,
                "MCP header environment value is invalid",
            ));
        }
        headers.push((header, value));
    }
    Ok(headers)
}

/// One MCP server requested for an agentic session.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct McpServer {
    /// Caller-visible server name.
    pub name: String,
    /// Transport used to reach the server.
    pub transport: McpTransport,
}

impl McpServer {
    /// Creates one MCP server request.
    #[must_use]
    pub fn new(name: impl Into<String>, transport: McpTransport) -> Self {
        Self {
            name: name.into(),
            transport,
        }
    }

    /// Replaces the caller-visible server name.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// Replaces the server transport.
    #[must_use]
    pub fn with_transport(mut self, transport: McpTransport) -> Self {
        self.transport = transport;
        self
    }
}

/// A bounded stateless structured-execution request.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct StructuredShotTask {
    /// Prompt supplied to the task.
    pub prompt: String,
    /// JSON Schema required for the result.
    pub output_schema: serde_json::Value,
    /// Optional system or developer instructions scoped to this task.
    pub instructions: Option<String>,
}

impl StructuredShotTask {
    /// Creates a structured-execution request.
    #[must_use]
    pub fn new(prompt: impl Into<String>, output_schema: serde_json::Value) -> Self {
        Self {
            prompt: prompt.into(),
            output_schema,
            instructions: None,
        }
    }

    /// Replaces the prompt.
    #[must_use]
    pub fn with_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.prompt = prompt.into();
        self
    }

    /// Replaces the required output schema.
    #[must_use]
    pub fn with_output_schema(mut self, output_schema: serde_json::Value) -> Self {
        self.output_schema = output_schema;
        self
    }

    /// Replaces the task-scoped instructions.
    #[must_use]
    pub fn with_instructions(mut self, instructions: Option<String>) -> Self {
        self.instructions = instructions;
        self
    }

    /// Returns the capabilities required to prove this contract.
    #[must_use]
    pub const fn required_capabilities() -> super::Capabilities {
        super::Capabilities {
            streaming: true,
            cancel: true,
            permission_policy: false,
            mcp_injection: false,
            resume: false,
        }
    }
}

/// One input block for an agentic request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ContentBlock {
    /// Plain UTF-8 text.
    Text {
        /// Text content.
        text: String,
    },
    /// Base64-encoded image bytes.
    ImageBase64 {
        /// MIME media type, for example `image/png`.
        media_type: String,
        /// Base64-encoded image bytes.
        data: String,
    },
    /// An image referenced by a local file path.
    ImagePath {
        /// Path to the image file.
        path: String,
    },
    /// A file reference attached to the request.
    FileRef {
        /// Path to the referenced file.
        path: String,
        /// Optional MIME type of the referenced file.
        #[serde(default)]
        mime_type: Option<String>,
    },
}

impl ContentBlock {
    /// Creates a plain-text block.
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text { text: text.into() }
    }

    /// Creates a base64-encoded image block.
    #[must_use]
    pub fn image_base64(media_type: impl Into<String>, data: impl Into<String>) -> Self {
        Self::ImageBase64 {
            media_type: media_type.into(),
            data: data.into(),
        }
    }

    /// Creates an image block referencing a local file path.
    #[must_use]
    pub fn image_path(path: impl Into<String>) -> Self {
        Self::ImagePath { path: path.into() }
    }

    /// Creates a file-reference block.
    #[must_use]
    pub fn file_ref(path: impl Into<String>, mime_type: Option<String>) -> Self {
        Self::FileRef {
            path: path.into(),
            mime_type,
        }
    }

    /// Returns the text when this block is plain text.
    #[must_use]
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text { text } => Some(text),
            _ => None,
        }
    }

    /// Returns whether this block is plain text.
    #[must_use]
    pub fn is_text(&self) -> bool {
        self.as_text().is_some()
    }

    /// Joins the text of a sequence of plain-text blocks; returns `None` when
    /// any block is not plain text.
    #[must_use]
    pub fn plain_text(blocks: &[Self]) -> Option<String> {
        let mut text = String::new();
        for block in blocks {
            text.push_str(block.as_text()?);
        }
        Some(text)
    }
}

impl From<String> for ContentBlock {
    fn from(text: String) -> Self {
        Self::Text { text }
    }
}

impl From<&str> for ContentBlock {
    fn from(text: &str) -> Self {
        Self::Text {
            text: text.to_owned(),
        }
    }
}

#[cfg(any(feature = "acp", feature = "claude", feature = "dsh", test))]
const BASE64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Encodes bytes as canonical padded base64 for native image blocks that carry
/// encoded data.
#[cfg(any(feature = "acp", feature = "claude", feature = "dsh", test))]
pub(crate) fn encode_base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = u32::from(chunk[0]);
        let second = chunk.get(1).map_or(0, |byte| u32::from(*byte));
        let third = chunk.get(2).map_or(0, |byte| u32::from(*byte));
        let triple = (first << 16) | (second << 8) | third;
        out.push(BASE64_TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(BASE64_TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(BASE64_TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(BASE64_TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Detects the image media type supported by native multimodal image blocks.
#[cfg(any(feature = "acp", feature = "claude", feature = "dsh", test))]
pub(crate) fn detect_image_media_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// Maximum local image file size loaded into a native image block (32 MiB).
#[cfg(any(feature = "acp", feature = "claude", feature = "dsh", test))]
const MAX_IMAGE_BYTES: u64 = 32 * 1024 * 1024;

// Opens without blocking on FIFOs so `fstat` can reject non-regular files.
#[cfg(any(feature = "acp", feature = "claude", feature = "dsh", test))]
fn open_image_file(path: &str) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        #[cfg(any(target_os = "linux", target_os = "android"))]
        const O_NONBLOCK: i32 = 0o4000;
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        const O_NONBLOCK: i32 = 0x0004;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(O_NONBLOCK)
            .open(path)
    }
    #[cfg(not(unix))]
    {
        std::fs::File::open(path)
    }
}

/// Reads a local image path into `(media_type, base64_data)` for drivers whose
/// native image blocks accept only encoded data.
#[cfg(any(feature = "acp", feature = "claude", feature = "dsh", test))]
pub(crate) fn load_image_block(path: &str) -> Result<(String, String), Refused> {
    use std::io::Read;
    let file = open_image_file(path)
        .map_err(|_| Refused::new(Refusal::InvalidInput, "image path could not be read"))?;
    let metadata = file
        .metadata()
        .map_err(|_| Refused::new(Refusal::InvalidInput, "image path could not be read"))?;
    if !metadata.is_file() {
        return Err(Refused::new(
            Refusal::InvalidInput,
            "image path must be a regular file",
        ));
    }
    if metadata.len() > MAX_IMAGE_BYTES {
        return Err(Refused::new(
            Refusal::InvalidInput,
            "image path exceeds the 32 MiB size limit",
        ));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    let mut limited = file.take(MAX_IMAGE_BYTES + 1);
    limited
        .read_to_end(&mut bytes)
        .map_err(|_| Refused::new(Refusal::InvalidInput, "image path could not be read"))?;
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err(Refused::new(
            Refusal::InvalidInput,
            "image path exceeds the 32 MiB size limit",
        ));
    }
    let media_type = detect_image_media_type(&bytes)
        .ok_or_else(|| Refused::new(Refusal::Unsupported, "image type is not supported"))?;
    Ok((media_type.to_owned(), encode_base64(&bytes)))
}

#[cfg(any(feature = "acp", feature = "claude", feature = "dsh", test))]
#[allow(dead_code)]
pub(crate) async fn load_image_block_async(path: &str) -> Result<(String, String), Refused> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || load_image_block(&path))
        .await
        .map_err(|_| Refused::new(Refusal::Internal, "image load task failed"))?
}

/// A request that starts exactly one turn.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TurnRequest {
    /// A sealed reasoning turn.
    PureReasoning(PureReasoning),
    /// An agentic prompt using the session's permission mode.
    Agentic { prompt: String },
    /// An agentic prompt carrying ordered content blocks using the session's
    /// permission mode.
    Multimodal { content: Vec<ContentBlock> },
    /// A stateless structured task.
    StructuredShot(StructuredShotTask),
}

impl TurnRequest {
    /// Builds a plain-text agentic request.
    #[must_use]
    pub fn agentic(prompt: impl Into<String>) -> Self {
        Self::Agentic {
            prompt: prompt.into(),
        }
    }

    /// Builds an agentic request from ordered content blocks.
    #[must_use]
    pub fn multimodal(blocks: impl IntoIterator<Item = ContentBlock>) -> Self {
        Self::Multimodal {
            content: blocks.into_iter().collect(),
        }
    }

    /// Returns the content blocks of an agentic request; plain-text agentic
    /// requests normalize to a single text block.
    #[must_use]
    pub fn into_content_blocks(self) -> Option<Vec<ContentBlock>> {
        match self {
            Self::Agentic { prompt } => Some(vec![ContentBlock::Text { text: prompt }]),
            Self::Multimodal { content } => Some(content),
            Self::PureReasoning(_) | Self::StructuredShot(_) => None,
        }
    }

    /// Returns the joined text when every block of an agentic request is text.
    #[must_use]
    pub fn plain_prompt(self) -> Option<String> {
        self.into_content_blocks()
            .and_then(|blocks| ContentBlock::plain_text(&blocks))
    }
}

const MAX_TURN_ATTACHMENTS: usize = 32;

pub(crate) fn validate_turn_request(request: &TurnRequest) -> Result<(), Refused> {
    if let TurnRequest::Multimodal { content } = request {
        let attachments = content.iter().filter(|block| !block.is_text()).count();
        if attachments > MAX_TURN_ATTACHMENTS {
            return Err(Refused::new(
                Refusal::InvalidInput,
                format!("turn request exceeds the {MAX_TURN_ATTACHMENTS} attachment limit"),
            ));
        }
    }
    Ok(())
}

/// Lifecycle status of a tool call reported by a harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ToolCallStatus {
    /// The call has been accepted but not started.
    Pending,
    /// The call is executing.
    Running,
    /// The call completed successfully.
    Completed,
    /// The call failed.
    Failed,
}

/// One streamed frame emitted during a turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum TurnFrame {
    /// Incremental user-visible text.
    Text { delta: String },
    /// Incremental model reasoning text.
    Thought { delta: String },
    /// A tool invocation started by the model.
    ToolCall {
        /// Caller-visible call identifier.
        id: String,
        /// Tool identifier.
        name: String,
        /// Structured tool input.
        input: serde_json::Value,
    },
    /// New output from an existing tool call.
    ToolCallUpdate {
        /// Identifier of the original call.
        id: String,
        /// New tool output.
        output: String,
        /// Optional lifecycle status of the call.
        #[serde(default)]
        status: Option<ToolCallStatus>,
        /// Whether the harness reported the call as failed.
        #[serde(default)]
        is_error: Option<bool>,
        /// Optional process exit code for command tools.
        #[serde(default)]
        exit_code: Option<i32>,
        /// Optional unified diff or file-change output.
        #[serde(default)]
        diff: Option<String>,
    },
    /// A human-readable session status update.
    ///
    /// Deprecated: no built-in driver emits this variant; retained for 0.5.x compatibility.
    Status { message: String },
    /// A plan update reported by the model.
    Plan {
        /// Plan text as reported by the harness.
        text: String,
    },
    /// Updated usage reported mid-turn by the harness.
    Usage {
        /// Snapshot of the usage reported so far.
        usage: UsageFrame,
    },
}

/// `Eq`-safe representation of [`Usage`] for use inside [`TurnFrame`].
///
/// `Usage` carries a floating-point `cost_usd`, which cannot derive `Eq`.
/// Equality compares the IEEE-754 bit pattern of the cost, so `UsageFrame`
/// remains `Eq` while preserving the exact reported value.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UsageFrame(Usage);

impl UsageFrame {
    /// Returns the wrapped usage snapshot.
    #[must_use]
    pub const fn to_usage(&self) -> Usage {
        self.0
    }
}

impl From<Usage> for UsageFrame {
    fn from(usage: Usage) -> Self {
        Self(usage)
    }
}

impl From<UsageFrame> for Usage {
    fn from(frame: UsageFrame) -> Self {
        frame.0
    }
}

impl PartialEq for UsageFrame {
    fn eq(&self, other: &Self) -> bool {
        let (a, b) = (&self.0, &other.0);
        a.input_tokens == b.input_tokens
            && a.output_tokens == b.output_tokens
            && a.cache_read_tokens == b.cache_read_tokens
            && a.cache_write_tokens == b.cache_write_tokens
            && a.reasoning_tokens == b.reasoning_tokens
            && a.cost_usd.map(f64::to_bits) == b.cost_usd.map(f64::to_bits)
            && a.context_window_used == b.context_window_used
            && a.context_window_size == b.context_window_size
    }
}

impl Eq for UsageFrame {}

/// The reason a turn stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum StopReason {
    /// The model finished its turn normally.
    EndTurn,
    /// The session reached its turn bound.
    MaxTurns,
    /// Cancellation settled the turn.
    Cancelled,
}

impl StopReason {
    /// Returns the stable snake_case literal for this stop reason.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::EndTurn => "end_turn",
            Self::MaxTurns => "max_turns",
            Self::Cancelled => "cancelled",
        }
    }
}

/// Token usage reported for a completed turn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    /// Number of input tokens consumed.
    pub input_tokens: u64,
    /// Number of output tokens produced.
    pub output_tokens: u64,
    /// Prompt cache read tokens reported by the harness.
    #[serde(default)]
    pub cache_read_tokens: Option<u64>,
    /// Prompt cache write tokens reported by the harness.
    #[serde(default)]
    pub cache_write_tokens: Option<u64>,
    /// Reasoning tokens reported by the harness.
    #[serde(default)]
    pub reasoning_tokens: Option<u64>,
    /// Reported cost in USD.
    #[serde(default)]
    pub cost_usd: Option<f64>,
    /// Tokens currently occupying the context window.
    #[serde(default)]
    pub context_window_used: Option<u64>,
    /// Total context window size in tokens.
    #[serde(default)]
    pub context_window_size: Option<u64>,
}

impl Usage {
    /// Creates usage with input and output tokens and no optional details.
    #[must_use]
    pub const fn new(input_tokens: u64, output_tokens: u64) -> Self {
        Self {
            input_tokens,
            output_tokens,
            cache_read_tokens: None,
            cache_write_tokens: None,
            reasoning_tokens: None,
            cost_usd: None,
            context_window_used: None,
            context_window_size: None,
        }
    }
}

/// The single final outcome of a turn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TurnOutcome {
    /// Why the turn stopped.
    pub stop: StopReason,
    /// Usage when the transport reported it.
    pub usage: Option<Usage>,
}

/// Destination for frames produced by one turn.
pub trait FrameSink: Send {
    /// Returns this sink as a type-erased value when the implementation supports it.
    fn as_any(&self) -> &dyn std::any::Any {
        &()
    }

    /// Delivers one frame, preserving its order relative to other frames.
    ///
    /// # Errors
    ///
    /// Returns a `Refused` when the consumer can no longer accept frames.
    fn push(&mut self, frame: TurnFrame) -> Result<(), Refused>;
}

impl FrameSink for () {
    fn push(&mut self, _frame: TurnFrame) -> Result<(), Refused> {
        Ok(())
    }
}

impl FrameSink for Vec<TurnFrame> {
    fn push(&mut self, frame: TurnFrame) -> Result<(), Refused> {
        self.push(frame);
        Ok(())
    }
}

impl<F> FrameSink for F
where
    F: FnMut(TurnFrame) -> Result<(), Refused> + Send,
{
    fn push(&mut self, frame: TurnFrame) -> Result<(), Refused> {
        self(frame)
    }
}

impl FrameSink for std::sync::Mutex<Vec<TurnFrame>> {
    fn push(&mut self, frame: TurnFrame) -> Result<(), Refused> {
        self.get_mut()
            .map_err(|_| Refused::from(Refusal::Internal))?
            .push(frame);
        Ok(())
    }
}

impl FrameSink for std::sync::Arc<std::sync::Mutex<Vec<TurnFrame>>> {
    fn push(&mut self, frame: TurnFrame) -> Result<(), Refused> {
        self.lock()
            .map_err(|_| Refused::from(Refusal::Internal))?
            .push(frame);
        Ok(())
    }
}

/// Default number of frames buffered by a [`TurnStream`] before the turn pauses.
pub const TURN_STREAM_CAPACITY: usize = 16;

/// Signals that the turn future has been polled at least once (or the producer
/// exited), so `cancel`/`steer` can observe an active turn without blocking.
struct EnteredSignal {
    done: tokio::sync::watch::Sender<bool>,
}

impl EnteredSignal {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            done: tokio::sync::watch::channel(false).0,
        })
    }

    fn signal(&self) {
        self.done.send_replace(true);
    }

    async fn wait(&self) {
        let mut done = self.done.subscribe();
        let _ = done.wait_for(|entered| *entered).await;
    }
}

struct TurnStreamState {
    frames: VecDeque<TurnFrame>,
    outcome: Option<Result<TurnOutcome, Refused>>,
    stopped: bool,
    consumer_closed: bool,
    cancels_in_flight: usize,
}

struct TurnStreamQueue {
    capacity: usize,
    state: StdMutex<TurnStreamState>,
    space: Condvar,
    wake: tokio::sync::Notify,
    stop: tokio::sync::Notify,
    entered: Arc<EnteredSignal>,
}

impl TurnStreamQueue {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            state: StdMutex::new(TurnStreamState {
                frames: VecDeque::new(),
                outcome: None,
                stopped: false,
                consumer_closed: false,
                cancels_in_flight: 0,
            }),
            space: Condvar::new(),
            wake: tokio::sync::Notify::new(),
            stop: tokio::sync::Notify::new(),
            entered: EnteredSignal::new(),
        }
    }

    fn push(&self, frame: TurnFrame) -> Result<(), Refused> {
        self.entered.signal();
        let mut state = self
            .state
            .lock()
            .map_err(|_| Refused::from(Refusal::Internal))?;
        while state.frames.len() >= self.capacity && !state.stopped && !state.consumer_closed {
            if state.cancels_in_flight > 0 {
                return Ok(());
            }
            state = self
                .space
                .wait(state)
                .map_err(|_| Refused::from(Refusal::Internal))?;
        }
        if state.stopped || state.consumer_closed {
            return Err(Refused::new(Refusal::Cancelled, "turn stream closed"));
        }
        state.frames.push_back(frame);
        drop(state);
        self.wake.notify_one();
        Ok(())
    }

    fn request_cancel(self: &Arc<Self>) -> CancelGuard {
        if let Ok(mut state) = self.state.lock() {
            state.cancels_in_flight += 1;
        }
        self.space.notify_all();
        CancelGuard {
            queue: Arc::clone(self),
        }
    }

    fn clear_cancel(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.cancels_in_flight = state.cancels_in_flight.saturating_sub(1);
        }
        self.space.notify_all();
    }

    fn pop(&self) -> Option<TurnFrame> {
        let mut state = self.state.lock().ok()?;
        let frame = state.frames.pop_front();
        if frame.is_some() {
            drop(state);
            self.space.notify_one();
        }
        frame
    }

    fn len(&self) -> usize {
        self.state.lock().map_or(0, |state| state.frames.len())
    }

    fn set_outcome(&self, result: Result<TurnOutcome, Refused>) {
        if let Ok(mut state) = self.state.lock() {
            state.outcome = Some(result);
        }
        self.wake.notify_one();
    }

    fn outcome(&self) -> Option<Result<TurnOutcome, Refused>> {
        let state = self.state.lock().ok()?;
        state.outcome.as_ref().map(|result| match result {
            Ok(outcome) => Ok(*outcome),
            Err(error) => Err(clone_refusal(error)),
        })
    }

    fn is_stopped(&self) -> bool {
        self.state
            .lock()
            .map_or(true, |state| state.stopped || state.consumer_closed)
    }

    fn stop(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.stopped = true;
            state.consumer_closed = true;
        }
        self.entered.signal();
        self.space.notify_all();
        self.stop.notify_one();
        self.wake.notify_one();
    }
}

/// RAII guard that clears a queued cancel request when its control future
/// finishes or is dropped mid-await.
struct CancelGuard {
    queue: Arc<TurnStreamQueue>,
}

impl Drop for CancelGuard {
    fn drop(&mut self) {
        self.queue.clear_cancel();
    }
}

struct StreamFrameSink {
    queue: Arc<TurnStreamQueue>,
}

impl FrameSink for StreamFrameSink {
    fn push(&mut self, frame: TurnFrame) -> Result<(), Refused> {
        self.queue.push(frame)
    }
}

async fn run_producer(
    mut future: TurnStreamFuture,
    queue: Arc<TurnStreamQueue>,
) -> Option<Result<TurnOutcome, Refused>> {
    let stopped = async {
        loop {
            if queue.is_stopped() {
                break;
            }
            queue.stop.notified().await;
        }
    };
    tokio::select! {
        biased;
        () = stopped => None,
        result = &mut future => Some(result),
    }
}

struct ProducerGuard {
    queue: Arc<TurnStreamQueue>,
    done: bool,
}

impl Drop for ProducerGuard {
    fn drop(&mut self) {
        self.queue.entered.signal();
        if !self.done && !self.queue.is_stopped() {
            self.queue.set_outcome(Err(Refused::new(
                Refusal::Internal,
                "turn stream producer stopped unexpectedly",
            )));
        }
    }
}

fn turn_stream_closed_refusal() -> Refused {
    Refused::new(Refusal::Cancelled, "turn stream closed")
}

async fn drive_producer(queue: Arc<TurnStreamQueue>, future: TurnStreamFuture) {
    let mut guard = ProducerGuard {
        queue: Arc::clone(&queue),
        done: false,
    };
    let outcome = run_producer(future, queue).await;
    guard.done = true;
    guard
        .queue
        .set_outcome(outcome.unwrap_or_else(|| Err(turn_stream_closed_refusal())));
}

fn spawn_producer(
    queue: Arc<TurnStreamQueue>,
    future: TurnStreamFuture,
) -> Option<tokio::task::JoinHandle<()>> {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => {
            let task_handle = handle.clone();
            Some(handle.spawn_blocking(move || {
                task_handle.block_on(drive_producer(queue, future));
            }))
        }
        Err(_) => {
            std::thread::Builder::new()
                .name("agents-hub-turn-stream".to_owned())
                .spawn(move || {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .expect("build turn stream runtime");
                    let _entered = runtime.enter();
                    runtime.block_on(drive_producer(queue, future));
                })
                .expect("spawn turn stream producer");
            None
        }
    }
}

struct SignalAfterFirstPoll<F> {
    inner: F,
    entered: Arc<EnteredSignal>,
    signaled: bool,
}

impl<F: Future + Unpin> Future for SignalAfterFirstPoll<F> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let poll = Pin::new(&mut this.inner).poll(cx);
        if !this.signaled {
            this.signaled = true;
            this.entered.signal();
        }
        poll
    }
}

type TurnStreamFuture =
    Pin<Box<dyn Future<Output = Result<TurnOutcome, Refused>> + Send + 'static>>;

/// Queue-aware wrapper around the session a [`TurnStream`] drives.
///
/// `cancel` releases a producer parked on a full frame buffer by abandoning
/// overflow frames so the turn future can observe the cancellation, while
/// `steer` keeps the turn running under true backpressure without discarding
/// frames. Generic over `T: ?Sized` so the [`Session::turn_stream`] default
/// can wrap `Arc<dyn Session>` handles.
struct StreamSession<T: ?Sized> {
    inner: Arc<T>,
    queue: Arc<TurnStreamQueue>,
}

#[async_trait]
impl<T: Session + ?Sized + 'static> Session for StreamSession<T> {
    fn as_any(&self) -> &dyn std::any::Any {
        self.inner.as_any()
    }

    fn id(&self) -> SessionHandle {
        self.inner.id()
    }

    fn capabilities(&self) -> super::Capabilities {
        self.inner.capabilities()
    }

    fn resume_token(&self) -> Option<String> {
        self.inner.resume_token()
    }

    fn prompt_dispatched(&self) -> bool {
        self.inner.prompt_dispatched()
    }

    async fn advertised_models(&self) -> Result<Vec<ModelInfo>, Refused> {
        self.inner
            .advertised_models()
            .await
            .map_err(|error| error.with_default_stage(FailureStage::Catalog))
    }

    async fn current_model(&self) -> Result<Option<ModelInfo>, Refused> {
        self.inner
            .current_model()
            .await
            .map_err(|error| error.with_default_stage(FailureStage::Catalog))
    }

    async fn set_model(&self, selection: ModelSelection) -> Result<(), Refused> {
        self.inner
            .set_model(selection)
            .await
            .map_err(|error| error.with_default_stage(FailureStage::Catalog))
    }

    async fn steer(&self, prompt: String) -> Result<(), Refused> {
        self.queue.entered.wait().await;
        let mut steer = std::pin::pin!(self.inner.steer(prompt));
        if let Some(result) = poll_once(steer.as_mut()).await {
            return result.map_err(|error| error.with_default_stage(FailureStage::PromptDispatch));
        }
        steer
            .await
            .map_err(|error| error.with_default_stage(FailureStage::PromptDispatch))
    }

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        self.inner.pure_reasoning_support()
    }

    async fn attest(&self) -> Result<Attestation, Refused> {
        self.inner
            .attest()
            .await
            .map_err(|error| error.with_default_stage(FailureStage::PreludeSeal))
    }

    async fn turn(
        &self,
        request: TurnRequest,
        sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        validate_turn_request(&request)
            .map_err(|error| error.with_default_stage(FailureStage::PromptDispatch))?;
        self.inner.turn(request, sink).await.map_err(|error| {
            let stage = if error.prompt_dispatched {
                FailureStage::Stream
            } else {
                FailureStage::PromptDispatch
            };
            error.with_default_stage(stage)
        })
    }

    fn turn_stream(self: Arc<Self>, request: TurnRequest) -> TurnStream {
        TurnStream::from_arc_generic(Arc::clone(&self.inner), request)
    }

    async fn cancel(&self) -> Result<(), Refused> {
        self.queue.entered.wait().await;
        let mut cancel = std::pin::pin!(self.inner.cancel());
        if let Some(result) = poll_once(cancel.as_mut()).await {
            return result.map_err(|error| error.with_default_stage(FailureStage::Cancel));
        }
        let _guard = self.queue.request_cancel();
        cancel
            .await
            .map_err(|error| error.with_default_stage(FailureStage::Cancel))
    }

    async fn close(&self) -> Result<super::supervise::ReclaimProof, Refused> {
        self.queue.stop();
        self.inner
            .close()
            .await
            .map_err(|error| error.with_default_stage(FailureStage::Reclaim))
    }
}

/// Polls `future` once so a session's cancel or steer path can record its
/// request before the producer is released, returning the output if ready.
async fn poll_once<F: Future>(mut future: Pin<&mut F>) -> Option<F::Output> {
    std::future::poll_fn(|cx| match future.as_mut().poll(cx) {
        Poll::Ready(output) => Poll::Ready(Some(output)),
        Poll::Pending => Poll::Ready(None),
    })
    .await
}

/// Pull-based async frame stream for one turn.
///
/// Frames are delivered one at a time with [`TurnStream::next_frame`]. The turn
/// future runs on Tokio's blocking pool via `Handle::spawn_blocking` plus
/// `Handle::block_on` because the public synchronous [`FrameSink::push`]
/// contract applies bounded backpressure by blocking; a parked push must never
/// stall a runtime worker thread (including a `current_thread` runtime). The
/// producer pauses before buffering more than [`TURN_STREAM_CAPACITY`] frames,
/// so a slow consumer applies backpressure while `cancel` and `steer` still
/// make progress. When the buffer is full, a pending `cancel` releases the
/// producer and abandons overflow frames of the terminating turn so the turn
/// future can observe the request; `steer` waits for capacity instead so no
/// turn output frames are lost. The stream owns an `Arc` session handle, so
/// construction returns immediately and the producer never borrows the session
/// across threads. Dropping the stream sends a non-blocking stop signal (which
/// wakes a parked push and the producer select) and aborts the stored blocking
/// task handle, so the worker drops the in-flight turn future and its
/// cancel-safe Drop Guards without blocking the caller. Without a current Tokio
/// runtime, a dedicated thread drives the same producer future and the stop
/// signal ends it.
pub struct TurnStream {
    session: Arc<dyn Session>,
    queue: Arc<TurnStreamQueue>,
    capacity: usize,
    producer: Option<tokio::task::JoinHandle<()>>,
}

impl TurnStream {
    fn start(
        session: Arc<dyn Session>,
        queue: Arc<TurnStreamQueue>,
        future: TurnStreamFuture,
    ) -> Self {
        let producer = spawn_producer(Arc::clone(&queue), future);
        Self {
            session,
            queue,
            capacity: TURN_STREAM_CAPACITY,
            producer,
        }
    }

    /// Creates a stream that owns an `Arc` session handle and drives one turn
    /// on its producer task.
    #[must_use]
    pub fn from_arc(session: Arc<dyn Session>, request: TurnRequest) -> TurnStream {
        TurnStream::from_arc_generic(session, request)
    }

    fn from_arc_generic<T: Session + ?Sized + 'static>(
        session: Arc<T>,
        request: TurnRequest,
    ) -> TurnStream {
        let queue = Arc::new(TurnStreamQueue::new(TURN_STREAM_CAPACITY));
        let wrapped: Arc<dyn Session> = Arc::new(StreamSession {
            inner: session,
            queue: Arc::clone(&queue),
        });
        let sink_queue = Arc::clone(&queue);
        let entered = Arc::clone(&queue.entered);
        let turn_session = Arc::clone(&wrapped);
        let future = Box::pin(async move {
            let mut sink = StreamFrameSink { queue: sink_queue };
            let turn = turn_session.turn(request, &mut sink);
            SignalAfterFirstPoll {
                inner: turn,
                entered,
                signaled: false,
            }
            .await
        });
        TurnStream::start(wrapped, queue, future)
    }

    /// Returns the bounded frame buffer capacity.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Returns the number of frames currently buffered and not yet consumed.
    #[must_use]
    pub fn buffered_frames(&self) -> usize {
        self.queue.len()
    }

    /// Returns the session this stream drives.
    #[must_use]
    pub fn session(&self) -> &dyn Session {
        self.session.as_ref()
    }

    /// Returns a cloneable session handle whose `cancel` and `steer` drive the
    /// stream's queue-aware control path: a full-buffer cancel releases the
    /// producer, while a full-buffer steer preserves frames under backpressure.
    ///
    /// Use this handle for external cancellation or steering while the
    /// consumer is idle; a separately cloned raw session handle cannot signal
    /// the stream's bounded queue.
    #[must_use]
    pub fn session_arc(&self) -> Arc<dyn Session> {
        Arc::clone(&self.session)
    }

    /// Requests cancellation of the active turn.
    ///
    /// Waits asynchronously for the turn future's first poll before delegating
    /// to the session, so cancellation before the first frame still targets an
    /// active turn. A full frame buffer does not block cancellation.
    ///
    /// # Errors
    ///
    /// Returns the session's deterministic cancellation refusal.
    pub async fn cancel(&self) -> Result<(), Refused> {
        self.session.cancel().await
    }

    /// Delivers a mid-turn steering prompt to the active turn.
    ///
    /// Waits asynchronously for the turn future's first poll before delegating
    /// to the session, so steering before the first frame still targets an
    /// active turn. Steering never discards frames: while the frame buffer is
    /// full the producer stays backpressured and steering settles as the
    /// consumer drains frames, so a full buffer requires the consumer to keep
    /// calling [`TurnStream::next_frame`] (or to steer through a
    /// [`TurnStream::session_arc`] handle concurrently with draining).
    ///
    /// # Errors
    ///
    /// Returns the session's deterministic steering refusal.
    pub async fn steer(&self, prompt: String) -> Result<(), Refused> {
        self.session.steer(prompt).await
    }

    /// Returns the next frame, `Ok(None)` after a successful completion, or the
    /// turn's refusal once all buffered frames have been delivered.
    ///
    /// # Errors
    ///
    /// Returns the deterministic refusal that ended the turn.
    pub async fn next_frame(&mut self) -> Result<Option<TurnFrame>, Refused> {
        loop {
            if let Some(frame) = self.queue.pop() {
                return Ok(Some(frame));
            }
            if let Some(outcome) = self.queue.outcome() {
                return match outcome {
                    Ok(_) => Ok(None),
                    Err(error) => Err(error),
                };
            }
            if self.queue.is_stopped() {
                return Err(turn_stream_closed_refusal());
            }
            self.queue.wake.notified().await;
        }
    }

    /// Drives the turn to completion, discarding unconsumed frames, and returns
    /// its final outcome.
    ///
    /// # Errors
    ///
    /// Returns the deterministic refusal that ended the turn.
    pub async fn finish(mut self) -> Result<TurnOutcome, Refused> {
        while let Ok(Some(_)) = self.next_frame().await {}
        match self.queue.outcome() {
            Some(outcome) => outcome,
            None if self.queue.is_stopped() => Err(turn_stream_closed_refusal()),
            None => Err(Refused::from(Refusal::Internal).with_stage(FailureStage::Stream)),
        }
    }
}

impl Drop for TurnStream {
    fn drop(&mut self) {
        self.queue.stop();
        if let Some(producer) = self.producer.take() {
            producer.abort();
        }
    }
}

fn clone_refusal(error: &Refused) -> Refused {
    crate::refusal::clone_refused(error)
}

/// A concrete headless driver implementation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DriverId {
    /// Agent Client Protocol driver.
    Acp,
    /// Native Claude Code SDK driver.
    Claude,
    /// Native Codex SDK driver.
    Codex,
    /// Native DeepSeek Harness SDK driver.
    Dsh,
    /// oh-my-pi RPC PureReasoning driver.
    OmpRpc,
    /// Isolated oh-my-pi headless StructuredShot driver.
    OmpStructuredShot,
    /// Pi-compatible JSONL RPC driver.
    PiRpc,
}

impl DriverId {
    /// Returns the stable snake_case literal for this driver id.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Acp => "acp",
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Dsh => "dsh",
            Self::OmpRpc => "omp_rpc",
            Self::OmpStructuredShot => "omp_structured_shot",
            Self::PiRpc => "pi_rpc",
        }
    }
}

/// Native SDK implementations supported by the kernel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Sdk {
    /// Claude Code native SDK.
    Claude,
    /// Codex native SDK.
    Codex,
    /// DeepSeek Harness native SDK.
    Dsh,
}

impl Sdk {
    /// Returns the stable snake_case literal for this native SDK.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Dsh => "dsh",
        }
    }
}

/// A closed list of headless transports, with no PTY or TUI recipe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum Transport {
    /// Agent Client Protocol over stdio.
    Acp {
        /// Additional transport arguments.
        #[serde(default)]
        args: Vec<String>,
    },
    /// An in-process native SDK.
    NativeSdk {
        /// SDK selected for this transport.
        sdk: Sdk,
        /// Additional runtime arguments.
        #[serde(default)]
        args: Vec<String>,
    },
    /// A versioned native RPC protocol.
    Rpc {
        /// RPC protocol identifier.
        protocol: String,
        /// Additional runtime arguments.
        #[serde(default)]
        args: Vec<String>,
    },
    /// A one-shot headless JSON-lines protocol.
    Headless {
        /// Headless protocol identifier.
        protocol: String,
        /// Additional runtime arguments.
        #[serde(default)]
        args: Vec<String>,
    },
}

impl Transport {
    /// Returns the launch arguments carried by this transport variant.
    #[must_use]
    pub fn args(&self) -> &[String] {
        match self {
            Self::Acp { args }
            | Self::NativeSdk { args, .. }
            | Self::Rpc { args, .. }
            | Self::Headless { args, .. } => args,
        }
    }
}

/// Policy for binding-supplied extra launch arguments.
#[cfg(any(
    feature = "acp",
    feature = "claude",
    feature = "codex",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "omp-structured-shot",
    feature = "pi-rpc",
    test
))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExtraArgPolicy {
    /// Append extras unchanged after driver-owned sealed arguments.
    #[cfg(any(
        feature = "acp",
        feature = "codex",
        feature = "omp-rpc",
        feature = "omp-structured-shot",
        feature = "pi-rpc",
        test
    ))]
    Append,
    /// Refuse any non-empty extras because the driver has no passthrough.
    Refuse,
}

/// Validates binding extras against a driver's sealed options and policy.
#[cfg(any(
    feature = "acp",
    feature = "claude",
    feature = "codex",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "omp-structured-shot",
    feature = "pi-rpc",
    test
))]
pub(crate) fn validate_binding_extras(
    sealed_options: &[&str],
    extra_args: &[String],
    policy: ExtraArgPolicy,
) -> Result<(), Refused> {
    for extra in extra_args {
        for option in sealed_options {
            if extra
                .strip_prefix(option)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('='))
            {
                return Err(Refused {
                    code: Refusal::InvalidInput,
                    message: format!("binding argument redefines sealed option {option}"),
                    source: None,
                    prompt_dispatched: false,
                });
            }
        }
    }
    if policy == ExtraArgPolicy::Refuse && !extra_args.is_empty() {
        return Err(Refused {
            code: Refusal::Unsupported,
            message: "driver does not accept binding arguments".to_owned(),
            source: None,
            prompt_dispatched: false,
        });
    }
    Ok(())
}

/// Composes direct-launch arguments as sealed arguments followed by binding
/// extras. SDK-owned drivers use the same validation and pass only extras to
/// their SDK's argv builder where one exists.
#[cfg(any(
    feature = "acp",
    feature = "claude",
    feature = "codex",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "omp-structured-shot",
    feature = "pi-rpc",
    test
))]
pub(crate) fn compose_launch_args(
    sealed_args: &[&str],
    sealed_options: &[&str],
    extra_args: &[String],
    policy: ExtraArgPolicy,
) -> Result<Vec<String>, Refused> {
    validate_binding_extras(sealed_options, extra_args, policy)?;
    let mut args = Vec::with_capacity(sealed_args.len() + extra_args.len());
    args.extend(sealed_args.iter().map(|arg| (*arg).to_owned()));
    args.extend(extra_args.iter().cloned());
    Ok(args)
}

/// Observations produced by a driver handshake.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProbeReport {
    /// Runtime that completed the handshake.
    pub runtime: RuntimeHandle,
    /// Driver that performed the handshake.
    pub driver: DriverId,
    /// Session profile probed.
    pub profile: SessionProfile,
    /// Declared capabilities intersected with observations.
    pub negotiated: super::Capabilities,
    /// Driver support levels after probe narrowing; `negotiated` is its projection.
    pub support: super::CapabilitySupportSet,
    /// Session profiles the driver declares.
    pub supported_profiles: Vec<SessionProfile>,
    /// PureReasoning-scoped seal and attestation support levels.
    pub pure_reasoning_support: PureReasoningSupport,
    /// StructuredShot-scoped structured output support.
    pub structured_shot_support: StructuredShotSupport,
    /// Host authentication observed by the probe or handshake.
    pub host_auth: HostAuthStatus,
    /// Time spent completing the handshake.
    pub handshake: Duration,
}

impl ProbeReport {
    /// Creates one driver handshake report.
    #[must_use]
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors the locked public record"
    )]
    pub fn new(
        runtime: RuntimeHandle,
        driver: DriverId,
        profile: SessionProfile,
        negotiated: super::Capabilities,
        support: super::CapabilitySupportSet,
        supported_profiles: Vec<SessionProfile>,
        pure_reasoning_support: PureReasoningSupport,
        structured_shot_support: StructuredShotSupport,
        host_auth: HostAuthStatus,
        handshake: Duration,
    ) -> Self {
        Self {
            runtime,
            driver,
            profile,
            negotiated,
            support,
            supported_profiles,
            pure_reasoning_support,
            structured_shot_support,
            host_auth,
            handshake,
        }
    }

    /// Replaces the verified runtime handle.
    #[must_use]
    pub fn with_runtime(mut self, runtime: RuntimeHandle) -> Self {
        self.runtime = runtime;
        self
    }

    /// Replaces the driver identifier.
    #[must_use]
    pub fn with_driver(mut self, driver: DriverId) -> Self {
        self.driver = driver;
        self
    }

    /// Replaces the probed session profile.
    #[must_use]
    pub fn with_profile(mut self, profile: SessionProfile) -> Self {
        self.profile = profile;
        self
    }

    /// Replaces the negotiated capabilities.
    #[must_use]
    pub fn with_negotiated(mut self, negotiated: super::Capabilities) -> Self {
        self.negotiated = negotiated;
        self
    }

    /// Replaces the driver support levels.
    #[must_use]
    pub fn with_support(mut self, support: super::CapabilitySupportSet) -> Self {
        self.support = support;
        self
    }

    /// Replaces the supported session profiles.
    #[must_use]
    pub fn with_supported_profiles(mut self, supported_profiles: Vec<SessionProfile>) -> Self {
        self.supported_profiles = supported_profiles;
        self
    }

    /// Replaces the PureReasoning support levels.
    #[must_use]
    pub fn with_pure_reasoning_support(
        mut self,
        pure_reasoning_support: PureReasoningSupport,
    ) -> Self {
        self.pure_reasoning_support = pure_reasoning_support;
        self
    }

    /// Replaces the StructuredShot support level.
    #[must_use]
    pub fn with_structured_shot_support(
        mut self,
        structured_shot_support: StructuredShotSupport,
    ) -> Self {
        self.structured_shot_support = structured_shot_support;
        self
    }

    /// Replaces the observed host authentication status.
    #[must_use]
    pub fn with_host_auth(mut self, host_auth: HostAuthStatus) -> Self {
        self.host_auth = host_auth;
        self
    }

    /// Replaces the handshake duration.
    #[must_use]
    pub fn with_handshake(mut self, handshake: Duration) -> Self {
        self.handshake = handshake;
        self
    }
}

/// Caller-owned options used to open a driver session.
#[non_exhaustive]
pub struct SessionOptions {
    /// Execution profile admitted when the session opens.
    pub profile: SessionProfile,
    /// Optional manifest binding id selecting one binding for `profile`.
    pub binding: Option<String>,
    /// Static permission mode; agentic profiles only.
    pub permission_mode: PermissionMode,
    /// Interactive approval handler; used by [`PermissionMode::Interactive`].
    pub approval_handler: Option<Arc<dyn ApprovalHandler>>,
    /// Sandbox policy requested for the session.
    pub sandbox_policy: SandboxPolicy,
    /// Optional system or developer instructions for an agentic session.
    pub instructions: Option<String>,
    /// Optional maximum number of turns for an agentic session.
    pub max_turns: Option<u32>,
    /// Additional environment variables overlaid on the inherited caller
    /// environment. Values are never printed in `Debug`, logs, or refusals.
    pub env: Vec<(String, String)>,
    /// Working directory owned by the caller.
    pub cwd: PathBuf,
    /// Wall-clock bound for one turn when set.
    pub timeout: Option<Duration>,
    /// Optional model and provider override for an agentic or structured-shot session.
    pub model: Option<ModelSelection>,
    /// Optional reasoning effort override without a model selection.
    pub reasoning_effort: Option<String>,
    /// Optional token identifying a prior session to resume.
    pub resume: Option<String>,
    /// Opts into a persistent Pi-RPC session so `resume_token()` closes the loop.
    pub persist_session: bool,
    /// MCP servers requested for an agentic session.
    pub mcp_servers: Vec<McpServer>,
}

impl Default for SessionOptions {
    /// Creates default agentic options with an empty `cwd`, inheriting [`AgentsHub::cwd`](crate::AgentsHub::cwd) on open.
    fn default() -> Self {
        Self::new(PathBuf::new())
    }
}

impl SessionOptions {
    /// Creates default agentic options with `DenyAll`, no timeout, model, resume or MCP servers.
    #[must_use]
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        Self {
            profile: SessionProfile::Agentic,
            binding: None,
            permission_mode: PermissionMode::DenyAll,
            approval_handler: None,
            sandbox_policy: SandboxPolicy::HostDefault,
            instructions: None,
            max_turns: None,
            env: Vec::new(),
            cwd: cwd.into(),
            timeout: None,
            model: None,
            reasoning_effort: None,
            resume: None,
            persist_session: false,
            mcp_servers: Vec::new(),
        }
    }

    /// Replaces the execution profile admitted when the session opens.
    #[must_use]
    pub fn with_profile(mut self, profile: SessionProfile) -> Self {
        self.profile = profile;
        self
    }

    /// Replaces the optional manifest binding id.
    #[must_use]
    pub fn with_binding(mut self, binding: Option<String>) -> Self {
        self.binding = binding;
        self
    }

    /// Replaces the static permission mode.
    #[must_use]
    pub fn with_permission_mode(mut self, permission_mode: PermissionMode) -> Self {
        self.permission_mode = permission_mode;
        self
    }

    /// Replaces the interactive approval handler.
    #[must_use]
    pub fn with_approval_handler(
        mut self,
        approval_handler: Option<Arc<dyn ApprovalHandler>>,
    ) -> Self {
        self.approval_handler = approval_handler;
        self
    }

    /// Replaces the sandbox policy.
    #[must_use]
    pub fn with_sandbox_policy(mut self, sandbox_policy: SandboxPolicy) -> Self {
        self.sandbox_policy = sandbox_policy;
        self
    }

    /// Replaces the optional system or developer instructions.
    #[must_use]
    pub fn with_instructions(mut self, instructions: Option<String>) -> Self {
        self.instructions = instructions;
        self
    }

    /// Replaces the optional maximum number of turns.
    #[must_use]
    pub fn with_max_turns(mut self, max_turns: Option<u32>) -> Self {
        self.max_turns = max_turns;
        self
    }

    /// Replaces the per-session environment overlay.
    #[must_use]
    pub fn with_env(mut self, env: Vec<(String, String)>) -> Self {
        self.env = env;
        self
    }

    /// Replaces the working directory.
    #[must_use]
    pub fn with_cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = cwd.into();
        self
    }

    /// Replaces the overall turn timeout.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Option<Duration>) -> Self {
        self.timeout = timeout;
        self
    }

    /// Replaces the optional model selection.
    #[must_use]
    pub fn with_model(mut self, model: Option<ModelSelection>) -> Self {
        self.model = model;
        self
    }

    /// Replaces the optional reasoning effort override.
    #[must_use]
    pub fn with_reasoning_effort(mut self, reasoning_effort: Option<String>) -> Self {
        self.reasoning_effort = reasoning_effort;
        self
    }

    /// Replaces the resume token requested for the session.
    #[must_use]
    pub fn with_resume(mut self, resume: Option<String>) -> Self {
        self.resume = resume;
        self
    }

    /// Opts into a persistent Pi-RPC session instead of `--no-session`.
    #[must_use]
    pub fn with_persist_session(mut self, persist_session: bool) -> Self {
        self.persist_session = persist_session;
        self
    }

    /// Replaces the MCP servers requested for the session.
    #[must_use]
    pub fn with_mcp_servers(mut self, mcp_servers: Vec<McpServer>) -> Self {
        self.mcp_servers = mcp_servers;
        self
    }
}

impl std::fmt::Debug for SessionOptions {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let env_keys: Vec<&str> = self.env.iter().map(|(key, _)| key.as_str()).collect();
        formatter
            .debug_struct("SessionOptions")
            .field("profile", &self.profile)
            .field("binding", &self.binding)
            .field("permission_mode", &self.permission_mode)
            .field("has_approval_handler", &self.approval_handler.is_some())
            .field("sandbox_policy", &self.sandbox_policy)
            .field("has_instructions", &self.instructions.is_some())
            .field("max_turns", &self.max_turns)
            .field("env_keys", &env_keys)
            .field("cwd", &self.cwd)
            .field("timeout", &self.timeout)
            .field("model", &self.model)
            .field("reasoning_effort", &self.reasoning_effort)
            .field("persist_session", &self.persist_session)
            .finish()
    }
}

/// Validates profile, permission mode, model, resume, MCP servers and timeout
/// for hub, NSHM and direct driver opens.
///
/// # Errors
///
/// Returns `INVALID_INPUT` for misplaced or malformed options and an
/// unrepresentable timeout, and `UNSUPPORTED` when the driver does not
/// admit the requested profile or capability.
pub(crate) fn validate_admission<D: Driver + ?Sized>(
    driver: &D,
    options: &SessionOptions,
) -> Result<(), Refused> {
    if options.profile != SessionProfile::Agentic
        && (options.permission_mode == PermissionMode::AllowAll
            || options.permission_mode == PermissionMode::Interactive
            || options.instructions.is_some()
            || options.max_turns.is_some()
            || options.resume.is_some()
            || options.persist_session
            || !options.mcp_servers.is_empty())
    {
        return Err(Refusal::InvalidInput.into());
    }
    if options.profile == SessionProfile::PureReasoning && options.model.is_some() {
        return Err(Refusal::InvalidInput.into());
    }
    if let Some(effort) = options.reasoning_effort.as_deref() {
        if options
            .model
            .as_ref()
            .and_then(|model| model.reasoning_effort.as_deref())
            .is_some()
        {
            return Err(Refused::new(
                Refusal::InvalidInput,
                "reasoning_effort cannot be set on both SessionOptions and ModelSelection",
            ));
        }
        if options.profile == SessionProfile::PureReasoning {
            return Err(Refused::new(
                Refusal::InvalidInput,
                "reasoning_effort is only valid for agentic and structured_shot profiles",
            ));
        }
        if !driver.supports_reasoning_effort() {
            return Err(Refused::new(
                Refusal::Unsupported,
                "driver does not accept a reasoning effort override",
            ));
        }
        if !crate::catalog::safe_catalog_name(effort) {
            return Err(Refused::new(
                Refusal::InvalidInput,
                "reasoning_effort must be an exact catalog name",
            ));
        }
    }
    if options.timeout.is_some_and(|timeout| {
        timeout.is_zero() || std::time::Instant::now().checked_add(timeout).is_none()
    }) {
        return Err(Refusal::InvalidInput.into());
    }
    if let Some(resume) = &options.resume {
        validate_resume(resume)?;
    }
    validate_mcp_servers(&options.mcp_servers)?;
    if !options.env.is_empty() {
        crate::supervise::env::validate_overlay(&options.env)?;
    }
    if let Some(max_turns) = options.max_turns
        && max_turns == 0
    {
        return Err(Refused::new(
            Refusal::InvalidInput,
            "max_turns must be positive",
        ));
    }
    if !driver.supported_profiles().contains(&options.profile) {
        return Err(Refusal::Unsupported.into());
    }
    if options.profile == SessionProfile::Agentic
        && options.permission_mode == PermissionMode::AllowAll
        && !driver.declared().permission_policy
    {
        return Err(Refusal::Unsupported.into());
    }
    if options.permission_mode == PermissionMode::Interactive
        && !driver.declared().permission_policy
    {
        return Err(Refused::new(
            Refusal::Unsupported,
            "driver does not implement interactive permission policy",
        ));
    }
    if options.sandbox_policy != SandboxPolicy::HostDefault && !driver.supports_sandbox_policy() {
        return Err(Refused::new(
            Refusal::Unsupported,
            "driver does not enforce the requested sandbox policy",
        ));
    }
    if options.instructions.is_some() && !driver.supports_instructions() {
        return Err(Refused::new(
            Refusal::Unsupported,
            "driver does not accept session instructions",
        ));
    }
    if options.max_turns.is_some() && !driver.supports_max_turns() {
        return Err(Refused::new(
            Refusal::Unsupported,
            "driver does not enforce max_turns",
        ));
    }
    if !options.env.is_empty() && !driver.supports_session_env() {
        return Err(Refused::new(
            Refusal::Unsupported,
            "driver does not apply session environment overlays",
        ));
    }
    if options.persist_session && !driver.supports_persist_session() {
        return Err(Refused::new(
            Refusal::Unsupported,
            "driver does not support persistent sessions",
        ));
    }
    if let Some(model) = &options.model {
        if !driver.supports_model_selection() {
            return Err(Refusal::Unsupported.into());
        }
        if model.provider.is_some() && !driver.supports_model_provider() {
            return Err(Refused {
                code: Refusal::Unsupported,
                message: "driver does not accept a model provider override".to_owned(),
                source: None,
                prompt_dispatched: false,
            });
        }
        if model
            .provider
            .as_deref()
            .is_some_and(|provider| !crate::catalog::safe_catalog_name(provider))
        {
            return Err(Refused {
                code: Refusal::InvalidInput,
                message: "model provider must be an exact catalog provider id".to_owned(),
                source: None,
                prompt_dispatched: false,
            });
        }
        if model.reasoning_effort.is_some() && !driver.supports_reasoning_effort() {
            return Err(Refused::new(
                Refusal::Unsupported,
                "driver does not accept a reasoning effort override",
            ));
        }
        if model
            .reasoning_effort
            .as_deref()
            .is_some_and(|effort| !crate::catalog::safe_catalog_name(effort))
        {
            return Err(Refused::new(
                Refusal::InvalidInput,
                "model reasoning_effort must be an exact catalog name",
            ));
        }
        if model.service_tier.is_some() && !driver.supports_service_tier() {
            return Err(Refused::new(
                Refusal::Unsupported,
                "driver does not accept a service tier override",
            ));
        }
        if model
            .service_tier
            .as_deref()
            .is_some_and(|tier| !crate::catalog::safe_catalog_name(tier))
        {
            return Err(Refused::new(
                Refusal::InvalidInput,
                "model service_tier must be an exact catalog name",
            ));
        }
    }
    let support = driver.support();
    if options.resume.is_some() && support.resume != CapabilitySupport::Supported {
        return Err(Refused {
            code: Refusal::Unsupported,
            message: "driver does not implement resume".to_owned(),
            source: None,
            prompt_dispatched: false,
        });
    }
    if !options.mcp_servers.is_empty() && support.mcp_injection != CapabilitySupport::Supported {
        return Err(Refused {
            code: Refusal::Unsupported,
            message: "driver does not implement MCP injection".to_owned(),
            source: None,
            prompt_dispatched: false,
        });
    }
    Ok(())
}

/// Validates a model selection supplied to [`Session::set_model`].
pub(crate) fn validate_model_switch(selection: &ModelSelection) -> Result<(), Refused> {
    if !crate::catalog::safe_catalog_model_id(&selection.model_id) {
        return Err(Refused::new(
            Refusal::InvalidInput,
            "model_id must be an exact catalog model identifier",
        ));
    }
    for (label, value) in [
        ("provider", selection.provider.as_deref()),
        ("reasoning_effort", selection.reasoning_effort.as_deref()),
        ("service_tier", selection.service_tier.as_deref()),
    ] {
        if value.is_some_and(|value| !crate::catalog::safe_catalog_name(value)) {
            return Err(Refused::new(
                Refusal::InvalidInput,
                format!("model {label} must be an exact catalog name"),
            ));
        }
    }
    Ok(())
}

/// Whether a provider is reported by the runtime or managed by the host account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ProviderKind {
    /// A real provider reported by the runtime.
    #[default]
    Real,
    /// The host's single account-managed destination.
    HostManaged,
}

impl ProviderKind {
    /// Every provider kind in declaration order.
    pub const ALL: &'static [Self] = &[Self::Real, Self::HostManaged];

    /// Returns the stable snake_case literal for this provider kind.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Real => "real",
            Self::HostManaged => "host_managed",
        }
    }
}

/// What a host can list for a model catalog binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CatalogTier {
    /// A readable catalog is available.
    Catalog,
    /// Only the runtime's default destination is known.
    DefaultOnly,
    /// Models are advertised only inside an open session.
    SessionAdvertised,
    /// No catalog listing is available.
    Unavailable,
}

impl CatalogTier {
    /// Every catalog tier in declaration order.
    pub const ALL: &'static [Self] = &[
        Self::Catalog,
        Self::DefaultOnly,
        Self::SessionAdvertised,
        Self::Unavailable,
    ];

    /// Returns the stable snake_case literal for this tier.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Catalog => "catalog",
            Self::DefaultOnly => "default_only",
            Self::SessionAdvertised => "session_advertised",
            Self::Unavailable => "unavailable",
        }
    }
}

/// Why a host has its catalog tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CatalogReason {
    /// No catalog recipe is declared or supplied.
    NoRecipe,
    /// No registered driver serves the catalog binding.
    DriverNotRegistered,
    /// The driver does not accept the declared catalog source.
    SourceUnsupported,
    /// Discovery did not produce a verified runtime.
    RuntimeUnverified,
    /// The protocol has no listing, headless or in-session.
    ProtocolHasNoListing,
}

impl CatalogReason {
    /// Every catalog reason in declaration order.
    pub const ALL: &'static [Self] = &[
        Self::NoRecipe,
        Self::DriverNotRegistered,
        Self::SourceUnsupported,
        Self::RuntimeUnverified,
        Self::ProtocolHasNoListing,
    ];

    /// Returns the stable snake_case literal for this reason.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::NoRecipe => "no_recipe",
            Self::DriverNotRegistered => "driver_not_registered",
            Self::SourceUnsupported => "source_unsupported",
            Self::RuntimeUnverified => "runtime_unverified",
            Self::ProtocolHasNoListing => "protocol_has_no_listing",
        }
    }
}

/// Where a runtime model catalog was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CatalogSource {
    /// Codex app-server `model/list`.
    CodexModelList,
    /// omp RPC `get_available_models`.
    OmpRpcAvailableModels,
    /// kimi `provider list --json`.
    KimiProviderList,
    /// opencode `models`.
    OpencodeModels,
    /// pi RPC available models.
    PiRpcAvailableModels,
    /// dsh dumped configuration default destination.
    DshDumpConfig,
    /// A manifest-declared declarative CLI recipe.
    CliRecipe,
}

impl CatalogSource {
    /// Returns the stable snake_case literal for this catalog recipe.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::CodexModelList => "codex_model_list",
            Self::OmpRpcAvailableModels => "omp_rpc_available_models",
            Self::KimiProviderList => "kimi_provider_list",
            Self::OpencodeModels => "opencode_models",
            Self::PiRpcAvailableModels => "pi_rpc_available_models",
            Self::DshDumpConfig => "dsh_dump_config",
            Self::CliRecipe => "cli_recipe",
        }
    }

    /// Returns true when the hub executes this source without a driver.
    #[must_use]
    pub const fn is_cli(&self) -> bool {
        matches!(
            self,
            Self::KimiProviderList | Self::OpencodeModels | Self::CliRecipe
        )
    }

    /// Returns the discovery tier this source can supply when accepted.
    #[must_use]
    pub const fn tier(&self) -> CatalogTier {
        match self {
            Self::DshDumpConfig => CatalogTier::DefaultOnly,
            Self::CodexModelList
            | Self::OmpRpcAvailableModels
            | Self::KimiProviderList
            | Self::OpencodeModels
            | Self::PiRpcAvailableModels
            | Self::CliRecipe => CatalogTier::Catalog,
        }
    }
}

/// One provider and the models it serves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ProviderInfo {
    /// Provider identifier as reported by the runtime.
    pub id: String,
    /// Models served by this provider.
    pub models: Vec<ModelInfo>,
    /// Whether this is a real runtime provider or a host-managed destination.
    #[serde(default)]
    pub kind: ProviderKind,
    /// Human-readable provider name.
    #[serde(default)]
    pub display_name: Option<String>,
    /// Provider type as reported by the runtime.
    #[serde(default)]
    pub provider_type: Option<String>,
    /// Upstream base URL reported for this provider.
    #[serde(default)]
    pub base_url: Option<String>,
    /// Whether the runtime marks this provider as default.
    #[serde(default)]
    pub is_default: bool,
    /// Whether the consumer may override this provider's destination fields.
    #[serde(default)]
    pub can_edit: bool,
}

impl ProviderInfo {
    /// Constant provider id for a host-managed destination.
    pub const HOST_MANAGED_ID: &'static str = "host_managed";

    /// Creates one real provider and its models.
    #[must_use]
    pub fn new(id: impl Into<String>, models: Vec<ModelInfo>) -> Self {
        Self {
            id: id.into(),
            models,
            kind: ProviderKind::Real,
            display_name: None,
            provider_type: None,
            base_url: None,
            is_default: false,
            can_edit: false,
        }
    }

    /// Creates the single host-managed destination for an account-managed list.
    #[must_use]
    pub fn host_managed(models: Vec<ModelInfo>) -> Self {
        Self {
            id: Self::HOST_MANAGED_ID.to_owned(),
            models,
            kind: ProviderKind::HostManaged,
            display_name: None,
            provider_type: None,
            base_url: None,
            is_default: false,
            can_edit: false,
        }
    }

    /// Replaces the provider kind.
    #[must_use]
    pub fn with_kind(mut self, kind: ProviderKind) -> Self {
        self.kind = kind;
        if kind == ProviderKind::HostManaged {
            self.is_default = false;
            self.can_edit = false;
        }
        self
    }

    /// Replaces the provider display name.
    #[must_use]
    pub fn with_display_name(mut self, display_name: Option<String>) -> Self {
        self.display_name = display_name;
        self
    }

    /// Replaces the provider type.
    #[must_use]
    pub fn with_provider_type(mut self, provider_type: Option<String>) -> Self {
        self.provider_type = provider_type;
        self
    }

    /// Replaces the provider base URL.
    #[must_use]
    pub fn with_base_url(mut self, base_url: Option<String>) -> Self {
        self.base_url = base_url;
        self
    }

    /// Replaces whether the provider is the runtime default.
    #[must_use]
    pub fn with_is_default(mut self, is_default: bool) -> Self {
        self.is_default = is_default && self.kind == ProviderKind::Real;
        self
    }

    /// Replaces whether the consumer may override this provider.
    #[must_use]
    pub fn with_can_edit(mut self, can_edit: bool) -> Self {
        self.can_edit = can_edit && self.kind == ProviderKind::Real;
        self
    }
}

/// One model a runtime reports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ModelInfo {
    /// Exact model identifier.
    pub model_id: String,
    /// Provider that advertises this model; absent when the runtime omits it.
    #[serde(default)]
    pub provider: Option<String>,
    /// API protocol identifier; absent when the runtime owns it.
    pub api: Option<String>,
    /// Upstream base URL; absent when the runtime owns it.
    pub base_url: Option<String>,
    /// Human-readable model name.
    #[serde(default)]
    pub display_name: Option<String>,
    /// Model description.
    #[serde(default)]
    pub description: Option<String>,
    /// Whether the runtime marks this model as default.
    #[serde(default)]
    pub is_default: bool,
    /// Context window size in tokens.
    #[serde(default)]
    pub context_window: Option<u64>,
    /// Maximum output tokens.
    #[serde(default)]
    pub max_output_tokens: Option<u64>,
    /// Model capability labels.
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Accepted input modalities.
    #[serde(default)]
    pub input_modalities: Vec<String>,
    /// Supported reasoning efforts.
    #[serde(default)]
    pub reasoning_efforts: Vec<String>,
    /// Default reasoning effort.
    #[serde(default)]
    pub default_reasoning_effort: Option<String>,
    /// Service tiers reported for the model.
    #[serde(default)]
    pub service_tiers: Vec<String>,
    /// Upgrade target reported for the model.
    #[serde(default)]
    pub upgrade: Option<String>,
}

impl ModelInfo {
    /// Creates one runtime model entry.
    #[must_use]
    pub fn new(model_id: impl Into<String>, api: Option<String>, base_url: Option<String>) -> Self {
        Self {
            model_id: model_id.into(),
            provider: None,
            api,
            base_url,
            display_name: None,
            description: None,
            is_default: false,
            context_window: None,
            max_output_tokens: None,
            capabilities: Vec::new(),
            input_modalities: Vec::new(),
            reasoning_efforts: Vec::new(),
            default_reasoning_effort: None,
            service_tiers: Vec::new(),
            upgrade: None,
        }
    }

    /// Replaces the provider that advertises this model.
    #[must_use]
    pub fn with_provider(mut self, provider: Option<String>) -> Self {
        self.provider = provider;
        self
    }

    /// Replaces the model display name.
    #[must_use]
    pub fn with_display_name(mut self, display_name: Option<String>) -> Self {
        self.display_name = display_name;
        self
    }

    /// Replaces the model description.
    #[must_use]
    pub fn with_description(mut self, description: Option<String>) -> Self {
        self.description = description;
        self
    }

    /// Replaces whether the model is the runtime default.
    #[must_use]
    pub fn with_is_default(mut self, is_default: bool) -> Self {
        self.is_default = is_default;
        self
    }

    /// Replaces the context window size.
    #[must_use]
    pub fn with_context_window(mut self, context_window: Option<u64>) -> Self {
        self.context_window = context_window;
        self
    }

    /// Replaces the maximum output token count.
    #[must_use]
    pub fn with_max_output_tokens(mut self, max_output_tokens: Option<u64>) -> Self {
        self.max_output_tokens = max_output_tokens;
        self
    }

    /// Replaces the capability labels.
    #[must_use]
    pub fn with_capabilities(mut self, capabilities: Vec<String>) -> Self {
        self.capabilities = capabilities;
        self
    }

    /// Replaces the accepted input modalities.
    #[must_use]
    pub fn with_input_modalities(mut self, input_modalities: Vec<String>) -> Self {
        self.input_modalities = input_modalities;
        self
    }

    /// Replaces the supported reasoning efforts.
    #[must_use]
    pub fn with_reasoning_efforts(mut self, reasoning_efforts: Vec<String>) -> Self {
        self.reasoning_efforts = reasoning_efforts;
        self
    }

    /// Replaces the default reasoning effort.
    #[must_use]
    pub fn with_default_reasoning_effort(
        mut self,
        default_reasoning_effort: Option<String>,
    ) -> Self {
        self.default_reasoning_effort = default_reasoning_effort;
        self
    }

    /// Replaces the service tiers.
    #[must_use]
    pub fn with_service_tiers(mut self, service_tiers: Vec<String>) -> Self {
        self.service_tiers = service_tiers;
        self
    }

    /// Replaces the upgrade target.
    #[must_use]
    pub fn with_upgrade(mut self, upgrade: Option<String>) -> Self {
        self.upgrade = upgrade;
        self
    }
}

/// A read-only provider/model catalog for one runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ModelCatalog {
    /// Providers in runtime order.
    pub providers: Vec<ProviderInfo>,
    /// Where the catalog was read from.
    pub source: CatalogSource,
    /// Whether the consumer may supply provider / API / base URL overrides.
    pub customizable: bool,
    /// Why the catalog is read-only; always `None` when `customizable` is true.
    pub readonly_reason: Option<String>,
    /// Harness entry identifier this catalog belongs to.
    #[serde(default)]
    pub harness_id: String,
    /// Runtime default provider identifier.
    #[serde(default)]
    pub default_provider: Option<String>,
    /// Runtime default model identifier.
    #[serde(default)]
    pub default_model: Option<String>,
    /// Count of providers and models removed by sanitization.
    #[serde(default)]
    pub dropped_count: usize,
}

fn grant_provider_permissions(
    mut providers: Vec<ProviderInfo>,
    customizable: bool,
) -> Vec<ProviderInfo> {
    for provider in &mut providers {
        provider.can_edit = customizable && provider.kind == ProviderKind::Real;
        if provider.kind == ProviderKind::HostManaged {
            provider.is_default = false;
        }
    }
    providers
}

impl ModelCatalog {
    /// Creates a complete runtime catalog.
    #[must_use]
    pub fn new(
        providers: Vec<ProviderInfo>,
        source: CatalogSource,
        customizable: bool,
        readonly_reason: Option<String>,
    ) -> Self {
        Self {
            providers: grant_provider_permissions(providers, customizable),
            source,
            customizable,
            readonly_reason,
            harness_id: String::new(),
            default_provider: None,
            default_model: None,
            dropped_count: 0,
        }
    }

    /// Removes providers and models that cross the kernel's credential/host-detail boundary.
    #[must_use]
    pub fn sanitized(self) -> Self {
        crate::catalog::sanitize_catalog(self)
    }

    /// Builds a catalog whose destination fields cannot be overridden.
    #[must_use]
    pub fn readonly(source: CatalogSource, providers: Vec<ProviderInfo>, reason: &str) -> Self {
        Self {
            providers: grant_provider_permissions(providers, false),
            source,
            customizable: false,
            readonly_reason: Some(reason.to_owned()),
            harness_id: String::new(),
            default_provider: None,
            default_model: None,
            dropped_count: 0,
        }
    }

    /// Builds a catalog whose destination fields the consumer may override.
    #[must_use]
    pub fn customizable(source: CatalogSource, providers: Vec<ProviderInfo>) -> Self {
        Self {
            providers: grant_provider_permissions(providers, true),
            source,
            customizable: true,
            readonly_reason: None,
            harness_id: String::new(),
            default_provider: None,
            default_model: None,
            dropped_count: 0,
        }
    }

    /// Replaces the harness entry identifier.
    #[must_use]
    pub fn with_harness_id(mut self, harness_id: impl Into<String>) -> Self {
        self.harness_id = harness_id.into();
        self
    }

    /// Replaces the default provider identifier.
    #[must_use]
    pub fn with_default_provider(mut self, default_provider: Option<String>) -> Self {
        self.default_provider = default_provider;
        self
    }

    /// Replaces the default model identifier.
    #[must_use]
    pub fn with_default_model(mut self, default_model: Option<String>) -> Self {
        self.default_model = default_model;
        self
    }

    /// Replaces the sanitizer dropped count.
    #[must_use]
    pub fn with_dropped_count(mut self, dropped_count: usize) -> Self {
        self.dropped_count = dropped_count;
        self
    }
}

/// Values `ModelCatalog::readonly_reason` takes.
pub mod readonly_reason {
    /// The runtime owns every destination field (codex).
    pub const RUNTIME_MANAGED_DESTINATION: &str = "runtime_managed_destination";
    /// The host account manages the single destination.
    pub const HOST_MANAGED_DESTINATION: &str = "host_managed_destination";
}

/// A headless driver that probes and opens verified runtimes.
#[async_trait]
pub trait Driver: Send + Sync {
    /// Returns the concrete driver identifier.
    fn id(&self) -> DriverId;
    /// Returns the transport variant served by this driver.
    fn transport(&self) -> Transport;
    /// Returns capabilities proven before any session is opened.
    fn declared(&self) -> super::Capabilities;
    /// Returns honest support levels for every capability.
    fn support(&self) -> super::CapabilitySupportSet {
        super::CapabilitySupportSet::from_capabilities(self.declared())
    }
    /// Returns the session profiles this driver admits, in `SessionProfile::ALL` order.
    ///
    /// Profile selection and admission query this method rather than comparing
    /// `required_capabilities()` alone; the default derivation also requires
    /// `pure_reasoning_support().is_supported()` for `PureReasoning` and
    /// `structured_shot_support().is_supported()` for `StructuredShot`.
    fn supported_profiles(&self) -> Vec<SessionProfile> {
        let declared = self.declared();
        SessionProfile::ALL
            .iter()
            .copied()
            .filter(|profile| match profile {
                SessionProfile::Agentic => declared.covers(SessionProfile::agentic_capabilities()),
                SessionProfile::PureReasoning => {
                    declared.covers(PureReasoning::required_capabilities())
                        && self.pure_reasoning_support().is_supported()
                }
                SessionProfile::StructuredShot => {
                    declared.covers(StructuredShotTask::required_capabilities())
                        && self.structured_shot_support().is_supported()
                }
            })
            .collect()
    }
    /// Returns PureReasoning-scoped seal and attestation support levels.
    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported)
    }
    /// Returns StructuredShot-scoped structured output support.
    fn structured_shot_support(&self) -> StructuredShotSupport {
        StructuredShotSupport::all(CapabilitySupport::ProtocolUnsupported)
    }
    /// Performs a handshake for one execution profile without sending a model prompt.
    ///
    /// # Errors
    ///
    /// Returns a deterministic refusal when probing fails.
    async fn probe(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        profile: SessionProfile,
    ) -> Result<ProbeReport, Refused>;
    /// Performs a handshake for the named binding when given, otherwise [`Driver::probe`].
    ///
    /// # Errors
    ///
    /// Returns a deterministic refusal when probing fails.
    async fn probe_binding(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        profile: SessionProfile,
        binding_id: Option<&str>,
    ) -> Result<ProbeReport, Refused> {
        let _ = binding_id;
        self.probe(runtime, registry, profile).await
    }
    /// Returns whether this driver can read a catalog from `source`.
    fn supports_catalog(&self, source: CatalogSource) -> bool {
        let _ = source;
        false
    }
    /// Returns whether an open session advertises a model list.
    fn advertises_session_models(&self) -> bool {
        false
    }
    /// Returns whether the protocol has no listing, headless or in-session.
    fn protocol_has_no_listing(&self) -> bool {
        false
    }
    /// Returns whether the driver accepts a per-session model override.
    fn supports_model_selection(&self) -> bool {
        false
    }
    /// Returns whether the driver can carry an exact catalog provider override.
    fn supports_model_provider(&self) -> bool {
        false
    }
    /// Returns whether the driver accepts a reasoning effort override.
    fn supports_reasoning_effort(&self) -> bool {
        false
    }
    /// Returns whether the driver accepts a service tier override.
    fn supports_service_tier(&self) -> bool {
        false
    }
    /// Returns whether the driver accepts multimodal content blocks natively.
    fn supports_multimodal(&self) -> bool {
        false
    }
    /// Returns whether the driver can steer an active turn mid-flight.
    fn supports_steering(&self) -> bool {
        false
    }
    /// Returns whether the driver enforces a non-default [`SandboxPolicy`].
    fn supports_sandbox_policy(&self) -> bool {
        false
    }
    /// Returns whether the driver accepts [`SessionOptions::instructions`] natively.
    fn supports_instructions(&self) -> bool {
        false
    }
    /// Returns whether the driver honors [`SessionOptions::persist_session`].
    fn supports_persist_session(&self) -> bool {
        false
    }
    /// Returns whether the driver enforces [`SessionOptions::max_turns`] natively.
    fn supports_max_turns(&self) -> bool {
        false
    }
    /// Returns whether the driver applies [`SessionOptions::env`] to spawned processes.
    fn supports_session_env(&self) -> bool {
        false
    }
    /// Returns whether an open session can switch models in place via
    /// [`Session::set_model`].
    fn supports_set_model(&self) -> bool {
        false
    }
    /// Returns whether the driver routes permission requests to an interactive
    /// [`ApprovalHandler`] under [`PermissionMode::Interactive`].
    fn supports_interactive_approval(&self) -> bool {
        self.declared().permission_policy
    }
    /// Lists the models a runtime reports, without sending a prompt.
    ///
    /// Implementations should sanitize any external harness data in the returned
    /// catalog, for example by calling [`ModelCatalog::sanitized`]. The hub
    /// sanitizes the final catalog at its boundary as defense in depth.
    ///
    /// # Errors
    ///
    /// Returns `UNSUPPORTED` when the driver cannot read a catalog headlessly.
    async fn list_models(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
    ) -> Result<ModelCatalog, Refused> {
        let _ = (runtime, registry);
        Err(Refused::from(Refusal::Unsupported).with_stage(FailureStage::Catalog))
    }
    /// Opens a session for a verified runtime after shared admission.
    ///
    /// Implementations must validate the options before spawning and apply
    /// the session timeout through the shared admission and timeout wrapper.
    ///
    /// # Errors
    ///
    /// Returns a deterministic refusal when admission fails or the session
    /// cannot be opened.
    async fn open(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused>;

    /// Opens the raw session without shared admission or timeout wrapping.
    ///
    /// Internal seam for the hub and built-in drivers. Custom drivers normally
    /// keep the default, which delegates to [`Driver::open`].
    ///
    /// # Errors
    ///
    /// Returns a deterministic refusal when the session cannot be opened.
    #[doc(hidden)]
    async fn open_unbounded(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        self.open(runtime, registry, options).await
    }
}

tokio::task_local! {
    static HUB_OPEN: ();
}

/// Runs a hub open so custom [`open_bounded`] drivers return the raw session
/// and the hub applies the single bounded wrapper.
pub(crate) async fn hub_open<F: Future>(future: F) -> F::Output {
    HUB_OPEN.scope((), future).await
}

/// Admits options, applies the shared timeout and wraps the returned session.
///
/// Custom [`Driver`] implementations can use this helper from their [`Driver::open`].
/// When the hub opens the session it owns the single bounded wrapper, so this
/// helper returns the raw session instead.
///
/// # Errors
///
/// Returns the admission refusal or the raw open refusal.
pub async fn open_bounded<D, F, Fut>(
    driver: &D,
    options: SessionOptions,
    raw: F,
) -> Result<Box<dyn Session>, Refused>
where
    D: Driver + ?Sized,
    F: FnOnce(SessionOptions) -> Fut,
    Fut: Future<Output = Result<Box<dyn Session>, Refused>>,
{
    if HUB_OPEN.try_with(|()| ()).is_ok() {
        return raw(options)
            .await
            .map_err(|error| error.with_default_stage(FailureStage::SessionNew));
    }
    let timeout = admit(driver, &options)?;
    let session = raw(options)
        .await
        .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?;
    Ok(bound_session(session, timeout))
}

/// Validates options and returns the session timeout to apply.
pub(crate) fn admit<D: Driver + ?Sized>(
    driver: &D,
    options: &SessionOptions,
) -> Result<Option<Duration>, Refused> {
    validate_admission(driver, options)
        .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?;
    Ok(options.timeout)
}

/// Wraps a driver session with the single shared timeout.
pub(crate) fn bound_session(
    session: Box<dyn Session>,
    timeout: Option<Duration>,
) -> Box<dyn Session> {
    Box::new(crate::hub::BoundedSession::new(session, timeout))
}

/// A live headless session owned by one driver.
#[async_trait]
pub trait Session: Send + Sync {
    /// Returns this session as a type-erased value for opt-in observation seams.
    fn as_any(&self) -> &dyn std::any::Any {
        &()
    }

    /// Returns this session's opaque handle.
    fn id(&self) -> SessionHandle;
    /// Returns declared capabilities intersected with observed capabilities.
    fn capabilities(&self) -> super::Capabilities;
    /// Returns the native session identifier needed to resume this session.
    ///
    /// Returns `None` when the driver does not expose a resumable identifier.
    fn resume_token(&self) -> Option<String> {
        None
    }
    /// Returns whether the active or most recent turn wrote or sent prompt
    /// bytes to the runtime.
    ///
    /// Timeout wrappers use this to keep `prompt_dispatched` exact: `true`
    /// only after the driver entered its prompt write/send stage.
    fn prompt_dispatched(&self) -> bool {
        false
    }
    /// Returns models advertised by an open session.
    ///
    /// # Errors
    ///
    /// Returns the session's deterministic refusal when the protocol read fails.
    async fn advertised_models(&self) -> Result<Vec<ModelInfo>, Refused> {
        Ok(Vec::new())
    }
    /// Returns the model currently selected by an open session.
    ///
    /// # Errors
    ///
    /// Returns the session's deterministic refusal when the protocol read fails.
    async fn current_model(&self) -> Result<Option<ModelInfo>, Refused> {
        Ok(None)
    }
    /// Switches the model of an open session in place.
    ///
    /// ACP switches by exact `model_id` and treats `provider` as optional
    /// catalog-selection metadata; Codex stores the selection for the next
    /// turn; Pi-RPC requires `provider` alongside `model_id`. Other drivers
    /// return `UNSUPPORTED`.
    ///
    /// # Errors
    ///
    /// Returns `UNSUPPORTED` when the session cannot switch models in place,
    /// or a deterministic refusal when the switch is rejected.
    async fn set_model(&self, selection: ModelSelection) -> Result<(), Refused> {
        let _ = selection;
        Err(Refused::from(Refusal::Unsupported).with_stage(FailureStage::Catalog))
    }
    /// Delivers a mid-turn steering prompt to the active turn.
    ///
    /// # Errors
    ///
    /// Returns `UNSUPPORTED` when the session cannot steer an active turn.
    async fn steer(&self, prompt: String) -> Result<(), Refused> {
        let _ = prompt;
        Err(Refused::from(Refusal::Unsupported).with_stage(FailureStage::PromptDispatch))
    }
    /// Returns PureReasoning-scoped seal and attestation support levels.
    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported)
    }
    /// Collects prelude evidence without sending a prompt.
    ///
    /// # Errors
    ///
    /// Returns `UNSUPPORTED` when required capabilities are false, or another
    /// deterministic refusal when attestation cannot be collected.
    async fn attest(&self) -> Result<Attestation, Refused>;
    /// Streams one turn and resolves with exactly one outcome.
    ///
    /// # Errors
    ///
    /// Returns a deterministic refusal when the turn fails before completion.
    async fn turn(
        &self,
        request: TurnRequest,
        sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused>;
    /// Streams one turn through an async pull-based [`TurnStream`].
    ///
    /// Additive convenience over [`Session::turn`]: callable on a concrete
    /// `Arc<Self>` handle and on `Arc<dyn Session>` trait objects. A
    /// `Box<dyn Session>` converts with `Arc::from(boxed)` or by calling
    /// `turn_stream` on the boxed handle directly. Frames are consumed with
    /// [`TurnStream::next_frame`] and the outcome with [`TurnStream::finish`].
    /// The stream owns an `Arc` handle so its producer never borrows the
    /// session across threads.
    #[must_use]
    fn turn_stream(self: Arc<Self>, request: TurnRequest) -> TurnStream
    where
        Self: 'static,
    {
        TurnStream::from_arc_generic(self, request)
    }
    /// Requests protocol-level cancellation and waits for the turn to settle.
    ///
    /// # Errors
    ///
    /// Returns a deterministic refusal when cancellation cannot be confirmed.
    async fn cancel(&self) -> Result<(), Refused>;
    /// Shuts down the protocol after the process tree has been reclaimed.
    ///
    /// # Errors
    ///
    /// Returns a deterministic refusal when protocol shutdown fails.
    async fn close(&self) -> Result<super::supervise::ReclaimProof, Refused>;
}

#[async_trait]
impl<T: Session + ?Sized> Session for Box<T> {
    fn as_any(&self) -> &dyn std::any::Any {
        (**self).as_any()
    }

    fn id(&self) -> SessionHandle {
        (**self).id()
    }

    fn capabilities(&self) -> super::Capabilities {
        (**self).capabilities()
    }

    fn resume_token(&self) -> Option<String> {
        (**self).resume_token()
    }

    fn prompt_dispatched(&self) -> bool {
        (**self).prompt_dispatched()
    }

    async fn advertised_models(&self) -> Result<Vec<ModelInfo>, Refused> {
        (**self).advertised_models().await
    }

    async fn current_model(&self) -> Result<Option<ModelInfo>, Refused> {
        (**self).current_model().await
    }

    async fn set_model(&self, selection: ModelSelection) -> Result<(), Refused> {
        (**self).set_model(selection).await
    }

    async fn steer(&self, prompt: String) -> Result<(), Refused> {
        (**self).steer(prompt).await
    }

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        (**self).pure_reasoning_support()
    }

    async fn attest(&self) -> Result<Attestation, Refused> {
        (**self).attest().await
    }

    async fn turn(
        &self,
        request: TurnRequest,
        sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        (**self).turn(request, sink).await
    }

    async fn cancel(&self) -> Result<(), Refused> {
        (**self).cancel().await
    }

    async fn close(&self) -> Result<super::supervise::ReclaimProof, Refused> {
        (**self).close().await
    }
}

impl dyn Session {
    /// Streams one turn through an async pull-based [`TurnStream`] from a boxed
    /// trait-object session handle.
    ///
    /// Equivalent to `Arc::from(boxed).turn_stream(request)`.
    #[must_use]
    pub fn turn_stream(self: Box<Self>, request: TurnRequest) -> TurnStream {
        let session: Arc<dyn Session> = Arc::from(self);
        TurnStream::from_arc(session, request)
    }
}

#[async_trait]
impl<T: Session + ?Sized> Session for Arc<T> {
    fn as_any(&self) -> &dyn std::any::Any {
        (**self).as_any()
    }

    fn id(&self) -> SessionHandle {
        (**self).id()
    }

    fn capabilities(&self) -> super::Capabilities {
        (**self).capabilities()
    }

    fn resume_token(&self) -> Option<String> {
        (**self).resume_token()
    }

    fn prompt_dispatched(&self) -> bool {
        (**self).prompt_dispatched()
    }

    async fn advertised_models(&self) -> Result<Vec<ModelInfo>, Refused> {
        (**self).advertised_models().await
    }

    async fn current_model(&self) -> Result<Option<ModelInfo>, Refused> {
        (**self).current_model().await
    }

    async fn set_model(&self, selection: ModelSelection) -> Result<(), Refused> {
        (**self).set_model(selection).await
    }

    async fn steer(&self, prompt: String) -> Result<(), Refused> {
        (**self).steer(prompt).await
    }

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        (**self).pure_reasoning_support()
    }

    async fn attest(&self) -> Result<Attestation, Refused> {
        (**self).attest().await
    }

    async fn turn(
        &self,
        request: TurnRequest,
        sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        (**self).turn(request, sink).await
    }

    async fn cancel(&self) -> Result<(), Refused> {
        (**self).cancel().await
    }

    async fn close(&self) -> Result<super::supervise::ReclaimProof, Refused> {
        (**self).close().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct StubDriver;

    #[async_trait]
    impl Driver for StubDriver {
        fn id(&self) -> DriverId {
            DriverId::Acp
        }

        fn transport(&self) -> Transport {
            Transport::Acp { args: Vec::new() }
        }

        fn declared(&self) -> super::super::Capabilities {
            super::super::Capabilities::default()
        }

        async fn probe(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _profile: SessionProfile,
        ) -> Result<ProbeReport, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn open(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _options: SessionOptions,
        ) -> Result<Box<dyn Session>, Refused> {
            Err(Refusal::Unsupported.into())
        }
    }

    #[test]
    fn compose_launch_args_keeps_sealed_order_and_refuses_sealed_redefinitions() {
        let sealed = ["--mode", "rpc", "--no-session"];
        let options = ["--mode", "--no-session"];
        let extras = vec!["--extra".to_owned(), "value".to_owned()];
        assert_eq!(
            compose_launch_args(&sealed, &options, &extras, ExtraArgPolicy::Append)
                .expect("append extras"),
            vec![
                "--mode".to_owned(),
                "rpc".to_owned(),
                "--no-session".to_owned(),
                "--extra".to_owned(),
                "value".to_owned(),
            ]
        );
        for collision in ["--mode", "--mode=rpc", "--no-session=true"] {
            let error = compose_launch_args(
                &sealed,
                &options,
                &[collision.to_owned()],
                ExtraArgPolicy::Append,
            )
            .expect_err("sealed option must be refused");
            assert_eq!(error.code, Refusal::InvalidInput);
        }
        let refused = compose_launch_args(
            &sealed,
            &options,
            &["--extra".to_owned()],
            ExtraArgPolicy::Refuse,
        )
        .expect_err("refuse policy rejects extras");
        assert_eq!(refused.code, Refusal::Unsupported);
        let collision = compose_launch_args(
            &sealed,
            &options,
            &["--mode=json".to_owned()],
            ExtraArgPolicy::Refuse,
        )
        .expect_err("refuse policy still refuses sealed collisions as invalid input");
        assert_eq!(collision.code, Refusal::InvalidInput);
    }

    struct ProfileStub {
        declared: super::super::Capabilities,
        pure_reasoning: PureReasoningSupport,
        structured_shot: StructuredShotSupport,
        model_selection: bool,
        model_provider: bool,
        reasoning_effort: bool,
        service_tier: bool,
        persist_session: bool,
    }

    impl Default for ProfileStub {
        fn default() -> Self {
            Self {
                declared: super::super::Capabilities {
                    streaming: true,
                    cancel: true,
                    ..super::super::Capabilities::default()
                },
                pure_reasoning: PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported),
                structured_shot: StructuredShotSupport::all(CapabilitySupport::ProtocolUnsupported),
                model_selection: true,
                model_provider: false,
                reasoning_effort: false,
                service_tier: false,
                persist_session: false,
            }
        }
    }

    #[async_trait]
    impl Driver for ProfileStub {
        fn id(&self) -> DriverId {
            DriverId::Acp
        }

        fn transport(&self) -> Transport {
            Transport::Acp { args: Vec::new() }
        }

        fn declared(&self) -> super::super::Capabilities {
            self.declared
        }

        fn pure_reasoning_support(&self) -> PureReasoningSupport {
            self.pure_reasoning
        }

        fn structured_shot_support(&self) -> StructuredShotSupport {
            self.structured_shot
        }

        fn supports_model_selection(&self) -> bool {
            self.model_selection
        }

        fn supports_model_provider(&self) -> bool {
            self.model_provider
        }

        fn supports_reasoning_effort(&self) -> bool {
            self.reasoning_effort
        }

        fn supports_service_tier(&self) -> bool {
            self.service_tier
        }

        fn supports_persist_session(&self) -> bool {
            self.persist_session
        }

        async fn probe(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _profile: SessionProfile,
        ) -> Result<ProbeReport, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn open(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _options: SessionOptions,
        ) -> Result<Box<dyn Session>, Refused> {
            Err(Refusal::Unsupported.into())
        }
    }

    #[test]
    fn validate_admission_persist_session_requires_driver_support() {
        let base = ProfileStub::default();
        let persistent = SessionOptions::new(".").with_persist_session(true);
        assert_eq!(
            validate_admission(&base, &persistent)
                .expect_err("unsupported driver refuses persist_session")
                .code,
            Refusal::Unsupported
        );
        let capable = ProfileStub {
            persist_session: true,
            ..base
        };
        assert!(validate_admission(&capable, &persistent).is_ok());
        let non_agentic = SessionOptions::new(".")
            .with_profile(SessionProfile::PureReasoning)
            .with_persist_session(true);
        assert_eq!(
            validate_admission(&base, &non_agentic)
                .expect_err("non-Agentic persist_session stays INVALID_INPUT")
                .code,
            Refusal::InvalidInput
        );
    }

    #[test]
    fn model_provider_requires_a_capable_driver_and_an_exact_catalog_id() {
        let base = ProfileStub::default();
        let selected = SessionOptions::new(".").with_model(Some(
            ModelSelection::new("model-1").with_provider(Some("openai".to_owned())),
        ));
        assert_eq!(
            validate_admission(&base, &selected)
                .expect_err("provider cannot be ignored")
                .code,
            Refusal::Unsupported
        );

        let capable = ProfileStub {
            model_provider: true,
            ..base
        };
        assert!(validate_admission(&capable, &selected).is_ok());
        let invalid = SessionOptions::new(".").with_model(Some(
            ModelSelection::new("model-1").with_provider(Some("bad provider".to_owned())),
        ));
        assert_eq!(
            validate_admission(&capable, &invalid)
                .expect_err("invalid provider id")
                .code,
            Refusal::InvalidInput
        );
    }

    #[test]
    fn reasoning_effort_and_service_tier_require_capability_and_safe_values() {
        let base = ProfileStub::default();
        let effort = SessionOptions::new(".").with_model(Some(
            ModelSelection::new("model-1").with_reasoning_effort(Some("high".to_owned())),
        ));
        assert_eq!(
            validate_admission(&base, &effort)
                .expect_err("unsupported reasoning effort")
                .code,
            Refusal::Unsupported
        );
        let tier = SessionOptions::new(".").with_model(Some(
            ModelSelection::new("model-1").with_service_tier(Some("priority".to_owned())),
        ));
        assert_eq!(
            validate_admission(&base, &tier)
                .expect_err("unsupported service tier")
                .code,
            Refusal::Unsupported
        );
        let capable = ProfileStub {
            reasoning_effort: true,
            service_tier: true,
            ..base
        };
        assert!(validate_admission(&capable, &effort).is_ok());
        assert!(validate_admission(&capable, &tier).is_ok());
        for level in ["off", "none", "low"] {
            let option = SessionOptions::new(".").with_model(Some(
                ModelSelection::new("model-1").with_reasoning_effort(Some(level.to_owned())),
            ));
            assert!(
                validate_admission(&capable, &option).is_ok(),
                "reasoning effort {level} must be admitted"
            );
        }
        let bad_effort = SessionOptions::new(".").with_model(Some(
            ModelSelection::new("model-1").with_reasoning_effort(Some("bad effort".to_owned())),
        ));
        assert_eq!(
            validate_admission(&capable, &bad_effort)
                .expect_err("invalid reasoning effort")
                .code,
            Refusal::InvalidInput
        );
        let bad_tier = SessionOptions::new(".").with_model(Some(
            ModelSelection::new("model-1").with_service_tier(Some("../tier".to_owned())),
        ));
        assert_eq!(
            validate_admission(&capable, &bad_tier)
                .expect_err("invalid service tier")
                .code,
            Refusal::InvalidInput
        );
        let pure = ProfileStub {
            pure_reasoning: PureReasoningSupport::all(CapabilitySupport::Supported),
            ..capable
        };
        let pure_model = SessionOptions::new(".")
            .with_profile(SessionProfile::PureReasoning)
            .with_model(Some(ModelSelection::new("model-1")));
        assert_eq!(
            validate_admission(&pure, &pure_model)
                .expect_err("PureReasoning rejects model selection")
                .code,
            Refusal::InvalidInput
        );
    }

    #[test]
    fn session_option_reasoning_effort_requires_capability_safe_value_and_no_conflict() {
        let base = ProfileStub::default();
        let standalone = SessionOptions::new(".").with_reasoning_effort(Some("high".to_owned()));
        assert_eq!(
            validate_admission(&base, &standalone)
                .expect_err("unsupported driver rejects option reasoning effort")
                .code,
            Refusal::Unsupported
        );
        let capable = ProfileStub {
            reasoning_effort: true,
            ..base
        };
        assert!(validate_admission(&capable, &standalone).is_ok());

        let structured = ProfileStub {
            reasoning_effort: true,
            structured_shot: StructuredShotSupport::all(CapabilitySupport::Supported),
            ..base
        };
        let shot = SessionOptions::new(".")
            .with_profile(SessionProfile::StructuredShot)
            .with_reasoning_effort(Some("high".to_owned()));
        assert!(validate_admission(&structured, &shot).is_ok());

        let pure = ProfileStub {
            reasoning_effort: true,
            pure_reasoning: PureReasoningSupport::all(CapabilitySupport::Supported),
            ..base
        };
        let pure_effort = SessionOptions::new(".")
            .with_profile(SessionProfile::PureReasoning)
            .with_reasoning_effort(Some("high".to_owned()));
        assert_eq!(
            validate_admission(&pure, &pure_effort)
                .expect_err("PureReasoning rejects reasoning effort")
                .code,
            Refusal::InvalidInput
        );

        let conflict = SessionOptions::new(".")
            .with_reasoning_effort(Some("high".to_owned()))
            .with_model(Some(
                ModelSelection::new("model-1").with_reasoning_effort(Some("low".to_owned())),
            ));
        assert_eq!(
            validate_admission(&capable, &conflict)
                .expect_err("simultaneous reasoning effort must refuse")
                .code,
            Refusal::InvalidInput
        );

        let invalid = SessionOptions::new(".").with_reasoning_effort(Some("bad effort".to_owned()));
        assert_eq!(
            validate_admission(&capable, &invalid)
                .expect_err("invalid option reasoning effort")
                .code,
            Refusal::InvalidInput
        );

        let model_only = SessionOptions::new(".").with_model(Some(
            ModelSelection::new("model-1").with_reasoning_effort(Some("high".to_owned())),
        ));
        assert!(validate_admission(&capable, &model_only).is_ok());
    }

    #[test]
    fn validate_model_switch_accepts_slash_model_ids_and_rejects_unsafe_values() {
        for model_id in [
            "alibaba/deepseek-v4-flash-0731",
            "provider:scoped/model@latest",
            "openai/gpt-5",
        ] {
            assert!(
                validate_model_switch(&ModelSelection::new(model_id)).is_ok(),
                "slash model id rejected: {model_id}"
            );
        }
        for model_id in ["bad model", "../escape", "/absolute", "sk-proj-abcdef"] {
            assert_eq!(
                validate_model_switch(&ModelSelection::new(model_id))
                    .expect_err("unsafe model id")
                    .code,
                Refusal::InvalidInput,
                "unsafe model id accepted: {model_id}"
            );
        }
        assert_eq!(
            validate_model_switch(
                &ModelSelection::new("openai/gpt-5").with_provider(Some("bad provider".to_owned()))
            )
            .expect_err("unsafe provider")
            .code,
            Refusal::InvalidInput
        );
    }

    #[test]
    fn default_supported_profiles_follow_requirements_in_all_order() {
        let none = PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported);
        let pure = PureReasoningSupport::all(CapabilitySupport::Supported);
        let agentic_only = super::super::Capabilities {
            streaming: true,
            cancel: true,
            ..super::super::Capabilities::default()
        };
        let streaming_only = super::super::Capabilities {
            streaming: true,
            ..super::super::Capabilities::default()
        };
        let all = super::super::Capabilities {
            streaming: true,
            cancel: true,
            permission_policy: true,
            mcp_injection: true,
            resume: true,
        };
        let unsupported_structured_shot =
            StructuredShotSupport::all(CapabilitySupport::ProtocolUnsupported);
        let supported_structured_shot = StructuredShotSupport::all(CapabilitySupport::Supported);
        let cases = [
            (
                agentic_only,
                none,
                unsupported_structured_shot,
                vec![SessionProfile::Agentic],
            ),
            (
                streaming_only,
                pure,
                unsupported_structured_shot,
                vec![SessionProfile::PureReasoning],
            ),
            (streaming_only, none, supported_structured_shot, Vec::new()),
            (
                agentic_only,
                none,
                supported_structured_shot,
                vec![SessionProfile::Agentic, SessionProfile::StructuredShot],
            ),
            (
                all,
                pure,
                supported_structured_shot,
                SessionProfile::ALL.to_vec(),
            ),
            (
                super::super::Capabilities::default(),
                pure,
                supported_structured_shot,
                Vec::new(),
            ),
        ];
        for (declared, pure_reasoning, structured_shot, expected) in cases {
            let driver = ProfileStub {
                declared,
                pure_reasoning,
                structured_shot,
                model_selection: false,
                ..ProfileStub::default()
            };
            assert_eq!(driver.supported_profiles(), expected);
        }
    }

    #[test]
    fn catalog_constructors_and_builders_preserve_harness_provider_separation() {
        let model = ModelInfo::new("gpt-5", Some("responses".to_owned()), None)
            .with_display_name(Some("GPT-5".to_owned()))
            .with_description(Some("reasoning".to_owned()))
            .with_is_default(true)
            .with_context_window(Some(400_000))
            .with_max_output_tokens(Some(128_000))
            .with_capabilities(vec!["reasoning".to_owned()])
            .with_input_modalities(vec!["text".to_owned(), "image".to_owned()])
            .with_reasoning_efforts(vec!["high".to_owned()])
            .with_default_reasoning_effort(Some("high".to_owned()))
            .with_service_tiers(vec!["priority".to_owned()])
            .with_upgrade(Some("gpt-5.1".to_owned()));
        assert_eq!(model.model_id, "gpt-5");
        assert_eq!(model.display_name.as_deref(), Some("GPT-5"));
        assert_eq!(model.description.as_deref(), Some("reasoning"));
        assert!(model.is_default);
        assert_eq!(model.context_window, Some(400_000));
        assert_eq!(model.max_output_tokens, Some(128_000));
        assert_eq!(model.capabilities, vec!["reasoning"]);
        assert_eq!(model.input_modalities, vec!["text", "image"]);
        assert_eq!(model.reasoning_efforts, vec!["high"]);
        assert_eq!(model.default_reasoning_effort.as_deref(), Some("high"));
        assert_eq!(model.service_tiers, vec!["priority"]);
        assert_eq!(model.upgrade.as_deref(), Some("gpt-5.1"));

        let real = ProviderInfo::new("openai", vec![model.clone()])
            .with_display_name(Some("OpenAI".to_owned()))
            .with_provider_type(Some("api".to_owned()))
            .with_base_url(Some("https://api.openai.com/v1".to_owned()))
            .with_is_default(true)
            .with_can_edit(true);
        assert_eq!(real.kind, ProviderKind::Real);
        assert!(real.is_default);
        assert!(real.can_edit);
        assert_eq!(real.display_name.as_deref(), Some("OpenAI"));
        assert_eq!(real.provider_type.as_deref(), Some("api"));
        assert_eq!(real.base_url.as_deref(), Some("https://api.openai.com/v1"));

        let host_managed = ProviderInfo::host_managed(vec![model.clone()])
            .with_is_default(true)
            .with_can_edit(true);
        assert_eq!(host_managed.id, ProviderInfo::HOST_MANAGED_ID);
        assert_eq!(host_managed.id, "host_managed");
        assert_eq!(host_managed.kind, ProviderKind::HostManaged);
        assert!(!host_managed.is_default);
        assert!(!host_managed.can_edit);

        let host_catalog =
            ModelCatalog::customizable(CatalogSource::CliRecipe, vec![host_managed.clone()])
                .with_harness_id("cursor-agent")
                .with_default_provider(Some("openai".to_owned()))
                .with_default_model(Some("gpt-5".to_owned()))
                .with_dropped_count(2);
        assert_eq!(host_catalog.harness_id, "cursor-agent");
        assert_ne!(host_catalog.harness_id, host_catalog.providers[0].id);
        assert_ne!(host_catalog.harness_id, "openai");
        assert!(!host_catalog.providers[0].can_edit);
        assert!(!host_catalog.providers[0].is_default);
        assert_eq!(host_catalog.default_provider.as_deref(), Some("openai"));
        assert_eq!(host_catalog.default_model.as_deref(), Some("gpt-5"));
        assert_eq!(host_catalog.dropped_count, 2);
        let sanitized = host_catalog.sanitized();
        assert_eq!(sanitized.harness_id, "cursor-agent");
        assert!(sanitized.default_provider.is_none());
        assert!(
            sanitized
                .providers
                .iter()
                .all(|provider| provider.id != sanitized.harness_id)
        );
        assert_eq!(
            readonly_reason::HOST_MANAGED_DESTINATION,
            "host_managed_destination"
        );

        let customizable = ModelCatalog::customizable(
            CatalogSource::CodexModelList,
            vec![real.clone(), host_managed],
        );
        assert!(customizable.providers[0].can_edit);
        assert!(!customizable.providers[1].can_edit);

        let readonly = ModelCatalog::readonly(
            CatalogSource::KimiProviderList,
            vec![real],
            readonly_reason::RUNTIME_MANAGED_DESTINATION,
        );
        assert!(!readonly.customizable);
        assert!(!readonly.providers[0].can_edit);
        assert_eq!(readonly.harness_id, "");
        assert_eq!(readonly.dropped_count, 0);

        let created = ModelCatalog::new(
            Vec::new(),
            CatalogSource::DshDumpConfig,
            false,
            Some("readonly".to_owned()),
        );
        assert_eq!(created.source, CatalogSource::DshDumpConfig);
        assert_eq!(created.readonly_reason.as_deref(), Some("readonly"));
    }

    #[test]
    fn catalog_records_deserialize_old_json_with_defaulted_added_fields() {
        let provider: ProviderInfo = serde_json::from_str(
            r#"{"id":"openai","models":[{"model_id":"gpt-5","api":"responses","base_url":"https://api.openai.com/v1"}]}"#,
        )
        .expect("old provider JSON");
        assert_eq!(provider.kind, ProviderKind::Real);
        assert_eq!(provider.display_name, None);
        assert_eq!(provider.provider_type, None);
        assert_eq!(provider.base_url, None);
        assert!(!provider.is_default);
        assert!(!provider.can_edit);
        assert_eq!(provider.models[0].display_name, None);
        assert!(!provider.models[0].is_default);
        assert!(provider.models[0].capabilities.is_empty());
        assert!(provider.models[0].service_tiers.is_empty());
        assert_eq!(provider.models[0].upgrade, None);

        let catalog: ModelCatalog = serde_json::from_str(
            r#"{
                "providers": [{"id":"openai","models":[{"model_id":"gpt-5","api":null,"base_url":null}]}],
                "source": "codex_model_list",
                "customizable": false,
                "readonly_reason": "runtime_managed_destination"
            }"#,
        )
        .expect("old catalog JSON");
        assert_eq!(catalog.harness_id, "");
        assert_eq!(catalog.default_provider, None);
        assert_eq!(catalog.default_model, None);
        assert_eq!(catalog.dropped_count, 0);
        assert_eq!(catalog.source, CatalogSource::CodexModelList);

        assert_eq!(
            serde_json::to_string(&ProviderKind::HostManaged).expect("kind JSON"),
            "\"host_managed\""
        );
        assert_eq!(ProviderKind::default(), ProviderKind::Real);
    }

    #[test]
    fn catalog_tiers_reasons_and_sources_use_stable_literals() {
        assert_eq!(
            CatalogTier::ALL
                .iter()
                .map(CatalogTier::as_str)
                .collect::<Vec<_>>(),
            vec![
                "catalog",
                "default_only",
                "session_advertised",
                "unavailable"
            ]
        );
        assert_eq!(
            CatalogReason::ALL
                .iter()
                .map(CatalogReason::as_str)
                .collect::<Vec<_>>(),
            vec![
                "no_recipe",
                "driver_not_registered",
                "source_unsupported",
                "runtime_unverified",
                "protocol_has_no_listing",
            ]
        );
        assert_eq!(
            serde_json::to_string(&CatalogTier::SessionAdvertised).expect("tier JSON"),
            "\"session_advertised\""
        );
        assert_eq!(
            serde_json::to_string(&CatalogReason::ProtocolHasNoListing).expect("reason JSON"),
            "\"protocol_has_no_listing\""
        );
        assert_eq!(
            CatalogSource::PiRpcAvailableModels.as_str(),
            "pi_rpc_available_models"
        );
        assert_eq!(CatalogSource::DshDumpConfig.as_str(), "dsh_dump_config");
        assert_eq!(CatalogSource::CliRecipe.as_str(), "cli_recipe");
        assert!(CatalogSource::KimiProviderList.is_cli());
        assert!(CatalogSource::OpencodeModels.is_cli());
        assert!(CatalogSource::CliRecipe.is_cli());
        assert!(!CatalogSource::CodexModelList.is_cli());
        assert!(!CatalogSource::PiRpcAvailableModels.is_cli());
        assert!(!CatalogSource::DshDumpConfig.is_cli());
        assert_eq!(
            CatalogSource::DshDumpConfig.tier(),
            CatalogTier::DefaultOnly
        );
        assert_eq!(CatalogSource::CodexModelList.tier(), CatalogTier::Catalog);
        assert_eq!(CatalogSource::CliRecipe.tier(), CatalogTier::Catalog);
        for (source, literal) in [
            (
                CatalogSource::PiRpcAvailableModels,
                "pi_rpc_available_models",
            ),
            (CatalogSource::DshDumpConfig, "dsh_dump_config"),
            (CatalogSource::CliRecipe, "cli_recipe"),
        ] {
            assert_eq!(
                serde_json::to_string(&source).expect("source JSON"),
                format!("\"{literal}\"")
            );
            assert_eq!(
                serde_json::from_str::<CatalogSource>(&format!("\"{literal}\"")).expect("parse"),
                source
            );
        }
    }

    struct DefaultSession;

    #[async_trait]
    impl Session for DefaultSession {
        fn id(&self) -> SessionHandle {
            SessionHandle::mint()
        }

        fn capabilities(&self) -> super::super::Capabilities {
            super::super::Capabilities::default()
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
            Err(Refusal::Unsupported.into())
        }

        async fn close(&self) -> Result<crate::supervise::ReclaimProof, Refused> {
            Err(Refusal::Unsupported.into())
        }
    }

    #[tokio::test]
    async fn driver_and_session_default_methods_are_honest() {
        assert!(!StubDriver.advertises_session_models());
        assert!(!StubDriver.protocol_has_no_listing());
        let runtime = RuntimeHandle::mint();
        let registry = RuntimeRegistry::new();
        let refused = StubDriver
            .list_models(&runtime, &registry)
            .await
            .expect_err("default list_models refuses");
        assert_eq!(refused.code, Refusal::Unsupported);

        let session = DefaultSession;
        assert_eq!(
            session.advertised_models().await.expect("default models"),
            Vec::new()
        );
        assert_eq!(session.current_model().await.expect("default model"), None);
    }

    #[test]
    fn session_options_default_matches_empty_cwd_constructor() {
        let options = SessionOptions::default();
        let constructed = SessionOptions::new(std::path::PathBuf::new());
        assert!(options.cwd.as_os_str().is_empty());
        assert_eq!(options.cwd, constructed.cwd);
        assert_eq!(options.profile, constructed.profile);
        assert_eq!(options.binding, constructed.binding);
        assert_eq!(options.permission_mode, constructed.permission_mode);
        assert_eq!(options.timeout, constructed.timeout);
        assert_eq!(options.model, constructed.model);
        assert_eq!(options.resume, constructed.resume);
        assert_eq!(options.mcp_servers, constructed.mcp_servers);
    }

    #[test]
    fn load_image_block_refuses_files_above_size_ceiling() {
        let small = tempfile::NamedTempFile::new().expect("small image");
        std::fs::write(small.path(), b"\x89PNG\r\n\x1a\n").expect("write small png");
        let (media_type, _) =
            load_image_block(small.path().to_str().expect("utf8 path")).expect("small image loads");
        assert_eq!(media_type, "image/png");

        let large = tempfile::NamedTempFile::new().expect("large image");
        std::fs::write(large.path(), b"\x89PNG\r\n\x1a\n").expect("write png magic");
        let handle = std::fs::OpenOptions::new()
            .write(true)
            .open(large.path())
            .expect("open large image");
        handle
            .set_len(MAX_IMAGE_BYTES + 1)
            .expect("extend sparse image");
        drop(handle);
        let refused = load_image_block(large.path().to_str().expect("utf8 path"))
            .expect_err("oversized image must refuse");
        assert_eq!(refused.code, Refusal::InvalidInput);
        assert_eq!(refused.message, "image path exceeds the 32 MiB size limit");
    }

    #[test]
    fn load_image_block_accepts_file_at_size_ceiling() {
        let exact = tempfile::NamedTempFile::new().expect("exact image");
        std::fs::write(exact.path(), b"\x89PNG\r\n\x1a\n").expect("write png magic");
        let handle = std::fs::OpenOptions::new()
            .write(true)
            .open(exact.path())
            .expect("open exact image");
        handle
            .set_len(MAX_IMAGE_BYTES)
            .expect("extend sparse image to ceiling");
        drop(handle);
        let (media_type, data) = load_image_block(exact.path().to_str().expect("utf8 path"))
            .expect("file at the size ceiling must load");
        assert_eq!(media_type, "image/png");
        assert!(data.starts_with("iVBORw0KGgo"));
    }

    #[cfg(unix)]
    #[test]
    fn load_image_block_rejects_char_device() {
        let refused = load_image_block("/dev/null").expect_err("char device must be refused");
        assert_eq!(refused.code, Refusal::InvalidInput);
    }

    #[cfg(unix)]
    #[test]
    fn load_image_block_rejects_dev_zero() {
        let refused = load_image_block("/dev/zero").expect_err("infinite device must be refused");
        assert_eq!(refused.code, Refusal::InvalidInput);
    }

    #[cfg(unix)]
    #[test]
    fn load_image_block_rejects_fifo_without_blocking() {
        let dir = tempfile::tempdir().expect("tempdir");
        let fifo = dir.path().join("pipe");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("create fifo");
        assert!(status.success(), "mkfifo must succeed");
        let path = fifo.to_str().expect("utf8 path").to_owned();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = load_image_block(&path);
            let _ = tx.send(result);
        });
        let result = rx
            .recv_timeout(Duration::from_millis(500))
            .expect("FIFO path must not block the image loader");
        let refused = result.expect_err("FIFO must be refused");
        assert_eq!(refused.code, Refusal::InvalidInput);
    }

    #[tokio::test]
    async fn load_image_block_async_matches_sync_loader() {
        let small = tempfile::NamedTempFile::new().expect("small image");
        std::fs::write(small.path(), b"\x89PNG\r\n\x1a\n").expect("write small png");
        let path = small.path().to_str().expect("utf8 path");
        let sync = load_image_block(path).expect("sync load");
        let async_result = load_image_block_async(path).await.expect("async load");
        assert_eq!(async_result, sync);
    }
}
