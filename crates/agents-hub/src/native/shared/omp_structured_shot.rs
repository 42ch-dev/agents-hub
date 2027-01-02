//! Isolated `omp` headless StructuredShot driver.
//!
//! Each turn owns a private schema/config-overlay guard and one supervised NDJSON
//! process. Raw host records never become turn frames; only the final valid `yield`
//! payload is emitted after a successful exit and clean reclaim.

use std::borrow::Cow;
use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::contracts::{ExtraArgPolicy, compose_launch_args};
use crate::driver_io::{AbortOnDrop, StderrTail, drain_stderr_tail};
use crate::native::drivers::is_auth_failure_text;
use crate::refusal::{FailureStage, host_auth_unavailable, upstream_refusal};
use crate::supervise::{
    AbortObservation, Cleanup, LeaderExit, LeaderState, ProcessTree, ReclaimCoordinator,
    ReclaimProof, ReclaimReason, ReclaimRequest, SpawnSpec, SpawnedTree, StdioMode, Supervisor,
    TreeExit, TreeStdio, ensure_reclaimed,
};
use crate::{
    Attestation, Capabilities, CapabilitySupport, CapabilitySupportSet, Driver, DriverId,
    FrameSink, HostAuthStatus, ModelSelection, ProbeReport, Refusal, Refused, RuntimeHandle,
    RuntimeRegistry, Session, SessionHandle, SessionOptions, SessionProfile, StopReason,
    StructuredShotSupport, Transport, TurnFrame, TurnOutcome, TurnRequest,
};
use async_trait::async_trait;
use serde_json::Value;
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::process::{ChildStderr, ChildStdin, ChildStdout};
use tokio::sync::{Mutex as AsyncMutex, Notify};

const PROTOCOL: &str = "omp-headless";
const HEADLESS_ARGS: &[&str] = &[
    "-p",
    "--mode",
    "json",
    "--output-schema-mode",
    "strict",
    "--no-session",
    "--no-tools",
    "--no-extensions",
    "--no-skills",
    "--no-rules",
    "--no-context-files",
    "--no-lsp",
    "--no-title",
];
const HEADLESS_SEALED_OPTIONS: &[&str] = &[
    "-p",
    "--mode",
    "--output-schema-mode",
    "--no-session",
    "--no-tools",
    "--no-extensions",
    "--no-skills",
    "--no-rules",
    "--no-context-files",
    "--no-lsp",
    "--no-title",
    "--config",
    "--model",
    "--thinking",
    "--output-schema",
    "--system-prompt",
];
const PROBE_BUDGET: Duration = Duration::from_secs(10);
const CANCEL_JOIN_BUDGET: Duration = Duration::from_secs(5);
const LEADER_EXIT_DRAIN_BUDGET: Duration = Duration::from_millis(200);
const MAX_LINE_BYTES: usize = 1024 * 1024;
const MAX_TRANSCRIPT_BYTES: usize = 64 * 1024 * 1024;
const MAX_STDERR_TAIL_BYTES: usize = 4096;
const STDERR_JOIN_BUDGET: Duration = Duration::from_millis(200);

const STDERR_DIAGNOSTIC_CLASSES: &[(&str, &str)] = &[
    ("no default model", "no_default_model"),
    ("model not found", "model_not_found"),
    ("unknown model", "unknown_model"),
    ("invalid model", "invalid_model"),
    ("no models available", "no_models_available"),
    ("forbidden", "forbidden"),
    ("403", "forbidden"),
    ("insufficient_quota", "quota_exceeded"),
    ("quota exceeded", "quota_exceeded"),
    ("quota exhausted", "quota_exceeded"),
    ("rate limit", "rate_limited"),
    ("too many requests", "rate_limited"),
    ("429", "rate_limited"),
    ("cost cap", "cost_cap"),
    ("budget exceeded", "cost_cap"),
    ("invalid schema", "schema_error"),
    ("schema validation", "schema_error"),
    ("context length", "context_length"),
    ("too many tokens", "context_length"),
    ("max tokens", "context_length"),
    ("timed out", "network_timeout"),
    ("etimedout", "network_timeout"),
    ("econnrefused", "network_error"),
    ("econnreset", "network_error"),
    ("enotfound", "network_error"),
    ("connection refused", "network_error"),
    ("overloaded", "upstream_error"),
    ("internal server error", "upstream_error"),
    ("500", "upstream_error"),
    ("502", "upstream_error"),
    ("503", "upstream_error"),
    ("504", "upstream_error"),
];

fn refused(code: Refusal, message: impl Into<String>) -> Refused {
    Refused {
        code,
        message: message.into(),
        source: None,
        prompt_dispatched: false,
    }
}

fn protocol_error(message: impl Into<String>) -> Refused {
    refused(Refusal::ProtocolError, message)
}

fn declared_capabilities() -> Capabilities {
    Capabilities {
        streaming: true,
        cancel: true,
        permission_policy: false,
        mcp_injection: false,
        resume: false,
    }
}

fn support_levels() -> CapabilitySupportSet {
    CapabilitySupportSet {
        streaming: CapabilitySupport::Supported,
        cancel: CapabilitySupport::Supported,
        permission_policy: CapabilitySupport::ProtocolUnsupported,
        mcp_injection: CapabilitySupport::ProtocolUnsupported,
        resume: CapabilitySupport::ProtocolUnsupported,
    }
}

fn validate_transport(transport: &Transport) -> Result<(), Refused> {
    if matches!(transport, Transport::Headless { protocol, .. } if protocol == PROTOCOL) {
        Ok(())
    } else {
        Err(refused(
            Refusal::Unsupported,
            "runtime transport is not omp-headless",
        ))
    }
}

fn validate_model_selection(model: &ModelSelection) -> Result<(), Refused> {
    if let Some(provider) = &model.provider
        && !crate::catalog::safe_catalog_name(provider)
    {
        return Err(refused(
            Refusal::InvalidInput,
            "omp headless model provider is invalid",
        ));
    }
    if model.model_id.is_empty()
        || model.model_id.starts_with('-')
        || model
            .model_id
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(refused(
            Refusal::InvalidInput,
            "omp headless model_id is invalid",
        ));
    }
    if let Some(effort) = &model.reasoning_effort {
        validate_effort(effort)?;
    }
    Ok(())
}

fn validate_effort(effort: &str) -> Result<(), Refused> {
    if !crate::catalog::safe_catalog_name(effort) || effort.starts_with('-') {
        return Err(refused(
            Refusal::InvalidInput,
            "omp headless reasoning_effort is invalid",
        ));
    }
    Ok(())
}

fn format_model_arg(model: &ModelSelection) -> String {
    match &model.provider {
        Some(provider) => format!("{provider}/{}", model.model_id),
        None => model.model_id.clone(),
    }
}

fn render_overlay(model: Option<&ModelSelection>) -> Result<String, Refused> {
    let mut yaml = String::from("update:\n  auto: false\ntelemetry:\n  otlpExportEnabled: false\n");
    if let Some(model) = model {
        yaml.push_str("retry:\n  modelFallback: false\n");
        if let Some(provider) = &model.provider {
            // JSON double-quoted string syntax is a valid YAML 1.2 scalar.
            let quoted = serde_json::to_string(provider).map_err(|_| {
                refused(
                    Refusal::InvalidInput,
                    "omp headless model provider cannot be encoded",
                )
            })?;
            yaml.push_str(&format!(
                "providers:\n  {quoted}:\n    serverSideFallback: false\n"
            ));
        }
    }
    Ok(yaml)
}

fn write_private_file(
    path: &Path,
    bytes: &[u8],
    error_message: &'static str,
) -> Result<(), Refused> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .map_err(|_| refused(Refusal::SpawnFailed, error_message))?;
    file.write_all(bytes)
        .map_err(|_| refused(Refusal::SpawnFailed, error_message))
}

struct TurnGuard {
    path: PathBuf,
}

impl TurnGuard {
    fn new(schema: Option<&Value>, overlay: Option<&str>) -> Result<Self, Refused> {
        let path =
            crate::driver_io::create_private_temp_dir("omp-structured-shot").map_err(|_| {
                refused(
                    Refusal::SpawnFailed,
                    "omp headless private guard cannot be created",
                )
            })?;
        let guard = Self { path };
        if let Some(overlay) = overlay {
            write_private_file(
                &guard.overlay_path(),
                overlay.as_bytes(),
                "omp headless private overlay cannot be written",
            )?;
        }
        if let Some(schema) = schema {
            let bytes = serde_json::to_vec(schema).map_err(|_| {
                refused(
                    Refusal::SpawnFailed,
                    "omp headless output schema cannot be encoded",
                )
            })?;
            write_private_file(
                &guard.schema_path(),
                &bytes,
                "omp headless private schema cannot be written",
            )?;
        }
        Ok(guard)
    }

    fn overlay_path(&self) -> PathBuf {
        self.path.join("overlay.yml")
    }

    fn schema_path(&self) -> PathBuf {
        self.path.join("schema.json")
    }
}

impl Drop for TurnGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn stderr_summary(tail: &StderrTail) -> Option<String> {
    if tail.total_bytes() == 0 {
        return None;
    }
    let bytes = tail.snapshot();
    let raw = String::from_utf8_lossy(&bytes);
    sanitize_stderr_summary(&raw)
}

fn matches_stderr_needle(lower: &str, needle: &str) -> bool {
    if needle.bytes().all(|byte| byte.is_ascii_digit()) {
        lower
            .split(|ch: char| !ch.is_ascii_alphanumeric())
            .any(|token| token == needle)
    } else {
        lower.contains(needle)
    }
}

/// Maps raw stderr text to a bounded safe ASCII diagnostic class without echoing host content.
fn sanitize_stderr_summary(raw: &str) -> Option<String> {
    if is_auth_failure_text(raw) {
        return Some("auth_error".to_owned());
    }
    let lower = raw.to_ascii_lowercase();
    STDERR_DIAGNOSTIC_CLASSES
        .iter()
        .find(|(needle, _)| matches_stderr_needle(&lower, needle))
        .map(|(_, label)| (*label).to_owned())
}

fn append_stderr_diagnostic(mut error: Refused, stderr: &StderrTail) -> Refused {
    if matches!(
        error.code,
        Refusal::HostAuthUnavailable
            | Refusal::Cancelled
            | Refusal::DescendantsAlive
            | Refusal::ReclaimUnverified
    ) {
        return error;
    }
    if stderr.total_bytes() > 0 {
        let summary = stderr_summary(stderr);
        if matches!(error.code, Refusal::ProtocolError | Refusal::ProbeFailed)
            && summary.as_deref() == Some("auth_error")
        {
            return host_auth_unavailable(DriverId::OmpStructuredShot)
                .with_prompt_dispatched(error.prompt_dispatched)
                .with_observed_codes(&error);
        }
        if error.code == Refusal::ProtocolError
            && let Some(marker) = summary.as_deref().and_then(|reason| match reason {
                "rate_limited" => Some("rate limit"),
                "quota_exceeded" => Some("quota exceeded"),
                "model_not_found" | "unknown_model" | "invalid_model" | "no_models_available" => {
                    Some("model not found")
                }
                "context_length" => Some("context length"),
                _ => None,
            })
        {
            return upstream_refusal(
                Refusal::ProtocolError,
                "omp headless request failed",
                marker,
            )
            .with_prompt_dispatched(error.prompt_dispatched)
            .with_observed_codes(&error);
        }
        error.message = match summary {
            Some(reason) => format!(
                "{} (reason: {reason}; stderr: {} bytes)",
                error.message,
                stderr.total_bytes()
            ),
            None => format!("{} (stderr: {} bytes)", error.message, stderr.total_bytes()),
        };
    }
    error
}

async fn finish_stderr(task: Option<tokio::task::JoinHandle<()>>) {
    let Some(mut task) = task else {
        return;
    };
    if tokio::time::timeout(STDERR_JOIN_BUDGET, &mut task)
        .await
        .is_err()
    {
        task.abort();
        let _ = task.await;
    }
}

async fn spawn_process(
    program: &Path,
    args: &[OsString],
    cwd: &Path,
    env: &[(String, OsString)],
) -> Result<(SpawnedTree, ChildStderr), Refused> {
    Supervisor::new()
        .spawn_with_stderr(SpawnSpec {
            program,
            args,
            cwd,
            env,
            stdin: StdioMode::Piped,
            stdout: StdioMode::Piped,
            stderr: StdioMode::Piped,
        })
        .await
        .map_err(|_| {
            refused(Refusal::SpawnFailed, "omp headless process failed to start")
                .with_stage(FailureStage::Spawn)
        })
}

async fn write_prompt(
    stdin: &mut ChildStdin,
    prompt: &str,
    cancel_requested: &AtomicBool,
    cancel_notify: &Notify,
    dispatched: &AtomicBool,
) -> Result<(), Refused> {
    let write = async {
        let bytes = prompt.as_bytes();
        let mut written = 0_usize;
        while written < bytes.len() {
            let count = stdin.write(&bytes[written..]).await.map_err(|_| {
                protocol_error("omp headless prompt write failed")
                    .with_stage(FailureStage::PromptDispatch)
                    .with_prompt_dispatched(dispatched.load(Ordering::Acquire))
            })?;
            if count == 0 {
                return Err(
                    protocol_error("omp headless prompt write returned zero bytes")
                        .with_stage(FailureStage::PromptDispatch)
                        .with_prompt_dispatched(dispatched.load(Ordering::Acquire)),
                );
            }
            if written == 0 {
                dispatched.store(true, Ordering::Release);
            }
            written += count;
        }
        if bytes.is_empty() {
            // An empty prompt is delivered when the caller drops stdin (EOF).
            dispatched.store(true, Ordering::Release);
        }
        Ok(())
    };
    tokio::pin!(write);
    loop {
        tokio::select! {
            biased;
            _ = cancel_notify.notified() => {
                if cancel_requested.load(Ordering::Acquire) {
                    return Err(Refused::from(Refusal::Cancelled)
                        .with_stage(FailureStage::Cancel)
                        .with_prompt_dispatched(dispatched.load(Ordering::Acquire)));
                }
            }
            result = &mut write => return result,
        }
    }
}

async fn next_line(
    reader: &mut BufReader<ChildStdout>,
    cancel_requested: &AtomicBool,
    cancel_notify: &Notify,
    leader_exited_at: &Mutex<Option<Instant>>,
    leader_notify: &Notify,
) -> Result<Option<Vec<u8>>, Refused> {
    loop {
        if cancel_requested.load(Ordering::Acquire) {
            return Err(Refused::from(Refusal::Cancelled).with_stage(FailureStage::Cancel));
        }
        let read = crate::driver_io::read_line_limited(reader, MAX_LINE_BYTES);
        tokio::pin!(read);
        let grace = async {
            let exited_at = loop {
                let observed = *leader_exited_at
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                if let Some(at) = observed {
                    break at;
                }
                leader_notify.notified().await;
            };
            if let Some(remaining) = LEADER_EXIT_DRAIN_BUDGET.checked_sub(exited_at.elapsed()) {
                tokio::time::sleep(remaining).await;
            }
        };
        tokio::pin!(grace);
        tokio::select! {
            biased;
            _ = cancel_notify.notified() => {
                if cancel_requested.load(Ordering::Acquire) {
                    return Err(Refused::from(Refusal::Cancelled)
                        .with_stage(FailureStage::Cancel));
                }
            }
            () = &mut grace => return Ok(None),
            result = &mut read => return result.map_err(|_| protocol_error("omp headless NDJSON is invalid or too large")),
        }
    }
}

