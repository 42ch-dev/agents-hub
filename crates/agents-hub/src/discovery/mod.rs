//! Layered runtime discovery over declarative manifests and opaque handles.

mod path_enrichment;
mod probe;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub use path_enrichment::PathEnrichment;
pub use probe::{BatchProbe, ProbeEnv, ProbeFailure, ProbeShell, ShellAnswer};

use crate::manifest::{Entry, Manifest};
use crate::supervise::Supervisor;
use crate::{RuntimeHandle, RuntimeRegistry, VerifiedRuntime};

/// The verdict for one manifest command or alias.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Discovered {
    /// A verified executable registered in the kernel.
    Verified(RuntimeHandle),
    /// The batch was clean but did not report this name.
    NotInstalled,
    /// No clean probe could be obtained.
    ProbeFailed(String),
    /// A reported file failed the executable trust rules.
    UntrustedFile(String),
}

/// Discovery batches and per-command results from one discovery run.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct DiscoveryReport {
    /// One answer per discovery source, including opt-in shell fallbacks.
    pub answers: Vec<ShellAnswer>,
    /// Verdicts in manifest command/alias order.
    pub candidates: Vec<(String, Discovered)>,
}

impl DiscoveryReport {
    /// Creates one discovery report.
    #[must_use]
    pub fn new(answers: Vec<ShellAnswer>, candidates: Vec<(String, Discovered)>) -> Self {
        Self {
            answers,
            candidates,
        }
    }

    /// Merges alias verdicts per manifest entry and groups them into buckets.
    #[must_use]
    pub fn classify(&self, manifest: &Manifest) -> DiscoveryClassification {
        let verdicts = crate::adaptation::collapse_verdicts(manifest, &self.candidates);
        let mut entries = Vec::with_capacity(manifest.entries.len());
        let mut verified = Vec::new();
        let mut seen_handles = BTreeSet::new();
        let mut not_installed = Vec::new();
        let mut probe_failed = Vec::new();
        let mut untrusted = Vec::new();
        for entry in &manifest.entries {
            let discovered = verdicts
                .get(&entry.id)
                .cloned()
                .unwrap_or(Discovered::NotInstalled);
            match &discovered {
                Discovered::Verified(handle) => {
                    if seen_handles.insert(handle.as_str().to_owned()) {
                        verified.push((entry.id.clone(), handle.clone()));
                    }
                }
                Discovered::NotInstalled => not_installed.push(entry.id.clone()),
                Discovered::ProbeFailed(_) => probe_failed.push(entry.id.clone()),
                Discovered::UntrustedFile(_) => untrusted.push(entry.id.clone()),
            }
            entries.push((entry.id.clone(), discovered));
        }
        DiscoveryClassification {
            entries,
            verified,
            not_installed,
            probe_failed,
            untrusted,
        }
    }
}

/// Merged, deduplicated discovery verdicts in manifest entry order.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DiscoveryClassification {
    /// One merged verdict per manifest entry id.
    pub entries: Vec<(String, Discovered)>,
    /// Verified `(entry id, handle)` pairs, deduplicated by handle.
    pub verified: Vec<(String, RuntimeHandle)>,
    /// Canonical manifest entry ids not installed.
    pub not_installed: Vec<String>,
    /// Canonical manifest entry ids whose probe failed.
    pub probe_failed: Vec<String>,
    /// Canonical manifest entry ids whose executable failed trust checks.
    pub untrusted: Vec<String>,
}

/// Options that control how one discovery run resolves runtimes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct DiscoveryOptions {
    /// Runs the user's login shell under the real home directory instead of a pure-Rust scan.
    pub login_shell: bool,
    /// Explicit directories prepended before the caller's `PATH`.
    pub extra_dirs: Vec<PathBuf>,
}

impl DiscoveryOptions {
    /// Creates default options: pure-Rust scan with no extra directories.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets whether discovery runs the user's login shell.
    #[must_use]
    pub fn with_login_shell(mut self, login_shell: bool) -> Self {
        self.login_shell = login_shell;
        self
    }

