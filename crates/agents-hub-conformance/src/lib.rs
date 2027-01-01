//! Black-box conformance suite for agents-hub drivers.
#![cfg_attr(
    not(any(
        feature = "acp",
        feature = "claude",
        feature = "codex",
        feature = "dsh",
        feature = "omp-rpc",
        feature = "omp-structured-shot",
        feature = "pi-rpc"
    )),
    allow(dead_code, unused_variables)
)]

use std::path::PathBuf;
use std::time::Duration;

use agents_hub::{
    AbortObservation, Cleanup, DriverId, LeaderExit, ReclaimClass, ReclaimProof, ReclaimReason,
    Refusal, TreeExit,
};
use serde::{Deserialize, Serialize};

mod checks;
mod driver;
#[cfg(feature = "real-binaries")]
mod real;

pub(crate) use driver::ActiveDriver;

/// Configuration for one black-box conformance run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConformanceConfig {
    /// Fixture family selected for the run.
    pub fixture: FixtureKind,
    /// Concrete driver selected for the run.
    pub driver: DriverId,
    /// Number of frames requested from the streaming fixture.
    pub stream_frames: u32,
    /// Deadline used by bounded conformance waits.
    pub deadline: Duration,
}

impl Default for ConformanceConfig {
    fn default() -> Self {
        Self {
            fixture: FixtureKind::Acp,
            driver: DriverId::Acp,
            stream_frames: 4,
            deadline: Duration::from_millis(500),
        }
    }
}

/// Fixture families understood by the conformance suite.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FixtureKind {
    /// Agent Client Protocol fixture.
    Acp,
    /// Native Codex app-server fixture.
    Codex,
    /// Native Claude fixture.
    Claude,
    /// DeepSeek Harness carrier fixture.
    Dsh,
    /// `omp --mode rpc` PureReasoning fixture.
    OmpRpc,
    /// `pi --mode rpc` Agentic fixture.
    PiRpc,
    /// Isolated `omp` StructuredShot headless fixture.
    OmpStructuredShot,
}

/// Closed check identity in report order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckName {
    /// Discovery and bucket separation.
    Discovery,
    /// Probe handshake and capability narrowing.
    Probe,
    /// Ordered streaming frames.
    Streaming,
    /// Cooperative cancel settlement.
    Cancel,
    /// Deadline expiry without prompt retries.
    Timeout,
    /// Reclaiming ignored-cancel process trees.
    ForceKillZeroOrphan,
    /// Fail-closed zero-tool prelude seal.
    ZeroToolSeal,
    /// Fail-closed MCP injection boundary.
    McpInjection,
}

impl CheckName {
    /// Every check in its closed wire order.
    pub const ALL: [Self; 8] = [
        Self::Discovery,
        Self::Probe,
        Self::Streaming,
        Self::Cancel,
        Self::Timeout,
        Self::ForceKillZeroOrphan,
        Self::ZeroToolSeal,
        Self::McpInjection,
    ];
}

/// Outcome of one conformance check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CheckStatus {
    /// The check ran and its assertions held.
    Pass,
    /// The check ran or failed to run and reports a stable refusal.
    Fail {
        /// Stable refusal code.
        code: Refusal,
    },
    /// The selected driver feature is disabled.
    Skip {
        /// Why the check was skipped.
        reason: String,
    },
}

/// One named check result with redacted evidence strings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckResult {
    /// Check identity.
    pub name: CheckName,
    /// Pass, fail or skip status.
    #[serde(flatten)]
    pub status: CheckStatus,
    /// Stable counts, codes and timings; never host paths or credentials.
    pub evidence: Vec<String>,
}

/// Version 0.4-0.5+ governance contract identity in report order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContractName {
    /// Interactive human-in-the-loop approvals.
    InteractiveHitl,
    /// Ordered multimodal content blocks.
    Multimodal,
    /// Session sandbox policy enforcement.
    SandboxPolicy,
    /// Resume-token closed loop.
    ResumeToken,
    /// Mid-turn steering.
    Steer,
    /// In-place model switching.
    SetModel,
    /// Structured-shot turns.
    StructuredShot,
    /// Rich token and cost usage.
    RichUsage,
    /// Structured tool call updates.
    StructuredToolCallUpdate,
    /// Runtime model catalog.
    ModelCatalog,
    /// Actionable refusal codes with exact prompt dispatch state.
    RefusalPromptDispatched,
}

