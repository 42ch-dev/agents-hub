//! Nonce-framed, single-batch shell discovery and executable trust checks.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use std::time::{Duration, Instant};

use tokio::io::AsyncReadExt;

use crate::FileId;
use crate::supervise::{
    AbortObservation, LeaderState, ReclaimBudget, ReclaimReason, ReclaimRequest, Supervisor,
};

const MAX_PROBE_STDOUT_BYTES: usize = 1024 * 1024;
const FORWARDED_ENV: [&str; 16] = [
    "PATH",
    "VOLTA_HOME",
    "NVM_DIR",
    "USER",
    "XDG_STATE_HOME",
    "NIX_PROFILES",
    "CARGO_HOME",
    "PNPM_HOME",
    "BUN_INSTALL",
    "FNM_DIR",
    "MISE_DATA_DIR",
    "ASDF_DATA_DIR",
    "PATHEXT",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
];

#[cfg(test)]
thread_local! {
    static FORCE_OBSERVATION_FAILURE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A shell dialect with a supported batch-probe script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProbeShell {
    /// Zsh.
    Zsh,
    /// Bash.
    Bash,
    /// Fish.
    Fish,
    /// POSIX system shell.
    Sh,
}

/// Caller-owned identity and timing for a discovery batch.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ProbeEnv {
    /// Login-shell executable used only by explicit shell probing.
    pub shell: PathBuf,
    /// Caller HOME used for PATH enrichment and isolated only for opt-in shell probing.
    pub home: PathBuf,
    /// Current user id used by the file trust rules.
    pub uid: u32,
    /// Maximum duration of an opt-in shell batch.
    pub deadline: Duration,
    /// Caller environment overrides; `PATH` selects the pure-Rust scan path when supplied.
    pub env: HashMap<String, String>,
}

impl ProbeEnv {
    /// Creates an explicit discovery environment.
    #[must_use]
    pub fn new(
        shell: impl Into<PathBuf>,
        home: impl Into<PathBuf>,
        uid: u32,
        deadline: Duration,
        env: HashMap<String, String>,
    ) -> Self {
        Self {
            shell: shell.into(),
            home: home.into(),
            uid,
            deadline,
            env,
        }
    }

    /// Replaces the opt-in login shell.
    #[must_use]
    pub fn with_shell(mut self, shell: impl Into<PathBuf>) -> Self {
        self.shell = shell.into();
        self
    }

    /// Replaces the caller home directory.
    #[must_use]
    pub fn with_home(mut self, home: impl Into<PathBuf>) -> Self {
        self.home = home.into();
        self
    }

    /// Replaces the current user id.
    #[must_use]
    pub fn with_uid(mut self, uid: u32) -> Self {
        self.uid = uid;
        self
    }

    /// Replaces the opt-in shell probe deadline.
    #[must_use]
    pub fn with_deadline(mut self, deadline: Duration) -> Self {
        self.deadline = deadline;
        self
    }

    /// Replaces the caller environment overrides.
    #[must_use]
    pub fn with_env(mut self, env: HashMap<String, String>) -> Self {
        self.env = env;
        self
    }

    /// Captures the current process identity, HOME, shell and discovery variables.
    #[must_use]
    pub fn current() -> Self {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_owned());
        let home = current_home(|key| std::env::var_os(key));
        let env = forwarded_env(|key| std::env::var(key).ok());
        Self {
            shell: PathBuf::from(shell),
            home,
            uid: crate::handles::current_uid(),
            deadline: Duration::from_secs(5),
            env,
        }
    }
}

fn forwarded_env(mut lookup: impl FnMut(&str) -> Option<String>) -> HashMap<String, String> {
    FORWARDED_ENV
        .into_iter()
        .filter_map(|key| lookup(key).map(|value| (key.to_owned(), value)))
        .collect()
}

fn current_home(mut lookup: impl FnMut(&str) -> Option<OsString>) -> PathBuf {
    #[cfg(windows)]
    let preferred = lookup("USERPROFILE").or_else(|| lookup("HOME"));
    #[cfg(not(windows))]
    let preferred = lookup("HOME");
    preferred.map_or_else(std::env::temp_dir, PathBuf::from)
}

/// One discovery batch, including an opt-in `/bin/sh` fallback.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum ShellAnswer {
    /// A clean discovery batch.
    Clean(BatchProbe),
    /// A failed discovery batch and its diagnostic.
    Failed(ProbeFailure),
}

/// Verified candidates from one batch.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct BatchProbe {
    /// Shell dialect used by the batch; `Sh` also identifies a pure-Rust PATH scan.
    pub shell: ProbeShell,
    /// Whether this was an opt-in `/bin/sh -c` fallback; false for pure-Rust PATH scans.
    pub fallback: bool,
    /// Wall time for the batch.
    pub elapsed: Duration,
    /// Command names paired with absolute paths reported by the batch.
    pub found: Vec<(String, PathBuf)>,
}

impl BatchProbe {
    /// Creates one verified discovery batch.
    #[must_use]
    pub fn new(
        shell: ProbeShell,
        fallback: bool,
        elapsed: Duration,
        found: Vec<(String, PathBuf)>,
    ) -> Self {
        Self {
            shell,
            fallback,
            elapsed,
            found,
        }
    }
}

/// A diagnostic that prevents treating absence as `NOT_INSTALLED`.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ProbeFailure {
    /// Requested shell dialect.
    pub shell: ProbeShell,
    /// Human-readable failure detail.
    pub detail: String,
}

