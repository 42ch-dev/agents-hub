//! One-call discovery summaries, doctor diagnostics, streaming turns and
//! portable output-schema validation.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;
use std::time::Instant;

use serde::ser::SerializeStruct;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::adaptation::{Adaptation, ProfileBindingAdaptation, classify, collapse_verdicts};
use crate::discovery::{Discovered, Discovery, DiscoveryOptions, ProbeEnv};
use crate::handles::TrustFailureReason;
use crate::manifest::{Entry, Manifest};
use crate::refusal::{FailureStage, Refusal, Refused};
use crate::supervise::{Cleanup, ReclaimProof, TreeExit};
use crate::{
    AdaptationReason, AgentsHub, CatalogTier, FrameSink, HostAuthStatus, ProbeReport,
    RuntimeHandle, SessionOptions, SessionProfile, TurnFrame, TurnOutcome, TurnRequest,
};

const DOCTOR_PROBE_CONCURRENCY: usize = 4;

/// Sanitized discovery verdict category for one manifest entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RuntimeStatus {
    /// A trusted executable was discovered and registered.
    Verified,
    /// No executable matching the entry was found on the search path.
    NotInstalled,
    /// Discovery could not obtain a clean probe batch.
    ProbeFailed,
    /// A file was found but failed executable trust checks.
    Untrusted,
}

impl RuntimeStatus {
    /// Returns the stable snake_case literal for this status.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::NotInstalled => "not_installed",
            Self::ProbeFailed => "probe_failed",
            Self::Untrusted => "untrusted",
        }
    }
}

/// Joined entry metadata, discovery verdict and adaptation rows for one manifest entry.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct RuntimeSummary {
    /// Canonical manifest entry identifier.
    pub entry: String,
    /// Human-readable harness name.
    pub display_name: Option<String>,
    /// Official project homepage.
    pub homepage: Option<String>,
    /// Short authentication hint.
    pub login_hint: Option<String>,
    /// Short installation hint.
    pub install_hint: Option<String>,
    /// Sanitized discovery verdict category.
    pub status: RuntimeStatus,
    /// Verified runtime handle when the entry is verified.
    pub runtime: Option<RuntimeHandle>,
    /// Concrete trust failure reason when the entry is untrusted.
    pub trust_failure_reason: Option<TrustFailureReason>,
    /// Aggregated adaptation verdict for the entry.
    pub adaptation: Adaptation,
    /// Per-binding, per-profile adaptation rows in manifest order.
    pub profile_bindings: Vec<ProfileBindingAdaptation>,
    /// Aggregated host authentication observed across the profile binding rows.
    pub host_auth: HostAuthStatus,
    /// Discovery tier this entry's catalog binding can reach.
    pub catalog_tier: CatalogTier,
}

impl fmt::Debug for RuntimeSummary {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RuntimeSummary")
            .field("entry", &self.entry)
            .field("display_name", &self.display_name)
            .field("homepage", &self.homepage)
            .field("login_hint", &self.login_hint)
            .field("install_hint", &self.install_hint)
            .field("status", &self.status)
            .field("runtime", &self.runtime.as_ref().map(|_| "<redacted>"))
            .field("trust_failure_reason", &self.trust_failure_reason)
            .field("adaptation", &self.adaptation)
            .field("profile_bindings", &self.profile_bindings)
            .field("host_auth", &self.host_auth)
            .field("catalog_tier", &self.catalog_tier)
            .finish()
    }
}

impl Serialize for RuntimeSummary {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let mut state = serializer.serialize_struct("RuntimeSummary", 12)?;
        state.serialize_field("entry", &self.entry)?;
        state.serialize_field("display_name", &self.display_name)?;
        state.serialize_field("homepage", &self.homepage)?;
        state.serialize_field("login_hint", &self.login_hint)?;
        state.serialize_field("install_hint", &self.install_hint)?;
        state.serialize_field("status", &self.status)?;
        state.serialize_field("runtime", &Option::<()>::None)?;
        state.serialize_field("trust_failure_reason", &self.trust_failure_reason)?;
        state.serialize_field("adaptation", &self.adaptation)?;
        state.serialize_field("profile_bindings", &self.profile_bindings)?;
        state.serialize_field("host_auth", &self.host_auth)?;
        state.serialize_field("catalog_tier", &self.catalog_tier)?;
        state.end()
    }
}

