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
use crate::{RuntimeHandle, RuntimeRegistry, TrustFailureReason, VerifiedRuntime};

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

impl Discovered {
    /// Returns the concrete trust failure reason carried by an untrusted file verdict.
    #[must_use]
    pub fn trust_failure_reason(&self) -> Option<TrustFailureReason> {
        let Self::UntrustedFile(detail) = self else {
            return None;
        };
        TrustFailureReason::from_literal(detail)
    }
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
        let mut alias_to_id = BTreeMap::new();
        for entry in &manifest.entries {
            alias_to_id.insert(entry.id.trim().to_lowercase(), entry.id.clone());
            for name in entry.command.iter().chain(&entry.aliases) {
                alias_to_id.insert(name.trim().to_lowercase(), entry.id.clone());
            }
        }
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
            alias_to_id,
        }
    }

    /// Resolves a canonical manifest entry id or alias and returns its verified runtime handle.
    #[must_use]
    pub fn verified(&self, manifest: &Manifest, entry_id: &str) -> Option<RuntimeHandle> {
        let wanted = entry_id.trim().to_lowercase();
        let entry = manifest
            .entries
            .iter()
            .find(|entry| entry.id.trim().to_lowercase() == wanted)
            .or_else(|| manifest.normalize(entry_id))?;
        self.candidates.iter().find_map(|(command, discovered)| {
            let Discovered::Verified(handle) = discovered else {
                return None;
            };
            entry_owns_spelling(manifest, &entry.id, command).then(|| handle.clone())
        })
    }
}

/// Returns whether `collapse_verdicts` assigns `spelling` to `entry_id`.
fn entry_owns_spelling(manifest: &Manifest, entry_id: &str, spelling: &str) -> bool {
    let wanted = spelling.trim().to_lowercase();
    for entry in &manifest.entries {
        if entry
            .command
            .as_deref()
            .is_some_and(|command| command.trim().to_lowercase() == wanted)
        {
            return entry.id == entry_id;
        }
    }
    for entry in &manifest.entries {
        if entry
            .aliases
            .iter()
            .any(|alias| alias.trim().to_lowercase() == wanted)
        {
            return entry.id == entry_id;
        }
    }
    false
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
    alias_to_id: BTreeMap<String, String>,
}

impl DiscoveryClassification {
    /// Returns the verified runtime handle for a canonical entry id or alias, trimmed and case-insensitive.
    #[must_use]
    pub fn verified_runtime(&self, entry_id: &str) -> Option<&RuntimeHandle> {
        let wanted = entry_id.trim().to_lowercase();
        let id = self.alias_to_id.get(&wanted)?;
        self.entries.iter().find_map(|(entry, discovered)| {
            if entry != id {
                return None;
            }
            match discovered {
                Discovered::Verified(handle) => Some(handle),
                _ => None,
            }
        })
    }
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
    /// The parsed manifest is cached so repeated runs do not re-parse the
    /// embedded inventory.
    ///
    /// # Errors
    /// Returns a manifest error if the embedded data violates the foundation schema.
    pub fn builtin_manifest() -> Result<Manifest, crate::manifest::ManifestError> {
        static BUILTIN_MANIFEST: std::sync::LazyLock<Result<Manifest, String>> =
            std::sync::LazyLock::new(|| {
                Manifest::parse(include_str!("../../harnesses.json"))
                    .map_err(|error| error.to_string())
            });
        match &*BUILTIN_MANIFEST {
            Ok(manifest) => Ok(manifest.clone()),
            // The embedded inventory is fixed at build time; malformed data
            // re-parses only to surface the original schema error type.
            Err(_) => Manifest::parse(include_str!("../../harnesses.json")),
        }
    }

    /// Scans the merged caller `PATH` and cross-platform enrichment without spawning a shell.
    pub async fn run(
        manifest: &Manifest,
        env: &ProbeEnv,
        registry: &RuntimeRegistry,
    ) -> DiscoveryReport {
        Self::run_with_extra_dirs(manifest, env, registry, &[]).await
    }