    /// Replaces the explicit directories prepended before the caller's `PATH`.
    #[must_use]
    pub fn with_extra_dirs(mut self, extra_dirs: Vec<PathBuf>) -> Self {
        self.extra_dirs = extra_dirs;
        self
    }
}

const LEADER_EXIT_DRAIN_BUDGET: Duration = Duration::from_millis(200);

/// Tracks when a leader exited so readers can stop waiting for pipe EOF after a bounded drain.
#[derive(Debug, Default)]
pub(crate) struct LeaderExitWait {
    exited_at: Option<Instant>,
}

impl LeaderExitWait {
    /// Records that the leader exit was observed.
    pub(crate) fn mark_exited(&mut self) {
        self.exited_at = Some(Instant::now());
    }

    /// Returns whether the post-exit drain budget has elapsed.
    pub(crate) fn drained(&self) -> bool {
        self.exited_at
            .is_some_and(|at| at.elapsed() >= LEADER_EXIT_DRAIN_BUDGET)
    }
}

/// Aborts a spawned task when dropped unless it is handed over for flushing.
pub(crate) struct AbortOnDrop(Option<tokio::task::JoinHandle<()>>);

impl AbortOnDrop {
    /// Wraps one spawned task.
    pub(crate) fn new(handle: tokio::task::JoinHandle<()>) -> Self {
        Self(Some(handle))
    }

    /// Releases the task handle so the caller can flush it explicitly.
    pub(crate) fn into_inner(mut self) -> Option<tokio::task::JoinHandle<()>> {
        self.0.take()
    }
}

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
}

/// Waits up to `budget` for a drain task, aborting it when the budget elapses.
pub(crate) async fn flush_task(task: Option<tokio::task::JoinHandle<()>>, budget: Duration) {
    let Some(mut task) = task else {
        return;
    };
    if tokio::time::timeout(budget, &mut task).await.is_err() {
        task.abort();
        let _ = task.await;
    }
}

/// The three-layer discovery runtime.
#[derive(Debug, Default)]
pub struct Discovery;

impl Discovery {
    /// Parses the built-in Step 0 candidate inventory as Layer 0 data.
    ///
    /// # Errors
    /// Returns a manifest error if the embedded data violates the foundation schema.
    pub fn builtin_manifest() -> Result<Manifest, crate::manifest::ManifestError> {
        Manifest::parse(include_str!("../../harnesses.json"))
    }

    /// Scans the merged caller `PATH` and cross-platform enrichment without spawning a shell.
    pub async fn run(
        manifest: &Manifest,
        env: &ProbeEnv,
        registry: &RuntimeRegistry,
    ) -> DiscoveryReport {
        Self::run_with_extra_dirs(manifest, env, registry, &[]).await
    }

    /// Runs discovery with explicit options, including optional login-shell probing.
    pub(crate) async fn run_with_options(
        manifest: &Manifest,
        env: &ProbeEnv,
        registry: &RuntimeRegistry,
        options: &DiscoveryOptions,
    ) -> DiscoveryReport {
        if options.login_shell {
            Self::run_with_login_shell_options(manifest, env, registry, &options.extra_dirs).await
        } else {
            Self::run_with_extra_dirs(manifest, env, registry, &options.extra_dirs).await
        }
    }

    async fn run_with_extra_dirs(
        manifest: &Manifest,
        env: &ProbeEnv,
        registry: &RuntimeRegistry,
        extra_dirs: &[PathBuf],
    ) -> DiscoveryReport {
        let started = Instant::now();
        let commands: Vec<String> = manifest
            .probe_commands()
            .into_iter()
            .map(|(_, command)| command)
            .collect();
        let found = match scan_path(&commands, env, extra_dirs) {
            Ok(found) => found,
            Err(failure) => return failed_report(manifest, failure),
        };
        let answers = vec![ShellAnswer::Clean(BatchProbe {
            // Pure-Rust discovery reports Sh for DiscoveryReport batch compatibility.
            shell: ProbeShell::Sh,
            fallback: false,
            elapsed: started.elapsed(),
            found,
        })];
        report_from_answers(manifest, env, registry, answers)
    }