impl RuntimeSummary {
    fn from_entry(hub: &AgentsHub, entry: &Entry, discovered: &Discovered) -> Self {
        let adaptation = classify(entry, discovered, hub);
        let profile_bindings = adaptation.profile_bindings.clone();
        let host_auth = aggregate_host_auth(&profile_bindings);
        let catalog_tier = adaptation.catalog_tier;
        let (status, runtime, trust_failure_reason) = match discovered {
            Discovered::Verified(handle) => (RuntimeStatus::Verified, Some(handle.clone()), None),
            Discovered::NotInstalled => (RuntimeStatus::NotInstalled, None, None),
            Discovered::ProbeFailed(_) => (RuntimeStatus::ProbeFailed, None, None),
            Discovered::UntrustedFile(_) => (
                RuntimeStatus::Untrusted,
                None,
                discovered.trust_failure_reason(),
            ),
        };
        Self {
            entry: entry.id.clone(),
            display_name: entry.display_name.clone(),
            homepage: entry.homepage.clone(),
            login_hint: entry.login_hint.clone(),
            install_hint: entry.install_hint.clone(),
            status,
            runtime,
            trust_failure_reason,
            adaptation,
            profile_bindings,
            host_auth,
            catalog_tier,
        }
    }
}

/// Options controlling a doctor run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct DoctorOptions {
    /// Discovery options for the underlying pure-Rust scan or opt-in login shell.
    pub discovery: DiscoveryOptions,
    /// Whether to run a prompt-free driver handshake probe for verified runtimes.
    pub probe: bool,
    /// Optional entry id, alias or command filter.
    pub entry: Option<String>,
}

impl DoctorOptions {
    /// Creates default options: pure-Rust discovery, no live probe and no entry filter.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces the underlying discovery options.
    #[must_use]
    pub fn with_discovery(mut self, discovery: DiscoveryOptions) -> Self {
        self.discovery = discovery;
        self
    }

    /// Sets whether verified runtimes receive a prompt-free handshake probe.
    #[must_use]
    pub fn with_probe(mut self, probe: bool) -> Self {
        self.probe = probe;
        self
    }

    /// Sets an optional entry id, alias or command filter.
    #[must_use]
    pub fn with_entry(mut self, entry: Option<String>) -> Self {
        self.entry = entry;
        self
    }
}

/// Sanitized diagnosis for one manifest entry.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct DoctorEntry {
    /// Canonical manifest entry identifier.
    pub entry: String,
    /// Human-readable harness name.
    pub display_name: Option<String>,
    /// Official project homepage.
    pub homepage: Option<String>,
    /// Short authentication hint.
    pub login_hint: Option<String>,
    /// Short installation hint.
    pub install_hint: Option<String>,
    /// Sanitized discovery verdict category.
    pub status: RuntimeStatus,
    /// Verified runtime handle when the entry is verified.
    pub runtime: Option<RuntimeHandle>,
    /// Concrete trust failure reason when the entry is untrusted.
    pub trust_failure_reason: Option<TrustFailureReason>,
    /// Human-readable, sanitized fix hint for a non-ready entry.
    pub fix_hint: Option<String>,
    /// Aggregated adaptation verdict for the entry.
    pub adaptation: Adaptation,
    /// Per-binding, per-profile adaptation rows in manifest order.
    pub profile_bindings: Vec<ProfileBindingAdaptation>,
    /// Aggregated host authentication observed across the profile binding rows.
    pub host_auth: HostAuthStatus,
    /// Discovery tier this entry's catalog binding can reach.
    pub catalog_tier: CatalogTier,
    /// Profile used for the optional live handshake probe.
    pub probe_profile: Option<SessionProfile>,
    /// Measured wall time of the optional live handshake probe in milliseconds.
    pub probe_latency_ms: Option<u64>,
    /// Host authentication reported by the optional live handshake probe.
    pub probe_host_auth: Option<HostAuthStatus>,
    /// Failure stage reported by the optional live handshake probe.
    pub probe_failure_stage: Option<FailureStage>,
    /// Refusal code reported by the optional live handshake probe.
    pub probe_refusal: Option<Refusal>,
}

impl fmt::Debug for DoctorEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DoctorEntry")
            .field("entry", &self.entry)
            .field("display_name", &self.display_name)
            .field("homepage", &self.homepage)
            .field("login_hint", &self.login_hint)
            .field("install_hint", &self.install_hint)
            .field("status", &self.status)
            .field("runtime", &self.runtime.as_ref().map(|_| "<redacted>"))
            .field("trust_failure_reason", &self.trust_failure_reason)
            .field("fix_hint", &self.fix_hint)
            .field("adaptation", &self.adaptation)
            .field("profile_bindings", &self.profile_bindings)
            .field("host_auth", &self.host_auth)
            .field("catalog_tier", &self.catalog_tier)
            .field("probe_profile", &self.probe_profile)
            .field("probe_latency_ms", &self.probe_latency_ms)
            .field("probe_host_auth", &self.probe_host_auth)
            .field("probe_failure_stage", &self.probe_failure_stage)
            .field("probe_refusal", &self.probe_refusal)
            .finish()
    }
}