    /// Discovers one manifest entry by canonical id or alias without probing
    /// other entries.
    pub async fn run_for_entry(
        manifest: &Manifest,
        env: &ProbeEnv,
        registry: &RuntimeRegistry,
        entry_id: &str,
    ) -> DiscoveryReport {
        let wanted = entry_id.trim();
        let matched = manifest
            .entries
            .iter()
            .find(|entry| entry.id.eq_ignore_ascii_case(wanted))
            .or_else(|| manifest.normalize(wanted));
        let Some(matched) = matched else {
            let empty = Manifest::new(manifest.version, Vec::new());
            return failed_report(
                &empty,
                ProbeFailure {
                    shell: ProbeShell::Sh,
                    detail: format!("unknown manifest entry {entry_id:?}"),
                },
            );
        };
        let mut filtered = manifest.clone();
        filtered.entries.retain(|entry| entry.id == matched.id);
        Self::run_with_extra_dirs(&filtered, env, registry, &[]).await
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
        let scan_env = env.clone();
        let scan_dirs = extra_dirs.to_vec();
        let found =
            match tokio::task::spawn_blocking(move || scan_path(&commands, &scan_env, &scan_dirs))
                .await
            {
                Ok(Ok(found)) => found,
                Ok(Err(failure)) => return failed_report(manifest, failure),
                Err(error) => {
                    return failed_report(
                        manifest,
                        ProbeFailure {
                            shell: ProbeShell::Sh,
                            detail: format!("discovery scan task failed: {error}"),
                        },
                    );
                }
            };
        let answers = vec![ShellAnswer::Clean(BatchProbe {
            // Pure-Rust discovery reports Sh for DiscoveryReport batch compatibility.
            shell: ProbeShell::Sh,
            fallback: false,
            elapsed: started.elapsed(),
            found,
        })];
        report_from_answers(manifest, env, registry, answers).await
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
        let commands: Vec<String> = manifest
            .probe_commands()
            .into_iter()
            .map(|(_, command)| command)
            .collect();
        if let Some(command) = commands.iter().find(|command| !valid_command(command)) {
            return failed_report(
                manifest,
                ProbeFailure {
                    shell: ProbeShell::Sh,
                    detail: format!("invalid manifest command {command:?}"),
                },
            );
        }
        let path = match merged_path(env, extra_dirs) {
            Ok(path) => path,
            Err(failure) => return failed_report(manifest, failure),
        };
        let mut probe_env = env.clone();
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut shell_path = path.to_string_lossy().into_owned();
        #[cfg(unix)]
        {
            if !shell_path.is_empty() {
                shell_path.push(':');
            }
            shell_path.push_str("/usr/bin:/bin");
        }
        probe_env.env.insert("PATH".to_owned(), shell_path);
        let answers = probe::probe(&commands, &probe_env, &Supervisor::new()).await;
        report_from_answers(manifest, env, registry, answers).await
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

/// Default Windows executable extensions in `PATHEXT` order.
#[cfg(any(windows, test))]
const DEFAULT_PATHEXT: &str = ".COM;.EXE;.BAT;.CMD";

/// Parses `PATHEXT` from the caller environment case-insensitively, always placing `.exe` first.
#[cfg(any(windows, test))]
fn parse_pathext(env: &std::collections::HashMap<String, String>) -> Vec<String> {
    let raw = env
        .iter()
        .find(|(key, value)| key.eq_ignore_ascii_case("PATHEXT") && !value.is_empty())
        .map_or(DEFAULT_PATHEXT, |(_, value)| value.as_str());
    let mut extensions: Vec<String> = Vec::new();
    for entry in raw.split(';') {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let extension = if entry.starts_with('.') {
            entry.to_ascii_lowercase()
        } else {
            format!(".{}", entry.to_ascii_lowercase())
        };
        if extension.len() > 1 && !extensions.contains(&extension) {
            extensions.push(extension);
        }
    }
    if extensions.is_empty() {
        extensions.push(".exe".to_owned());
    }
    if let Some(index) = extensions.iter().position(|extension| extension == ".exe") {
        let exe = extensions.remove(index);
        extensions.insert(0, exe);
    } else {
        extensions.insert(0, ".exe".to_owned());
    }
    extensions
}

/// Returns the bare command when it already has an extension, else the command with each extension appended.
#[cfg(any(windows, test))]
fn command_candidates(command: &str, extensions: &[String]) -> Vec<PathBuf> {
    let path = Path::new(command);
    if path.extension().is_some() {
        return vec![path.to_path_buf()];
    }
    extensions
        .iter()
        .map(|extension| PathBuf::from(format!("{command}{extension}")))
        .collect()
}

/// Checks whether a path's extension is one of the allowed `PATHEXT` extensions.
#[cfg(any(windows, test))]
fn has_allowed_extension(path: &Path, extensions: &[String]) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|extension| {
            extensions.iter().any(|allowed| {
                allowed
                    .trim_start_matches('.')
                    .eq_ignore_ascii_case(extension)
            })
        })
}