impl ContractName {
    /// Every governance contract in its closed wire order.
    pub const ALL: [Self; 11] = [
        Self::InteractiveHitl,
        Self::Multimodal,
        Self::SandboxPolicy,
        Self::ResumeToken,
        Self::Steer,
        Self::SetModel,
        Self::StructuredShot,
        Self::RichUsage,
        Self::StructuredToolCallUpdate,
        Self::ModelCatalog,
        Self::RefusalPromptDispatched,
    ];
}

/// One governance contract result with redacted evidence strings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractResult {
    /// Contract identity.
    pub name: ContractName,
    /// Pass, fail or skip status.
    #[serde(flatten)]
    pub status: CheckStatus,
    /// Stable counts, codes and observations; never host paths or credentials.
    pub evidence: Vec<String>,
}

/// Full structured report returned by the library and printed by the binary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConformanceReport {
    /// Eight results in [`CheckName::ALL`] order.
    pub results: Vec<CheckResult>,
    /// Governance contract results in [`ContractName::ALL`] order.
    pub contracts: Vec<ContractResult>,
    /// Redacted projection of the final reclaim proof.
    pub reclaim: ReclaimProofReport,
}

impl ConformanceReport {
    /// Reports whether any check or governance contract result failed.
    #[must_use]
    pub fn has_failures(&self) -> bool {
        self.results
            .iter()
            .any(|result| matches!(result.status, CheckStatus::Fail { .. }))
            || self
                .contracts
                .iter()
                .any(|contract| matches!(contract.status, CheckStatus::Fail { .. }))
    }
}

/// Real-binary conformance tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConformanceTier {
    /// Real discovery, handshake, shutdown and clean reclaim.
    Tier1,
    /// Real loopback turn, bounded cancel, shutdown and clean reclaim.
    Tier2,
}

impl ConformanceTier {
    /// Stable lowercase tier identity.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tier1 => "tier1",
            Self::Tier2 => "tier2",
        }
    }
}

/// One request for a real manifest entry.
#[cfg(feature = "real-binaries")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RealConformanceRequest {
    /// Manifest entry id, never a host path.
    pub entry: String,
    /// Optional manifest binding id or transport alias; the default entry binding applies when omitted.
    pub binding: Option<String>,
    /// Requested real-binary tier.
    pub tier: ConformanceTier,
    /// Overall operation deadline.
    pub timeout: Duration,
}

/// Overall real-binary outcome; skipped and vendor-locked rows are not passes.
#[cfg(feature = "real-binaries")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RealStatus {
    /// Every required check passed.
    Pass,
    /// An enabled check failed.
    Fail,
    /// The optional entry's binary is not installed.
    SkippedMissingBinary,
    /// A real no-credential probe refusal with clean reclaim was observed.
    /// Driver probes rewrite unclean reclaim to a reclaim refusal before returning.
    VendorAuthLocked,
    /// The requested capability or tier is unsupported.
    Unsupported,
    /// The requested outcome could not be verified.
    Unverified,
}

#[cfg(feature = "real-binaries")]
impl RealStatus {
    /// Whether this outcome must make an enabled invocation exit nonzero.
    pub const fn is_failure(self) -> bool {
        !matches!(
            self,
            Self::Pass | Self::SkippedMissingBinary | Self::VendorAuthLocked
        )
    }
}

/// One named real-binary check with stable, redacted evidence.
#[cfg(feature = "real-binaries")]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RealCheckResult {
    /// Stable check identity.
    pub name: String,
    /// Outcome of this check.
    pub status: RealStatus,
    /// Stable machine-readable failure code.
    pub code: Option<String>,
    /// Stable counts and observations, never raw diagnostics.
    pub evidence: Vec<String>,
}

/// Redacted real-binary report consumed by the CLI matrix.
#[cfg(feature = "real-binaries")]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RealConformanceReport {
    /// Report schema version.
    pub schema_version: u32,
    /// Manifest entry identity.
    pub entry: String,
    /// Requested tier.
    pub tier: ConformanceTier,
    /// Overall outcome.
    pub status: RealStatus,
    /// Named checks in execution order.
    pub checks: Vec<RealCheckResult>,
    /// Redacted final reclaim proof.
    pub reclaim: Option<ReclaimProofReport>,
    /// Observed wall duration.
    pub duration_ms: u128,
}