impl Serialize for DoctorEntry {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let mut state = serializer.serialize_struct("DoctorEntry", 18)?;
        state.serialize_field("entry", &self.entry)?;
        state.serialize_field("display_name", &self.display_name)?;
        state.serialize_field("homepage", &self.homepage)?;
        state.serialize_field("login_hint", &self.login_hint)?;
        state.serialize_field("install_hint", &self.install_hint)?;
        state.serialize_field("status", &self.status)?;
        state.serialize_field("runtime", &Option::<()>::None)?;
        state.serialize_field("trust_failure_reason", &self.trust_failure_reason)?;
        state.serialize_field("fix_hint", &self.fix_hint)?;
        state.serialize_field("adaptation", &self.adaptation)?;
        state.serialize_field("profile_bindings", &self.profile_bindings)?;
        state.serialize_field("host_auth", &self.host_auth)?;
        state.serialize_field("catalog_tier", &self.catalog_tier)?;
        state.serialize_field("probe_profile", &self.probe_profile)?;
        state.serialize_field("probe_latency_ms", &self.probe_latency_ms)?;
        state.serialize_field("probe_host_auth", &self.probe_host_auth)?;
        state.serialize_field("probe_failure_stage", &self.probe_failure_stage)?;
        state.serialize_field("probe_refusal", &self.probe_refusal)?;
        state.end()
    }
}

impl DoctorEntry {
    fn from_summary(summary: &RuntimeSummary) -> Self {
        Self {
            entry: summary.entry.clone(),
            display_name: summary.display_name.clone(),
            homepage: summary.homepage.clone(),
            login_hint: summary.login_hint.clone(),
            install_hint: summary.install_hint.clone(),
            status: summary.status,
            runtime: summary.runtime.clone(),
            trust_failure_reason: summary.trust_failure_reason,
            fix_hint: None,
            adaptation: summary.adaptation.clone(),
            profile_bindings: summary.profile_bindings.clone(),
            host_auth: summary.host_auth,
            catalog_tier: summary.catalog_tier,
            probe_profile: None,
            probe_latency_ms: None,
            probe_host_auth: None,
            probe_failure_stage: None,
            probe_refusal: None,
        }
    }
}

/// Sanitized diagnosis report covering every selected manifest entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DoctorReport {
    /// One sanitized diagnosis per selected manifest entry, in manifest order.
    pub entries: Vec<DoctorEntry>,
}

impl AgentsHub {
    /// Runs discovery and returns one joined summary per manifest entry.
    ///
    /// # Errors
    /// Returns `INTERNAL` when the built-in manifest is invalid.
    pub async fn discover_summary(
        &self,
        options: DiscoveryOptions,
    ) -> Result<Vec<RuntimeSummary>, Refused> {
        #[cfg(feature = "tracing")]
        let started = crate::trace_events::timer();
        let result: Result<Vec<RuntimeSummary>, Refused> = async {
            let manifest = self.manifest()?;
            let env = ProbeEnv::current();
            let report =
                Discovery::run_with_options(&manifest, &env, self.registry(), &options).await;
            Ok(summaries_from_report(self, &manifest, &report))
        }
        .await;
        #[cfg(feature = "tracing")]
        crate::trace_events::emit(
            "discover",
            None,
            None,
            None,
            result.as_ref().err().and_then(Refused::stage),
            started.elapsed(),
            result.as_ref().err().map(|error| &error.code),
            None,
        );
        result
    }