fn ordered_scan_dirs(env: &ProbeEnv, extra_dirs: &[PathBuf]) -> Vec<PathBuf> {
    let caller = env
        .env
        .get("PATH")
        .map(OsString::from)
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default();
    let existing: Vec<PathBuf> = std::env::split_paths(&caller)
        .filter(|entry| entry.as_os_str() != OsStr::new(""))
        .collect();
    let existing_set: BTreeSet<&PathBuf> = existing.iter().collect();
    let mut seen = BTreeSet::new();
    let mut dirs = Vec::new();
    for dir in extra_dirs {
        if dir.is_absolute() && !existing_set.contains(dir) && seen.insert(dir.clone()) {
            dirs.push(dir.clone());
        }
    }
    for dir in &existing {
        if dir.is_absolute() && seen.insert(dir.clone()) {
            dirs.push(dir.clone());
        }
    }
    for dir in path_enrichment::candidate_dirs(&env.home, &env.env) {
        if dir.is_absolute() && seen.insert(dir.clone()) {
            dirs.push(dir);
        }
    }
    dirs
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
    let dirs = ordered_scan_dirs(env, extra_dirs);
    #[cfg(windows)]
    let extensions = parse_pathext(&env.env);
    #[cfg(not(windows))]
    let extensions: Vec<String> = Vec::new();
    let mut resolved: Vec<Option<PathBuf>> = vec![None; commands.len()];

    #[cfg(not(windows))]
    {
        use std::collections::HashMap;
        let mut pending: HashMap<&OsStr, Vec<usize>> = HashMap::new();
        #[cfg(target_os = "macos")]
        let mut pending_lower: HashMap<String, Vec<&OsStr>> = HashMap::new();
        for (index, command) in commands.iter().enumerate() {
            if Path::new(command).is_absolute() {
                let candidate = PathBuf::from(command.as_str());
                if executable_candidate(&candidate, &extensions) {
                    resolved[index] = Some(candidate);
                }
            } else {
                let key = OsStr::new(command);
                pending.entry(key).or_default().push(index);
                #[cfg(target_os = "macos")]
                {
                    let lower = command.to_ascii_lowercase();
                    let names = pending_lower.entry(lower).or_default();
                    if !names.contains(&key) {
                        names.push(key);
                    }
                }
            }
        }
        for dir in dirs {
            if pending.is_empty() {
                break;
            }
            let entries = match std::fs::read_dir(&dir) {
                Ok(entries) => entries,
                // Execute-only directories (e.g. 0711) permit stat(dir/cmd) without listing.
                Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                    let matched: Vec<&OsStr> = pending
                        .keys()
                        .copied()
                        .filter(|name| executable_candidate(&dir.join(name), &extensions))
                        .collect();
                    for name in matched {
                        if let Some(indices) = pending.remove(name) {
                            let candidate = dir.join(name);
                            for index in indices {
                                resolved[index] = Some(candidate.clone());
                            }
                        }
                    }
                    continue;
                }
                Err(_) => continue,
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                if pending.contains_key(name.as_os_str()) {
                    let candidate = entry.path();
                    if !executable_candidate(&candidate, &extensions) {
                        continue;
                    }
                    if let Some(indices) = pending.remove(name.as_os_str()) {
                        for index in indices {
                            resolved[index] = Some(candidate.clone());
                        }
                    }
                    if pending.is_empty() {
                        break;
                    }
                    continue;
                }
                // On case-insensitive APFS, confirm via stat(dir/cmd) so case-sensitive
                // volumes never match a different-cased entry by mistake.
                #[cfg(target_os = "macos")]
                if let Some(utf8) = name.to_str()
                    && let Some(candidates) = pending_lower.get(&utf8.to_ascii_lowercase())
                {
                    let matched: Vec<&OsStr> = candidates
                        .iter()
                        .copied()
                        .filter(|wanted| {
                            pending.contains_key(wanted)
                                && executable_candidate(&dir.join(wanted), &extensions)
                        })
                        .collect();
                    for wanted in matched {
                        if let Some(indices) = pending.remove(wanted) {
                            let candidate = dir.join(wanted);
                            for index in indices {
                                resolved[index] = Some(candidate.clone());
                            }
                        }
                    }
                    if pending.is_empty() {
                        break;
                    }
                }
            }
        }
    }

    #[cfg(windows)]
    {
        use std::collections::HashMap;
        let mut pending: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
        let mut unresolved = 0usize;
        for (index, command) in commands.iter().enumerate() {
            let names = command_candidates(command, &extensions);
            if Path::new(command).is_absolute() {
                resolved[index] = names
                    .into_iter()
                    .find(|path| executable_candidate(path, &extensions));
            } else {
                unresolved += 1;
                for (rank, name) in names.into_iter().enumerate() {
                    let key = name.to_string_lossy().to_ascii_lowercase();
                    pending.entry(key).or_default().push((index, rank));
                }
            }
        }
        for dir in dirs {
            if unresolved == 0 {
                break;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            let mut dir_best: HashMap<usize, (usize, PathBuf)> = HashMap::new();
            for entry in entries.flatten() {
                let key = entry.file_name().to_string_lossy().to_ascii_lowercase();
                let Some(matches) = pending.get(&key) else {
                    continue;
                };
                let candidate = entry.path();
                if !executable_candidate(&candidate, &extensions) {
                    continue;
                }
                for &(index, rank) in matches {
                    if resolved[index].is_some() {
                        continue;
                    }
                    match dir_best.get_mut(&index) {
                        Some((best_rank, best_path)) if rank < *best_rank => {
                            *best_rank = rank;
                            *best_path = candidate.clone();
                        }
                        None => {
                            dir_best.insert(index, (rank, candidate.clone()));
                        }
                        _ => {}
                    }
                }
            }
            for (index, (_, path)) in dir_best {
                resolved[index] = Some(path);
                unresolved -= 1;
            }
        }
    }

    Ok(commands
        .iter()
        .zip(resolved)
        .filter_map(|(command, path)| path.map(|path| (command.clone(), path)))
        .collect())
}