    /// Runs the explicit opt-in login-shell probe with the user shell under the real `HOME`.
    pub async fn run_with_login_shell(
        manifest: &Manifest,
        env: &ProbeEnv,
        registry: &RuntimeRegistry,
    ) -> DiscoveryReport {
        Self::run_with_login_shell_options(manifest, env, registry, &[]).await
    }

    async fn run_with_login_shell_options(
        manifest: &Manifest,
        env: &ProbeEnv,
        registry: &RuntimeRegistry,
        extra_dirs: &[PathBuf],
    ) -> DiscoveryReport {
        let path = match merged_path(env, extra_dirs) {
            Ok(path) => path,
            Err(failure) => return failed_report(manifest, failure),
        };
        let commands: Vec<String> = manifest
            .probe_commands()
            .into_iter()
            .map(|(_, command)| command)
            .collect();
        let mut probe_env = env.clone();
        let mut shell_path = path.to_string_lossy().into_owned();
        if !shell_path.is_empty() {
            shell_path.push(':');
        }
        shell_path.push_str("/usr/bin:/bin");
        probe_env.env.insert("PATH".to_owned(), shell_path);
        let answers = probe::probe(&commands, &probe_env, &Supervisor::new()).await;
        report_from_answers(manifest, env, registry, answers)
    }
}

fn merged_path(env: &ProbeEnv, extra_dirs: &[PathBuf]) -> Result<OsString, ProbeFailure> {
    let caller = env
        .env
        .get("PATH")
        .map(OsString::from)
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default();
    PathEnrichment::detect(&env.home, &env.env)
        .with_extra_dirs(extra_dirs.to_vec())
        .merge_path(&caller)
        .map_err(|error| ProbeFailure {
            shell: ProbeShell::Sh,
            detail: format!("PATH merge failed: {error}"),
        })
}

fn scan_path(
    commands: &[String],
    env: &ProbeEnv,
    extra_dirs: &[PathBuf],
) -> Result<Vec<(String, PathBuf)>, ProbeFailure> {
    if let Some(command) = commands.iter().find(|command| !valid_command(command)) {
        return Err(ProbeFailure {
            shell: ProbeShell::Sh,
            detail: format!("invalid manifest command {command:?}"),
        });
    }
    let merged = merged_path(env, extra_dirs)?;
    let dirs: Vec<PathBuf> = std::env::split_paths(&merged)
        .filter(|dir| dir.is_absolute())
        .collect();
    let mut found = Vec::new();
    for command in commands {
        let candidate = if Path::new(command).is_absolute() {
            let path = PathBuf::from(command);
            executable_candidate(&path).then_some(path)
        } else {
            dirs.iter()
                .map(|dir| dir.join(command))
                .find(|candidate| executable_candidate(candidate))
        };
        if let Some(candidate) = candidate {
            found.push((command.clone(), candidate));
        }
    }
    Ok(found)
}

fn valid_command(command: &str) -> bool {
    if command.is_empty() || command.contains('\0') {
        return false;
    }
    if Path::new(command).is_absolute() {
        return true;
    }
    Path::new(command)
        .file_name()
        .is_some_and(|name| name == OsStr::new(command))
}

fn executable_candidate(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        metadata.is_file()
    }
}