/// Runs one real-binary Tier-1 or Tier-2 request.
///
/// Tier-2 is available only with the `tier2` feature and requires a real
/// loopback turn, cancellation and clean reclaim; it never inherits a Tier-1 pass.
#[cfg(feature = "real-binaries")]
pub async fn run_real(request: RealConformanceRequest) -> RealConformanceReport {
    real::run(request).await
}

/// Runs a real-binary Tier-2 request, available only with the `tier2` feature.
#[cfg(all(feature = "real-binaries", feature = "tier2"))]
pub async fn run_real_tier2(request: RealConformanceRequest) -> RealConformanceReport {
    real::run_tier2(request).await
}

/// Internal Tier-2 child entry; only valid inside a parent-created private root.
#[cfg(all(feature = "real-binaries", feature = "tier2"))]
#[doc(hidden)]
pub async fn run_real_tier2_internal(
    request: RealConformanceRequest,
    private_root: PathBuf,
) -> RealConformanceReport {
    real::run_tier2_internal(request, private_root).await
}

/// Redacted wire state of a reclaim tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TreeExitReport {
    /// No process group member remains.
    Gone,
    /// Only zombie members remain.
    ZombiesOnly,
    /// Live members remain.
    Alive,
    /// Tree exit could not be observed.
    Unverified,
}

/// Redacted wire state of the reclaim cleanup ladder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupReport {
    /// Cleanup completed.
    Done,
    /// Cleanup failed; details are intentionally omitted.
    Failed,
    /// Nothing was spawned, so no cleanup was needed.
    NotNeeded,
}

/// Redacted projection of the core reclaim facts, without process identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReclaimProofReport {
    /// Why reclamation ran.
    pub reason: ReclaimReason,
    /// Fact 1: leader observation.
    pub leader_exit: LeaderExit,
    /// Fact 2: tree state label.
    pub tree_exit: TreeExitReport,
    /// Number of live survivors observed at reclaim end.
    pub survivors: usize,
    /// Fact 3: caller abort observation.
    pub abort: AbortObservation,
    /// Fact 4: cleanup state label.
    pub cleanup: CleanupReport,
    /// Whether the ladder escalated to SIGKILL.
    pub escalated_to_kill: Option<bool>,
    /// Proof classification.
    pub class: ReclaimClass,
}

impl ReclaimProofReport {
    pub(crate) fn project(proof: &ReclaimProof) -> Self {
        let (tree_exit, survivors) = match &proof.tree_exit {
            TreeExit::Gone => (TreeExitReport::Gone, 0),
            TreeExit::ZombiesOnly => (TreeExitReport::ZombiesOnly, 0),
            TreeExit::Alive { survivors } => (TreeExitReport::Alive, survivors.len()),
            TreeExit::Unverified => (TreeExitReport::Unverified, 0),
            _ => (TreeExitReport::Unverified, 0),
        };
        let (cleanup, escalated_to_kill) = match &proof.cleanup {
            Cleanup::Done { escalated_to_kill } => (CleanupReport::Done, Some(*escalated_to_kill)),
            Cleanup::Failed { .. } => (CleanupReport::Failed, None),
            Cleanup::NotNeeded => (CleanupReport::NotNeeded, None),
            _ => (CleanupReport::Failed, None),
        };
        Self {
            reason: proof.reason,
            leader_exit: proof.leader_exit,
            tree_exit,
            survivors,
            abort: proof.abort,
            cleanup,
            escalated_to_kill,
            class: proof.class(),
        }
    }

    pub(crate) fn unverified() -> Self {
        Self {
            reason: ReclaimReason::Shutdown,
            leader_exit: LeaderExit::NotObserved,
            tree_exit: TreeExitReport::Unverified,
            survivors: 0,
            abort: AbortObservation::NotRequested,
            cleanup: CleanupReport::NotNeeded,
            escalated_to_kill: None,
            class: ReclaimClass::Unverified,
        }
    }
}

pub(crate) struct Suite {
    pub(crate) config: ConformanceConfig,
    pub(crate) driver: ActiveDriver,
    pub(crate) binary: PathBuf,
}