impl ProbeFailure {
    /// Creates one discovery probe failure.
    #[must_use]
    pub fn new(shell: ProbeShell, detail: impl Into<String>) -> Self {
        Self {
            shell,
            detail: detail.into(),
        }
    }
}

impl ProbeShell {
    fn from_path(path: &Path) -> Option<Self> {
        match path.file_name()?.to_str()? {
            "zsh" => Some(Self::Zsh),
            "bash" => Some(Self::Bash),
            "fish" => Some(Self::Fish),
            "sh" => Some(Self::Sh),
            _ => None,
        }
    }
}

impl ProbeShell {
    fn login_args(script: &str) -> Vec<OsString> {
        vec!["-lic".into(), script.into()]
    }
}

pub(super) struct Frame {
    pub(super) begin: String,
    end: String,
}

impl Frame {
    pub(super) fn random() -> Result<Self, ProbeFailure> {
        let mut bytes = [0_u8; 16];
        getrandom::fill(&mut bytes).map_err(|error| ProbeFailure {
            shell: ProbeShell::Sh,
            detail: format!("nonce generation failed: {error}"),
        })?;
        let mut nonce = String::with_capacity(32);
        for byte in bytes {
            use std::fmt::Write as _;
            write!(&mut nonce, "{byte:02x}").expect("writing to a string cannot fail");
        }
        Ok(Self {
            begin: format!("__AGENTS_HUB_{nonce}_BEGIN__"),
            end: format!("__AGENTS_HUB_{nonce}_END__"),
        })
    }
}

/// Runs one user login-shell batch.
///
/// Falls back to `/bin/sh` when the configured user shell is missing,
/// unsupported, relative, or untrusted. A trusted user shell that runs but
/// fails its batch is reported as [`ShellAnswer::Failed`] without a `/bin/sh`
/// fallback. `sh` (user-configured or `/bin/sh` fallback) uses `-c` because
/// POSIX sh/dash does not support `-l`; Bash, Zsh and Fish use `-lic`.
pub(crate) async fn probe(
    commands: &[String],
    env: &ProbeEnv,
    supervisor: &Supervisor,
) -> Vec<ShellAnswer> {
    let requested = ProbeShell::from_path(&env.shell);
    let mut answers = Vec::new();
    match requested {
        Some(shell) if env.shell.is_absolute() => match trusted_file(&env.shell, env.uid) {
            Ok(_) => {
                answers.push(run_batch(shell, false, &env.shell, commands, env, supervisor).await);
                return answers;
            }
            Err(reason) => answers.push(ShellAnswer::Failed(ProbeFailure {
                shell,
                detail: format!(
                    "shell is not a trusted executable: {reason}; using /bin/sh fallback"
                ),
            })),
        },
        Some(shell) => answers.push(ShellAnswer::Failed(ProbeFailure {
            shell,
            detail: "login shell is not an absolute path; using /bin/sh fallback".to_owned(),
        })),
        None => answers.push(ShellAnswer::Failed(ProbeFailure {
            shell: ProbeShell::Sh,
            detail: "login shell is not a supported probe dialect; using /bin/sh fallback"
                .to_owned(),
        })),
    }
    answers.push(
        run_batch(
            ProbeShell::Sh,
            true,
            Path::new("/bin/sh"),
            commands,
            env,
            supervisor,
        )
        .await,
    );
    answers
}