    /// Diagnoses selected manifest entries without sending prompts or reading credentials.
    ///
    /// # Errors
    /// Returns `INTERNAL` when the built-in manifest is invalid, or `INVALID_INPUT`
    /// for a blank or unknown entry filter.
    pub async fn doctor(&self, options: DoctorOptions) -> Result<DoctorReport, Refused> {
        #[cfg(feature = "tracing")]
        let started = crate::trace_events::timer();
        #[cfg(feature = "tracing")]
        let mut trace_entry: Option<String> = None;
        let result: Result<DoctorReport, Refused> = async {
            let manifest = self.manifest()?;
            let wanted = resolve_entry_filter(&manifest, options.entry.as_deref())?;
            #[cfg(feature = "tracing")]
            {
                trace_entry = wanted.clone();
            }
            let filtered = wanted.as_deref().map(|wanted| {
                Manifest::new(
                    manifest.version,
                    manifest
                        .entries
                        .iter()
                        .filter(|entry| entry.id == wanted)
                        .cloned()
                        .collect(),
                )
            });
            let scan_manifest = filtered.as_ref().unwrap_or(&manifest);
            let env = ProbeEnv::current();
            let report = Discovery::run_with_options(
                scan_manifest,
                &env,
                self.registry(),
                &options.discovery,
            )
            .await;
            let summaries = summaries_from_report(self, scan_manifest, &report);
            let mut entries: Vec<DoctorEntry> =
                summaries.iter().map(DoctorEntry::from_summary).collect();
            if options.probe {
                let jobs: Vec<(usize, RuntimeHandle, SessionProfile)> = summaries
                    .iter()
                    .enumerate()
                    .filter_map(|(index, summary)| {
                        let handle = summary.runtime.as_ref()?;
                        let profile = summary.adaptation.supported_profiles.first().copied()?;
                        Some((index, handle.clone(), profile))
                    })
                    .collect();
                let mut probes: Vec<Option<(u64, Result<ProbeReport, Refused>)>> =
                    (0..entries.len()).map(|_| None).collect();
                let mut join_set: tokio::task::JoinSet<(usize, u64, Result<ProbeReport, Refused>)> =
                    tokio::task::JoinSet::new();
                let mut next = 0;
                while next < jobs.len() || !join_set.is_empty() {
                    while next < jobs.len() && join_set.len() < DOCTOR_PROBE_CONCURRENCY {
                        let (index, handle, profile) = jobs[next].clone();
                        next += 1;
                        let hub = self.clone();
                        join_set.spawn(async move {
                            let started = Instant::now();
                            let result = hub.probe_for(&handle, profile).await;
                            let latency_ms =
                                u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                            (index, latency_ms, result)
                        });
                    }
                    let Some(joined) = join_set.join_next().await else {
                        break;
                    };
                    match joined {
                        Ok((index, latency_ms, result)) => {
                            probes[index] = Some((latency_ms, result));
                        }
                        Err(error) => {
                            if error.is_panic() {
                                std::panic::resume_unwind(error.into_panic());
                            }
                            return Err(Refused::new(
                                Refusal::Internal,
                                "doctor probe task was cancelled",
                            )
                            .with_stage(FailureStage::Discovery));
                        }
                    }
                }
                for (index, handle, profile) in jobs {
                    let Some((latency_ms, result)) = probes[index].take() else {
                        continue;
                    };
                    let entry = &mut entries[index];
                    entry.probe_profile = Some(profile);
                    entry.probe_latency_ms = Some(latency_ms);
                    match result {
                        Ok(probe) => {
                            entry.probe_host_auth = Some(probe.host_auth);
                            entry.host_auth = self
                                .host_auth_status_for(&handle, profile)
                                .unwrap_or(probe.host_auth);
                        }
                        Err(error) => {
                            entry.probe_failure_stage = error.stage();
                            entry.probe_refusal = Some(error.code);
                            entry.probe_host_auth =
                                Some(self.host_auth_status_for(&handle, profile).unwrap_or(
                                    if error.code == Refusal::HostAuthUnavailable {
                                        HostAuthStatus::Unavailable
                                    } else {
                                        HostAuthStatus::Unobserved
                                    },
                                ));
                            if error.code == Refusal::HostAuthUnavailable {
                                entry.host_auth = HostAuthStatus::Unavailable;
                            }
                        }
                    }
                    refresh_binding_host_auth(self, &handle, &mut entry.profile_bindings);
                    refresh_binding_host_auth(
                        self,
                        &handle,
                        &mut entry.adaptation.profile_bindings,
                    );
                    entry.host_auth = aggregate_host_auth(&entry.profile_bindings);
                }
            }
            for entry in &mut entries {
                entry.fix_hint = doctor_fix_hint(entry);
            }
            Ok(DoctorReport { entries })
        }
        .await;
        #[cfg(feature = "tracing")]
        crate::trace_events::emit(
            "doctor",
            trace_entry.as_deref(),
            None,
            None,
            result.as_ref().err().and_then(Refused::stage),
            started.elapsed(),
            result.as_ref().err().map(|error| &error.code),
            None,
        );
        result
    }