enum Prepared {
    Ready(Suite),
    #[cfg(any(
        not(feature = "acp"),
        not(feature = "codex"),
        not(feature = "dsh"),
        not(feature = "omp-rpc"),
        not(feature = "claude"),
        not(feature = "pi-rpc"),
        not(feature = "omp-structured-shot")
    ))]
    Unavailable(&'static str),
    Missing(&'static str),
    Invalid(&'static str),
}

/// Returns the conformance fixture binary name for the current platform.
#[must_use]
pub fn fixture_binary_name() -> String {
    format!("agents-hub-conformance{}", std::env::consts::EXE_SUFFIX)
}

fn fixture_binary_path() -> Result<PathBuf, ()> {
    let binary_name = fixture_binary_name();
    if let Some(path) = std::env::var_os("AGENTS_HUB_CONFORMANCE_BIN")
        .or_else(|| std::env::var_os("CARGO_BIN_EXE_agents-hub-conformance"))
    {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Ok(path);
        }
    }
    let exe = std::env::current_exe().map_err(|_| ())?;
    if exe.file_name().and_then(|name| name.to_str()) == Some(binary_name.as_str()) {
        return Ok(exe);
    }
    for ancestor in exe.ancestors().skip(1).take(3) {
        let candidate = ancestor.join(&binary_name);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(())
}

fn prepare(config: ConformanceConfig) -> Prepared {
    match config.fixture {
        FixtureKind::Acp => {
            if config.driver != DriverId::Acp {
                return Prepared::Invalid("driver_fixture_mismatch");
            }
            #[cfg(feature = "acp")]
            {
                match fixture_binary_path() {
                    Ok(binary) => Prepared::Ready(Suite {
                        config,
                        driver: ActiveDriver::Acp(agents_hub::AcpDriver::new()),
                        binary,
                    }),
                    Err(()) => Prepared::Missing("acp"),
                }
            }
            #[cfg(not(feature = "acp"))]
            {
                Prepared::Unavailable("acp")
            }
        }
        FixtureKind::Codex => {
            if config.driver != DriverId::Codex {
                return Prepared::Invalid("driver_fixture_mismatch");
            }
            #[cfg(feature = "codex")]
            {
                match fixture_binary_path() {
                    Ok(binary) => Prepared::Ready(Suite {
                        config,
                        driver: ActiveDriver::Codex(agents_hub::CodexDriver),
                        binary,
                    }),
                    Err(()) => Prepared::Missing("codex"),
                }
            }
            #[cfg(not(feature = "codex"))]
            {
                Prepared::Unavailable("codex")
            }
        }
        FixtureKind::Claude => {
            if config.driver != DriverId::Claude {
                return Prepared::Invalid("driver_fixture_mismatch");
            }
            #[cfg(feature = "claude")]
            {
                match fixture_binary_path() {
                    Ok(binary) => Prepared::Ready(Suite {
                        config,
                        driver: ActiveDriver::Claude(agents_hub::ClaudeDriver),
                        binary,
                    }),
                    Err(()) => Prepared::Missing("claude"),
                }
            }
            #[cfg(not(feature = "claude"))]
            {
                Prepared::Unavailable("claude")
            }
        }
        FixtureKind::Dsh => {
            if config.driver != DriverId::Dsh {
                return Prepared::Invalid("driver_fixture_mismatch");
            }
            #[cfg(feature = "dsh")]
            {
                match fixture_binary_path() {
                    Ok(binary) => Prepared::Ready(Suite {
                        config,
                        driver: ActiveDriver::Dsh(agents_hub::DshDriver::with_timeouts(
                            agents_hub::DshTimeouts::new(Duration::from_secs(10)),
                        )),
                        binary,
                    }),
                    Err(()) => Prepared::Missing("dsh"),
                }
            }
            #[cfg(not(feature = "dsh"))]
            {
                Prepared::Unavailable("dsh")
            }
        }
        FixtureKind::OmpRpc => {
            if config.driver != DriverId::OmpRpc {
                return Prepared::Invalid("driver_fixture_mismatch");
            }
            #[cfg(feature = "omp-rpc")]
            {
                match fixture_binary_path() {
                    Ok(binary) => Prepared::Ready(Suite {
                        config,
                        driver: ActiveDriver::OmpRpc(agents_hub::OmpRpcDriver::with_timeouts(
                            agents_hub::OmpRpcTimeouts::new(
                                Duration::from_secs(5),
                                Duration::from_secs(5),
                            ),
                        )),
                        binary,
                    }),
                    Err(()) => Prepared::Missing("omp-rpc"),
                }
            }
            #[cfg(not(feature = "omp-rpc"))]
            {
                Prepared::Unavailable("omp-rpc")
            }
        }
        FixtureKind::PiRpc => {
            if config.driver != DriverId::PiRpc {
                return Prepared::Invalid("driver_fixture_mismatch");
            }
            #[cfg(feature = "pi-rpc")]
            {
                match fixture_binary_path() {
                    Ok(binary) => Prepared::Ready(Suite {
                        config,
                        driver: ActiveDriver::PiRpc(agents_hub::PiRpcDriver::new()),
                        binary,
                    }),
                    Err(()) => Prepared::Missing("pi-rpc"),
                }
            }
            #[cfg(not(feature = "pi-rpc"))]
            {
                Prepared::Unavailable("pi-rpc")
            }
        }
        FixtureKind::OmpStructuredShot => {
            if config.driver != DriverId::OmpStructuredShot {
                return Prepared::Invalid("driver_fixture_mismatch");
            }
            #[cfg(feature = "omp-structured-shot")]
            {
                match fixture_binary_path() {
                    Ok(binary) => Prepared::Ready(Suite {
                        config,
                        driver: ActiveDriver::OmpStructuredShot(
                            agents_hub::OmpStructuredShotDriver::new(),
                        ),
                        binary,
                    }),
                    Err(()) => Prepared::Missing("omp-structured-shot"),
                }
            }
            #[cfg(not(feature = "omp-structured-shot"))]
            {
                Prepared::Unavailable("omp-structured-shot")
            }
        }
    }
}

#[cfg(any(
    not(feature = "acp"),
    not(feature = "codex"),
    not(feature = "dsh"),
    not(feature = "omp-rpc"),
    not(feature = "claude"),
    not(feature = "pi-rpc"),
    not(feature = "omp-structured-shot")
))]
fn skip_report(feature: &str) -> ConformanceReport {
    let reason = format!("driver feature disabled: {feature}");
    let results = CheckName::ALL
        .iter()
        .copied()
        .map(|name| CheckResult {
            name,
            status: CheckStatus::Skip {
                reason: reason.clone(),
            },
            evidence: vec![reason.clone()],
        })
        .collect();
    let contracts = ContractName::ALL
        .iter()
        .copied()
        .map(|name| ContractResult {
            name,
            status: CheckStatus::Skip {
                reason: reason.clone(),
            },
            evidence: vec![reason.clone()],
        })
        .collect();
    ConformanceReport {
        results,
        contracts,
        reclaim: ReclaimProofReport::unverified(),
    }
}