async fn run_batch(
    shell: ProbeShell,
    fallback: bool,
    program: &Path,
    commands: &[String],
    env: &ProbeEnv,
    supervisor: &Supervisor,
) -> ShellAnswer {
    let started = Instant::now();
    let deadline = started + env.deadline;
    let frame = match Frame::random() {
        Ok(frame) => frame,
        Err(failure) => return ShellAnswer::Failed(failure),
    };
    let script = script_for(shell, commands, &frame);
    let args: Vec<OsString> = if fallback || shell == ProbeShell::Sh {
        vec!["-c".into(), script.into()]
    } else {
        ProbeShell::login_args(&script)
    };
    let home = env.home.to_string_lossy().into_owned();
    let path = env
        .env
        .get("PATH")
        .cloned()
        .unwrap_or_else(|| "/usr/bin:/bin".to_owned());
    let environment = [
        ("HOME".to_owned(), OsString::from(home)),
        ("PATH".to_owned(), OsString::from(path)),
        ("TERM".to_owned(), OsString::from("dumb")),
        ("LANG".to_owned(), OsString::from("en_US.UTF-8")),
    ];
    let tree = match supervisor
        .spawn_isolated(crate::supervise::SpawnSpec {
            program,
            args: &args,
            cwd: &env.home,
            env: &environment,
            // Piped stdin is dropped immediately, so the shell reads EOF without the caller terminal.
            stdin: crate::supervise::StdioMode::Piped,
            stdout: crate::supervise::StdioMode::Piped,
            stderr: crate::supervise::StdioMode::Null,
        })
        .await
    {
        Ok(tree) => tree,
        Err(error) => {
            return ShellAnswer::Failed(ProbeFailure {
                shell,
                detail: error.to_string(),
            });
        }
    };
    let (mut process, pipes) = tree.into_parts();
    drop(pipes.stdin);
    let mut limited = pipes.stdout.take((MAX_PROBE_STDOUT_BYTES + 1) as u64);
    let mut output = Vec::new();
    let mut buffer = [0_u8; 8192];
    let mut read_error: Option<String> = None;
    let mut read_done = false;
    let mut leader: Option<(Option<std::process::ExitStatus>, Option<String>)> = None;
    let mut leader_exit_wait = super::LeaderExitWait::default();
    loop {
        if leader.is_none() {
            let state = {
                #[cfg(test)]
                {
                    if FORCE_OBSERVATION_FAILURE.with(std::cell::Cell::get) {
                        LeaderState::ObservationFailed
                    } else {
                        process.leader()
                    }
                }
                #[cfg(not(test))]
                {
                    process.leader()
                }
            };
            match state {
                LeaderState::Exited(status) => {
                    leader = Some((Some(status), None));
                    leader_exit_wait.mark_exited();
                }
                LeaderState::AlreadyReaped => {
                    leader = Some((None, Some("probe leader was already reaped".to_owned())));
                    leader_exit_wait.mark_exited();
                }
                LeaderState::ObservationFailed => {
                    leader = Some((None, Some("probe leader could not be observed".to_owned())));
                }
                LeaderState::Alive => {}
            }
        }
        if read_done && leader.is_some() {
            break;
        }
        if read_done {
            let now = Instant::now();
            if now >= deadline {
                let proof = process
                    .reclaim(ReclaimRequest {
                        reason: ReclaimReason::Timeout,
                        abort: AbortObservation::NotRequested,
                        budget: ReclaimBudget::default(),
                    })
                    .await;
                return ShellAnswer::Failed(ProbeFailure {
                    shell,
                    detail: format!(
                        "probe exceeded deadline {:?} waiting for leader; reclaim cleanup={:?} proof={proof:?}",
                        env.deadline,
                        proof.class()
                    ),
                });
            }
            let remaining = deadline.saturating_duration_since(now);
            tokio::time::sleep(remaining.min(Duration::from_millis(5))).await;
            continue;
        }
        if leader_exit_wait.drained() {
            break;
        }
        let now = Instant::now();
        if now >= deadline {
            let proof = process
                .reclaim(ReclaimRequest {
                    reason: ReclaimReason::Timeout,
                    abort: AbortObservation::NotRequested,
                    budget: ReclaimBudget::default(),
                })
                .await;
            return ShellAnswer::Failed(ProbeFailure {
                shell,
                detail: format!(
                    "probe exceeded deadline {:?}; reclaim cleanup={:?} proof={proof:?}",
                    env.deadline,
                    proof.class()
                ),
            });
        }
        let wake = deadline
            .saturating_duration_since(now)
            .min(Duration::from_millis(5));
        tokio::select! {
            read = limited.read(&mut buffer) => match read {
                Ok(0) => read_done = true,
                Ok(count) => {
                    if output.len().saturating_add(count) > MAX_PROBE_STDOUT_BYTES {
                        process
                            .reclaim(ReclaimRequest {
                                reason: ReclaimReason::Timeout,
                                abort: AbortObservation::NotRequested,
                                budget: ReclaimBudget::default(),
                            })
                            .await;
                        return ShellAnswer::Failed(ProbeFailure {
                            shell,
                            detail: format!("probe stdout exceeded {MAX_PROBE_STDOUT_BYTES} bytes"),
                        });
                    }
                    output.extend_from_slice(&buffer[..count]);
                }
                Err(error) => {
                    read_error = Some(error.to_string());
                    read_done = true;
                }
            },
            () = tokio::time::sleep(wake) => {}
        }
    }
    let (status, observation_failure) = leader.expect("leader observed before read loop settled");
    let proof = process
        .reclaim(ReclaimRequest {
            reason: ReclaimReason::Shutdown,
            abort: AbortObservation::NotRequested,
            budget: ReclaimBudget::default(),
        })
        .await;
    if let Some(observation_failure) = observation_failure {
        return ShellAnswer::Failed(ProbeFailure {
            shell,
            detail: format!(
                "{observation_failure}; reclaim cleanup={:?} proof={proof:?}",
                proof.class()
            ),
        });
    }
    let status = status.expect("exited status is present when observation succeeded");
    let cleanup_error = (proof.class() != crate::supervise::ReclaimClass::Reclaimed)
        .then(|| format!("probe cleanup failed: {proof:?}"));
    match finish_batch(
        shell,
        &status,
        read_error,
        cleanup_error,
        &output,
        &frame,
        commands,
    ) {
        Ok(found) => ShellAnswer::Clean(BatchProbe {
            shell,
            fallback,
            elapsed: started.elapsed(),
            found,
        }),
        Err(failure) => ShellAnswer::Failed(failure),
    }
}

fn finish_batch(
    shell: ProbeShell,
    status: &std::process::ExitStatus,
    read_error: Option<String>,
    cleanup_error: Option<String>,
    output: &[u8],
    frame: &Frame,
    commands: &[String],
) -> Result<Vec<(String, PathBuf)>, ProbeFailure> {
    if !status.success() {
        return Err(ProbeFailure {
            shell,
            detail: format!("probe exited with {status}"),
        });
    }
    if let Some(error) = read_error {
        return Err(ProbeFailure {
            shell,
            detail: format!("probe output failed: {error}"),
        });
    }
    if let Some(detail) = cleanup_error {
        return Err(ProbeFailure { shell, detail });
    }
    parse_frame(output, frame, commands).map_err(|detail| ProbeFailure { shell, detail })
}