    /// Opens a session, streams one turn to `on_frame`, and always closes the session.
    ///
    /// The reclaim proof is inspected before returning; a non-reclaimed tree or an
    /// unproven cleanup returns `DESCENDANTS_ALIVE` or `RECLAIM_UNVERIFIED`. A close
    /// failure after a successful turn is marked as prompt-dispatched. If both the
    /// turn and close fail, the close error is returned with the turn error retained
    /// as message context and source.
    ///
    /// # Errors
    /// Returns any refusal from opening the session, streaming the turn, closing it,
    /// or proving reclaim.
    pub async fn stream_once(
        &self,
        runtime: &RuntimeHandle,
        options: SessionOptions,
        request: TurnRequest,
        on_frame: impl FnMut(TurnFrame) -> Result<(), Refused> + Send,
    ) -> Result<(TurnOutcome, ReclaimProof), Refused> {
        let session: Arc<dyn crate::Session> =
            Arc::from(self.open_session(runtime, options).await?);
        let close_guard = CloseGuard::new(session);
        let mut sink = CallbackSink { on_frame };
        let turn_result = close_guard.session().turn(request, &mut sink).await;
        let close_result = match close_guard.session().close().await {
            Ok(proof) => match reclaim_failure(&proof) {
                Some(error) => Err(error),
                None => Ok(proof),
            },
            Err(error) => Err(error.with_default_stage(FailureStage::Reclaim)),
        };
        drop(close_guard.disarm());
        combine_turn_close(turn_result, close_result)
    }
}

fn summaries_from_report(
    hub: &AgentsHub,
    manifest: &Manifest,
    report: &crate::discovery::DiscoveryReport,
) -> Vec<RuntimeSummary> {
    let verdicts = collapse_verdicts(manifest, &report.candidates);
    manifest
        .entries
        .iter()
        .map(|entry| {
            let discovered = verdicts
                .get(&entry.id)
                .cloned()
                .unwrap_or(Discovered::NotInstalled);
            RuntimeSummary::from_entry(hub, entry, &discovered)
        })
        .collect()
}

fn resolve_entry_filter(
    manifest: &Manifest,
    entry: Option<&str>,
) -> Result<Option<String>, Refused> {
    let Some(raw) = entry else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Refused::new(
            Refusal::InvalidInput,
            "doctor entry filter must not be blank",
        )
        .with_stage(FailureStage::Discovery));
    }
    let canonical = manifest
        .entries
        .iter()
        .find(|candidate| candidate.id.eq_ignore_ascii_case(trimmed))
        .map(|candidate| candidate.id.clone())
        .or_else(|| {
            manifest
                .normalize(trimmed)
                .map(|candidate| candidate.id.clone())
        });
    canonical.map(Some).ok_or_else(|| {
        Refused::new(
            Refusal::InvalidInput,
            "doctor entry filter does not match a manifest entry",
        )
        .with_stage(FailureStage::Discovery)
    })
}

fn refresh_binding_host_auth(
    hub: &AgentsHub,
    handle: &RuntimeHandle,
    rows: &mut [ProfileBindingAdaptation],
) {
    for row in rows {
        if let Ok(status) = hub.host_auth_status_for_binding(handle, &row.binding, row.profile) {
            row.host_auth = status;
        }
    }
}

fn aggregate_host_auth(rows: &[ProfileBindingAdaptation]) -> HostAuthStatus {
    if rows
        .iter()
        .any(|row| row.host_auth == HostAuthStatus::Ready)
    {
        HostAuthStatus::Ready
    } else if rows
        .iter()
        .any(|row| row.host_auth == HostAuthStatus::Unavailable)
    {
        HostAuthStatus::Unavailable
    } else {
        HostAuthStatus::Unobserved
    }
}

fn doctor_fix_hint(entry: &DoctorEntry) -> Option<String> {
    if let Some(reason) = entry.trust_failure_reason {
        return Some(trust_fix_hint(reason).to_owned());
    }
    match entry.status {
        RuntimeStatus::NotInstalled => Some(entry.install_hint.clone().unwrap_or_else(|| {
            "Install the runtime and ensure its command is on PATH.".to_owned()
        })),
        RuntimeStatus::ProbeFailed => Some(
            "Discovery could not obtain a clean PATH probe; check your PATH and retry.".to_owned(),
        ),
        RuntimeStatus::Untrusted => Some(
            "Fix the runtime executable permissions or ownership, then retry discovery.".to_owned(),
        ),
        RuntimeStatus::Verified => {
            if entry.adaptation.reason == AdaptationReason::DriverNotRegistered {
                Some(
                    "Enable the matching driver feature or register a driver, then retry."
                        .to_owned(),
                )
            } else if entry.host_auth == HostAuthStatus::Unavailable {
                Some(
                    entry
                        .login_hint
                        .clone()
                        .unwrap_or_else(|| "Authenticate with the harness, then retry.".to_owned()),
                )
            } else {
                None
            }
        }
    }
}