fn parse_yield_details(frame: &mut serde_json::Map<String, Value>) -> Result<Value, Refused> {
    let details = frame
        .get_mut("result")
        .and_then(|result| result.get_mut("details"))
        .ok_or_else(|| protocol_error("omp headless yield is missing result.details"))?;
    let object = details
        .as_object_mut()
        .ok_or_else(|| protocol_error("omp headless yield result.details is not an object"))?;
    if object.get("status").and_then(Value::as_str) != Some("success") {
        return Err(protocol_error(
            "omp headless yield reported non-success status",
        ));
    }
    let is_section = object
        .get("type")
        .and_then(Value::as_array)
        .is_some_and(|labels| !labels.is_empty() && labels.iter().all(Value::is_string));
    if is_section {
        return Err(protocol_error(
            "omp headless yield returned a non-terminal section",
        ));
    }
    object
        .remove("data")
        .ok_or_else(|| protocol_error("omp headless yield envelope is missing data"))
}

fn deserialize_opt_cow_str<'de, D>(deserializer: D) -> Result<Option<Cow<'de, str>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct OptCowVisitor;

    impl<'de> serde::de::Visitor<'de> for OptCowVisitor {
        type Value = Option<Cow<'de, str>>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("an optional string")
        }

        fn visit_none<E>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_some<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
        where
            D: serde::Deserializer<'de>,
        {
            deserializer.deserialize_str(self)
        }

        fn visit_borrowed_str<E>(self, value: &'de str) -> Result<Self::Value, E> {
            Ok(Some(Cow::Borrowed(value)))
        }

        fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
            Ok(Some(Cow::Owned(value.to_owned())))
        }

        fn visit_string<E>(self, value: String) -> Result<Self::Value, E> {
            Ok(Some(Cow::Owned(value)))
        }
    }

    deserializer.deserialize_option(OptCowVisitor)
}

struct LineTag<'a> {
    kind: Option<Cow<'a, str>>,
}

impl<'de> serde::Deserialize<'de> for LineTag<'de> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct LineTagVisitor;

        impl<'de> serde::de::Visitor<'de> for LineTagVisitor {
            type Value = LineTag<'de>;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a JSON object NDJSON record")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                let mut kind = None;
                while let Some(key) = map.next_key::<Cow<'de, str>>()? {
                    if key == "type" {
                        kind = map.next_value::<OptCowStr<'de>>()?.0;
                    } else {
                        let _ = map.next_value::<serde::de::IgnoredAny>()?;
                    }
                }
                Ok(LineTag { kind })
            }
        }

        // Enforce JSON object shape; derived struct deserialization accepts arrays.
        deserializer.deserialize_map(LineTagVisitor)
    }
}

struct OptCowStr<'a>(Option<Cow<'a, str>>);

impl<'de> serde::Deserialize<'de> for OptCowStr<'de> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        deserialize_opt_cow_str(deserializer).map(Self)
    }
}

async fn read_transcript(
    stdout: ChildStdout,
    cancel_requested: &AtomicBool,
    cancel_notify: &Notify,
    leader_exited_at: &Mutex<Option<Instant>>,
    leader_notify: &Notify,
) -> Result<(Option<Value>, bool), Refused> {
    let mut reader = BufReader::new(stdout);
    let mut total_bytes = 0_usize;
    let mut yielded: Option<Result<Value, Refused>> = None;
    let mut agent_end = false;
    while let Some(line) = next_line(
        &mut reader,
        cancel_requested,
        cancel_notify,
        leader_exited_at,
        leader_notify,
    )
    .await?
    {
        total_bytes = total_bytes.saturating_add(line.len().saturating_add(1));
        if total_bytes > MAX_TRANSCRIPT_BYTES {
            return Err(protocol_error("omp headless NDJSON exceeds the byte bound"));
        }
        if line.is_empty() {
            continue;
        }
        let text = std::str::from_utf8(&line)
            .map_err(|_| protocol_error("omp headless NDJSON is not UTF-8"))?;
        let tag: LineTag<'_> = serde_json::from_str(text)
            .map_err(|_| protocol_error("omp headless NDJSON is malformed"))?;
        if agent_end {
            if tag.kind.as_deref() == Some("agent_start") {
                yielded = None;
                agent_end = false;
            }
            continue;
        }
        match tag.kind.as_deref() {
            Some("agent_start") => {
                yielded = None;
                agent_end = false;
            }
            Some("tool_execution_end") => {
                let mut value: Value = serde_json::from_str(text)
                    .map_err(|_| protocol_error("omp headless NDJSON is malformed"))?;
                let frame = value
                    .as_object_mut()
                    .ok_or_else(|| protocol_error("omp headless NDJSON record is not an object"))?;
                if frame.get("toolName").and_then(Value::as_str) == Some("yield") {
                    yielded = Some(
                        if frame.get("isError").and_then(Value::as_bool) == Some(false) {
                            parse_yield_details(frame)
                        } else {
                            Err(protocol_error("omp headless yield tool failed"))
                        },
                    );
                }
            }
            Some("agent_end") => agent_end = true,
            _ => {}
        }
    }
    let yielded = match yielded {
        Some(Ok(value)) => Some(value),
        Some(Err(error)) => return Err(error),
        None => None,
    };
    Ok((yielded, agent_end))
}

fn reclaim_reason_for(error: &Refused) -> ReclaimReason {
    match error.code {
        Refusal::Cancelled => ReclaimReason::Cancelled,
        Refusal::Timeout => ReclaimReason::Timeout,
        _ => ReclaimReason::Shutdown,
    }
}

fn with_reclaim_verdict<T>(result: Result<T, Refused>, proof: &ReclaimProof) -> Result<T, Refused> {
    match ensure_reclaimed(proof) {
        Ok(()) => result,
        Err(reclaim) => {
            let prompt_dispatched = match &result {
                Ok(_) => true,
                Err(error) => error.prompt_dispatched,
            };
            Err(Refused {
                code: reclaim.code,
                message: reclaim.message,
                source: result
                    .err()
                    .map(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>),
                prompt_dispatched,
            }
            .with_stage(FailureStage::Reclaim))
        }
    }
}

fn outcome_for_exit(
    code: Option<i32>,
    yielded: Option<Value>,
    agent_end: bool,
) -> Result<String, Refused> {
    let with_exit = |error: Refused| match code {
        Some(exit_code) => error
            .with_stage(FailureStage::Stream)
            .with_exit_code(exit_code),
        None => error.with_stage(FailureStage::Stream),
    };
    match (code, yielded, agent_end) {
        (Some(0), Some(yielded), true) => serde_json::to_string(&yielded)
            .map_err(|_| with_exit(protocol_error("omp headless yield cannot be encoded"))),
        (Some(0) | Some(4), _, _) => Err(with_exit(protocol_error(
            "omp headless exited without a structured yield",
        ))),
        (Some(2), _, _) => Err(with_exit(refused(
            Refusal::InvalidInput,
            "omp headless rejected the schema or input",
        ))),
        (Some(1), _, _) => Err(with_exit(protocol_error(
            "omp headless request failed (exit 1)",
        ))),
        (Some(3), _, _) => Err(with_exit(protocol_error(
            "omp headless cost cap refused the request",
        ))),
        _ => Err(with_exit(protocol_error(
            "omp headless exited unexpectedly",
        ))),
    }
}

/// Driver for the isolated `omp --mode json` StructuredShot binding.
#[derive(Debug, Clone, Copy, Default)]
pub struct OmpStructuredShotDriver;

impl OmpStructuredShotDriver {
    /// Creates the isolated headless driver.
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl Driver for OmpStructuredShotDriver {
    fn id(&self) -> DriverId {
        DriverId::OmpStructuredShot
    }

    fn transport(&self) -> Transport {
        Transport::Headless {
            protocol: PROTOCOL.to_owned(),
            args: Vec::new(),
        }
    }

    fn declared(&self) -> Capabilities {
        declared_capabilities()
    }

    fn support(&self) -> CapabilitySupportSet {
        support_levels()
    }

    fn supported_profiles(&self) -> Vec<SessionProfile> {
        vec![SessionProfile::StructuredShot]
    }

    fn structured_shot_support(&self) -> StructuredShotSupport {
        StructuredShotSupport::all(CapabilitySupport::Supported)
    }

    fn supports_model_selection(&self) -> bool {
        true
    }

    fn supports_model_provider(&self) -> bool {
        true
    }

    fn supports_reasoning_effort(&self) -> bool {
        true
    }

    fn supports_session_env(&self) -> bool {
        true
    }

    fn protocol_has_no_listing(&self) -> bool {
        true
    }

    async fn probe(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        profile: SessionProfile,
    ) -> Result<ProbeReport, Refused> {
        self.probe_binding(runtime, registry, profile, None).await
    }

    async fn probe_binding(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        profile: SessionProfile,
        binding_id: Option<&str>,
    ) -> Result<ProbeReport, Refused> {
        if profile != SessionProfile::StructuredShot {
            return Err(Refused::from(Refusal::Unsupported).with_stage(FailureStage::SessionNew));
        }
        let started = Instant::now();
        let verified = registry.resolve(runtime)?;
        registry.revalidate(runtime)?;
        let binding = verified
            .binding_matching(profile, binding_id, &self.transport())
            .ok_or_else(|| {
                Refused::from(Refusal::Unsupported).with_stage(FailureStage::SessionNew)
            })?;
        validate_transport(&binding.transport)
            .map_err(|error| error.with_default_stage(FailureStage::Startup))?;
        let launch_args = compose_launch_args(
            HEADLESS_ARGS,
            HEADLESS_SEALED_OPTIONS,
            binding.transport.args(),
            ExtraArgPolicy::Append,
        )
        .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?;
        let guard = TurnGuard::new(None, None)
            .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?;
        let mut args: Vec<OsString> = launch_args.into_iter().map(OsString::from).collect();
        args.push(OsString::from("--version"));
        let (spawned, stderr) = spawn_process(&verified.canonical, &args, &guard.path, &[]).await?;
        let (mut tree, stdio) = spawned.into_parts();
        let stderr_state = Arc::new(Mutex::new(StderrTail::new(MAX_STDERR_TAIL_BYTES)));
        let stderr_task = AbortOnDrop::new(tokio::spawn(drain_stderr_tail(
            stderr,
            Arc::clone(&stderr_state),
        )));
        drop(stdio);
        let result = wait_for_exit(&mut tree, Instant::now() + PROBE_BUDGET)
            .await
            .and_then(|code| {
                if code == Some(0) {
                    Ok(())
                } else {
                    Err(probe_exit_refusal(code))
                }
            });
        let proof = tree
            .reclaim(ReclaimRequest {
                reason: ReclaimReason::Shutdown,
                abort: AbortObservation::NotRequested,
                budget: ReclaimCoordinator::default_budget(),
            })
            .await;
        finish_stderr(stderr_task.into_inner()).await;
        ensure_reclaimed(&proof)?;
        if let Err(error) = result {
            let tail = stderr_state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            return Err(
                append_stderr_diagnostic(error, &tail).with_default_stage(FailureStage::Startup)
            );
        }
        let support = support_levels().narrowed(&declared_capabilities());
        Ok(ProbeReport {
            runtime: runtime.clone(),
            driver: DriverId::OmpStructuredShot,
            profile,
            negotiated: support.to_capabilities(),
            support,
            supported_profiles: self.supported_profiles(),
            pure_reasoning_support: self.pure_reasoning_support(),
            structured_shot_support: self.structured_shot_support(),
            host_auth: HostAuthStatus::Unobserved,
            handshake: started.elapsed(),
        })
    }

    async fn open(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        let timeout = crate::contracts::admit(self, &options)?;
        let session = self
            .open_unbounded(runtime, registry, options)
            .await
            .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?;
        Ok(crate::contracts::bound_session(session, timeout))
    }

    async fn open_unbounded(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        if options.profile != SessionProfile::StructuredShot {
            return Err(Refused::from(Refusal::Unsupported).with_stage(FailureStage::SessionNew));
        }
        let verified = registry.resolve(runtime)?;
        registry.revalidate(runtime)?;
        let binding = verified
            .binding_matching(
                options.profile,
                options.binding.as_deref(),
                &self.transport(),
            )
            .ok_or_else(|| {
                Refused::from(Refusal::Unsupported).with_stage(FailureStage::SessionNew)
            })?;
        validate_transport(&binding.transport)
            .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?;
        compose_launch_args(
            HEADLESS_ARGS,
            HEADLESS_SEALED_OPTIONS,
            binding.transport.args(),
            ExtraArgPolicy::Append,
        )
        .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?;
        let cwd = fs::canonicalize(&options.cwd).map_err(|_| {
            refused(
                Refusal::InvalidInput,
                "omp headless working directory is missing",
            )
            .with_stage(FailureStage::SessionNew)
        })?;
        if !cwd.is_dir() {
            return Err(refused(
                Refusal::InvalidInput,
                "omp headless working directory is not a directory",
            )
            .with_stage(FailureStage::SessionNew));
        }
        if let Some(model) = &options.model {
            validate_model_selection(model)
                .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?;
        }
        if let Some(effort) = &options.reasoning_effort {
            validate_effort(effort)
                .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?;
        }
        let reasoning_effort = options.reasoning_effort.clone().or_else(|| {
            options
                .model
                .as_ref()
                .and_then(|model| model.reasoning_effort.clone())
        });
        Ok(Box::new(OmpStructuredShotSession {
            handle: SessionHandle::mint(),
            capabilities: support_levels()
                .narrowed(&declared_capabilities())
                .to_capabilities(),
            runtime: runtime.clone(),
            registry: registry.clone(),
            program: verified.canonical.clone(),
            args: HEADLESS_ARGS.iter().map(|arg| (*arg).to_owned()).collect(),
            extra_args: binding.transport.args().to_vec(),
            cwd,
            model: options.model,
            reasoning_effort,
            env: crate::supervise::env::spawn_overlay(&options.env),
            closed: AtomicBool::new(false),
            active: AtomicBool::new(false),
            cancel_requested: AtomicBool::new(false),
            prompt_dispatched: AtomicBool::new(false),
            cancel_notify: Notify::new(),
            cancel_complete: AsyncMutex::new(None),
            turning: AsyncMutex::new(()),
            process: AsyncMutex::new(None),
            reclaim: ReclaimCoordinator::new(),
            #[cfg(all(test, unix))]
            reclaim_barrier: Mutex::new(None),
            #[cfg(test)]
            spawn_barrier: None,
            #[cfg(test)]
            execute_barrier: None,
            #[cfg(test)]
            reclaim_proof_override: None,
        }) as Box<dyn Session>)
    }
}

fn probe_exit_refusal(code: Option<i32>) -> Refused {
    let refusal = refused(Refusal::ProbeFailed, "omp headless probe failed")
        .with_stage(FailureStage::Startup);
    match code {
        Some(exit_code) => refusal.with_exit_code(exit_code),
        None => refusal,
    }
}

async fn wait_for_exit(tree: &mut ProcessTree, deadline: Instant) -> Result<Option<i32>, Refused> {
    let mut backoff = Duration::from_millis(2);
    loop {
        match tree.leader() {
            LeaderState::Exited(status) => return Ok(status.code()),
            LeaderState::AlreadyReaped => return Ok(None),
            LeaderState::ObservationFailed => {
                return Err(protocol_error(
                    "omp headless process exit cannot be observed",
                ));
            }
            LeaderState::Alive => {}
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(Refused::from(Refusal::Timeout).with_stage(FailureStage::Startup));
        }
        tokio::time::sleep(backoff.min(remaining)).await;
        backoff = (backoff * 2).min(Duration::from_millis(25));
    }
}

#[cfg(test)]
#[derive(Default)]
struct SpawnBarrier {
    spawned: Notify,
    published: Notify,
    release: Notify,
    close_started: Notify,
    cancel_started: Notify,
    pgid: Mutex<Option<u32>>,
}

#[cfg(test)]
#[derive(Default)]
struct ExecuteBarrier {
    finished: Notify,
    release: Notify,
    cancel_started: Notify,
}

/// A live session that spawns one isolated process per StructuredShot turn.
#[non_exhaustive]
pub struct OmpStructuredShotSession {
    handle: SessionHandle,
    capabilities: Capabilities,
    runtime: RuntimeHandle,
    registry: RuntimeRegistry,
    program: PathBuf,
    args: Vec<String>,
    extra_args: Vec<String>,
    cwd: PathBuf,
    model: Option<ModelSelection>,
    reasoning_effort: Option<String>,
    env: Vec<(String, OsString)>,
    closed: AtomicBool,
    active: AtomicBool,
    cancel_requested: AtomicBool,
    prompt_dispatched: AtomicBool,
    cancel_notify: Notify,
    cancel_complete: AsyncMutex<Option<Result<(), Refused>>>,
    turning: AsyncMutex<()>,
    process: AsyncMutex<Option<ProcessTree>>,
    reclaim: Arc<ReclaimCoordinator>,
    #[cfg(all(test, unix))]
    reclaim_barrier: Mutex<Option<Arc<Notify>>>,
    #[cfg(test)]
    spawn_barrier: Option<Arc<SpawnBarrier>>,
    #[cfg(test)]
    execute_barrier: Option<Arc<ExecuteBarrier>>,
    #[cfg(test)]
    reclaim_proof_override: Option<ReclaimProof>,
}

struct TurnDropGuard<'a> {
    session: &'a OmpStructuredShotSession,
    armed: bool,
}