fn script_for(shell: ProbeShell, commands: &[String], frame: &Frame) -> String {
    let mut script = String::new();
    push_line(
        &mut script,
        &format!("printf '%s\\n' {}", quote_for(shell, &frame.begin)),
    );
    if shell == ProbeShell::Fish {
        push_line(
            &mut script,
            &format!(
                "for c in {}",
                commands
                    .iter()
                    .map(|command| quote_fish(command))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
        );
        push_line(&mut script, "set -l p (command -v $c 2>/dev/null)");
        push_line(
            &mut script,
            "string match -q '/*' -- $p; and printf '%s\\t%s\\n' $c $p",
        );
        push_line(&mut script, "end");
    } else {
        for command in commands {
            let quoted = quote(command);
            push_line(&mut script, &format!("unalias -- {quoted} 2>/dev/null"));
            push_line(
                &mut script,
                &format!(
                    "p=$(command -v -- {quoted} 2>/dev/null); rc=$?; if [ \"$rc\" -eq 0 ]; then case \"$p\" in /*) printf '%s\\t%s\\n' {quoted} \"$p\";; esac; fi"
                ),
            );
        }
    }
    push_line(
        &mut script,
        &format!("printf '%s\\n' {}", quote_for(shell, &frame.end)),
    );
    script
}

fn quote_for(shell: ProbeShell, value: &str) -> String {
    if shell == ProbeShell::Fish {
        quote_fish(value)
    } else {
        quote(value)
    }
}

fn quote_fish(value: &str) -> String {
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}

fn push_line(script: &mut String, line: &str) {
    script.push_str(line);
    script.push('\n');
}

fn parse_frame(
    output: &[u8],
    frame: &Frame,
    commands: &[String],
) -> Result<Vec<(String, PathBuf)>, String> {
    let output =
        std::str::from_utf8(output).map_err(|error| format!("non-UTF-8 output: {error}"))?;
    let begin = output.lines().filter(|line| *line == frame.begin).count();
    let end = output.lines().filter(|line| *line == frame.end).count();
    if begin != 1 || end != 1 {
        return Err(format!(
            "invalid sentinel framing: begin={begin}, end={end}"
        ));
    }
    let body = output
        .split_once(frame.begin.as_str())
        .and_then(|(_, rest)| rest.split_once(frame.end.as_str()))
        .map(|(body, _)| body)
        .ok_or("invalid sentinel order")?;
    let mut found = Vec::new();
    for line in body.lines() {
        let Some((command, path)) = line.split_once('\t') else {
            continue;
        };
        if commands.iter().any(|expected| expected == command) && Path::new(path).is_absolute() {
            found.push((command.to_owned(), PathBuf::from(path)));
        }
    }
    Ok(found)
}

pub(super) fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Applies the runtime-probe file rules and bounded shebang chain validation.
pub(crate) fn trusted_file(
    path: &Path,
    uid: u32,
) -> Result<(PathBuf, FileId), crate::TrustFailureReason> {
    crate::handles::trusted_file_chain(path, uid)
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    #[cfg(unix)]
    use std::os::unix::process::ExitStatusExt;

    use super::*;

    fn frame() -> Frame {
        Frame {
            begin: "__AGENTS_HUB_TEST_BEGIN__".to_owned(),
            end: "__AGENTS_HUB_TEST_END__".to_owned(),
        }
    }

    fn commands() -> Vec<String> {
        vec!["ke-shell".to_owned()]
    }

    #[cfg(unix)]
    #[test]
    fn trusted_file_rejects_non_regular_non_executable_and_writable_files() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let root = temp.path();
        assert!(
            trusted_file(root, current_uid())
                .expect_err("directory")
                .to_string()
                .contains("not a regular file")
        );

        let executable = root.join("executable");
        fs::write(&executable, b"#!/bin/sh\nexit 0\n").expect("write executable");
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o644)).expect("set mode");
        assert!(
            trusted_file(&executable, current_uid())
                .expect_err("non-executable")
                .to_string()
                .contains("not executable")
        );
        for mode in [0o755, 0o775] {
            fs::set_permissions(&executable, fs::Permissions::from_mode(mode)).expect("set mode");
            let result = trusted_file(&executable, current_uid());
            assert!(result.is_ok(), "{result:?}");
        }
        if current_uid() != 0 {
            assert!(
                trusted_file(&executable, current_uid() + 1)
                    .expect_err("wrong owner")
                    .to_string()
                    .contains("foreign owner")
            );
        }
        for mode in [0o757, 0o777] {
            fs::set_permissions(&executable, fs::Permissions::from_mode(mode)).expect("set mode");
            assert!(
                trusted_file(&executable, current_uid())
                    .expect_err("world-writable file")
                    .to_string()
                    .contains("world writable")
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn ownership_predicate_accepts_root_and_rejects_foreign_nonroot() {
        use crate::handles::validate_owner;
        assert!(validate_owner(0, 1001).is_ok(), "root owner is trusted");
        assert!(
            validate_owner(1001, 1001).is_ok(),
            "equal nonroot owner is trusted"
        );
        assert_eq!(
            validate_owner(1001, 1002).expect_err("unequal nonroot owner"),
            crate::TrustFailureReason::ForeignOwner
        );
    }

    #[cfg(unix)]
    #[test]
    fn trusted_file_ownership_is_independent_of_the_runner() {
        use std::os::unix::fs::MetadataExt;

        let root = tempfile::tempdir().expect("temporary directory");
        let executable = root.path().join("executable");
        fs::write(&executable, b"exit 0\n").expect("write executable");
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).expect("set mode");
        let owner = fs::metadata(&executable).expect("metadata").uid();
        assert!(
            trusted_file(&executable, owner).is_ok(),
            "same owner is trusted"
        );
        let other = if owner == 0 { 1 } else { owner + 1 };
        if owner == 0 {
            assert!(
                trusted_file(&executable, other).is_ok(),
                "root-owned executable is trusted"
            );
        } else {
            assert!(
                trusted_file(&executable, other)
                    .expect_err("unequal nonroot owner")
                    .to_string()
                    .contains("foreign owner")
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn trusted_file_parses_only_the_first_shebang_line() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let root = temp.path();
        let interpreter = root.join("interpreter");
        fs::write(&interpreter, "#!/bin/sh\nexit 0\n").expect("write interpreter");
        fs::set_permissions(&interpreter, fs::Permissions::from_mode(0o755)).expect("set mode");
        let empty_first = root.join("empty-first");
        fs::write(
            &empty_first,
            format!("#!\n{}\nexit 0\n", interpreter.display()),
        )
        .expect("write script");
        fs::set_permissions(&empty_first, fs::Permissions::from_mode(0o755)).expect("set mode");
        assert!(
            trusted_file(&empty_first, current_uid())
                .expect_err("empty first line")
                .to_string()
                .contains("empty shebang")
        );
        let non_utf8_body = root.join("non-utf8-body");
        let mut body = format!("#!{}\n", interpreter.display()).into_bytes();
        body.extend_from_slice(&[0xff, 0xfe, 0x0a]);
        fs::write(&non_utf8_body, body).expect("write script");
        fs::set_permissions(&non_utf8_body, fs::Permissions::from_mode(0o755)).expect("set mode");
        assert!(trusted_file(&non_utf8_body, current_uid()).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn trusted_file_rejects_shebang_chains_longer_than_four_files() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let root = temp.path();
        for index in 0..5 {
            let path = root.join(format!("interpreter-{index}"));
            let body = if index == 4 {
                "#!/bin/sh\nexit 0\n".to_owned()
            } else {
                format!(
                    "#!{}\n",
                    root.join(format!("interpreter-{}", index + 1)).display()
                )
            };
            fs::write(&path, body).expect("write interpreter");
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("set mode");
        }
        let error = trusted_file(&root.join("interpreter-0"), current_uid())
            .expect_err("five-file shebang chain");
        assert!(
            error.to_string().contains("chain exceeds four files"),
            "{error}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn trusted_file_uses_the_retargeted_canonical_file() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().expect("temporary directory");
        let first = temp.path().join("first");
        let second = temp.path().join("second");
        for path in [&first, &second] {
            fs::write(path, b"exit 0\n").expect("write executable");
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("set mode");
        }
        let link = temp.path().join("runtime");
        symlink(&first, &link).expect("runtime symlink");
        assert_eq!(
            trusted_file(&link, current_uid()).expect("first target").0,
            fs::canonicalize(first).expect("canonical first")
        );
        fs::remove_file(&link).expect("remove symlink");
        symlink(&second, &link).expect("retarget symlink");
        assert_eq!(
            trusted_file(&link, current_uid()).expect("second target").0,
            fs::canonicalize(second).expect("canonical second")
        );
    }

    #[cfg(unix)]
    fn current_uid() -> u32 {
        ProbeEnv::current().uid
    }

    #[cfg(unix)]
    #[test]
    fn finish_batch_accepts_cleanly_framed_output() {
        let frame = frame();
        let output = format!(
            "{}\nke-shell\t/usr/bin/ke-shell\n{}\n",
            frame.begin, frame.end
        );
        let found = finish_batch(
            ProbeShell::Bash,
            &std::process::ExitStatus::from_raw(0),
            None,
            None,
            output.as_bytes(),
            &frame,
            &commands(),
        )
        .expect("clean batch");
        assert_eq!(
            found,
            vec![("ke-shell".to_owned(), PathBuf::from("/usr/bin/ke-shell"))]
        );
    }

    #[cfg(unix)]
    #[test]
    fn finish_batch_fails_when_shell_exits_nonzero_after_begin() {
        let frame = frame();
        let output = format!("{}\n", frame.begin);
        let failure = finish_batch(
            ProbeShell::Bash,
            &std::process::ExitStatus::from_raw(1 << 8),
            None,
            None,
            output.as_bytes(),
            &frame,
            &commands(),
        )
        .expect_err("non-zero exit after BEGIN must fail the probe");
        assert_eq!(failure.shell, ProbeShell::Bash);
        assert!(failure.detail.contains("probe exited"), "{failure:?}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_batch_observation_failure_reclaims_descendants_and_stays_failed() {
        struct ForceGuard;
        impl ForceGuard {
            fn new() -> Self {
                FORCE_OBSERVATION_FAILURE.with(|flag| flag.set(true));
                Self
            }
        }
        impl Drop for ForceGuard {
            fn drop(&mut self) {
                FORCE_OBSERVATION_FAILURE.with(|flag| flag.set(false));
            }
        }

        let dir = tempfile::tempdir().expect("probe temp dir");
        let program = dir.path().join("probe-shell.sh");
        fs::write(
            &program,
            "#!/bin/sh\ntrap '' TERM\n/bin/sleep 30 </dev/null >/dev/null 2>&1 &\necho $! > child.pid\n: > ready\nexit 0\n",
        )
        .expect("write probe shell");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755))
            .expect("chmod probe shell");
        let env = ProbeEnv {
            shell: PathBuf::from("/bin/sh"),
            home: dir.path().to_path_buf(),
            uid: current_uid(),
            deadline: Duration::from_secs(5),
            env: HashMap::new(),
        };
        let _guard = ForceGuard::new();
        let answer = run_batch(
            ProbeShell::Sh,
            true,
            &program,
            &commands(),
            &env,
            &Supervisor::new(),
        )
        .await;
        let child = fs::read_to_string(dir.path().join("child.pid"))
            .expect("child pid recorded")
            .trim()
            .parse::<u32>()
            .expect("numeric child pid");
        let alive = match observe_descendant_alive(child) {
            Ok(alive) => alive,
            Err(detail) => {
                let _ = rustix::process::kill_process(
                    rustix::process::Pid::from_raw(child as i32).expect("valid child pid"),
                    rustix::process::Signal::KILL,
                );
                panic!("{detail}");
            }
        };
        if alive {
            let _ = rustix::process::kill_process(
                rustix::process::Pid::from_raw(child as i32).expect("valid child pid"),
                rustix::process::Signal::KILL,
            );
            panic!("observation-failure path left a surviving descendant pid {child}");
        }
        match answer {
            ShellAnswer::Failed(failure) => {
                assert!(
                    failure
                        .detail
                        .contains("probe leader could not be observed"),
                    "{failure:?}"
                );
                assert!(failure.detail.contains("reclaim cleanup="), "{failure:?}");
                assert!(failure.detail.contains("proof="), "{failure:?}");
            }
            ShellAnswer::Clean(probe) => panic!("observation failure must not succeed: {probe:?}"),
        }
    }

    #[cfg(unix)]
    fn observe_descendant_alive(pid: u32) -> Result<bool, String> {
        let output = std::process::Command::new("/bin/ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .map_err(|error| format!("failed to invoke /bin/ps for descendant {pid}: {error}"))?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if output.status.success() {
            let stat = stdout.trim();
            if stat.is_empty() {
                return Err(format!(
                    "/bin/ps reported success without state for descendant {pid}"
                ));
            }
            return Ok(!stat.starts_with('Z'));
        }
        let no_such_process = matches!(
            rustix::process::test_kill_process(
                rustix::process::Pid::from_raw(pid as i32).expect("valid child pid")
            ),
            Err(rustix::io::Errno::SRCH)
        );
        if no_such_process {
            return Ok(false);
        }
        Err(format!(
            "failed to observe descendant {pid} via /bin/ps: status={} stdout={:?} stderr={:?}",
            output.status, stdout, stderr
        ))
    }

    #[cfg(unix)]
    #[test]
    fn finish_batch_fails_when_end_sentinel_is_missing() {
        let frame = frame();
        let output = format!("{}\nke-shell\t/usr/bin/ke-shell\n", frame.begin);
        let failure = finish_batch(
            ProbeShell::Zsh,
            &std::process::ExitStatus::from_raw(0),
            None,
            None,
            output.as_bytes(),
            &frame,
            &commands(),
        )
        .expect_err("missing END sentinel must fail the probe");
        assert_eq!(failure.shell, ProbeShell::Zsh);
        assert!(
            failure.detail.contains("invalid sentinel framing"),
            "{failure:?}"
        );
    }

    #[cfg(unix)]
    fn probe_env(home: &Path, deadline: Duration) -> ProbeEnv {
        ProbeEnv {
            shell: PathBuf::from("/bin/sh"),
            home: home.to_path_buf(),
            uid: current_uid(),
            deadline,
            env: HashMap::new(),
        }
    }

    #[test]
    fn fish_script_emits_loop_body_once_for_any_command_count() {
        let frame = frame();
        let body = "set -l p (command -v $c 2>/dev/null)";
        let print = "string match -q '/*' -- $p; and printf '%s\\t%s\\n' $c $p";
        for count in [1usize, 16, 128] {
            let commands: Vec<String> =
                (0..count).map(|index| format!("ke-fish-{index}")).collect();
            let script = script_for(ProbeShell::Fish, &commands, &frame);
            let lines: Vec<&str> = script.lines().collect();
            assert_eq!(
                lines
                    .iter()
                    .filter(|line| line.starts_with("for c in "))
                    .count(),
                1
            );
            assert_eq!(lines.iter().filter(|line| **line == body).count(), 1);
            assert_eq!(lines.iter().filter(|line| **line == print).count(), 1);
            assert_eq!(lines.iter().filter(|line| **line == "end").count(), 1);
            assert!(lines[1].contains("'ke-fish-0'"), "{script}");
        }
    }

    #[test]
    fn forwarded_env_keeps_only_documented_discovery_variables() {
        let expected = [
            "PATH",
            "VOLTA_HOME",
            "NVM_DIR",
            "USER",
            "XDG_STATE_HOME",
            "NIX_PROFILES",
            "CARGO_HOME",
            "PNPM_HOME",
            "BUN_INSTALL",
            "FNM_DIR",
            "MISE_DATA_DIR",
            "ASDF_DATA_DIR",
            "PATHEXT",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
        ];
        let forwarded = forwarded_env(|key| {
            (expected.contains(&key) || key == "OPENAI_API_KEY").then(|| format!("value-{key}"))
        });
        assert_eq!(forwarded.len(), expected.len());
        for key in expected {
            assert_eq!(
                forwarded.get(key).map(String::as_str),
                Some(format!("value-{key}").as_str()),
                "{key}"
            );
        }
        assert!(!forwarded.contains_key("OPENAI_API_KEY"));
        assert!(forwarded_env(|_| None).is_empty());
    }

    #[test]
    fn home_prefers_platform_profile_variable() {
        let lookup = |key: &str| match key {
            "HOME" => Some(OsString::from("/unix-home")),
            "USERPROFILE" => Some(OsString::from("C:\\Users\\runner")),
            _ => None,
        };
        let home = current_home(lookup);
        #[cfg(windows)]
        assert_eq!(home, PathBuf::from("C:\\Users\\runner"));
        #[cfg(not(windows))]
        assert_eq!(home, PathBuf::from("/unix-home"));
        assert_eq!(current_home(|_| None), std::env::temp_dir());
    }

    #[cfg(windows)]
    #[test]
    fn current_probe_env_forwards_windows_home_and_discovery_variables() {
        let env = ProbeEnv::current();
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            assert_eq!(env.home, PathBuf::from(&profile));
            assert_eq!(
                env.env.get("USERPROFILE").map(String::as_str),
                profile.to_str()
            );
        }
        for key in ["PATHEXT", "APPDATA", "LOCALAPPDATA"] {
            assert_eq!(env.env.get(key), std::env::var(key).ok().as_ref(), "{key}");
        }
    }

    #[test]
    fn non_fish_script_invokes_command_v_once_per_command() {
        let script = script_for(ProbeShell::Bash, &commands(), &frame());
        assert_eq!(
            script.matches("command -v -- 'ke-shell'").count(),
            1,
            "{script}"
        );
        assert!(
            script.contains("command -v -- 'ke-shell' 2>/dev/null"),
            "{script}"
        );
        assert!(
            script.contains("unalias -- 'ke-shell' 2>/dev/null"),
            "{script}"
        );
    }

    #[test]
    fn fish_script_uses_fish_single_quote_escaping_for_quotes_and_backslashes() {
        let command = "ke'fish\\cmd";
        let script = script_for(ProbeShell::Fish, &[command.to_owned()], &frame());
        assert!(
            script.contains(r"'ke\'fish\\cmd'"),
            "Fish single quotes must escape quotes and backslashes: {script}"
        );
        assert!(
            !script.contains(r"'\''"),
            "Fish script must not use POSIX quote escaping: {script}"
        );
    }

    #[test]
    fn posix_quote_keeps_posix_single_quote_escaping() {
        assert_eq!(quote("ke'fish\\cmd"), r"'ke'\''fish\cmd'");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_runs_only_the_user_shell_under_the_real_home() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let shell = dir.path().join("sh");
        let marker = dir.path().join("marker");
        fs::write(
            &shell,
            format!(
                "#!/bin/sh\nprintf '%s\\n%s\\n' \"$HOME\" \"$PWD\" > '{}'\nexit 0\n",
                marker.display()
            ),
        )
        .expect("write shell");
        fs::set_permissions(&shell, fs::Permissions::from_mode(0o755)).expect("set mode");
        let mut env = probe_env(dir.path(), Duration::from_secs(5));
        env.shell = shell;
        let answers = probe(&commands(), &env, &Supervisor::new()).await;
        assert_eq!(answers.len(), 1, "{answers:?}");
        assert!(matches!(&answers[0], ShellAnswer::Failed(_)));
        let recorded = fs::read_to_string(&marker).expect("marker");
        let lines: Vec<&str> = recorded.lines().collect();
        assert_eq!(lines.len(), 2, "{recorded}");
        assert_eq!(lines[0], env.home.to_string_lossy());
        assert_eq!(
            fs::canonicalize(lines[1]).expect("canonical pwd"),
            fs::canonicalize(&env.home).expect("canonical home")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn user_sh_shell_and_fallback_both_use_dash_c() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let shell = dir.path().join("sh");
        let marker = dir.path().join("marker");
        fs::write(
            &shell,
            format!(
                "#!/bin/sh\nprintf '%s' \"$1\" > '{}'\nexit 0\n",
                marker.display()
            ),
        )
        .expect("write shell");
        fs::set_permissions(&shell, fs::Permissions::from_mode(0o755)).expect("set mode");
        let mut env = probe_env(dir.path(), Duration::from_secs(5));
        env.shell = shell;
        let answers = probe(&commands(), &env, &Supervisor::new()).await;
        assert_eq!(answers.len(), 1, "{answers:?}");
        assert_eq!(fs::read_to_string(&marker).expect("marker"), "-c");

        let fallback_marker = dir.path().join("fallback-marker");
        let program = dir.path().join("fallback-recorder");
        fs::write(
            &program,
            format!(
                "#!/bin/sh\nprintf '%s' \"$1\" > '{}'\nexit 0\n",
                fallback_marker.display()
            ),
        )
        .expect("write fallback program");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("set mode");
        let _ = run_batch(
            ProbeShell::Sh,
            true,
            &program,
            &commands(),
            &env,
            &Supervisor::new(),
        )
        .await;
        assert_eq!(
            fs::read_to_string(&fallback_marker).expect("fallback marker"),
            "-c"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_falls_back_to_sh_when_the_user_shell_is_untrusted() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let shell = dir.path().join("zsh");
        fs::write(&shell, "#!/bin/sh\nexit 0\n").expect("write shell");
        fs::set_permissions(&shell, fs::Permissions::from_mode(0o777)).expect("set mode");
        let mut env = probe_env(dir.path(), Duration::from_secs(5));
        env.shell = shell;
        let answers = probe(&commands(), &env, &Supervisor::new()).await;
        assert_eq!(answers.len(), 2, "{answers:?}");
        assert!(matches!(
            &answers[0],
            ShellAnswer::Failed(failure)
                if failure.shell == ProbeShell::Zsh
                    && failure.detail.contains("not a trusted executable")
        ));
        assert!(matches!(
            &answers[1],
            ShellAnswer::Clean(batch) if batch.fallback && batch.shell == ProbeShell::Sh
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_batch_bounds_stdout_at_one_mebibyte() {
        let dir = tempfile::tempdir().expect("probe temp dir");
        let program = dir.path().join("oversized-shell.sh");
        fs::write(&program, "#!/bin/sh\n/usr/bin/head -c 1200000 /dev/zero\n")
            .expect("write probe shell");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755))
            .expect("chmod probe shell");
        let env = probe_env(dir.path(), Duration::from_secs(5));
        let started = Instant::now();
        let answer = run_batch(
            ProbeShell::Sh,
            true,
            &program,
            &commands(),
            &env,
            &Supervisor::new(),
        )
        .await;
        assert!(started.elapsed() < Duration::from_secs(5));
        match answer {
            ShellAnswer::Failed(failure) => assert!(
                failure.detail.contains(&format!(
                    "probe stdout exceeded {MAX_PROBE_STDOUT_BYTES} bytes"
                )),
                "{failure:?}"
            ),
            ShellAnswer::Clean(probe) => panic!("oversized stdout must fail: {probe:?}"),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_batch_observes_leader_exit_before_stdout_eof() {
        let dir = tempfile::tempdir().expect("probe temp dir");
        let program = dir.path().join("stdout-holder-shell.sh");
        fs::write(&program, "#!/bin/sh\n/bin/sleep 30 &\nexit 0\n").expect("write probe shell");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755))
            .expect("chmod probe shell");
        let env = probe_env(dir.path(), Duration::from_secs(5));
        let answer = run_batch(
            ProbeShell::Sh,
            true,
            &program,
            &commands(),
            &env,
            &Supervisor::new(),
        )
        .await;
        match answer {
            ShellAnswer::Failed(failure) => {
                assert!(
                    failure.detail.contains("invalid sentinel framing"),
                    "{failure:?}"
                );
                assert!(!failure.detail.contains("exceeded deadline"), "{failure:?}");
            }
            ShellAnswer::Clean(probe) => panic!("empty frame must fail: {probe:?}"),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_batch_bounds_leader_wait_by_shared_deadline_and_reclaims() {
        let dir = tempfile::tempdir().expect("probe temp dir");
        let program = dir.path().join("eof-ignoring-shell.sh");
        fs::write(
            &program,
            "#!/bin/sh\necho $$ > leader.pid.tmp && mv leader.pid.tmp leader.pid\nwhile [ ! -f release ]; do /bin/sleep 0.01; done\nexec 1>/dev/null\n/bin/sleep 30\n",
        )
        .expect("write probe shell");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755))
            .expect("chmod probe shell");
        let env = probe_env(dir.path(), Duration::from_secs(3));
        let commands = commands();
        let supervisor = Supervisor::new();
        let started = Instant::now();
        let batch = run_batch(ProbeShell::Sh, true, &program, &commands, &env, &supervisor);
        tokio::pin!(batch);
        let read_leader = |path: &Path| {
            fs::read_to_string(path.join("leader.pid"))
                .ok()
                .and_then(|text| text.trim().parse::<u32>().ok())
        };
        let mut leader = None;
        let answer = loop {
            tokio::select! {
                answer = &mut batch => break answer,
                () = tokio::time::sleep(Duration::from_millis(2)) => {
                    if leader.is_none()
                        && let Some(pid) = read_leader(dir.path())
                    {
                        leader = Some(pid);
                        fs::write(dir.path().join("release"), b"1")
                            .expect("release probe shell");
                    }
                }
            }
        };
        if leader.is_none() {
            leader = read_leader(dir.path());
            if leader.is_some() {
                let _ = fs::write(dir.path().join("release"), b"1");
            }
        }
        let leader = leader.expect("leader pid recorded before the deadline");
        assert!(started.elapsed() < Duration::from_secs(8));
        match answer {
            ShellAnswer::Failed(failure) => {
                assert!(
                    failure.detail.contains("probe exceeded deadline"),
                    "{failure:?}"
                );
                assert!(failure.detail.contains("waiting for leader"), "{failure:?}");
                assert!(failure.detail.contains("reclaim cleanup="), "{failure:?}");
            }
            ShellAnswer::Clean(probe) => panic!("leader timeout must fail: {probe:?}"),
        }
        match observe_descendant_alive(leader) {
            Ok(alive) => {
                if alive {
                    let _ = rustix::process::kill_process(
                        rustix::process::Pid::from_raw(leader as i32).expect("valid leader pid"),
                        rustix::process::Signal::KILL,
                    );
                }
                assert!(!alive, "leader pid {leader} survived the deadline reclaim");
            }
            Err(detail) => panic!("{detail}"),
        }
    }
}