fn trust_fix_hint(reason: TrustFailureReason) -> &'static str {
    match reason {
        TrustFailureReason::Unreadable => {
            "Check that the runtime executable is readable, then retry."
        }
        TrustFailureReason::NotRegularFile => {
            "Point the runtime command at a regular executable file."
        }
        TrustFailureReason::NotExecutable => {
            "Make the runtime executable (for example chmod +x) and retry."
        }
        TrustFailureReason::WorldWritable => {
            "Remove world-write permission from the runtime (for example chmod go-w) and retry."
        }
        TrustFailureReason::ForeignOwner => {
            "Install the runtime under your own account or as root so its owner is trusted."
        }
        TrustFailureReason::IdentityUnobservable => {
            "Replace the runtime with a stable, readable executable file and retry."
        }
        TrustFailureReason::IdentityChanged => {
            "Reinstall or replace the runtime, then re-run discovery."
        }
        TrustFailureReason::ShebangChainTooDeep => {
            "Reduce the shebang interpreter chain to at most four files."
        }
        TrustFailureReason::ShebangLineTooLong => {
            "Shorten the runtime shebang line to 4096 bytes or fewer."
        }
        TrustFailureReason::ShebangNotUtf8 => "Use a UTF-8 shebang line in the runtime script.",
        TrustFailureReason::EmptyShebang => "Add an interpreter after #! or remove the shebang.",
        TrustFailureReason::ShebangNotAbsolute => {
            "Use an absolute interpreter path in the runtime shebang."
        }
        TrustFailureReason::DaclUnreadable => {
            "Fix the runtime permissions so its Windows DACL can be read, then retry."
        }
        TrustFailureReason::UntrustedDacl => {
            "Remove write access for untrusted users from the runtime's Windows DACL."
        }
        TrustFailureReason::UntrustedOwner => {
            "Make the runtime file owned by you or a trusted system account."
        }
        TrustFailureReason::UnsupportedPlatform => {
            "Run discovery on a platform that supports executable trust checks."
        }
    }
}

struct CallbackSink<F> {
    on_frame: F,
}

impl<F> FrameSink for CallbackSink<F>
where
    F: FnMut(TurnFrame) -> Result<(), Refused> + Send,
{
    fn push(&mut self, frame: TurnFrame) -> Result<(), Refused> {
        (self.on_frame)(frame)
    }
}

pub(crate) struct CloseGuard {
    session: Option<Arc<dyn crate::Session>>,
}

impl CloseGuard {
    pub(crate) fn new(session: Arc<dyn crate::Session>) -> Self {
        Self {
            session: Some(session),
        }
    }

    pub(crate) fn session(&self) -> &Arc<dyn crate::Session> {
        self.session.as_ref().expect("close guard is armed")
    }

    pub(crate) fn disarm(mut self) -> Arc<dyn crate::Session> {
        self.session.take().expect("close guard is armed")
    }
}

impl Drop for CloseGuard {
    fn drop(&mut self) {
        let Some(session) = self.session.take() else {
            return;
        };
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                #[cfg(feature = "tracing")]
                let started = crate::trace_events::timer();
                let failure = match session.close().await {
                    Ok(proof) => reclaim_failure(&proof).map(|error| (error, Some(proof.class()))),
                    Err(error) => Some((error.with_default_stage(FailureStage::Reclaim), None)),
                };
                #[cfg(feature = "tracing")]
                if let Some((error, class)) = failure {
                    crate::trace_events::emit(
                        "close",
                        None,
                        None,
                        None,
                        error.stage(),
                        started.elapsed(),
                        Some(&error.code),
                        class,
                    );
                }
                #[cfg(not(feature = "tracing"))]
                let _ = failure;
            });
        }
    }
}

fn reclaim_failure(proof: &ReclaimProof) -> Option<Refused> {
    let (code, class) = match (&proof.tree_exit, &proof.cleanup) {
        (TreeExit::Alive { .. }, _) => (Refusal::DescendantsAlive, "DescendantsAlive"),
        (TreeExit::Unverified, _) => (Refusal::ReclaimUnverified, "Unverified"),
        (TreeExit::Gone | TreeExit::ZombiesOnly, Cleanup::Done { .. }) => return None,
        (TreeExit::Gone, Cleanup::NotNeeded) if proof.pgid.is_none() => return None,
        (TreeExit::Gone | TreeExit::ZombiesOnly, Cleanup::Failed { .. } | Cleanup::NotNeeded) => {
            (Refusal::ReclaimUnverified, "Unverified")
        }
    };
    Some(Refused::new(code, format!("reclaim={class}")).with_stage(FailureStage::Reclaim))
}