impl Drop for TurnDropGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let session = self.session;
        session.closed.store(true, Ordering::Release);
        session.active.store(false, Ordering::Release);
        session.cancel_notify.notify_waiters();
    }
}

impl OmpStructuredShotSession {
    async fn wait_for_exit(&self) -> Result<Option<i32>, Refused> {
        let mut backoff = Duration::from_millis(2);
        loop {
            let state = {
                let mut process = self.process.lock().await;
                process.as_mut().map(ProcessTree::leader)
            };
            match state {
                Some(LeaderState::Exited(status)) => return Ok(status.code()),
                Some(LeaderState::AlreadyReaped) | None => return Ok(None),
                Some(LeaderState::ObservationFailed) => {
                    return Err(protocol_error(
                        "omp headless process exit cannot be observed",
                    ));
                }
                Some(LeaderState::Alive) => {}
            }
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(Duration::from_millis(25));
        }
    }

    async fn reclaim(&self, reason: ReclaimReason, abort: AbortObservation) -> ReclaimProof {
        if let Some(proof) = self.reclaim.proof() {
            return proof;
        }
        #[cfg(all(test, unix))]
        let barrier = self.reclaim_barrier();
        // Hold the process lock across take and claim (mirroring
        // `DshSession::reclaim_tree_and_wait`): `reset` and `claim` only run
        // under this lock, so no concurrent caller can claim first and let a
        // synthetic `pgid: None` proof win over a live tree.
        let started = {
            let mut process = self.process.lock().await;
            if self.reclaim.claimed() {
                false
            } else {
                let tree = process.take();
                // Reclaim runs in a detached task so cancelling a caller can
                // never leave the claim inflight without a proof.
                self.reclaim.claim(async move {
                    #[cfg(all(test, unix))]
                    if let Some(barrier) = barrier {
                        barrier.notified().await;
                    }
                    match tree {
                        Some(tree) => {
                            tree.reclaim(ReclaimRequest {
                                reason,
                                abort,
                                budget: ReclaimCoordinator::default_budget(),
                            })
                            .await
                        }
                        None => ReclaimProof {
                            pgid: None,
                            reason,
                            leader_exit: LeaderExit::NotObserved,
                            tree_exit: TreeExit::Gone,
                            abort,
                            cleanup: Cleanup::NotNeeded,
                        },
                    }
                })
            }
        };
        // A losing claim already has an owner waiting on the shared proof;
        // waiting here returns that proof without taking a live tree.
        debug_assert!(started || self.reclaim.claimed());
        self.reclaim.wait().await
    }

    #[cfg(all(test, unix))]
    fn set_reclaim_barrier(&self, barrier: Arc<Notify>) {
        *self
            .reclaim_barrier
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(barrier);
    }

    #[cfg(all(test, unix))]
    fn reclaim_barrier(&self) -> Option<Arc<Notify>> {
        self.reclaim_barrier
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    async fn execute(&self, stdio: TreeStdio, prompt: &str) -> Result<String, Refused> {
        let TreeStdio { mut stdin, stdout } = stdio;
        let write = async {
            write_prompt(
                &mut stdin,
                prompt,
                &self.cancel_requested,
                &self.cancel_notify,
                &self.prompt_dispatched,
            )
            .await?;
            drop(stdin);
            Ok::<_, Refused>(())
        };
        let leader_exited_at = Mutex::new(None);
        let leader_notify = Notify::new();
        let read = read_transcript(
            stdout,
            &self.cancel_requested,
            &self.cancel_notify,
            &leader_exited_at,
            &leader_notify,
        );
        let exit = async {
            let code = self.wait_for_exit().await?;
            *leader_exited_at
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = Some(Instant::now());
            leader_notify.notify_one();
            Ok::<_, Refused>(code)
        };
        let ((), (yielded, agent_end), code) =
            tokio::try_join!(write, read, exit).map_err(|error| {
                let dispatched =
                    error.prompt_dispatched || self.prompt_dispatched.load(Ordering::Acquire);
                error.with_prompt_dispatched(dispatched)
            })?;
        let dispatched = self.prompt_dispatched.load(Ordering::Acquire);
        outcome_for_exit(code, yielded, agent_end)
            .map_err(|error| error.with_prompt_dispatched(dispatched))
    }

    async fn run_turn(
        &self,
        task: crate::StructuredShotTask,
        sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        let overlay = render_overlay(self.model.as_ref())
            .map_err(|error| error.with_default_stage(FailureStage::PromptDispatch))?;
        let guard = TurnGuard::new(Some(&task.output_schema), Some(&overlay))
            .map_err(|error| error.with_default_stage(FailureStage::PromptDispatch))?;
        let mut args: Vec<OsString> = self.args.iter().map(OsString::from).collect();
        args.push(OsString::from("--config"));
        args.push(OsString::from(guard.overlay_path()));
        if let Some(model) = &self.model {
            args.push(OsString::from("--model"));
            args.push(OsString::from(format_model_arg(model)));
        }
        if let Some(effort) = self.reasoning_effort.as_deref() {
            args.push(OsString::from("--thinking"));
            args.push(OsString::from(effort));
        }
        args.push(OsString::from("--output-schema"));
        args.push(OsString::from(guard.schema_path()));
        if let Some(instructions) = &task.instructions {
            args.push(OsString::from("--system-prompt"));
            args.push(OsString::from(instructions));
        }
        args.extend(self.extra_args.iter().map(OsString::from));
        let (stdio, stderr_state, stderr_task) =
            {
                let mut process = self.process.lock().await;
                if self.closed.load(Ordering::Acquire) {
                    return Err(Refused::from(Refusal::HandleClosed)
                        .with_stage(FailureStage::PromptDispatch));
                }
                if let Some(proof) = self.reclaim.proof()
                    && ensure_reclaimed(&proof).is_err()
                {
                    self.closed.store(true, Ordering::Release);
                    return Err(Refused::from(Refusal::HandleClosed)
                        .with_stage(FailureStage::PromptDispatch));
                }
                if self.cancel_requested.load(Ordering::Acquire) {
                    return Err(
                        Refused::from(Refusal::Cancelled).with_stage(FailureStage::PromptDispatch)
                    );
                }
                self.registry
                    .revalidate(&self.runtime)
                    .map_err(|error| error.with_default_stage(FailureStage::PromptDispatch))?;
                self.reclaim.reset();
                let (spawned, stderr) =
                    spawn_process(&self.program, &args, &self.cwd, &self.env).await?;
                let (tree, stdio) = spawned.into_parts();
                let stderr_state = Arc::new(Mutex::new(StderrTail::new(MAX_STDERR_TAIL_BYTES)));
                let stderr_task = AbortOnDrop::new(tokio::spawn(drain_stderr_tail(
                    stderr,
                    Arc::clone(&stderr_state),
                )));
                #[cfg(test)]
                if let Some(barrier) = &self.spawn_barrier {
                    *barrier.pgid.lock().expect("spawn pgid lock") = Some(tree.id().pgid);
                    barrier.spawned.notify_one();
                    barrier.release.notified().await;
                }
                *process = Some(tree);
                #[cfg(test)]
                if let Some(barrier) = &self.spawn_barrier {
                    barrier.published.notify_one();
                }
                (stdio, stderr_state, stderr_task)
            };
        let result = self.execute(stdio, &task.prompt).await;
        #[cfg(test)]
        if let Some(barrier) = &self.execute_barrier {
            barrier.finished.notify_one();
            barrier.release.notified().await;
        }
        let result = if self.cancel_requested.load(Ordering::Acquire) {
            let (prompt_dispatched, observed) = match &result {
                Ok(_) => (true, None),
                Err(error) => (error.prompt_dispatched, Some(error)),
            };
            let mut cancelled = Refused::from(Refusal::Cancelled)
                .with_stage(FailureStage::Cancel)
                .with_prompt_dispatched(prompt_dispatched);
            if let Some(error) = observed {
                cancelled = cancelled.with_observed_codes(error);
            }
            Err(cancelled)
        } else {
            result
        };
        let reason = match &result {
            Err(error) => reclaim_reason_for(error),
            Ok(_) => ReclaimReason::Shutdown,
        };
        let abort = if self.cancel_requested.load(Ordering::Acquire)
            || matches!(reason, ReclaimReason::Cancelled | ReclaimReason::Timeout)
        {
            AbortObservation::Requested
        } else {
            AbortObservation::NotRequested
        };
        let proof = self.reclaim(reason, abort).await;
        finish_stderr(stderr_task.into_inner()).await;
        #[cfg(test)]
        let proof = self.reclaim_proof_override.clone().unwrap_or(proof);
        let result = result.map_err(|error| {
            let tail = stderr_state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            append_stderr_diagnostic(error, &tail).with_default_stage(FailureStage::Stream)
        });
        let result = with_reclaim_verdict(result, &proof);
        if ensure_reclaimed(&proof).is_err() {
            self.closed.store(true, Ordering::Release);
        }
        let cancelled = self.cancel_requested.load(Ordering::Acquire);
        let delta = match result {
            Ok(delta) if !cancelled => delta,
            Ok(_) => {
                return Ok(TurnOutcome {
                    stop: StopReason::Cancelled,
                    usage: None,
                });
            }
            Err(error) if cancelled && error.code == Refusal::Cancelled => {
                return Ok(TurnOutcome {
                    stop: StopReason::Cancelled,
                    usage: None,
                });
            }
            Err(error) => return Err(error),
        };
        let dispatched = self.prompt_dispatched.load(Ordering::Acquire);
        sink.push(TurnFrame::Text { delta }).map_err(|error| {
            error
                .with_default_stage(FailureStage::Stream)
                .with_prompt_dispatched(dispatched)
        })?;
        Ok(TurnOutcome {
            stop: StopReason::EndTurn,
            usage: None,
        })
    }
}

#[async_trait]
impl Session for OmpStructuredShotSession {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn id(&self) -> SessionHandle {
        self.handle.clone()
    }

    fn capabilities(&self) -> Capabilities {
        self.capabilities
    }

    fn prompt_dispatched(&self) -> bool {
        self.prompt_dispatched.load(Ordering::Acquire)
    }

    async fn attest(&self) -> Result<Attestation, Refused> {
        Err(Refused::from(Refusal::Unsupported).with_stage(FailureStage::PreludeSeal))
    }

    async fn turn(
        &self,
        request: TurnRequest,
        sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        if self.closed.load(Ordering::Acquire) {
            return Err(
                Refused::from(Refusal::HandleClosed).with_stage(FailureStage::PromptDispatch)
            );
        }
        let _turning = self.turning.lock().await;
        if self.closed.load(Ordering::Acquire) {
            return Err(
                Refused::from(Refusal::HandleClosed).with_stage(FailureStage::PromptDispatch)
            );
        }
        let TurnRequest::StructuredShot(task) = request else {
            return Err(
                Refused::from(Refusal::Unsupported).with_stage(FailureStage::PromptDispatch)
            );
        };
        self.cancel_requested.store(false, Ordering::Release);
        self.prompt_dispatched.store(false, Ordering::Release);
        *self.cancel_complete.lock().await = None;
        self.active.store(true, Ordering::Release);
        let mut drop_guard = TurnDropGuard {
            session: self,
            armed: true,
        };
        let result = self.run_turn(task, sink).await;
        let outcome = if self.cancel_requested.load(Ordering::Acquire) {
            match result {
                Err(error) if error.code == Refusal::Cancelled => Ok(TurnOutcome {
                    stop: StopReason::Cancelled,
                    usage: None,
                }),
                other => other,
            }
        } else {
            result
        };
        let dispatched = self.prompt_dispatched.load(Ordering::Acquire);
        let cancel_result = match &outcome {
            Ok(turn_outcome) if turn_outcome.stop == StopReason::Cancelled => Ok(()),
            Ok(_) => Err(Refused::from(Refusal::InvalidInput)
                .with_stage(FailureStage::Cancel)
                .with_prompt_dispatched(dispatched)),
            Err(error) => Err(Refused::new(error.code, error.message.clone())
                .with_prompt_dispatched(error.prompt_dispatched)
                .with_observed_codes(error)
                .with_stage(FailureStage::Cancel)),
        };
        *self.cancel_complete.lock().await = Some(cancel_result);
        self.active.store(false, Ordering::Release);
        drop_guard.armed = false;
        outcome
    }