fn fail_report(code: Refusal, evidence: &str) -> ConformanceReport {
    let results = CheckName::ALL
        .iter()
        .copied()
        .map(|name| CheckResult {
            name,
            status: CheckStatus::Fail { code },
            evidence: vec![evidence.to_owned()],
        })
        .collect();
    let contracts = ContractName::ALL
        .iter()
        .copied()
        .map(|name| ContractResult {
            name,
            status: CheckStatus::Fail { code },
            evidence: vec![evidence.to_owned()],
        })
        .collect();
    ConformanceReport {
        results,
        contracts,
        reclaim: ReclaimProofReport::unverified(),
    }
}

/// Runs all eight black-box checks against the configured fixture and driver.
pub async fn run(config: ConformanceConfig) -> ConformanceReport {
    match prepare(config) {
        Prepared::Ready(suite) => checks::run_suite(suite).await,
        #[cfg(any(
            not(feature = "acp"),
            not(feature = "codex"),
            not(feature = "dsh"),
            not(feature = "omp-rpc"),
            not(feature = "claude"),
            not(feature = "pi-rpc"),
            not(feature = "omp-structured-shot")
        ))]
        Prepared::Unavailable(feature) => skip_report(feature),
        Prepared::Missing(feature) => fail_report(
            Refusal::Unsupported,
            &format!("driver feature enabled but fixture integration unavailable: {feature}"),
        ),
        Prepared::Invalid(reason) => fail_report(Refusal::InvalidInput, reason),
    }
}