pub(crate) fn combine_turn_close(
    turn_result: Result<TurnOutcome, Refused>,
    close_result: Result<ReclaimProof, Refused>,
) -> Result<(TurnOutcome, ReclaimProof), Refused> {
    match (turn_result, close_result) {
        (Ok(outcome), Ok(proof)) => Ok((outcome, proof)),
        (Err(turn_error), Ok(_)) => Err(turn_error),
        (Ok(_), Err(close_error)) => Err(close_error.with_prompt_dispatched(true)),
        (Err(turn_error), Err(mut close_error)) => {
            close_error.prompt_dispatched |= turn_error.prompt_dispatched;
            close_error.message = format!("{}; turn error: {turn_error}", close_error.message);
            if !close_error.has_cause() {
                close_error = close_error
                    .with_stage(FailureStage::Reclaim)
                    .with_cause(turn_error);
            }
            Err(close_error.with_default_stage(FailureStage::Reclaim))
        }
    }
}

const MAX_SCHEMA_DEPTH: usize = 64;
const FORBIDDEN_KEYWORDS: [&str; 5] = ["$ref", "oneOf", "anyOf", "allOf", "const"];
const PORTABLE_TYPES: [&str; 7] = [
    "object", "array", "string", "number", "integer", "boolean", "null",
];

/// Validates a JSON Schema against the portable strict-object subset.
///
/// The subset requires `type: "object"`, `additionalProperties: false`, every
/// declared property listed in `required`, and nullable types written as
/// `["<type>", "null"]`. Discriminator and reference keywords (`$ref`, `oneOf`,
/// `anyOf`, `allOf`, `const`) are rejected anywhere in the schema with an
/// `INVALID_INPUT` refusal naming the JSON pointer.
///
/// # Errors
/// Returns `INVALID_INPUT` when the schema leaves the portable subset or exceeds
/// the maximum nesting depth.
pub fn validate_portable_output_schema(schema: &Value) -> Result<(), Refused> {
    reject_forbidden_keywords(schema, "", 0)?;
    validate_schema_node(schema, "", true, 0)
}

fn check_schema_depth(pointer: &str, depth: usize) -> Result<(), Refused> {
    if depth > MAX_SCHEMA_DEPTH {
        return Err(invalid_input(format!(
            "portable output schema exceeds maximum nesting depth ({MAX_SCHEMA_DEPTH}) at {}",
            display_pointer(pointer)
        )));
    }
    Ok(())
}

fn invalid_input(message: impl Into<String>) -> Refused {
    Refused::new(Refusal::InvalidInput, message)
}

fn escape_pointer_segment(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}

fn join_pointer(pointer: &str, segment: &str) -> String {
    format!("{pointer}/{}", escape_pointer_segment(segment))
}

fn display_pointer(pointer: &str) -> &str {
    if pointer.is_empty() { "/" } else { pointer }
}

fn reject_forbidden_keywords(value: &Value, pointer: &str, depth: usize) -> Result<(), Refused> {
    check_schema_depth(pointer, depth)?;
    let Some(object) = value.as_object() else {
        if let Some(entries) = value.as_array() {
            for (index, entry) in entries.iter().enumerate() {
                if entry.is_object() || entry.is_array() {
                    reject_forbidden_keywords(
                        entry,
                        &join_pointer(pointer, &index.to_string()),
                        depth + 1,
                    )?;
                }
            }
        }
        return Ok(());
    };
    for (key, child) in object {
        let child_pointer = join_pointer(pointer, key);
        if key == "properties" {
            if let Some(properties) = child.as_object() {
                for (name, schema) in properties {
                    reject_forbidden_keywords(
                        schema,
                        &join_pointer(&child_pointer, name),
                        depth + 1,
                    )?;
                }
            } else {
                if child.is_object() || child.is_array() {
                    reject_forbidden_keywords(child, &child_pointer, depth + 1)?;
                }
            }
            continue;
        }
        if FORBIDDEN_KEYWORDS.contains(&key.as_str()) {
            return Err(invalid_input(format!(
                "portable output schema does not allow `{key}` at {child_pointer}"
            )));
        }
        if matches!(
            key.as_str(),
            "$defs" | "definitions" | "patternProperties" | "dependentSchemas"
        ) && let Some(schemas) = child.as_object()
        {
            for (name, schema) in schemas {
                reject_forbidden_keywords(schema, &join_pointer(&child_pointer, name), depth + 1)?;
            }
            continue;
        }
        if child.is_object() || child.is_array() {
            reject_forbidden_keywords(child, &child_pointer, depth + 1)?;
        }
    }
    Ok(())
}

fn type_includes(type_value: Option<&Value>, wanted: &str) -> bool {
    match type_value {
        Some(Value::String(kind)) => kind == wanted,
        Some(Value::Array(kinds)) => kinds.iter().any(|kind| kind.as_str() == Some(wanted)),
        _ => false,
    }
}