fn valid_command(command: &str) -> bool {
    if command.is_empty() || command.contains('\0') || command.starts_with('-') {
        return false;
    }
    if Path::new(command).is_absolute() {
        return true;
    }
    Path::new(command)
        .file_name()
        .is_some_and(|name| name == OsStr::new(command))
}

fn executable_candidate(path: &Path, extensions: &[String]) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = extensions;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(windows)]
    {
        has_allowed_extension(path, extensions)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = extensions;
        true
    }
}

async fn report_from_answers(
    manifest: &Manifest,
    env: &ProbeEnv,
    registry: &RuntimeRegistry,
    answers: Vec<ShellAnswer>,
) -> DiscoveryReport {
    let owned_manifest = manifest.clone();
    let fallback_manifest = manifest.clone();
    let owned_env = env.clone();
    let owned_registry = registry.clone();
    match tokio::task::spawn_blocking(move || {
        report_from_answers_blocking(&owned_manifest, &owned_env, &owned_registry, answers)
    })
    .await
    {
        Ok(report) => report,
        Err(error) => failed_report(
            &fallback_manifest,
            ProbeFailure {
                shell: ProbeShell::Sh,
                detail: format!("discovery verification task failed: {error}"),
            },
        ),
    }
}

/// Blocking verification half of [`report_from_answers`], run off Tokio worker
/// threads because trust checks touch the filesystem.
fn report_from_answers_blocking(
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
            let mut untrusted_reason = None;
            let verified = paths.iter().find_map(|path| {
                let (canonical, file_id) = match probe::trusted_file(path, env.uid) {
                    Ok(trusted) => trusted,
                    Err(reason) => {
                        untrusted_reason.get_or_insert(reason);
                        return None;
                    }
                };
                VerifiedRuntime::from_trusted(
                    entry_id.clone(),
                    entry.bindings.clone(),
                    entry.catalog.clone(),
                    canonical,
                    file_id,
                )
                .ok()
            });
            match verified {
                None => Discovered::UntrustedFile(
                    untrusted_reason
                        .unwrap_or(TrustFailureReason::IdentityChanged)
                        .as_str()
                        .to_owned(),
                ),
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

    #[cfg(unix)]
    #[tokio::test]
    async fn verification_failed_fallback_round_trips_to_concrete_trust_reason() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().expect("temporary directory");
        let executable = root.path().join("ke-discovery-fallback");
        std::fs::write(&executable, b"exit 0\n").expect("write executable");
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755))
            .expect("set mode");
        let manifest = Manifest::new(
            2,
            vec![Entry::new(
                "ke-fallback".to_owned(),
                None,
                Some("ke-discovery-fallback".to_owned()),
                Vec::new(),
                Vec::new(),
                None,
            )],
        );
        let env = ProbeEnv::new(
            PathBuf::from("/bin/sh"),
            root.path().to_path_buf(),
            ProbeEnv::current().uid,
            Duration::from_secs(1),
            std::collections::HashMap::new(),
        );
        let answers = vec![ShellAnswer::Clean(BatchProbe::new(
            ProbeShell::Sh,
            false,
            Duration::ZERO,
            vec![("ke-discovery-fallback".to_owned(), executable)],
        ))];
        let report = report_from_answers(&manifest, &env, &RuntimeRegistry::new(), answers).await;
        let verdict = &report.candidates[0].1;
        assert_eq!(
            verdict,
            &Discovered::UntrustedFile(TrustFailureReason::IdentityChanged.as_str().to_owned())
        );
        assert_eq!(
            verdict.trust_failure_reason(),
            Some(TrustFailureReason::IdentityChanged)
        );
    }

    #[test]
    fn builtin_manifest_is_cached_and_returns_equal_manifests() {
        let first = Discovery::builtin_manifest().expect("builtin manifest");
        let second = Discovery::builtin_manifest().expect("builtin manifest");
        assert_eq!(first, second);
    }

    #[test]
    fn ordered_scan_dirs_dedups_in_order_and_skips_relative_entries() {
        let root = tempfile::tempdir().expect("temporary directory");
        let home = root.path().join("home");
        let first = root.path().join("first");
        let second = root.path().join("second");
        std::fs::create_dir_all(&home).expect("home dir");
        std::fs::create_dir_all(&first).expect("first dir");
        std::fs::create_dir_all(&second).expect("second dir");
        let missing = root.path().join("missing");
        let path_val = std::env::join_paths([
            missing.as_os_str(),
            first.as_os_str(),
            first.as_os_str(),
            OsStr::new("relative/dir"),
            second.as_os_str(),
        ])
        .expect("joined PATH")
        .to_string_lossy()
        .into_owned();
        let env = ProbeEnv::new(
            "/bin/sh",
            &home,
            ProbeEnv::current().uid,
            Duration::from_secs(5),
            std::collections::HashMap::from([("PATH".to_owned(), path_val)]),
        );
        let dirs = ordered_scan_dirs(&env, &[]);
        let missing_pos = dirs
            .iter()
            .position(|d| d == &missing)
            .expect("missing kept before read_dir");
        let first_pos = dirs
            .iter()
            .position(|d| d == &first)
            .expect("first present");
        let second_pos = dirs
            .iter()
            .position(|d| d == &second)
            .expect("second present");
        assert!(
            missing_pos < first_pos && first_pos < second_pos,
            "{dirs:?}"
        );
        assert_eq!(dirs.iter().filter(|d| *d == &first).count(), 1);
        assert!(!dirs.iter().any(|d| !d.is_absolute()));
    }

    #[test]
    fn valid_command_rejects_option_like_empty_and_path_traversal_commands() {
        for command in [
            "-rf",
            "--version",
            "",
            "bad\0command",
            "../escape",
            "dir/tool",
        ] {
            assert!(!valid_command(command), "{command:?}");
        }
        #[cfg(windows)]
        for command in [r"dir\tool", r"..\escape"] {
            assert!(!valid_command(command), "{command:?}");
        }
        #[cfg(not(windows))]
        let legal_absolute = "/usr/bin/codex";
        #[cfg(windows)]
        let legal_absolute = r"C:\tools\codex.exe";
        for command in ["codex", legal_absolute, "ke-tool.v2"] {
            assert!(valid_command(command), "{command:?}");
        }
        #[cfg(windows)]
        assert!(!valid_command("/usr/bin/codex"));
    }

    #[test]
    fn parse_pathext_defaults_to_exe_first_and_honors_case_insensitive_env() {
        let defaults = parse_pathext(&std::collections::HashMap::new());
        assert_eq!(defaults, vec![".exe", ".com", ".bat", ".cmd"]);
        let custom = std::collections::HashMap::from([(
            "PathExt".to_owned(),
            "CMD;.BAT;.exe;.CMD;".to_owned(),
        )]);
        assert_eq!(parse_pathext(&custom), vec![".exe", ".cmd", ".bat"]);
        let empty = std::collections::HashMap::from([("PATHEXT".to_owned(), ";;".to_owned())]);
        assert_eq!(parse_pathext(&empty), vec![".exe"]);
    }

    #[test]
    fn command_candidates_try_bare_extensions_and_append_otherwise() {
        let extensions = vec![".exe".to_owned(), ".bat".to_owned(), ".cmd".to_owned()];
        assert_eq!(
            command_candidates("tool", &extensions),
            vec![
                PathBuf::from("tool.exe"),
                PathBuf::from("tool.bat"),
                PathBuf::from("tool.cmd"),
            ]
        );
        assert_eq!(
            command_candidates("tool.cmd", &extensions),
            vec![PathBuf::from("tool.cmd")]
        );
        assert_eq!(
            command_candidates("tool.ps1", &extensions),
            vec![PathBuf::from("tool.ps1")]
        );
    }

    #[test]
    fn allowed_extensions_match_case_insensitively() {
        let extensions = vec![".exe".to_owned(), ".cmd".to_owned()];
        assert!(has_allowed_extension(Path::new("tool.EXE"), &extensions));
        assert!(has_allowed_extension(
            Path::new("dir/tool.cmd"),
            &extensions
        ));
        assert!(!has_allowed_extension(Path::new("tool.ps1"), &extensions));
        assert!(!has_allowed_extension(Path::new("tool"), &extensions));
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

    #[cfg(unix)]
    #[test]
    fn scan_path_preserves_order_symlinks_non_exec_and_absolute_commands() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let temp = tempfile::tempdir().expect("tempdir");
        let home = temp.path().join("home");
        let first = temp.path().join("first");
        let second = temp.path().join("second");
        let real_bin = temp.path().join("real-bin");
        for dir in [&home, &first, &second, &real_bin] {
            std::fs::create_dir_all(dir).expect("mkdir");
        }

        // Non-executable in first dir must be skipped in favor of executable in second.
        let non_exec = first.join("tool");
        std::fs::write(&non_exec, b"").expect("non-exec");
        std::fs::set_permissions(&non_exec, std::fs::Permissions::from_mode(0o644))
            .expect("chmod 644");
        let exec_second = second.join("tool");
        std::fs::write(&exec_second, b"").expect("exec second");
        std::fs::set_permissions(&exec_second, std::fs::Permissions::from_mode(0o755))
            .expect("chmod 755");

        // Symlink to executable in first dir must resolve cleanly.
        let target = real_bin.join("link-target");
        std::fs::write(&target, b"").expect("target");
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755))
            .expect("chmod target");
        let link = first.join("linked");
        symlink(&target, &link).expect("symlink");

        // Broken symlink in first dir must be skipped in favor of second dir.
        let broken = first.join("broken");
        symlink(temp.path().join("does-not-exist"), &broken).expect("broken symlink");
        let broken_fallback = second.join("broken");
        std::fs::write(&broken_fallback, b"").expect("fallback");
        std::fs::set_permissions(&broken_fallback, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fallback");

        // Executable in both dirs keeps first-seen PATH order.
        let dup_first = first.join("dup");
        let dup_second = second.join("dup");
        for path in [&dup_first, &dup_second] {
            std::fs::write(path, b"").expect("dup");
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
                .expect("chmod dup");
        }

        let path_val = std::env::join_paths([&first, &second])
            .expect("join")
            .to_string_lossy()
            .into_owned();
        let env = ProbeEnv::new(
            "/bin/sh",
            &home,
            ProbeEnv::current().uid,
            Duration::from_secs(5),
            std::collections::HashMap::from([("PATH".to_owned(), path_val)]),
        );
        let commands = vec![
            "tool".to_owned(),
            "linked".to_owned(),
            "broken".to_owned(),
            "dup".to_owned(),
            target.to_string_lossy().into_owned(),
            "missing".to_owned(),
        ];
        let found = scan_path(&commands, &env, &[]).expect("scan_path");
        assert_eq!(
            found,
            vec![
                ("tool".to_owned(), exec_second),
                ("linked".to_owned(), link),
                ("broken".to_owned(), broken_fallback),
                ("dup".to_owned(), dup_first),
                (target.to_string_lossy().into_owned(), target),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn scan_path_handles_execute_only_dirs_and_macos_case_insensitivity() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().expect("tempdir");
        let home = temp.path().join("home");
        let exec_only = temp.path().join("exec-only");
        let case_dir = temp.path().join("case-dir");
        for dir in [&home, &exec_only, &case_dir] {
            std::fs::create_dir_all(dir).expect("mkdir");
        }
        struct RestoreMode<'a>(&'a Path);
        impl Drop for RestoreMode<'_> {
            fn drop(&mut self) {
                let _ = std::fs::set_permissions(self.0, std::fs::Permissions::from_mode(0o755));
            }
        }

        let hidden = exec_only.join("hidden-bin");
        std::fs::write(&hidden, b"#!/bin/sh\nexit 0\n").expect("write hidden");
        std::fs::set_permissions(&hidden, std::fs::Permissions::from_mode(0o755))
            .expect("chmod hidden");
        // Mode 0o111 removes owner read bit so non-root read_dir hits PermissionDenied.
        std::fs::set_permissions(&exec_only, std::fs::Permissions::from_mode(0o111))
            .expect("chmod 0111");
        let _restore = RestoreMode(&exec_only);
        if ProbeEnv::current().uid != 0 {
            let err =
                std::fs::read_dir(&exec_only).expect_err("non-root read_dir on 0111 dir must fail");
            assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied, "{err}");
        }

        let lower = case_dir.join("casetool");
        std::fs::write(&lower, b"#!/bin/sh\nexit 0\n").expect("write lower");
        std::fs::set_permissions(&lower, std::fs::Permissions::from_mode(0o755))
            .expect("chmod lower");
        let fs_is_case_insensitive = case_dir.join("CaseTool").exists();

        let path_val = std::env::join_paths([&exec_only, &case_dir])
            .expect("join")
            .to_string_lossy()
            .into_owned();
        let env = ProbeEnv::new(
            "/bin/sh",
            &home,
            ProbeEnv::current().uid,
            Duration::from_secs(5),
            std::collections::HashMap::from([("PATH".to_owned(), path_val)]),
        );
        let commands = vec!["hidden-bin".to_owned(), "CaseTool".to_owned()];
        let found = scan_path(&commands, &env, &[]).expect("scan_path");

        assert!(
            found.contains(&("hidden-bin".to_owned(), hidden)),
            "execute-only dir must resolve: {found:?}"
        );
        if fs_is_case_insensitive {
            assert!(
                found.contains(&("CaseTool".to_owned(), case_dir.join("CaseTool"))),
                "case-insensitive FS must resolve CaseTool: {found:?}"
            );
        }
    }

    #[test]
    fn discovery_report_verified_respects_command_over_alias_ownership() {
        let binding = crate::manifest::ProfileBinding::new(
            "agentic".to_owned(),
            vec![crate::SessionProfile::Agentic],
            crate::Transport::Acp { args: Vec::new() },
        );
        let manifest = Manifest::new(
            2,
            vec![
                Entry {
                    id: "alpha".to_owned(),
                    display_name: None,
                    homepage: None,
                    login_hint: None,
                    install_hint: None,
                    command: Some("shared".to_owned()),
                    aliases: vec!["only-alpha".to_owned()],
                    bindings: vec![binding.clone()],
                    catalog: None,
                },
                Entry {
                    id: "beta".to_owned(),
                    display_name: None,
                    homepage: None,
                    login_hint: None,
                    install_hint: None,
                    command: Some("beta-cmd".to_owned()),
                    aliases: vec!["shared".to_owned()],
                    bindings: vec![binding],
                    catalog: None,
                },
            ],
        );
        let alpha_handle = RuntimeHandle::mint();
        let report = DiscoveryReport::new(
            Vec::new(),
            vec![
                (
                    "shared".to_owned(),
                    Discovered::Verified(alpha_handle.clone()),
                ),
                ("only-alpha".to_owned(), Discovered::NotInstalled),
                ("beta-cmd".to_owned(), Discovered::NotInstalled),
            ],
        );
        assert_eq!(report.verified(&manifest, "alpha"), Some(alpha_handle));
        assert_eq!(report.verified(&manifest, "beta"), None);
    }
}