    async fn cancel(&self) -> Result<(), Refused> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Refused::from(Refusal::HandleClosed).with_stage(FailureStage::Cancel));
        }
        if !self.active.load(Ordering::Acquire) {
            return Err(Refused::from(Refusal::InvalidInput).with_stage(FailureStage::Cancel));
        }
        if self.cancel_requested.swap(true, Ordering::AcqRel) {
            return Err(Refused::from(Refusal::InvalidInput).with_stage(FailureStage::Cancel));
        }
        #[cfg(test)]
        if let Some(barrier) = &self.spawn_barrier {
            barrier.cancel_started.notify_one();
        }
        #[cfg(test)]
        if let Some(barrier) = &self.execute_barrier {
            barrier.cancel_started.notify_one();
        }
        self.cancel_notify.notify_waiters();
        let proof = self
            .reclaim(ReclaimReason::Cancelled, AbortObservation::Requested)
            .await;
        ensure_reclaimed(&proof)?;
        let _turning = tokio::time::timeout(CANCEL_JOIN_BUDGET, self.turning.lock())
            .await
            .map_err(|_| Refused::from(Refusal::Timeout).with_stage(FailureStage::Cancel))?;
        match self.cancel_complete.lock().await.take() {
            Some(result) => result,
            None => Ok(()),
        }
    }

    async fn close(&self) -> Result<ReclaimProof, Refused> {
        #[cfg(test)]
        if let Some(barrier) = &self.spawn_barrier {
            barrier.close_started.notify_one();
        }
        {
            let _process = self.process.lock().await;
            self.closed.store(true, Ordering::Release);
            if self.active.load(Ordering::Acquire) {
                self.cancel_requested.store(true, Ordering::Release);
            }
        }
        self.cancel_notify.notify_waiters();
        let active =
            self.active.load(Ordering::Acquire) || self.cancel_requested.load(Ordering::Acquire);
        let abort = if active {
            AbortObservation::Requested
        } else {
            AbortObservation::NotRequested
        };
        let reason = if active {
            ReclaimReason::Cancelled
        } else {
            ReclaimReason::Shutdown
        };
        let proof = self.reclaim(reason, abort).await;
        let _turning = tokio::time::timeout(CANCEL_JOIN_BUDGET, self.turning.lock())
            .await
            .map_err(|_| Refused::from(Refusal::Timeout).with_stage(FailureStage::Reclaim))?;
        ensure_reclaimed(&proof)?;
        Ok(proof)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::VerifiedRuntime;
    use crate::hub::BoundedSession;
    use std::error::Error;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;
    use std::task::Poll;
    use tempfile::TempDir;

    const WAIT_BUDGET: Duration = Duration::from_secs(10);
    const SUCCESS_SCRIPT: &str = r#"#!/bin/sh
cat >/dev/null
while [ ! -f release ]; do sleep 0.01; done
printf '%s\n' '{"type":"tool_execution_end","toolName":"yield","isError":false,"result":{"details":{"status":"success","data":{"answer":42}}}}' '{"type":"agent_end"}'
"#;
    const YIELD_SCRIPT: &str = r#"#!/bin/sh
cat >/dev/null
printf '%s\n' '{"type":"tool_execution_end","toolName":"yield","isError":false,"result":{"details":{"status":"success","data":{"answer":42}}}}' '{"type":"agent_end"}'
"#;
    const HANG_SCRIPT: &str = r#"#!/bin/sh
sleep 60 &
child=$!
printf '%s %s\n' "$$" "$child" > pids.tmp && mv pids.tmp pids && : > ready
cat >/dev/null
wait
"#;
    const NON_READING_SCRIPT: &str = r#"#!/bin/sh
exec sleep 60
"#;
    const YIELD_LINE: &str = r#"{"type":"tool_execution_end","toolName":"yield","isError":false,"result":{"details":{"status":"success","data":{"answer":42}}}}"#;
    const AGENT_END_LINE: &str = r#"{"type":"agent_end"}"#;

    #[derive(Default, Clone)]
    struct Recorder(std::sync::Arc<Mutex<Vec<TurnFrame>>>);

    impl Recorder {
        fn frames(&self) -> Vec<TurnFrame> {
            self.0.lock().expect("recorder lock").clone()
        }
    }

    impl FrameSink for Recorder {
        fn push(&mut self, frame: TurnFrame) -> Result<(), Refused> {
            self.0.lock().expect("recorder lock").push(frame);
            Ok(())
        }
    }

    struct ReclaimCheckingRecorder {
        frames: Recorder,
        reclaim: Arc<ReclaimCoordinator>,
    }

    impl FrameSink for ReclaimCheckingRecorder {
        fn push(&mut self, frame: TurnFrame) -> Result<(), Refused> {
            let proof = self
                .reclaim
                .proof()
                .expect("final frame emitted before reclaim proof");
            assert!(
                ensure_reclaimed(&proof).is_ok(),
                "final frame emitted before clean reclaim: {proof:?}"
            );
            self.frames.push(frame)
        }
    }

    struct ReleaseOnDrop(PathBuf);

    impl Drop for ReleaseOnDrop {
        fn drop(&mut self) {
            let _ = fs::write(&self.0, b"");
        }
    }

    struct ProcessTeardown {
        pgid: u32,
        barrier: Arc<SpawnBarrier>,
        armed: bool,
    }

    impl Drop for ProcessTeardown {
        fn drop(&mut self) {
            if !self.armed {
                return;
            }
            self.barrier.release.notify_one();
            let _ = Command::new("/bin/kill")
                .arg("-KILL")
                .arg(format!("-{}", self.pgid))
                .status();
        }
    }

    fn request(_deadline: Option<Duration>) -> TurnRequest {
        request_with_prompt("deterministic prompt".to_owned(), None)
    }

    fn request_with_prompt(prompt: String, _deadline: Option<Duration>) -> TurnRequest {
        TurnRequest::StructuredShot(crate::StructuredShotTask {
            prompt,
            output_schema: serde_json::json!({"type": "object"}),
            instructions: None,
        })
    }

    fn write_executable(root: &Path, script: &str) {
        let program = root.join("omp");
        fs::write(&program, script).expect("write fixture executable");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755))
            .expect("fixture executable mode");
    }

    fn protocol_script(body: &str) -> String {
        format!(
            "#!/bin/sh\noverlay=''\nprev=''\nfor arg do\n  if [ \"$prev\" = '--config' ]; then overlay=$arg; fi\n  prev=$arg\n  schema=$arg\ndone\nprintf '%s\\n' \"$overlay\" \"$schema\" > private-paths\n{body}\n"
        )
    }

    fn success_suffix() -> String {
        format!("{YIELD_LINE}\n{AGENT_END_LINE}\n")
    }

    fn assert_private_cleanup(root: &Path) {
        let observed = fs::read_to_string(root.join("private-paths")).expect("private paths");
        let mut paths = observed.lines();
        let overlay = PathBuf::from(paths.next().expect("private overlay path"));
        let schema = PathBuf::from(paths.next().expect("private schema path"));
        assert!(
            !overlay.exists(),
            "private overlay survived: {}",
            overlay.display()
        );
        assert!(
            !schema.exists(),
            "private schema survived: {}",
            schema.display()
        );
        let guard = schema.parent().expect("private schema guard");
        assert!(
            !guard.exists(),
            "private guard survived: {}",
            guard.display()
        );
    }

    type FixtureResult = (Result<TurnOutcome, Refused>, Vec<TurnFrame>, ReclaimProof);
    type TurnJoin = tokio::task::JoinHandle<Result<TurnOutcome, Refused>>;

    async fn run_session_fixture(root: &Path, script: &str, prompt: &str) -> FixtureResult {
        write_executable(root, script);
        let session = test_session(root, None);
        let mut recorder = Recorder::default();
        let result = session
            .turn(request_with_prompt(prompt.to_owned(), None), &mut recorder)
            .await;
        let proof = session.close().await.expect("close fixture session");
        assert_clean_proof(&proof);
        assert_private_cleanup(root);
        (result, recorder.frames(), proof)
    }

    async fn run_fixture(script: &str, prompt: &str) -> FixtureResult {
        let root = tempfile::tempdir().expect("fixture root");
        run_session_fixture(root.path(), script, prompt).await
    }

    async fn run_transcript_fixture(transcript: &[u8]) -> FixtureResult {
        let root = tempfile::tempdir().expect("fixture root");
        fs::write(root.path().join("transcript"), transcript).expect("fixture transcript");
        run_session_fixture(
            root.path(),
            &protocol_script("cat >/dev/null\ncat transcript"),
            "deterministic prompt",
        )
        .await
    }

    fn assert_protocol_failure(
        result: &Result<TurnOutcome, Refused>,
        frames: &[TurnFrame],
        case: &str,
    ) {
        let error = result
            .as_ref()
            .expect_err(&format!("{case} must fail closed"));
        assert_eq!(
            error.code,
            Refusal::ProtocolError,
            "{case}: unexpected refusal {error:?}"
        );
        assert!(frames.is_empty(), "{case}: emitted frames {frames:?}");
    }

    fn auth_stderr() -> StderrTail {
        let mut tail = StderrTail::default();
        tail.push(b"401 Unauthorized: API_KEY=sentinel-structured-shot-key /private/path\n");
        tail
    }

    fn line_bound_transcript(line_bytes: usize) -> Vec<u8> {
        let mut transcript = br#"{"type":"noop"}"#.to_vec();
        assert!(line_bytes > transcript.len(), "line bound is too small");
        transcript.resize(line_bytes, b' ');
        transcript.push(b'\n');
        transcript.extend_from_slice(success_suffix().as_bytes());
        transcript
    }

    fn padded_noop_transcript(extra_byte: bool) -> Vec<u8> {
        let suffix = success_suffix();
        let target = MAX_TRANSCRIPT_BYTES + usize::from(extra_byte);
        let filler_bytes = MAX_TRANSCRIPT_BYTES - suffix.len();
        let lines = 64;
        let base = filler_bytes / lines;
        let remainder = filler_bytes % lines;
        assert!(base <= MAX_LINE_BYTES, "filler line exceeds the line bound");
        let mut transcript = Vec::with_capacity(target);
        for index in 0..lines {
            let line_bytes = base + usize::from(index < remainder);
            let prefix = br#"{"type":"noop"}"#;
            assert!(
                line_bytes > prefix.len(),
                "filler line is too small for its JSON prefix"
            );
            transcript.extend_from_slice(prefix);
            transcript.resize(transcript.len() + line_bytes - prefix.len() - 1, b' ');
            transcript.push(b'\n');
        }
        transcript.extend_from_slice(suffix.as_bytes());
        if extra_byte {
            transcript.push(b'\n');
        }
        assert_eq!(transcript.len(), target, "transcript bound fixture size");
        transcript
    }

    fn test_session(root: &Path, barrier: Option<Arc<SpawnBarrier>>) -> OmpStructuredShotSession {
        let program = root.join("omp");
        let registry = RuntimeRegistry::new();
        let verification_path = if program.is_file() {
            program.clone()
        } else {
            PathBuf::from("/bin/sh")
        };
        let verified = VerifiedRuntime::verify(
            "omp-headless".to_owned(),
            vec![crate::ProfileBinding {
                id: "structured".to_owned(),
                profiles: vec![SessionProfile::StructuredShot],
                transport: Transport::Rpc {
                    protocol: "omp-headless".to_owned(),
                    args: Vec::new(),
                },
            }],
            None,
            &verification_path,
        )
        .expect("verify fixture omp");
        let runtime = registry.issue(verified);
        OmpStructuredShotSession {
            handle: SessionHandle::mint(),
            capabilities: support_levels()
                .narrowed(&declared_capabilities())
                .to_capabilities(),
            runtime,
            registry,
            program,
            args: HEADLESS_ARGS.iter().map(|arg| (*arg).to_owned()).collect(),
            extra_args: Vec::new(),
            cwd: root.to_path_buf(),
            model: None,
            reasoning_effort: None,
            env: Vec::new(),
            closed: AtomicBool::new(false),
            active: AtomicBool::new(false),
            cancel_requested: AtomicBool::new(false),
            prompt_dispatched: AtomicBool::new(false),
            cancel_notify: Notify::new(),
            cancel_complete: AsyncMutex::new(None),
            turning: AsyncMutex::new(()),
            process: AsyncMutex::new(None),
            reclaim: ReclaimCoordinator::new(),
            #[cfg(all(test, unix))]
            reclaim_barrier: Mutex::new(None),
            spawn_barrier: barrier,
            execute_barrier: None,
            reclaim_proof_override: None,
        }
    }

    fn group_members(pgid: u32) -> Vec<u32> {
        let output = Command::new("/bin/ps")
            .args(["-axo", "pgid=,stat=,pid="])
            .output()
            .expect("ps");
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| {
                let mut fields = line.split_whitespace();
                let group: u32 = fields.next()?.parse().ok()?;
                let stat = fields.next()?;
                let pid: u32 = fields.next()?.parse().ok()?;
                (group == pgid && !stat.starts_with('Z')).then_some(pid)
            })
            .collect()
    }

    fn assert_clean_proof(proof: &ReclaimProof) {
        assert!(proof.pgid.is_some(), "missing process group: {proof:?}");
        assert!(
            matches!(proof.tree_exit, TreeExit::Gone | TreeExit::ZombiesOnly),
            "tree was not reclaimed: {proof:?}"
        );
        assert!(
            matches!(proof.cleanup, Cleanup::Done { .. }),
            "cleanup did not finish: {proof:?}"
        );
    }

    async fn wait_for_file(path: &Path) {
        tokio::time::timeout(WAIT_BUDGET, async {
            while !path.exists() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|error| panic!("fixture never wrote {}: {error}", path.display()));
    }

    async fn spawn_blocked_turn(
        timeout: Option<Duration>,
    ) -> (Arc<BoundedSession>, TurnJoin, Recorder, TempDir) {
        let root = tempfile::tempdir().expect("fixture root");
        write_executable(root.path(), NON_READING_SCRIPT);
        let barrier = Arc::new(SpawnBarrier::default());
        barrier.release.notify_one();
        let session = Arc::new(BoundedSession::new(
            Box::new(test_session(root.path(), Some(Arc::clone(&barrier)))),
            timeout,
        ));
        let recorder = Recorder::default();
        let turn_session = Arc::clone(&session);
        let mut turn_recorder = recorder.clone();
        let turn = tokio::spawn(async move {
            turn_session
                .turn(
                    request_with_prompt("x".repeat(1024 * 1024), None),
                    &mut turn_recorder,
                )
                .await
        });
        tokio::time::timeout(WAIT_BUDGET, barrier.published.notified())
            .await
            .expect("blocked-write publication settle budget");
        tokio::task::yield_now().await;
        (session, turn, recorder, root)
    }

    async fn assert_blocked_write_survives(timeout: Option<Duration>, elapsed: Duration) {
        let (session, turn, recorder, _root) = spawn_blocked_turn(timeout).await;
        tokio::time::advance(elapsed).await;
        tokio::task::yield_now().await;
        assert!(
            !turn.is_finished(),
            "blocked write hit an implicit timeout before {elapsed:?}"
        );

        let close_session = Arc::clone(&session);
        let (proof, outcome) = tokio::time::timeout(WAIT_BUDGET, async {
            tokio::join!(close_session.close(), turn)
        })
        .await
        .expect("blocked-write close/turn settle budget");
        let proof = proof.expect("close blocked-write session");
        let outcome = outcome
            .expect("blocked-write turn join")
            .expect("cancelled blocked-write outcome");
        assert_eq!(outcome.stop, StopReason::Cancelled);
        assert!(recorder.frames().is_empty());
        assert_clean_proof(&proof);
        assert!(group_members(proof.pgid.expect("blocked-write pgid")).is_empty());
    }

    struct HungTurn {
        session: Arc<OmpStructuredShotSession>,
        turn: TurnJoin,
        recorder: Recorder,
        teardown: ProcessTeardown,
        pgid: u32,
        _root: TempDir,
    }

    async fn hung_turn() -> HungTurn {
        let root = tempfile::tempdir().expect("fixture root");
        write_executable(root.path(), HANG_SCRIPT);
        let barrier = Arc::new(SpawnBarrier::default());
        barrier.release.notify_one();
        let session = Arc::new(test_session(root.path(), Some(Arc::clone(&barrier))));
        let recorder = Recorder::default();
        let turn_session = Arc::clone(&session);
        let mut turn_recorder = recorder.clone();
        let turn =
            tokio::spawn(async move { turn_session.turn(request(None), &mut turn_recorder).await });
        tokio::time::timeout(WAIT_BUDGET, barrier.published.notified())
            .await
            .expect("hung-turn publication settle budget");
        let pgid = *barrier
            .pgid
            .lock()
            .expect("spawn pgid lock")
            .as_ref()
            .expect("spawned tree pgid");
        let teardown = ProcessTeardown {
            pgid,
            barrier: Arc::clone(&barrier),
            armed: true,
        };
        wait_for_file(&root.path().join("ready")).await;
        let pids = fs::read_to_string(root.path().join("pids"))
            .expect("fixture pids")
            .split_whitespace()
            .map(|pid| pid.parse::<u32>().expect("numeric fixture pid"))
            .collect::<Vec<_>>();
        assert_eq!(pids.len(), 2, "leader and descendant pids: {pids:?}");
        assert_eq!(pids[0], pgid, "fixture leader must match the spawned pgid");
        HungTurn {
            session,
            turn,
            recorder,
            teardown,
            pgid,
            _root: root,
        }
    }

    async fn assert_turn_survives_former_budget(deadline: Option<Duration>, elapsed: Duration) {
        let root = tempfile::tempdir().expect("fixture root");
        write_executable(root.path(), SUCCESS_SCRIPT);
        let release = root.path().join("release");
        let _release = ReleaseOnDrop(release.clone());
        let barrier = Arc::new(SpawnBarrier::default());
        barrier.release.notify_one();
        let session = Arc::new(test_session(root.path(), Some(Arc::clone(&barrier))));
        let recorder = Recorder::default();
        let turn_session = Arc::clone(&session);
        let mut turn_recorder = recorder.clone();
        let turn = tokio::spawn(async move {
            turn_session
                .turn(request(deadline), &mut turn_recorder)
                .await
        });

        tokio::time::timeout(WAIT_BUDGET, barrier.published.notified())
            .await
            .expect("turn publication settle budget");
        tokio::time::advance(elapsed).await;
        tokio::time::resume();
        fs::write(release, b"").expect("release fixture");
        let outcome = tokio::time::timeout(WAIT_BUDGET, turn)
            .await
            .expect("turn settle budget")
            .expect("turn join")
            .expect("turn outcome");
        assert_eq!(outcome.stop, StopReason::EndTurn);

        let frames = recorder.frames();
        assert_eq!(frames.len(), 1, "only the yielded JSON may be framed");
        let TurnFrame::Text { delta } = &frames[0] else {
            panic!("expected one Text frame, got {:?}", frames[0]);
        };
        let emitted: Value = serde_json::from_str(delta).expect("yielded JSON text frame");
        assert_eq!(emitted, serde_json::json!({"answer": 42}));
        let proof = tokio::time::timeout(WAIT_BUDGET, session.close())
            .await
            .expect("close settle budget")
            .expect("close session");
        assert_clean_proof(&proof);
    }

    #[tokio::test]
    async fn leader_exit_ends_transcript_without_stdout_eof() {
        let root = tempfile::tempdir().expect("fixture root");
        let script = format!(
            "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' '{YIELD_LINE}' '{AGENT_END_LINE}'\n/bin/sleep 30 &\nexit 0\n"
        );
        write_executable(root.path(), &script);
        let session = test_session(root.path(), None);
        let mut recorder = Recorder::default();
        let outcome = tokio::time::timeout(WAIT_BUDGET, session.turn(request(None), &mut recorder))
            .await
            .expect("turn must not wait for descendant-held stdout EOF")
            .expect("leader exit yields the structured outcome");
        assert_eq!(outcome.stop, StopReason::EndTurn);
        let frames = recorder.frames();
        assert_eq!(frames.len(), 1, "only the yielded JSON may be framed");
        let TurnFrame::Text { delta } = &frames[0] else {
            panic!("expected one Text frame, got {:?}", frames[0]);
        };
        let emitted: Value = serde_json::from_str(delta).expect("yielded JSON text frame");
        assert_eq!(emitted, serde_json::json!({"answer": 42}));
        let proof = session.close().await.expect("close holder session");
        assert_clean_proof(&proof);
    }

    #[tokio::test]
    async fn leader_exit_drain_is_bounded_despite_descendant_chatter() {
        let root = tempfile::tempdir().expect("fixture root");
        let noise = r#"{"type":"noise"}"#;
        let script = format!(
            "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' '{YIELD_LINE}' '{AGENT_END_LINE}'\n( i=0; while [ $i -lt 200 ]; do printf '%s\\n' '{noise}'; i=$((i+1)); sleep 0.05; done ) 2>/dev/null &\nexit 0\n"
        );
        write_executable(root.path(), &script);
        let session = test_session(root.path(), None);
        let mut recorder = Recorder::default();
        let started = Instant::now();
        let outcome = tokio::time::timeout(WAIT_BUDGET, session.turn(request(None), &mut recorder))
            .await
            .expect("turn must end after the bounded leader-exit drain")
            .expect("leader exit yields the structured outcome");
        assert_eq!(outcome.stop, StopReason::EndTurn);
        // Bounded by the 200ms drain plus the default reclaim budget, not the 10s chatter.
        assert!(
            started.elapsed() < Duration::from_secs(6),
            "descendant chatter extended the leader-exit drain: {:?}",
            started.elapsed()
        );
        let frames = recorder.frames();
        assert_eq!(frames.len(), 1, "only the yielded JSON may be framed");
        let proof = session.close().await.expect("close chatter session");
        assert_clean_proof(&proof);
    }

    #[tokio::test]
    async fn success_frame_waits_for_clean_reclaim() {
        let root = tempfile::tempdir().expect("fixture root");
        write_executable(root.path(), YIELD_SCRIPT);
        let session = Arc::new(test_session(root.path(), None));
        let mut recorder = ReclaimCheckingRecorder {
            frames: Recorder::default(),
            reclaim: Arc::clone(&session.reclaim),
        };

        let outcome = session
            .turn(request(None), &mut recorder)
            .await
            .expect("successful StructuredShot turn");
        assert_eq!(outcome.stop, StopReason::EndTurn);
        let frames = recorder.frames.frames();
        assert_eq!(frames.len(), 1, "success emitted {frames:?}");
        let TurnFrame::Text { delta } = &frames[0] else {
            panic!("success did not emit Text: {frames:?}");
        };
        let emitted: Value = serde_json::from_str(delta).expect("yielded JSON text frame");
        assert_eq!(emitted, serde_json::json!({"answer": 42}));
        let proof = session.close().await.expect("close successful session");
        assert_clean_proof(&proof);
    }

    #[tokio::test]
    async fn failed_reclaim_after_valid_yield_emits_no_frame() {
        let root = tempfile::tempdir().expect("fixture root");
        write_executable(root.path(), YIELD_SCRIPT);
        let mut session = test_session(root.path(), None);
        session.reclaim_proof_override = Some(ReclaimProof {
            pgid: Some(123),
            reason: ReclaimReason::Shutdown,
            leader_exit: LeaderExit::Gone,
            tree_exit: TreeExit::Gone,
            abort: AbortObservation::NotRequested,
            cleanup: Cleanup::Failed {
                detail: "deterministic reclaim failure".to_owned(),
            },
        });
        let mut recorder = Recorder::default();

        let error = session
            .turn(request(None), &mut recorder)
            .await
            .expect_err("failed reclaim must refuse the yielded turn");
        assert_eq!(error.code, Refusal::ReclaimUnverified);
        assert!(
            recorder.frames().is_empty(),
            "failed reclaim emitted frames: {:?}",
            recorder.frames()
        );
        let proof = session.close().await.expect("close failed-reclaim session");
        assert_clean_proof(&proof);
    }

    #[tokio::test]
    async fn cancel_after_yield_before_reclaim_emits_no_frame() {
        let root = tempfile::tempdir().expect("fixture root");
        write_executable(root.path(), YIELD_SCRIPT);
        let barrier = Arc::new(ExecuteBarrier::default());
        let mut session = test_session(root.path(), None);
        session.execute_barrier = Some(Arc::clone(&barrier));
        let session = Arc::new(session);
        let recorder = Recorder::default();
        let turn_session = Arc::clone(&session);
        let mut turn_recorder = recorder.clone();
        let turn =
            tokio::spawn(async move { turn_session.turn(request(None), &mut turn_recorder).await });
        tokio::time::timeout(WAIT_BUDGET, barrier.finished.notified())
            .await
            .expect("post-execute barrier settle budget");

        let cancel_session = Arc::clone(&session);
        let cancel = tokio::spawn(async move { cancel_session.cancel().await });
        tokio::time::timeout(WAIT_BUDGET, barrier.cancel_started.notified())
            .await
            .expect("cancel startup settle budget");
        barrier.release.notify_one();
        let (cancel_result, turn_result) =
            tokio::time::timeout(WAIT_BUDGET, async { tokio::join!(cancel, turn) })
                .await
                .expect("post-yield cancel/turn settle budget");
        cancel_result.expect("cancel join").expect("cancel session");
        let outcome = turn_result
            .expect("turn join")
            .expect("cancelled turn outcome");
        assert_eq!(outcome.stop, StopReason::Cancelled);
        assert!(
            recorder.frames().is_empty(),
            "post-yield cancel emitted frames: {:?}",
            recorder.frames()
        );
        let proof = session.close().await.expect("close cancelled session");
        assert_clean_proof(&proof);
        assert!(group_members(proof.pgid.expect("cancelled pgid")).is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn unbounded_turn_outlives_the_former_result_budget() {
        assert_turn_survives_former_budget(None, Duration::from_secs(61)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn turn_deadline_longer_than_the_former_result_budget_is_preserved() {
        assert_turn_survives_former_budget(Some(Duration::from_secs(61)), Duration::from_secs(60))
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn unbounded_blocked_write_has_no_implicit_timeout() {
        assert_blocked_write_survives(None, Duration::from_secs(61)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn long_blocked_write_uses_the_session_timeout() {
        assert_blocked_write_survives(Some(Duration::from_secs(61)), Duration::from_secs(60)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn short_session_timeout_bounds_blocked_write() {
        let (session, turn, recorder, _root) =
            spawn_blocked_turn(Some(Duration::from_millis(500))).await;
        for _ in 0..2 {
            tokio::time::advance(Duration::from_millis(750)).await;
            tokio::task::yield_now().await;
        }
        let error = tokio::time::timeout(WAIT_BUDGET, turn)
            .await
            .expect("session timeout did not bound the blocked prompt write")
            .expect("blocked-write turn join")
            .expect_err("blocked write must time out");
        assert_eq!(error.code, Refusal::Timeout);
        assert!(recorder.frames().is_empty());
        let proof = session
            .close()
            .await
            .expect("close timed-out blocked-write session");
        assert_clean_proof(&proof);
        assert!(group_members(proof.pgid.expect("blocked-write pgid")).is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn stale_cancel_permit_does_not_bypass_reused_session_deadline() {
        let root = tempfile::tempdir().expect("fixture root");
        write_executable(root.path(), NON_READING_SCRIPT);
        let barrier = Arc::new(SpawnBarrier::default());
        barrier.release.notify_one();
        let session = Arc::new(BoundedSession::new(
            Box::new(test_session(root.path(), Some(Arc::clone(&barrier)))),
            Some(Duration::from_millis(500)),
        ));
        let raw = session
            .as_any()
            .downcast_ref::<OmpStructuredShotSession>()
            .expect("bounded omp session inner");
        let recorder = Recorder::default();

        let process = raw.process.lock().await;
        let turn_session = Arc::clone(&session);
        let mut turn_recorder = recorder.clone();
        let cancelled_turn =
            tokio::spawn(async move { turn_session.turn(request(None), &mut turn_recorder).await });
        tokio::task::yield_now().await;
        assert!(raw.active.load(Ordering::Acquire));

        let cancel_session = Arc::clone(&session);
        let cancel = tokio::spawn(async move { cancel_session.cancel().await });
        tokio::task::yield_now().await;
        assert!(raw.cancel_requested.load(Ordering::Acquire));
        drop(process);
        let outcome = tokio::time::timeout(WAIT_BUDGET, cancelled_turn)
            .await
            .expect("cancelled-turn settle budget")
            .expect("cancelled-turn join")
            .expect("cancelled-turn outcome");
        assert_eq!(outcome.stop, StopReason::Cancelled);
        tokio::time::timeout(WAIT_BUDGET, cancel)
            .await
            .expect("cancel settle budget")
            .expect("cancel join")
            .expect("cancel session");

        let turn_session = Arc::clone(&session);
        let mut turn_recorder = recorder.clone();
        let turn = tokio::spawn(async move {
            turn_session
                .turn(
                    request_with_prompt("x".repeat(1024 * 1024), None),
                    &mut turn_recorder,
                )
                .await
        });
        tokio::time::timeout(WAIT_BUDGET, barrier.published.notified())
            .await
            .expect("reused-session publication settle budget");
        let pgid = *barrier
            .pgid
            .lock()
            .expect("spawn pgid lock")
            .as_ref()
            .expect("reused-session tree pgid");
        let _teardown = ProcessTeardown {
            pgid,
            barrier: Arc::clone(&barrier),
            armed: true,
        };
        for _ in 0..2 {
            tokio::time::advance(Duration::from_millis(750)).await;
            tokio::task::yield_now().await;
        }
        let error = tokio::time::timeout(WAIT_BUDGET, turn)
            .await
            .expect("stale permit bypassed the reused session timeout")
            .expect("reused-session join")
            .expect_err("reused blocked write must time out");
        assert_eq!(error.code, Refusal::Timeout);
        assert!(recorder.frames().is_empty());
        let proof = session.close().await.expect("close reused-session fixture");
        assert_clean_proof(&proof);
        assert!(group_members(proof.pgid.expect("reused-session pgid")).is_empty());
    }

    #[tokio::test]
    async fn explicit_outer_yield_status_controls_passthrough_and_refusal() {
        let cases = [
            (
                "approved payload is caller data",
                r#"{"type":"tool_execution_end","toolName":"yield","isError":false,"result":{"details":{"status":"success","data":{"status":"approved"}}}}"#,
                Some(serde_json::json!({"status": "approved"})),
            ),
            (
                "nested success payload is caller data",
                r#"{"type":"tool_execution_end","toolName":"yield","isError":false,"result":{"details":{"status":"success","data":{"status":"success","data":1}}}}"#,
                Some(serde_json::json!({"status": "success", "data": 1})),
            ),
            (
                "success with extra siblings",
                r#"{"type":"tool_execution_end","toolName":"yield","isError":false,"result":{"details":{"status":"success","data":{"ok":true},"extra":true}}}"#,
                Some(serde_json::json!({"ok": true})),
            ),
            (
                "terminal type with data",
                r#"{"type":"tool_execution_end","toolName":"yield","isError":false,"result":{"details":{"status":"success","type":"result","data":{"ok":true}}}}"#,
                Some(serde_json::json!({"ok": true})),
            ),
            (
                "null is present data",
                r#"{"type":"tool_execution_end","toolName":"yield","isError":false,"result":{"details":{"status":"success","data":null}}}"#,
                Some(Value::Null),
            ),
            (
                "success missing data",
                r#"{"type":"tool_execution_end","toolName":"yield","isError":false,"result":{"details":{"status":"success"}}}"#,
                None,
            ),
            (
                "section with data",
                r#"{"type":"tool_execution_end","toolName":"yield","isError":false,"result":{"details":{"status":"success","type":["section"],"data":{"ok":true}}}}"#,
                None,
            ),
            (
                "section without data",
                r#"{"type":"tool_execution_end","toolName":"yield","isError":false,"result":{"details":{"status":"success","type":["section"]}}}"#,
                None,
            ),
            (
                "aborted with data",
                r#"{"type":"tool_execution_end","toolName":"yield","isError":false,"result":{"details":{"status":"aborted","data":{"ok":true}}}}"#,
                None,
            ),
            (
                "non-success status",
                r#"{"type":"tool_execution_end","toolName":"yield","isError":false,"result":{"details":{"status":"error","error":"boom"}}}"#,
                None,
            ),
            (
                "missing status",
                r#"{"type":"tool_execution_end","toolName":"yield","isError":false,"result":{"details":{"data":{"ok":true}}}}"#,
                None,
            ),
            (
                "malformed status",
                r#"{"type":"tool_execution_end","toolName":"yield","isError":false,"result":{"details":{"status":7,"data":{"ok":true}}}}"#,
                None,
            ),
            (
                "non-object details",
                r#"{"type":"tool_execution_end","toolName":"yield","isError":false,"result":{"details":"raw"}}"#,
                None,
            ),
            (
                "missing details",
                r#"{"type":"tool_execution_end","toolName":"yield","isError":false,"result":{}}"#,
                None,
            ),
        ];
        for (case, yield_line, expected) in cases {
            let transcript = format!("{yield_line}\n{AGENT_END_LINE}\n");
            let (result, frames, _) = run_transcript_fixture(transcript.as_bytes()).await;
            match expected {
                Some(payload) => {
                    let outcome =
                        result.unwrap_or_else(|error| panic!("{case} must succeed: {error:?}"));
                    assert_eq!(outcome.stop, StopReason::EndTurn, "{case}");
                    assert_eq!(frames.len(), 1, "{case}: {frames:?}");
                    let TurnFrame::Text { delta } = &frames[0] else {
                        panic!("{case}: expected Text frame, got {:?}", frames[0]);
                    };
                    let emitted: Value = serde_json::from_str(delta).expect("yield JSON");
                    assert_eq!(emitted, payload, "{case}");
                }
                None => assert_protocol_failure(&result, &frames, case),
            }
        }
    }

    #[tokio::test]
    async fn failed_or_malformed_final_yield_cannot_reuse_earlier_success() {
        for (final_yield, failed_message) in [
            (
                r#"{"type":"tool_execution_end","toolName":"yield","isError":false}"#,
                None,
            ),
            (
                r#"{"type":"tool_execution_end","toolName":"yield","isError":true,"result":{"details":{"status":"success","data":{"stale":true}}}}"#,
                Some("omp headless yield tool failed"),
            ),
            (
                r#"{"type":"tool_execution_end","toolName":"yield","result":{"details":{"status":"success","data":{"stale":true}}}}"#,
                Some("omp headless yield tool failed"),
            ),
        ] {
            let transcript = format!("{YIELD_LINE}\n{final_yield}\n{AGENT_END_LINE}\n");
            let (result, frames, _) = run_transcript_fixture(transcript.as_bytes()).await;
            assert_protocol_failure(&result, &frames, "failed final yield");
            let error = result.expect_err("failed final yield must refuse");
            if let Some(message) = failed_message {
                assert_eq!(error.message, message);
                assert!(error.source.is_none() || error.diagnostic().is_some());
            }
        }
    }

    #[tokio::test]
    async fn multi_agent_end_retry_recovers_and_resets_stale_yield() {
        let retry_transcript = concat!(
            r#"{"type":"agent_start"}"#,
            "\n",
            r#"{"type":"tool_execution_end","toolName":"yield","isError":false,"result":{"details":{"status":"aborted","error":"transient"}}}"#,
            "\n",
            r#"{"type":"agent_end"}"#,
            "\n",
            r#"{"type":"agent_start"}"#,
            "\n",
            r#"{"type":"tool_execution_end","toolName":"yield","isError":false,"result":{"details":{"status":"success","data":{"ok":true}}}}"#,
            "\n",
            r#"{"type":"agent_end"}"#,
            "\n",
        );
        let (result, frames, _) = run_transcript_fixture(retry_transcript.as_bytes()).await;
        let outcome = result.expect("retry recovery must succeed");
        assert_eq!(outcome.stop, StopReason::EndTurn);
        assert_eq!(frames.len(), 1);
        let TurnFrame::Text { delta } = &frames[0] else {
            panic!("expected Text frame, got {:?}", frames[0]);
        };
        assert_eq!(
            serde_json::from_str::<Value>(delta).expect("retry JSON"),
            serde_json::json!({"ok": true})
        );

        let stale_transcript = concat!(
            r#"{"type":"agent_start"}"#,
            "\n",
            r#"{"type":"tool_execution_end","toolName":"yield","isError":false,"result":{"details":{"status":"success","data":{"ok":true}}}}"#,
            "\n",
            r#"{"type":"agent_end"}"#,
            "\n",
            r#"{"type":"agent_start"}"#,
            "\n",
            r#"{"type":"agent_end"}"#,
            "\n",
        );
        let (result, frames, _) = run_transcript_fixture(stale_transcript.as_bytes()).await;
        assert_protocol_failure(&result, &frames, "stale yield across agent_start");
    }

    #[tokio::test]
    async fn stray_yield_after_agent_end_without_agent_start_is_ignored() {
        let transcript = concat!(
            r#"{"type":"agent_start"}"#,
            "\n",
            r#"{"type":"tool_execution_end","toolName":"yield","isError":false,"result":{"details":{"status":"success","data":{"kept":true}}}}"#,
            "\n",
            r#"{"type":"agent_end"}"#,
            "\n",
            r#"{"type":"tool_execution_end","toolName":"yield","isError":false,"result":{"details":{"status":"success","data":{"stray":true}}}}"#,
            "\n",
        );
        let (result, frames, _) = run_transcript_fixture(transcript.as_bytes()).await;
        let outcome = result.expect("original yield must remain valid");
        assert_eq!(outcome.stop, StopReason::EndTurn);
        assert_eq!(frames.len(), 1);
        let TurnFrame::Text { delta } = &frames[0] else {
            panic!("expected Text frame, got {:?}", frames[0]);
        };
        assert_eq!(
            serde_json::from_str::<Value>(delta).expect("kept JSON"),
            serde_json::json!({"kept": true})
        );
    }

    #[test]
    fn model_selection_validation_and_overlay_rendering() {
        assert!(
            validate_model_selection(
                &ModelSelection::new("step-2-16k")
                    .with_provider(Some("stepfun-cn".to_owned()))
                    .with_reasoning_effort(Some("high".to_owned()))
            )
            .is_ok()
        );
        assert!(validate_model_selection(&ModelSelection::new("openai/gpt-5")).is_ok());
        for bad in [
            ModelSelection::new(String::new()),
            ModelSelection::new("has space"),
            ModelSelection::new("bad\nline"),
            ModelSelection::new("-flag"),
            ModelSelection::new("m").with_provider(Some(String::new())),
            ModelSelection::new("m").with_provider(Some("bad/provider".to_owned())),
            ModelSelection::new("m").with_provider(Some("bad\"quote".to_owned())),
            ModelSelection::new("m").with_reasoning_effort(Some("bad effort".to_owned())),
            ModelSelection::new("m").with_reasoning_effort(Some("-flag".to_owned())),
        ] {
            assert_eq!(
                validate_model_selection(&bad).unwrap_err().code,
                Refusal::InvalidInput,
                "expected INVALID_INPUT for {bad:?}"
            );
        }

        let base = render_overlay(None).expect("base overlay");
        assert!(base.contains("update:\n  auto: false\n"));
        assert!(base.contains("telemetry:\n  otlpExportEnabled: false\n"));
        assert!(!base.contains("retry:"));
        assert!(!base.contains("providers:"));

        let no_provider =
            render_overlay(Some(&ModelSelection::new("gpt-5"))).expect("model overlay");
        assert!(no_provider.contains("retry:\n  modelFallback: false\n"));
        assert!(!no_provider.contains("providers:"));

        let with_provider = render_overlay(Some(
            &ModelSelection::new("step-2-16k").with_provider(Some("stepfun-cn".to_owned())),
        ))
        .expect("provider overlay");
        assert!(with_provider.contains("retry:\n  modelFallback: false\n"));
        assert!(
            with_provider
                .contains("providers:\n  \"stepfun-cn\":\n    serverSideFallback: false\n")
        );
    }

    #[test]
    fn sanitize_stderr_summary_never_leaks_paths_secrets_or_arbitrary_text() {
        let auth_raw = "401 Unauthorized: Bearer sk-test-not-real-000000 OPENAI_API_KEY=sk-nope /var/tmp/example/.omp/logs/omp.2026.log";
        let summary = sanitize_stderr_summary(auth_raw).expect("auth summary");
        assert_eq!(summary, "auth_error");
        assert!(summary.is_ascii() && summary.len() <= 160);
        for forbidden in [
            "/var/tmp", ".omp", ".log", "sk-test", "Bearer", "API_KEY", "sk-nope",
        ] {
            assert!(
                !summary.contains(forbidden),
                "leaked {forbidden}: {summary}"
            );
        }

        let opaque_raw = "boom /some/private/path/.omp/logs/run.log sk-opaque-999999 Bearer abcdefgh API_KEY=secretvalue";
        assert_eq!(sanitize_stderr_summary(opaque_raw), None);

        let pid_only_raw = "process 14019 crashed without matching status";
        assert_eq!(sanitize_stderr_summary(pid_only_raw), None);

        let mut tail = StderrTail::default();
        tail.push(&vec![b'x'; MAX_STDERR_TAIL_BYTES + 128]);
        assert_eq!(tail.snapshot().len(), MAX_STDERR_TAIL_BYTES);
        assert_eq!(tail.total_bytes(), (MAX_STDERR_TAIL_BYTES + 128) as u64);
        tail.push(b"rate limit exceeded");
        assert_eq!(tail.snapshot().len(), MAX_STDERR_TAIL_BYTES);
        assert_eq!(stderr_summary(&tail).as_deref(), Some("rate_limited"));
    }

    #[test]
    fn host_auth_failure_maps_to_stable_refusal_without_stderr_detail() {
        for generic in [
            "unknown field api_key",
            "credential helper failed to start",
            "request 401 not found",
            "upstream error 1401",
        ] {
            assert_eq!(sanitize_stderr_summary(generic), None, "{generic}");
            let mut tail = StderrTail::default();
            tail.push(generic.as_bytes());
            let error = append_stderr_diagnostic(
                refused(
                    Refusal::ProtocolError,
                    "omp headless request failed (exit 1)",
                ),
                &tail,
            );
            assert_eq!(error.code, Refusal::ProtocolError, "{generic}");
        }
        let mut auth = StderrTail::default();
        auth.push(b"401 Unauthorized: Bearer secret /private/path API_KEY=value\n");
        let error = append_stderr_diagnostic(
            refused(
                Refusal::ProtocolError,
                "omp headless request failed (exit 1)",
            ),
            &auth,
        );
        assert_eq!(error.code, Refusal::HostAuthUnavailable);
        assert_eq!(
            error.message,
            "omp StructuredShot host authentication is unavailable; run omp /login or configure credentials in omp's own host configuration or the caller environment"
        );
        for forbidden in [
            "secret",
            "/private/path",
            "API_KEY",
            "Unauthorized",
            "stderr:",
        ] {
            assert!(!error.message.contains(forbidden));
        }
    }

    #[test]
    fn actionable_stderr_diagnostics_classify_upstream_refusals() {
        for (raw, expected) in [
            (
                "429 Too Many Requests: rate limit exceeded API_KEY=secret",
                Refusal::RateLimited,
            ),
            (
                "insufficient_quota: billing hard limit reached account=alice",
                Refusal::QuotaExceeded,
            ),
            (
                "model not found for requested model",
                Refusal::ModelNotFound,
            ),
            ("maximum context length exceeded", Refusal::ContextOverflow),
        ] {
            let mut tail = StderrTail::default();
            tail.push(raw.as_bytes());
            let error = append_stderr_diagnostic(
                refused(
                    Refusal::ProtocolError,
                    "omp headless request failed (exit 1)",
                ),
                &tail,
            );
            assert_eq!(error.code, expected, "{raw}");
            assert!(error.source.is_none() || error.diagnostic().is_some());
            assert!(!error.prompt_dispatched);
            for forbidden in ["secret", "alice", "API_KEY"] {
                assert!(
                    !error.message.contains(forbidden),
                    "leaked {forbidden} for {raw}: {}",
                    error.message
                );
            }
        }
        let mut tail = StderrTail::default();
        tail.push(b"429 Too Many Requests: rate limit exceeded");
        let error = append_stderr_diagnostic(
            Refused {
                prompt_dispatched: true,
                ..refused(Refusal::ProtocolError, "primary")
            }
            .with_exit_code(1)
            .with_protocol_code(-32091),
            &tail,
        );
        assert_eq!(error.code, Refusal::RateLimited);
        assert!(error.prompt_dispatched);
        assert_eq!(error.exit_code(), Some(1));
        assert_eq!(error.protocol_code(), Some(-32091));
    }

    #[test]
    fn append_stderr_diagnostic_auth_stderr_classifies_only_protocol_and_probe() {
        let auth = auth_stderr();
        let cases = [
            (Refusal::HostAuthUnavailable, false),
            (Refusal::Cancelled, false),
            (Refusal::DescendantsAlive, false),
            (Refusal::ReclaimUnverified, false),
            (Refusal::Timeout, false),
            (Refusal::InvalidInput, false),
            (Refusal::ProtocolError, true),
            (Refusal::ProbeFailed, true),
        ];
        for (code, reclassified) in cases {
            let mapped = append_stderr_diagnostic(refused(code, "primary refusal"), &auth);
            assert!(
                mapped.source.is_none() || mapped.diagnostic().is_some(),
                "{code:?} gained an unexpected source"
            );
            if reclassified {
                assert_eq!(mapped.code, Refusal::HostAuthUnavailable, "{code:?}");
                for forbidden in [
                    "sentinel-structured-shot-key",
                    "/private/path",
                    "API_KEY",
                    "Unauthorized",
                    "stderr:",
                ] {
                    assert!(
                        !mapped.message.contains(forbidden),
                        "{code:?} leaked {forbidden}"
                    );
                }
            } else {
                assert_eq!(mapped.code, code, "{code:?} must not be reclassified");
                if matches!(code, Refusal::Timeout | Refusal::InvalidInput) {
                    assert!(
                        mapped.message.starts_with("primary refusal"),
                        "{code:?} lost the primary message: {}",
                        mapped.message
                    );
                } else {
                    assert_eq!(
                        mapped.message, "primary refusal",
                        "{code:?} must stay unchanged"
                    );
                }
            }
        }
    }

    #[tokio::test]
    async fn run_turn_invalid_input_with_auth_stderr_stays_invalid_input() {
        let script = protocol_script(
            "cat >/dev/null\nprintf '%s\\n' '401 Unauthorized: API_KEY=sentinel-structured-shot-key /private/path' >&2\nexit 2\n",
        );
        let (result, frames, _) = run_fixture(&script, "deterministic prompt").await;
        let error = result.expect_err("invalid input must stay invalid input");
        assert_eq!(error.code, Refusal::InvalidInput);
        assert!(error.source.is_none() || error.diagnostic().is_some());
        assert!(
            frames.is_empty(),
            "invalid input emitted frames: {frames:?}"
        );
        for forbidden in ["sentinel-structured-shot-key", "/private/path", "API_KEY"] {
            assert!(!error.message.contains(forbidden), "leaked {forbidden}");
        }
    }

    #[tokio::test]
    async fn probe_signal_exit_reports_no_exit_code() {
        let root = tempfile::tempdir().expect("fixture root");
        write_executable(root.path(), "#!/bin/sh\nkill -TERM $$\n");
        let verified = VerifiedRuntime::verify(
            "omp".to_owned(),
            vec![crate::ProfileBinding {
                id: "structured_shot".to_owned(),
                profiles: vec![SessionProfile::StructuredShot],
                transport: Transport::Headless {
                    protocol: PROTOCOL.to_owned(),
                    args: Vec::new(),
                },
            }],
            None,
            &root.path().join("omp"),
        )
        .expect("verify omp fixture");
        let registry = RuntimeRegistry::new();
        let runtime = registry.issue(verified);
        let error = OmpStructuredShotDriver::new()
            .probe(&runtime, &registry, SessionProfile::StructuredShot)
            .await
            .expect_err("signal exit must refuse probe");
        assert_eq!(error.code, Refusal::ProbeFailed);
        assert_eq!(error.stage(), Some(crate::FailureStage::Startup));
        assert_eq!(error.exit_code(), None);
    }

    #[tokio::test]
    async fn run_turn_protocol_error_with_auth_stderr_maps_to_sanitized_host_auth() {
        let script = protocol_script(
            "cat >/dev/null\nprintf '%s\\n' '401 Unauthorized: API_KEY=sentinel-structured-shot-key /private/path' >&2\nexit 1\n",
        );
        let (result, frames, _) = run_fixture(&script, "deterministic prompt").await;
        let error = result.expect_err("protocol auth failure must refuse");
        assert_eq!(error.code, Refusal::HostAuthUnavailable);
        assert!(error.source.is_none() || error.diagnostic().is_some());
        assert!(frames.is_empty(), "auth failure emitted frames: {frames:?}");
        for forbidden in [
            "sentinel-structured-shot-key",
            "/private/path",
            "API_KEY",
            "Unauthorized",
            "stderr:",
        ] {
            assert!(!error.message.contains(forbidden), "leaked {forbidden}");
        }
    }

    #[tokio::test]
    async fn run_turn_failed_reclaim_with_auth_stderr_preserves_source() {
        let root = tempfile::tempdir().expect("fixture root");
        let script = protocol_script(
            "cat >/dev/null\nprintf '%s\\n' '401 Unauthorized: API_KEY=sentinel-structured-shot-key /private/path' >&2\nexit 1\n",
        );
        write_executable(root.path(), &script);
        let mut session = test_session(root.path(), None);
        session.reclaim_proof_override = Some(ReclaimProof {
            pgid: Some(123),
            reason: ReclaimReason::Shutdown,
            leader_exit: LeaderExit::Gone,
            tree_exit: TreeExit::Gone,
            abort: AbortObservation::NotRequested,
            cleanup: Cleanup::Failed {
                detail: "deterministic reclaim failure".to_owned(),
            },
        });
        let mut recorder = Recorder::default();

        let error = session
            .turn(request(None), &mut recorder)
            .await
            .expect_err("failed reclaim must win over auth stderr");
        assert_eq!(error.code, Refusal::ReclaimUnverified);
        let mut current: &(dyn std::error::Error + 'static) = error
            .source()
            .expect("primary auth refusal must remain the reclaim source");
        let source = loop {
            if let Some(refused) = current.downcast_ref::<Refused>() {
                break refused;
            }
            current = current
                .source()
                .expect("primary auth refusal must remain reachable in the source chain");
        };
        assert_eq!(source.code, Refusal::HostAuthUnavailable);
        assert!(!source.has_cause());
        assert_eq!(
            source.message,
            "omp StructuredShot host authentication is unavailable; run omp /login or configure credentials in omp's own host configuration or the caller environment"
        );
        for forbidden in [
            "sentinel-structured-shot-key",
            "/private/path",
            "API_KEY",
            "Unauthorized",
            "stderr:",
        ] {
            assert!(!source.message.contains(forbidden), "leaked {forbidden}");
        }
        assert!(
            recorder.frames().is_empty(),
            "failed reclaim emitted frames: {:?}",
            recorder.frames()
        );
        let proof = session.close().await.expect("close failed-reclaim session");
        assert_clean_proof(&proof);
    }

    #[tokio::test]
    async fn malformed_ndjson_records_fail_closed_and_clean_up() {
        for (case, record) in [
            ("invalid UTF-8", "printf '\\377\\n'"),
            ("malformed JSON", "printf '%s\\n' '{'"),
            ("non-object record", "printf '%s\\n' '[]'"),
        ] {
            let script = protocol_script(&format!("cat >/dev/null\n{record}"));
            let (result, frames, _) = run_fixture(&script, "deterministic prompt").await;
            assert_protocol_failure(&result, &frames, case);
        }
    }

    #[tokio::test]
    async fn transcript_bounds_accept_exact_and_refuse_over() {
        for (case, transcript, expect_success) in [
            (
                "exact line bound",
                line_bound_transcript(MAX_LINE_BYTES),
                true,
            ),
            (
                "over-limit line",
                line_bound_transcript(MAX_LINE_BYTES + 1),
                false,
            ),
            (
                "exact transcript bound",
                padded_noop_transcript(false),
                true,
            ),
            ("over-limit transcript", padded_noop_transcript(true), false),
        ] {
            let (result, frames, _) = run_transcript_fixture(&transcript).await;
            if expect_success {
                let outcome =
                    result.unwrap_or_else(|error| panic!("{case} must succeed: {error:?}"));
                assert_eq!(outcome.stop, StopReason::EndTurn, "{case}");
                assert_eq!(frames.len(), 1, "{case}: {frames:?}");
                let TurnFrame::Text { delta } = &frames[0] else {
                    panic!("{case}: expected Text frame, got {frames:?}");
                };
                let emitted: Value = serde_json::from_str(delta).expect("yield JSON");
                assert_eq!(emitted, serde_json::json!({"answer": 42}), "{case}");
            } else {
                assert_protocol_failure(&result, &frames, case);
            }
        }
    }

    #[tokio::test]
    async fn close_alone_interrupts_active_turn_and_reclaims() {
        let mut hung = hung_turn().await;
        assert!(hung.session.active.load(Ordering::Acquire));
        assert!(!hung.turn.is_finished(), "turn settled before close");
        let close_session = Arc::clone(&hung.session);
        let close = tokio::spawn(async move { close_session.close().await });
        let (proof, outcome) =
            tokio::time::timeout(WAIT_BUDGET, async { tokio::join!(close, hung.turn) })
                .await
                .expect("close-only turn settle budget");
        let proof = proof
            .expect("close-only close join")
            .expect("close session");
        let outcome = outcome
            .expect("close-only turn join")
            .expect("close-only turn outcome");
        assert_eq!(outcome.stop, StopReason::Cancelled);
        assert!(hung.recorder.frames().is_empty());
        assert_eq!(proof.pgid, Some(hung.pgid));
        assert_clean_proof(&proof);
        assert!(group_members(hung.pgid).is_empty());
        assert_eq!(proof.abort, AbortObservation::Requested);
        hung.teardown.armed = false;
    }

    #[tokio::test]
    async fn close_reports_abort_observation_for_idle_and_cancelled_sessions() {
        let root = tempfile::tempdir().expect("fixture root");
        let idle = test_session(root.path(), None);
        let proof = idle.close().await.expect("close idle session");
        assert_eq!(proof.abort, AbortObservation::NotRequested);
        assert_eq!(proof.pgid, None);
        assert_eq!(proof.cleanup, Cleanup::NotNeeded);
        assert_eq!(proof.class(), crate::ReclaimClass::Reclaimed);
        assert!(!idle.cancel_requested.load(Ordering::Acquire));

        let cancelled = test_session(root.path(), None);
        cancelled.active.store(true, Ordering::Release);
        cancelled.cancel().await.expect("cancel session");
        let proof = cancelled.close().await.expect("close cancelled session");
        assert_eq!(proof.abort, AbortObservation::Requested);
    }

    #[tokio::test]
    async fn close_and_cancel_wait_for_atomic_tree_publication() {
        let root = tempfile::tempdir().expect("fixture root");
        write_executable(root.path(), HANG_SCRIPT);
        let barrier = Arc::new(SpawnBarrier::default());
        let session = Arc::new(test_session(root.path(), Some(Arc::clone(&barrier))));
        let recorder = Recorder::default();
        let turn_session = Arc::clone(&session);
        let mut turn_recorder = recorder.clone();
        let turn =
            tokio::spawn(async move { turn_session.turn(request(None), &mut turn_recorder).await });

        tokio::time::timeout(WAIT_BUDGET, barrier.spawned.notified())
            .await
            .expect("spawn barrier settle budget");
        let pgid = *barrier
            .pgid
            .lock()
            .expect("spawn pgid lock")
            .as_ref()
            .expect("spawned tree pgid");
        let mut teardown = ProcessTeardown {
            pgid,
            barrier: Arc::clone(&barrier),
            armed: true,
        };
        wait_for_file(&root.path().join("ready")).await;
        let pids = fs::read_to_string(root.path().join("pids"))
            .expect("fixture pids")
            .split_whitespace()
            .map(|pid| pid.parse::<u32>().expect("numeric fixture pid"))
            .collect::<Vec<_>>();
        assert_eq!(pids.len(), 2, "leader and descendant pids: {pids:?}");
        assert_eq!(pids[0], pgid, "fixture leader must match the spawned pgid");

        let cancel_session = Arc::clone(&session);
        let cancel = tokio::spawn(async move { cancel_session.cancel().await });
        tokio::time::timeout(WAIT_BUDGET, barrier.cancel_started.notified())
            .await
            .expect("cancel startup settle budget");
        let close_session = Arc::clone(&session);
        let close = tokio::spawn(async move { close_session.close().await });
        tokio::time::timeout(WAIT_BUDGET, barrier.close_started.notified())
            .await
            .expect("close startup settle budget");
        tokio::task::yield_now().await;
        assert!(
            session.reclaim.proof().is_none(),
            "close/cancel cached an empty proof while spawn was unpublished"
        );

        barrier.release.notify_one();
        let (close_result, cancel_result, turn_result) =
            tokio::time::timeout(WAIT_BUDGET, async { tokio::join!(close, cancel, turn) })
                .await
                .expect("close/cancel/turn settle budget");
        let proof = close_result
            .expect("close join")
            .expect("close cancelled session");
        cancel_result.expect("cancel join").expect("cancel session");
        let outcome = turn_result
            .expect("turn join")
            .expect("cancelled turn outcome");
        assert_eq!(outcome.stop, StopReason::Cancelled);
        assert!(recorder.frames().is_empty());
        assert_eq!(proof.pgid, Some(pgid));
        assert_clean_proof(&proof);
        assert!(group_members(pgid).is_empty());
        teardown.armed = false;
    }

    #[tokio::test]
    async fn cancelled_reclaim_then_close_converges_to_real_proof() {
        let mut hung = hung_turn().await;
        let barrier = Arc::new(Notify::new());
        hung.session.set_reclaim_barrier(Arc::clone(&barrier));
        let mut close = Box::pin(hung.session.close());
        std::future::poll_fn(|cx| {
            assert!(
                matches!(close.as_mut().poll(cx), Poll::Pending),
                "close must wait for the real reclaim"
            );
            std::task::Poll::Ready(())
        })
        .await;
        drop(close);
        assert!(hung.session.reclaim.claimed());
        assert_eq!(hung.session.reclaim.proof(), None);
        barrier.notify_one();
        let proof = tokio::time::timeout(WAIT_BUDGET, hung.session.close())
            .await
            .expect("retry close must not hang")
            .expect("retry close must return the real proof");
        assert_eq!(proof.pgid, Some(hung.pgid));
        assert_clean_proof(&proof);
        assert!(group_members(hung.pgid).is_empty());
        assert_eq!(proof.abort, AbortObservation::Requested);
        let outcome = tokio::time::timeout(WAIT_BUDGET, hung.turn)
            .await
            .expect("turn join")
            .expect("turn task")
            .expect("cancelled turn outcome");
        assert_eq!(outcome.stop, StopReason::Cancelled);
        hung.teardown.armed = false;
    }

    #[tokio::test]
    async fn reclaim_completion_wakes_all_waiters() {
        let shared = ReclaimCoordinator::new();
        let expected = ReclaimProof {
            pgid: Some(123),
            reason: ReclaimReason::Cancelled,
            leader_exit: LeaderExit::Gone,
            tree_exit: TreeExit::Gone,
            abort: AbortObservation::Requested,
            cleanup: Cleanup::Done {
                escalated_to_kill: false,
            },
        };
        let (release, gate) = tokio::sync::oneshot::channel::<()>();
        let proof = expected.clone();
        assert!(shared.claim(async move {
            let _ = gate.await;
            proof
        }));
        let mut waiters = (0..3).map(|_| Box::pin(shared.wait())).collect::<Vec<_>>();
        std::future::poll_fn(|cx| {
            for waiter in &mut waiters {
                assert!(
                    matches!(waiter.as_mut().poll(cx), Poll::Pending),
                    "waiter completed before reclaim proof was published"
                );
            }
            Poll::Ready(())
        })
        .await;

        release.send(()).expect("release claim");
        for _ in 0..100 {
            if shared.proof().is_some() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(shared.proof(), Some(expected.clone()));
        std::future::poll_fn(|cx| {
            for waiter in &mut waiters {
                match waiter.as_mut().poll(cx) {
                    Poll::Ready(actual) => assert_eq!(actual, expected),
                    Poll::Pending => panic!("reclaim waiter was not awakened"),
                }
            }
            Poll::Ready(())
        })
        .await;
    }

    #[tokio::test]
    async fn prompt_dispatched_is_false_before_write_and_true_after() {
        let root = tempfile::tempdir().expect("fixture root");
        let session = test_session(root.path(), None);
        assert!(!session.prompt_dispatched());
        let mut recorder = Recorder::default();
        let preflight = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "unsupported".to_owned(),
                },
                &mut recorder,
            )
            .await
            .expect_err("agentic request is unsupported");
        assert_eq!(preflight.code, Refusal::Unsupported);
        assert!(!preflight.prompt_dispatched);
        let spawn = session
            .turn(request(None), &mut recorder)
            .await
            .expect_err("missing executable fails to spawn");
        assert_eq!(spawn.code, Refusal::SpawnFailed);
        assert!(!spawn.prompt_dispatched);
        session.close().await.expect("close");

        let script = protocol_script(&format!(
            "cat >/dev/null\nprintf '%s\\n' '{YIELD_LINE}' '{AGENT_END_LINE}'\n"
        ));
        write_executable(root.path(), &script);
        let session = test_session(root.path(), None);
        assert!(!session.prompt_dispatched());
        session
            .turn(request(None), &mut recorder)
            .await
            .expect("structured shot turn");
        assert!(session.prompt_dispatched());
        session.close().await.expect("close");

        let script = protocol_script("cat >/dev/null\nexit 2\n");
        let (result, frames, _) = run_fixture(&script, "deterministic prompt").await;
        let error = result.expect_err("post-write failure refuses");
        assert_eq!(error.code, Refusal::InvalidInput);
        assert!(error.prompt_dispatched);
        assert!(frames.is_empty());
    }

    #[tokio::test]
    async fn instructions_pass_through_as_sealed_system_prompt() {
        let root = tempfile::tempdir().expect("fixture root");
        let script = protocol_script(&format!(
            "cat >/dev/null\nprintf '%s\\n' \"$@\" > args\nprintf '%s\\n' '{YIELD_LINE}' '{AGENT_END_LINE}'\n"
        ));
        write_executable(root.path(), &script);
        let session = test_session(root.path(), None);
        let mut recorder = Recorder::default();
        let task = crate::StructuredShotTask::new(
            "deterministic prompt".to_owned(),
            serde_json::json!({"type": "object"}),
        )
        .with_instructions(Some("be strict".to_owned()));
        let outcome = session
            .turn(TurnRequest::StructuredShot(task), &mut recorder)
            .await
            .expect("structured shot with instructions");
        assert_eq!(outcome.stop, StopReason::EndTurn);
        session.close().await.expect("close");
        assert_private_cleanup(root.path());
        let args = fs::read_to_string(root.path().join("args")).expect("args witness");
        let args: Vec<&str> = args.lines().collect();
        let position = args
            .iter()
            .position(|arg| *arg == "--system-prompt")
            .expect("system prompt flag");
        assert_eq!(args.get(position + 1), Some(&"be strict"));
        let rejected = compose_launch_args(
            HEADLESS_ARGS,
            HEADLESS_SEALED_OPTIONS,
            &["--system-prompt".to_owned(), "x".to_owned()],
            crate::contracts::ExtraArgPolicy::Append,
        )
        .expect_err("sealed system prompt rejects binding extras");
        assert_eq!(rejected.code, Refusal::InvalidInput);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dropping_turn_future_closes_session_and_reclaims() {
        let root = tempfile::tempdir().expect("fixture root");
        write_executable(root.path(), NON_READING_SCRIPT);
        let session = test_session(root.path(), None);
        let mut recorder = Recorder::default();
        {
            let turn = session.turn(request_with_prompt("drop".to_owned(), None), &mut recorder);
            tokio::pin!(turn);
            tokio::select! {
                _ = &mut turn => panic!("turn must stay pending until dropped"),
                () = async {
                    while !session.prompt_dispatched.load(Ordering::Acquire) {
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                } => {}
            }
        }
        assert!(session.prompt_dispatched.load(Ordering::Acquire));
        assert!(session.closed.load(Ordering::Acquire));
        assert!(!session.active.load(Ordering::Acquire));
        assert!(!session.cancel_requested.load(Ordering::Acquire));
        let error = session
            .cancel()
            .await
            .expect_err("dropped turn must close the handle");
        assert_eq!(error.code, Refusal::HandleClosed);
        let error = session
            .turn(request_with_prompt("again".to_owned(), None), &mut recorder)
            .await
            .expect_err("closed handle must refuse another turn");
        assert_eq!(error.code, Refusal::HandleClosed);
        let proof = session.close().await.expect("close");
        assert_clean_proof(&proof);
    }
    #[tokio::test]
    async fn public_preconditions_carry_prelude_and_prompt_stages() {
        let root = tempfile::tempdir().expect("temp dir");
        let session = test_session(root.path(), None);
        let error = session.attest().await.expect_err("attest unsupported");
        assert_eq!(error.code, Refusal::Unsupported);
        assert_eq!(error.stage(), Some(FailureStage::PreludeSeal));
        let error = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "hello".to_owned(),
                },
                &mut (),
            )
            .await
            .expect_err("wrong request must refuse");
        assert_eq!(error.code, Refusal::Unsupported);
        assert_eq!(error.stage(), Some(FailureStage::PromptDispatch));
        session.closed.store(true, Ordering::Release);
        let error = session
            .turn(
                TurnRequest::StructuredShot(crate::StructuredShotTask::new(
                    "hello",
                    serde_json::json!({"type": "object"}),
                )),
                &mut (),
            )
            .await
            .expect_err("closed turn must refuse");
        assert_eq!(error.code, Refusal::HandleClosed);
        assert_eq!(error.stage(), Some(FailureStage::PromptDispatch));
    }

    #[test]
    fn diagnostic_structured_shot_wiring_carries_exit_code_and_stage() {
        let refusal = super::outcome_for_exit(Some(2), None, false).expect_err("schema rejection");
        assert_eq!(refusal.stage(), Some(crate::FailureStage::Stream));
        assert_eq!(refusal.exit_code(), Some(2));
        let auth = super::host_auth_unavailable(DriverId::OmpStructuredShot);
        assert_eq!(auth.stage(), Some(crate::FailureStage::AuthCheck));
        let cancelled = super::refused(Refusal::InvalidInput, "fixture")
            .with_stage(crate::FailureStage::Cancel);
        assert_eq!(cancelled.stage(), Some(crate::FailureStage::Cancel));
        let unobserved = super::probe_exit_refusal(None);
        assert_eq!(unobserved.code, Refusal::ProbeFailed);
        assert_eq!(unobserved.stage(), Some(crate::FailureStage::Startup));
        assert_eq!(unobserved.exit_code(), None);
        let observed = super::probe_exit_refusal(Some(3));
        assert_eq!(observed.exit_code(), Some(3));

        let mut auth_stderr = StderrTail::default();
        auth_stderr.push(b"401 Unauthorized: API_KEY=secret\n");
        let auth = super::append_stderr_diagnostic(
            super::refused(Refusal::ProtocolError, "primary")
                .with_protocol_code(-32092)
                .with_exit_code(1),
            &auth_stderr,
        );
        assert_eq!(auth.code, Refusal::HostAuthUnavailable);
        assert_eq!(auth.protocol_code(), Some(-32092));
        assert_eq!(auth.exit_code(), Some(1));
    }

    #[tokio::test]
    async fn failed_reclaim_closes_session_and_retains_proof_across_turns() {
        let dir = TempDir::new().expect("temp dir");
        let spawn_count = dir.path().join("spawns");
        let script = format!(
            "#!/bin/sh\necho x >> '{}'\ncat >/dev/null\nprintf '%s\\n' '{{\"type\":\"tool_execution_end\",\"toolName\":\"yield\",\"isError\":false,\"result\":{{\"details\":{{\"status\":\"success\",\"data\":{{\"ok\":true}}}}}}}}' '{{\"type\":\"agent_end\"}}'\n",
            spawn_count.display()
        );
        let program = dir.path().join("omp");
        std::fs::write(&program, script).expect("write script");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
            .expect("chmod script");
        let mut session = test_session(dir.path(), None);
        session.reclaim_proof_override = Some(ReclaimProof {
            pgid: Some(999_999),
            reason: ReclaimReason::Shutdown,
            leader_exit: LeaderExit::NotObserved,
            tree_exit: TreeExit::Alive {
                survivors: vec![crate::supervise::Survivor {
                    pid: 999_999,
                    ppid: 1,
                    comm: "synthetic".to_owned(),
                }],
            },
            abort: AbortObservation::NotRequested,
            cleanup: Cleanup::Failed {
                detail: "synthetic survivor".to_owned(),
            },
        });
        let mut frames = Vec::new();
        let task =
            crate::StructuredShotTask::new("hi".to_owned(), serde_json::json!({"type": "object"}));
        let first = session
            .turn(TurnRequest::StructuredShot(task.clone()), &mut frames)
            .await
            .expect_err("failed reclaim must refuse turn 1");
        assert_eq!(first.code, Refusal::DescendantsAlive);
        assert!(session.closed.load(Ordering::Acquire));

        let second = session
            .turn(TurnRequest::StructuredShot(task), &mut frames)
            .await
            .expect_err("turn 2 must refuse with HandleClosed after failed reclaim");
        assert_eq!(second.code, Refusal::HandleClosed);
        let spawns = std::fs::read_to_string(&spawn_count).unwrap_or_default();
        assert_eq!(spawns.lines().count(), 1, "turn 2 must not respawn");
    }

    #[test]
    fn stderr_bare_quota_is_not_reclassified_as_rate_limited() {
        let mut tail = StderrTail::default();
        tail.push(b"disk quota exceeded on temporary volume");
        let error = append_stderr_diagnostic(
            refused(
                Refusal::ProtocolError,
                "omp headless request failed (exit 1)",
            ),
            &tail,
        );
        assert_ne!(error.code, Refusal::RateLimited);
    }

    #[tokio::test]
    async fn line_tag_accepts_escaped_type_strings() {
        let borrowed: LineTag<'_> =
            serde_json::from_str(r#"{"type":"message_update"}"#).expect("unescaped type");
        assert!(matches!(
            borrowed.kind,
            Some(Cow::Borrowed("message_update"))
        ));

        let owned: LineTag<'_> =
            serde_json::from_str(r#"{"type":"agent_\u0065nd"}"#).expect("escaped type");
        assert!(matches!(owned.kind, Some(Cow::Owned(ref s)) if s == "agent_end"));

        for non_object in ["[]", r#"["agent_end"]"#, "123", r#""agent_end""#, "null"] {
            assert!(
                serde_json::from_str::<LineTag<'_>>(non_object).is_err(),
                "non-object NDJSON record must be rejected: {non_object}"
            );
        }

        let mut child = tokio::process::Command::new("/bin/sh")
            .args([
                "-c",
                r#"printf '%s\n' '{"type":"tool_execution_\u0065nd","toolName":"yield","isError":false,"result":{"details":{"status":"success","data":{"ok":true}}}}' '{"type":"agent_\u0065nd"}'"#,
            ])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("spawn escaped ndjson emitter");
        let stdout = child.stdout.take().expect("stdout");
        let cancel_requested = AtomicBool::new(false);
        let cancel_notify = Notify::new();
        let leader_exited_at = Mutex::new(None);
        let leader_notify = Notify::new();
        let (yielded, agent_end) = read_transcript(
            stdout,
            &cancel_requested,
            &cancel_notify,
            &leader_exited_at,
            &leader_notify,
        )
        .await
        .expect("read transcript with escaped type fields");
        assert_eq!(yielded, Some(serde_json::json!({"ok": true})));
        assert!(agent_end);
        let _ = child.wait().await;
    }

    #[tokio::test]
    async fn empty_prompt_marks_prompt_dispatched() {
        let mut child = tokio::process::Command::new("/bin/sh")
            .args(["-c", "cat >/dev/null"])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .expect("spawn cat");
        let mut stdin = child.stdin.take().expect("stdin");
        let cancel_requested = AtomicBool::new(false);
        let cancel_notify = Notify::new();
        let dispatched = AtomicBool::new(false);
        write_prompt(
            &mut stdin,
            "",
            &cancel_requested,
            &cancel_notify,
            &dispatched,
        )
        .await
        .expect("empty prompt write succeeds");
        drop(stdin);
        assert!(dispatched.load(Ordering::Acquire));
        let _ = child.wait().await;
    }
}