fn validate_schema_node(
    value: &Value,
    pointer: &str,
    is_root: bool,
    depth: usize,
) -> Result<(), Refused> {
    check_schema_depth(pointer, depth)?;
    let Some(object) = value.as_object() else {
        return Err(invalid_input(format!(
            "schema node must be a JSON object at {}",
            display_pointer(pointer)
        )));
    };
    if is_root {
        if object.get("type").and_then(Value::as_str) != Some("object") {
            return Err(invalid_input(format!(
                "top-level schema type must be \"object\" at {}",
                join_pointer(pointer, "type")
            )));
        }
        if object.get("additionalProperties") != Some(&Value::Bool(false)) {
            return Err(invalid_input(format!(
                "top-level schema must set additionalProperties: false at {}",
                join_pointer(pointer, "additionalProperties")
            )));
        }
    }
    if let Some(type_value) = object.get("type") {
        validate_type_value(&join_pointer(pointer, "type"), type_value)?;
    }
    let is_object = object
        .get("type")
        .is_some_and(|type_value| type_includes(Some(type_value), "object"));
    let has_object_keywords = object.contains_key("properties")
        || object.contains_key("required")
        || object.contains_key("additionalProperties");
    if is_object || has_object_keywords {
        validate_strict_object(object, pointer, depth)?;
    }
    if let Some(items) = object.get("items") {
        validate_schema_node(items, &join_pointer(pointer, "items"), false, depth + 1)?;
    }
    Ok(())
}

fn validate_type_value(pointer: &str, type_value: &Value) -> Result<(), Refused> {
    match type_value {
        Value::String(kind) => {
            if PORTABLE_TYPES.contains(&kind.as_str()) {
                Ok(())
            } else {
                Err(invalid_input(format!(
                    "unsupported schema type at {pointer}"
                )))
            }
        }
        Value::Array(kinds) => {
            let is_nullable_pair = kinds.len() == 2
                && kinds.iter().all(|kind| {
                    kind.as_str()
                        .is_some_and(|kind| PORTABLE_TYPES.contains(&kind))
                })
                && kinds
                    .iter()
                    .filter(|kind| kind.as_str() == Some("null"))
                    .count()
                    == 1;
            if is_nullable_pair {
                Ok(())
            } else {
                Err(invalid_input(format!(
                    "nullable schema type must be [\"<type>\", \"null\"] at {pointer}"
                )))
            }
        }
        _ => Err(invalid_input(format!(
            "schema type must be a string or nullable pair at {pointer}"
        ))),
    }
}

fn validate_strict_object(
    object: &Map<String, Value>,
    pointer: &str,
    depth: usize,
) -> Result<(), Refused> {
    if !type_includes(object.get("type"), "object") {
        return Err(invalid_input(format!(
            "object schema must declare type \"object\" at {}",
            join_pointer(pointer, "type")
        )));
    }
    if object.get("additionalProperties") != Some(&Value::Bool(false)) {
        return Err(invalid_input(format!(
            "object schema must set additionalProperties: false at {}",
            join_pointer(pointer, "additionalProperties")
        )));
    }
    let empty = Map::new();
    let properties = match object.get("properties") {
        Some(Value::Object(properties)) => properties,
        Some(_) => {
            return Err(invalid_input(format!(
                "schema properties must be an object at {}",
                join_pointer(pointer, "properties")
            )));
        }
        None => &empty,
    };
    let required_pointer = join_pointer(pointer, "required");
    let required = match object.get("required") {
        Some(Value::Array(required)) => required,
        Some(_) => {
            return Err(invalid_input(format!(
                "schema required must be an array at {required_pointer}"
            )));
        }
        None => &Vec::new(),
    };
    let mut declared_required = BTreeSet::new();
    for (index, name) in required.iter().enumerate() {
        let Some(name) = name.as_str() else {
            return Err(invalid_input(format!(
                "schema required entries must be strings at {}",
                join_pointer(&required_pointer, &index.to_string())
            )));
        };
        if !declared_required.insert(name) {
            return Err(invalid_input(format!(
                "schema required entry `{name}` is duplicated at {}",
                join_pointer(&required_pointer, &index.to_string())
            )));
        }
        if !properties.contains_key(name) {
            return Err(invalid_input(format!(
                "schema required entry `{name}` is not declared in properties at {}",
                join_pointer(&required_pointer, &index.to_string())
            )));
        }
    }
    for name in properties.keys() {
        if !declared_required.contains(name.as_str()) {
            return Err(invalid_input(format!(
                "schema property `{name}` must be listed in required at {required_pointer}"
            )));
        }
    }
    let properties_pointer = join_pointer(pointer, "properties");
    for (name, schema) in properties {
        validate_schema_node(
            schema,
            &join_pointer(&properties_pointer, name),
            false,
            depth + 1,
        )?;
    }
    Ok(())
}