fn report_from_answers(
    manifest: &Manifest,
    env: &ProbeEnv,
    registry: &RuntimeRegistry,
    answers: Vec<ShellAnswer>,
) -> DiscoveryReport {
    let clean: Vec<&BatchProbe> = answers
        .iter()
        .filter_map(|answer| match answer {
            ShellAnswer::Clean(batch) => Some(batch),
            ShellAnswer::Failed(_) => None,
        })
        .collect();
    let mut reported: BTreeMap<String, BTreeSet<PathBuf>> = BTreeMap::new();
    for batch in &clean {
        for (command, path) in &batch.found {
            reported
                .entry(command.clone())
                .or_default()
                .insert(path.clone());
        }
    }

    let entries: BTreeMap<&str, &Entry> = manifest
        .entries
        .iter()
        .map(|entry| (entry.id.as_str(), entry))
        .collect();
    let mut runtimes: BTreeMap<String, RuntimeHandle> = BTreeMap::new();
    let mut candidates = Vec::new();
    for (entry_id, command) in manifest.probe_commands() {
        let entry = entries[entry_id.as_str()];
        let verdict = if clean.is_empty() {
            Discovered::ProbeFailed("all discovery batches failed".to_owned())
        } else if reported.get(&command).is_none_or(BTreeSet::is_empty) {
            Discovered::NotInstalled
        } else if let Some(handle) = runtimes.get(&entry_id) {
            Discovered::Verified(handle.clone())
        } else {
            let paths = &reported[&command];
            let verified = paths.iter().find_map(|path| {
                let (canonical, _) = probe::trusted_file(path, env.uid).ok()?;
                VerifiedRuntime::verify(
                    entry_id.clone(),
                    entry.bindings.clone(),
                    entry.catalog.clone(),
                    &canonical,
                )
                .ok()
            });
            match verified {
                None => Discovered::UntrustedFile(format!(
                    "{} is not a trusted executable",
                    paths
                        .first()
                        .map(|path| path.display().to_string())
                        .unwrap_or_else(|| "file".to_owned())
                )),
                Some(runtime) => {
                    let handle = registry.issue(runtime);
                    runtimes.insert(entry_id, handle.clone());
                    Discovered::Verified(handle)
                }
            }
        };
        candidates.push((command, verdict));
    }
    DiscoveryReport {
        answers,
        candidates,
    }
}

fn failed_report(manifest: &Manifest, failure: ProbeFailure) -> DiscoveryReport {
    let detail = failure.detail.clone();
    let candidates = manifest
        .probe_commands()
        .into_iter()
        .map(|(_, command)| (command, Discovered::ProbeFailed(detail.clone())))
        .collect();
    DiscoveryReport {
        answers: vec![ShellAnswer::Failed(failure)],
        candidates,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_options_builders_preserve_defaults() {
        let options = DiscoveryOptions::new();
        assert!(!options.login_shell);
        assert!(options.extra_dirs.is_empty());
        let options = options
            .with_login_shell(true)
            .with_extra_dirs(vec![PathBuf::from("/extra/bin")]);
        assert!(options.login_shell);
        assert_eq!(options.extra_dirs, vec![PathBuf::from("/extra/bin")]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn extra_dirs_prepend_before_the_caller_path() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let home = temp.path().join("home");
        let caller_dir = temp.path().join("caller");
        let extra_dir = temp.path().join("extra");
        for dir in [&home, &caller_dir, &extra_dir] {
            std::fs::create_dir_all(dir).expect("fixture dir");
        }
        let caller_tool = caller_dir.join("ke-extra");
        std::fs::write(&caller_tool, "#!/bin/sh\nexit 0\n").expect("caller tool");
        let extra_tool = extra_dir.join("ke-extra");
        std::fs::write(&extra_tool, "#!/bin/sh\nexit 0\n").expect("extra tool");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&caller_tool, std::fs::Permissions::from_mode(0o777))
                .expect("caller mode");
            std::fs::set_permissions(&extra_tool, std::fs::Permissions::from_mode(0o755))
                .expect("extra mode");
        }
        let manifest = Manifest::parse(
            r#"{"version":2,"entries":[{"id":"ke-extra","command":"ke-extra","bindings":[{"id":"agentic","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]}]}"#,
        )
        .expect("manifest");
        let env = ProbeEnv::new(
            "/bin/sh",
            &home,
            ProbeEnv::current().uid,
            Duration::from_secs(5),
            std::collections::HashMap::from([(
                "PATH".to_owned(),
                caller_dir.to_string_lossy().into_owned(),
            )]),
        );
        let registry = RuntimeRegistry::new();
        let report = Discovery::run_with_options(
            &manifest,
            &env,
            &registry,
            &DiscoveryOptions::new().with_extra_dirs(vec![extra_dir]),
        )
        .await;
        assert!(
            matches!(report.candidates[0].1, Discovered::Verified(_)),
            "{report:#?}"
        );
    }
}
