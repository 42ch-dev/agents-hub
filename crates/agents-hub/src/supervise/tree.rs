//! Kernel-private process-tree ownership and spawn facade.

use std::process::ExitStatus;
#[cfg(windows)]
use std::time::Duration;

use tokio::process::{Child, ChildStdin, ChildStdout};

use super::reclaim;
use super::spawn;
#[cfg(windows)]
use super::win32_job::{Win32Job, prepare_suspended, resume_process};
use super::{ReclaimProof, ReclaimRequest};
use crate::refusal::{FailureStage, Refusal, Refused};

/// Identity of a spawned process tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TreeId {
    /// Leader process id.
    pub pid: u32,
    /// Process group id used on Unix (equal to `pid` after `setsid()`).
    /// Windows has no process group id; this repeats `pid` only as tree identity.
    pub pgid: u32,
}

/// Owns the platform containment for one spawned tree.
///
/// Windows retains a kill-on-close Job Object containing the leader and
/// descendants created after assignment; closing it terminates those survivors
/// even after the leader is reaped. Unix containment is the process group, so no
/// extra state is stored.
pub(crate) struct TreeJob {
    #[cfg(windows)]
    job: Option<Win32Job>,
}

impl TreeJob {
    /// Creates a Job Object for a new Windows tree.
    #[cfg(windows)]
    fn create() -> Result<Self, Refused> {
        Win32Job::create()
            .map(|job| Self { job: Some(job) })
            .map_err(|error| {
                Refused::new(
                    Refusal::SpawnFailed,
                    format!("failed to create job object: {error}"),
                )
                .with_stage(FailureStage::Spawn)
            })
    }

    /// Builds the non-Windows containment slot.
    #[cfg(not(windows))]
    fn create() -> Result<Self, Refused> {
        Ok(Self {})
    }

    /// Binds an already spawned child to the retained Job Object.
    ///
    /// Only the child itself is assigned; its pipes stay owned by Tokio or the SDK
    /// and descendants it creates after assignment join the job through normal
    /// inheritance.
    #[cfg(windows)]
    fn assign(&self, child: &Child) -> Result<(), Refused> {
        let job = self.job.as_ref().ok_or_else(|| {
            Refused::new(Refusal::SpawnFailed, "job object was not created")
                .with_stage(FailureStage::Spawn)
        })?;
        let handle = child.raw_handle().ok_or_else(|| {
            Refused::new(Refusal::SpawnFailed, "spawned process has no handle")
                .with_stage(FailureStage::Spawn)
        })?;
        job.assign(handle).map_err(|error| {
            Refused::new(
                Refusal::SpawnFailed,
                format!("failed to assign process to job object: {error}"),
            )
            .with_stage(FailureStage::Spawn)
        })
    }

    /// Terminates every process still belonging to the job or group.
    ///
    /// Closing the kill-on-close job handle terminates descendants created after
    /// assignment even when the leader was already reaped. Without a job the
    /// platform fallback (`taskkill` on Windows, group signal on Unix) still runs.
    pub(crate) fn terminate(&mut self, id: TreeId) -> Result<(), String> {
        #[cfg(windows)]
        if let Some(job) = self.job.take() {
            job.close();
            return Ok(());
        }
        reclaim::kill_now(id)
    }

    /// Terminates the Windows job and polls its pid list until empty or `grace`
    /// elapses. The job handle closes after observation, preserving kill-on-close.
    #[cfg(windows)]
    pub(crate) async fn terminate_and_observe(
        &mut self,
        id: TreeId,
        grace: Duration,
        poll: Duration,
    ) -> Result<Vec<u32>, String> {
        let Some(job) = self.job.take() else {
            reclaim::kill_now(id)?;
            return Err("job object was not created; tree exit cannot be observed".to_owned());
        };
        let observation = job.terminate_and_observe(grace, poll).await;
        job.close();
        observation
    }
}

/// A freshly spawned tree whose leader is still owned by the supervisor.
pub struct SpawnedTree {
    leader: Child,
    id: TreeId,
    job: TreeJob,
}

/// Pipes handed to a driver that owns the protocol streams.
pub struct TreeStdio {
    /// Child standard input.
    pub stdin: ChildStdin,
    /// Child standard output.
    pub stdout: ChildStdout,
}

/// The supervisor keeps the leader while a driver takes the pipes (ACP).
pub struct ProcessTree {
    leader: Child,
    id: TreeId,
    leader_reaped: bool,
    leader_observation_failed: bool,
    reclaimed: bool,
    #[cfg(unix)]
    observed_exit: Option<ExitStatus>,
    job: TreeJob,
}

/// The SDK keeps the leader while the supervisor keeps the identity.
///
/// On Unix the driver must keep the leader unreaped until `reclaim` returns, so its
/// process-group id cannot be recycled while the ladder sends group signals. Drop
/// probes the leader without reaping it: a live or zombie leader keeps the group
/// identity valid and is killed, while `ECHILD` means the SDK already reaped it and
/// suppresses signaling. Other observation errors preserve the kill safety net.
/// On non-Unix, dropping an unreclaimed guard runs the available tree-kill safety net.
pub struct TreeGuard {
    id: TreeId,
    reclaimed: bool,
    job: TreeJob,
}

/// Observation of the leader process.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LeaderState {
    /// The leader is still running.
    Alive,
    /// The leader exited; observing it does not reap it.
    Exited(ExitStatus),
    /// The leader was already reaped, so no status is available.
    AlreadyReaped,
    /// The leader could not be observed; it remains owned and reclaimable.
    ObservationFailed,
}

/// Spawns detached process trees.
#[derive(Default, Clone, Copy, Debug)]
pub struct Supervisor();

impl Supervisor {
    /// Creates a supervisor.
    pub fn new() -> Self {
        Self()
    }

    /// Spawns a detached tree that inherits the caller environment.
    /// `SPAWN_FAILED` when the program cannot be started. stderr is drained and
    /// discarded: it may carry credential material.
    pub async fn spawn(&self, spec: spawn::SpawnSpec<'_>) -> Result<SpawnedTree, Refused> {
        Self::spawn_inner(spec, false).await
    }

    /// Spawns a detached fixture tree with only `SpawnSpec::env` visible.
    /// stderr is drained and discarded: it may carry credential material.
    pub async fn spawn_isolated(&self, spec: spawn::SpawnSpec<'_>) -> Result<SpawnedTree, Refused> {
        Self::spawn_inner(spec, true).await
    }

    async fn spawn_inner(
        spec: spawn::SpawnSpec<'_>,
        isolated: bool,
    ) -> Result<SpawnedTree, Refused> {
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (spec, isolated);
            return Err(Refusal::Unsupported.into());
        }
        #[cfg(any(unix, windows))]
        {
            use tokio::io::AsyncReadExt;

            let (mut child, id, job) = Self::spawn_child(spec, isolated).await?;
            if let Some(mut stderr) = child.stderr.take() {
                tokio::spawn(async move {
                    let mut buffer = [0u8; 4096];
                    loop {
                        match stderr.read(&mut buffer).await {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {}
                        }
                    }
                });
            }
            Ok(SpawnedTree {
                leader: child,
                id,
                job,
            })
        }
    }

    /// Spawns a detached tree that inherits the caller environment and returns
    /// its piped stderr for bounded diagnostics.
    pub async fn spawn_with_stderr(
        &self,
        spec: spawn::SpawnSpec<'_>,
    ) -> Result<(SpawnedTree, tokio::process::ChildStderr), Refused> {
        self.spawn_with_stderr_inner(spec, false).await
    }

    async fn spawn_with_stderr_inner(
        &self,
        spec: spawn::SpawnSpec<'_>,
        isolated: bool,
    ) -> Result<(SpawnedTree, tokio::process::ChildStderr), Refused> {
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (spec, isolated);
            return Err(Refusal::Unsupported.into());
        }
        #[cfg(any(unix, windows))]
        {
            if spec.stderr != spawn::StdioMode::Piped {
                return Err(Refused {
                    code: Refusal::SpawnFailed,
                    message: "spawn_with_stderr requires piped stderr".to_owned(),
                    source: None,
                    prompt_dispatched: false,
                }
                .with_stage(FailureStage::Spawn));
            }
            let (mut child, id, job) = Self::spawn_child(spec, isolated).await?;
            let stderr = child.stderr.take().ok_or_else(|| {
                Refused {
                    code: Refusal::SpawnFailed,
                    message: "spawned process has no stderr pipe".to_owned(),
                    source: None,
                    prompt_dispatched: false,
                }
                .with_stage(FailureStage::Spawn)
            })?;
            Ok((
                SpawnedTree {
                    leader: child,
                    id,
                    job,
                },
                stderr,
            ))
        }
    }

    #[cfg(any(unix, windows))]
    async fn spawn_child(
        spec: spawn::SpawnSpec<'_>,
        isolated: bool,
    ) -> Result<(Child, TreeId, TreeJob), Refused> {
        fn stdio(mode: spawn::StdioMode) -> std::process::Stdio {
            match mode {
                spawn::StdioMode::Piped => std::process::Stdio::piped(),
                spawn::StdioMode::Null => std::process::Stdio::null(),
            }
        }

        #[cfg(windows)]
        spawn::validate_batch_argv(spec.program, spec.args)?;
        let mut command = spawn::detached_command(spec.program);
        command.args(spec.args);
        command.current_dir(spec.cwd);
        if isolated {
            command.env_clear();
        }
        for (key, value) in spec.env {
            command.env(key, value);
        }
        command
            .stdin(stdio(spec.stdin))
            .stdout(stdio(spec.stdout))
            .stderr(stdio(spec.stderr));

        #[cfg(windows)]
        prepare_suspended(&mut command);
        let job = TreeJob::create()?;
        let child = tokio::process::Command::from(command)
            .spawn()
            .map_err(|error| {
                Refused {
                    code: Refusal::SpawnFailed,
                    message: format!("failed to spawn process: {error}"),
                    source: Some(Box::new(error)),
                    prompt_dispatched: false,
                }
                .with_stage(FailureStage::Spawn)
            })?;
        let pid = child
            .id()
            .ok_or_else(|| Refused::from(Refusal::SpawnFailed).with_stage(FailureStage::Spawn))?;
        #[cfg(windows)]
        {
            if let Err(error) = job.assign(&child) {
                let mut child = child;
                let _ = child.start_kill();
                let _ = child.wait().await;
                return Err(error);
            }
            if let Err(detail) = resume_process(pid) {
                let mut child = child;
                let _ = child.start_kill();
                let _ = child.wait().await;
                return Err(Refused::new(Refusal::SpawnFailed, detail));
            }
        }
        Ok((child, TreeId { pid, pgid: pid }, job))
    }

    /// Spawns an SDK-configured command without replacing its stdio wiring.
    ///
    /// The caller keeps the pipes through `hand_over`; no stderr drain is installed.
    #[cfg(any(feature = "claude", feature = "codex"))]
    pub async fn spawn_command(
        &self,
        command: tokio::process::Command,
    ) -> Result<SpawnedTree, Refused> {
        let mut command = command;
        #[cfg(windows)]
        spawn::validate_batch_argv(
            std::path::Path::new(command.as_std().get_program()),
            command.as_std().get_args(),
        )?;
        spawn::apply_detached_hygiene(command.as_std_mut());
        #[cfg(windows)]
        prepare_suspended(command.as_std_mut());
        let job = TreeJob::create()?;
        let child = command.spawn().map_err(|error| {
            Refused {
                code: Refusal::SpawnFailed,
                message: format!("failed to spawn process: {error}"),
                source: Some(Box::new(error)),
                prompt_dispatched: false,
            }
            .with_stage(FailureStage::Spawn)
        })?;
        let pid = child
            .id()
            .ok_or_else(|| Refused::from(Refusal::SpawnFailed).with_stage(FailureStage::Spawn))?;
        #[cfg(windows)]
        {
            if let Err(error) = job.assign(&child) {
                let mut child = child;
                let _ = child.start_kill();
                let _ = child.wait().await;
                return Err(error);
            }
            if let Err(detail) = resume_process(pid) {
                let mut child = child;
                let _ = child.start_kill();
                let _ = child.wait().await;
                return Err(Refused::new(Refusal::SpawnFailed, detail));
            }
        }

        Ok(SpawnedTree {
            leader: child,
            id: TreeId { pid, pgid: pid },
            job,
        })
    }
}

impl SpawnedTree {
    /// Returns the identity of the spawned tree.
    #[allow(dead_code)]
    pub fn id(&self) -> TreeId {
        self.id
    }

    /// Splits the tree into the supervisor-owned leader and the driver-owned pipes.
    ///
    /// Panics when stdin or stdout was not spawned as `StdioMode::Piped`.
    pub fn into_parts(mut self) -> (ProcessTree, TreeStdio) {
        let stdin = self.leader.stdin.take().expect("stdin was not piped");
        let stdout = self.leader.stdout.take().expect("stdout was not piped");
        (
            ProcessTree {
                leader: self.leader,
                id: self.id,
                leader_reaped: false,
                leader_observation_failed: false,
                reclaimed: false,
                #[cfg(unix)]
                observed_exit: None,
                job: self.job,
            },
            TreeStdio { stdin, stdout },
        )
    }

    /// Hands the leader to an SDK while the supervisor keeps the tree identity.
    #[cfg(any(feature = "claude", feature = "codex", test))]
    pub fn hand_over(self) -> (Child, TreeGuard) {
        (
            self.leader,
            TreeGuard {
                id: self.id,
                reclaimed: false,
                job: self.job,
            },
        )
    }
}

impl ProcessTree {
    /// Returns the identity of the tree.
    #[allow(dead_code)]
    pub fn id(&self) -> TreeId {
        self.id
    }

    /// Observes the leader without reaping it on Unix. Closing stdin is never an
    /// input to this answer.
    ///
    /// The leader remains unreaped until `reclaim` finishes so its process-group id
    /// cannot be recycled before the ladder sends group signals.
    pub fn leader(&mut self) -> LeaderState {
        if self.leader_reaped {
            return LeaderState::AlreadyReaped;
        }
        #[cfg(unix)]
        {
            use rustix::io::Errno;
            use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};

            if let Some(status) = &self.observed_exit {
                self.leader_observation_failed = false;
                return LeaderState::Exited(*status);
            }
            loop {
                match waitid(
                    WaitId::Pid(Pid::from_raw(self.id.pid as i32).expect("valid spawned pid")),
                    WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT | WaitIdOptions::EXITED,
                ) {
                    Ok(Some(status)) if status.exited() => {
                        use std::os::unix::process::ExitStatusExt;

                        let raw = status.exit_status().expect("exited status has a code") << 8;
                        let status = ExitStatus::from_raw(raw);
                        self.leader_observation_failed = false;
                        self.observed_exit = Some(status);
                        return LeaderState::Exited(status);
                    }
                    Ok(Some(status)) => {
                        use std::os::unix::process::ExitStatusExt;

                        let signal = status
                            .terminating_signal()
                            .expect("exited leader has a termination signal");
                        let status = ExitStatus::from_raw(signal);
                        self.leader_observation_failed = false;
                        self.observed_exit = Some(status);
                        return LeaderState::Exited(status);
                    }
                    Ok(None) => {
                        self.leader_observation_failed = false;
                        return LeaderState::Alive;
                    }
                    Err(Errno::INTR) => continue,
                    Err(_) => {
                        // Do not latch AlreadyReaped: the leader remains owned and
                        // reclaim must still run the group TERM/KILL ladder.
                        self.leader_observation_failed = true;
                        return LeaderState::ObservationFailed;
                    }
                }
            }
        }
        #[cfg(not(unix))]
        {
            match self.leader.try_wait() {
                Ok(Some(status)) => {
                    self.leader_reaped = true;
                    self.leader_observation_failed = false;
                    LeaderState::Exited(status)
                }
                Ok(None) => {
                    self.leader_observation_failed = false;
                    LeaderState::Alive
                }
                Err(_) => {
                    self.leader_observation_failed = true;
                    LeaderState::ObservationFailed
                }
            }
        }
    }

    /// Reclaims the whole process group and returns the separate proof facts.
    pub async fn reclaim(mut self, request: ReclaimRequest) -> ReclaimProof {
        let leader_observation_failed = self.leader_observation_failed;
        let proof = reclaim::run(
            self.id,
            Some(&mut self.leader),
            &mut self.leader_reaped,
            leader_observation_failed,
            request,
            &mut self.job,
        )
        .await;
        self.reclaimed = true;
        proof
    }
}

fn drop_should_kill(reclaimed: bool, leader_reaped: bool, unix: bool) -> bool {
    !reclaimed && (!leader_reaped || !unix)
}

#[cfg(unix)]
fn unix_leader_reaped(pid: u32) -> bool {
    use rustix::io::Errno;
    use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};

    let Some(pid) = Pid::from_raw(pid as i32) else {
        return false;
    };
    loop {
        match waitid(
            WaitId::Pid(pid),
            WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT | WaitIdOptions::EXITED,
        ) {
            Ok(_) => return false,
            Err(Errno::CHILD) => return true,
            Err(Errno::INTR) => continue,
            Err(_) => return false,
        }
    }
}

impl Drop for ProcessTree {
    fn drop(&mut self) {
        if drop_should_kill(self.reclaimed, self.leader_reaped, cfg!(unix)) {
            let _ = self.job.terminate(self.id);
        }
    }
}

impl TreeGuard {
    /// Returns the identity of the handed-over tree.
    #[allow(dead_code)]
    pub fn id(&self) -> TreeId {
        self.id
    }

    /// Reclaims the whole process group while the SDK owns the leader handle.
    #[cfg(any(feature = "claude", feature = "codex", test))]
    pub async fn reclaim(mut self, request: ReclaimRequest) -> ReclaimProof {
        #[cfg(unix)]
        let mut leader_reaped = unix_leader_reaped(self.id.pid);
        #[cfg(not(unix))]
        let mut leader_reaped = false;
        let proof = reclaim::run(
            self.id,
            None,
            &mut leader_reaped,
            false,
            request,
            &mut self.job,
        )
        .await;
        self.reclaimed = true;
        proof
    }
}

impl Drop for TreeGuard {
    fn drop(&mut self) {
        let leader_reaped = if self.reclaimed {
            false
        } else {
            #[cfg(unix)]
            let reaped = unix_leader_reaped(self.id.pid);
            #[cfg(not(unix))]
            let reaped = false;
            reaped
        };
        if drop_should_kill(self.reclaimed, leader_reaped, cfg!(unix)) {
            let _ = self.job.terminate(self.id);
        }
    }
}

#[cfg(test)]
mod drop_tests {
    use super::drop_should_kill;

    #[test]
    fn drop_should_kill_covers_reclaim_and_unix_reap_guard() {
        let cases = [
            (false, false, true, true),
            (false, true, true, false),
            (false, false, false, true),
            (false, true, false, true),
            (true, false, true, false),
            (true, true, true, false),
            (true, false, false, false),
            (true, true, false, false),
        ];
        for (reclaimed, leader_reaped, unix, expected) in cases {
            assert_eq!(
                drop_should_kill(reclaimed, leader_reaped, unix),
                expected,
                "reclaimed={reclaimed} leader_reaped={leader_reaped} unix={unix}"
            );
        }
    }

    #[cfg(windows)]
    mod windows_fixture {
        use std::ffi::OsString;
        use std::fs;
        use std::path::{Path, PathBuf};
        use std::process::Command;
        use std::time::{Duration, Instant};

        use super::super::spawn::{SpawnSpec, StdioMode};
        use super::super::{LeaderState, ProcessTree, Supervisor};

        pub(super) struct ReapedLeaderTree {
            pub(super) _dir: tempfile::TempDir,
            pub(super) tree: ProcessTree,
            pub(super) descendant_pid: u32,
            pub(super) tasklist: PathBuf,
            pub(super) taskkill: PathBuf,
        }

        pub(super) async fn spawn_reaped_leader_with_sleeping_descendant() -> ReapedLeaderTree {
            let dir = tempfile::tempdir().unwrap();
            let system_root = PathBuf::from(
                std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()),
            );
            let powershell = system_root
                .join("System32")
                .join("WindowsPowerShell")
                .join("v1.0")
                .join("powershell.exe");
            let tasklist = system_root.join("System32").join("tasklist.exe");
            let taskkill = system_root.join("System32").join("taskkill.exe");
            assert!(powershell.exists(), "missing {}", powershell.display());

            let pid_path = dir.path().join("child.pid");
            let child_script = dir.path().join("child.ps1");
            let quoted_pid_path = pid_path.display().to_string().replace('\'', "''");
            fs::write(
                &child_script,
                format!(
                    "[System.IO.File]::WriteAllText('{quoted_pid_path}', [string]$PID)\nStart-Sleep -Seconds 30\n"
                ),
            )
            .unwrap();

            let quoted_powershell = powershell.display().to_string().replace('\'', "''");
            let quoted_child_script = child_script.display().to_string().replace('\'', "''");
            let leader_script = dir.path().join("leader.ps1");
            fs::write(
                &leader_script,
                format!(
                    "$startInfo = New-Object System.Diagnostics.ProcessStartInfo\n$startInfo.FileName = '{quoted_powershell}'\n$startInfo.Arguments = '-NoProfile -NonInteractive -ExecutionPolicy Bypass -File \"{quoted_child_script}\"'\n$startInfo.UseShellExecute = $false\n[void][System.Diagnostics.Process]::Start($startInfo)\n"
                ),
            )
            .unwrap();

            let args = vec![
                OsString::from("-NoProfile"),
                OsString::from("-NonInteractive"),
                OsString::from("-ExecutionPolicy"),
                OsString::from("Bypass"),
                OsString::from("-File"),
                leader_script.into_os_string(),
            ];
            let mut env = vec![("SystemRoot".to_owned(), system_root.into_os_string())];
            for key in [
                "SystemDrive",
                "WINDIR",
                "PATH",
                "PATHEXT",
                "COMSPEC",
                "TEMP",
                "TMP",
                "USERPROFILE",
                "LOCALAPPDATA",
                "APPDATA",
                "PSModulePath",
            ] {
                if let Some(value) = std::env::var_os(key) {
                    env.push((key.to_owned(), value));
                }
            }
            let spawned = Supervisor::new()
                .spawn_isolated(SpawnSpec {
                    program: Path::new(&powershell),
                    args: &args,
                    cwd: dir.path(),
                    env: &env,
                    stdin: StdioMode::Piped,
                    stdout: StdioMode::Piped,
                    stderr: StdioMode::Null,
                })
                .await
                .unwrap();
            let (mut tree, _stdio) = spawned.into_parts();

            let deadline = Instant::now() + Duration::from_secs(10);
            let descendant_pid = loop {
                if let Ok(text) = fs::read_to_string(&pid_path)
                    && let Ok(pid) = text.trim().parse::<u32>()
                {
                    break pid;
                }
                assert!(
                    Instant::now() < deadline,
                    "descendant did not report its pid"
                );
                tokio::time::sleep(Duration::from_millis(5)).await;
            };

            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                match tree.leader() {
                    LeaderState::Exited(status) => {
                        assert!(status.success(), "leader failed: {status}");
                        break;
                    }
                    LeaderState::Alive => {}
                    other => panic!("unexpected leader state: {other:?}"),
                }
                assert!(Instant::now() < deadline, "leader did not exit");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert!(
                tree.leader_reaped,
                "leader was not reaped before reclaim/drop"
            );

            ReapedLeaderTree {
                _dir: dir,
                tree,
                descendant_pid,
                tasklist,
                taskkill,
            }
        }

        pub(super) fn running(tasklist: &Path, pid: u32) -> bool {
            let output = Command::new(tasklist)
                .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
                .output()
                .unwrap();
            assert!(output.status.success(), "tasklist failed: {output:?}");
            String::from_utf8_lossy(&output.stdout).lines().any(|line| {
                line.split(',')
                    .nth(1)
                    .and_then(|field| field.trim_matches('"').parse::<u32>().ok())
                    == Some(pid)
            })
        }

        pub(super) async fn assert_terminated(tasklist: &Path, taskkill: &Path, pid: u32) {
            let deadline = Instant::now() + Duration::from_secs(5);
            while running(tasklist, pid) {
                if Instant::now() >= deadline {
                    let _ = Command::new(taskkill)
                        .args(["/PID", &pid.to_string(), "/T", "/F"])
                        .status();
                    panic!("descendant {pid} survived tree termination");
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn drop_kills_descendant_after_leader_is_reaped() {
        use self::windows_fixture::{
            assert_terminated, running, spawn_reaped_leader_with_sleeping_descendant,
        };

        let fixture = spawn_reaped_leader_with_sleeping_descendant().await;
        let pid = fixture.descendant_pid;
        assert!(
            running(&fixture.tasklist, pid),
            "descendant {pid} was not live before drop"
        );

        drop(fixture.tree);
        assert_terminated(&fixture.tasklist, &fixture.taskkill, pid).await;
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn reclaim_kills_descendant_after_leader_is_reaped() {
        use self::windows_fixture::{
            assert_terminated, running, spawn_reaped_leader_with_sleeping_descendant,
        };
        use super::super::{
            AbortObservation, Cleanup, ReclaimBudget, ReclaimClass, ReclaimReason, ReclaimRequest,
            TreeExit,
        };

        let fixture = spawn_reaped_leader_with_sleeping_descendant().await;
        let pid = fixture.descendant_pid;
        assert!(
            running(&fixture.tasklist, pid),
            "descendant {pid} was not live before reclaim"
        );

        let proof = fixture
            .tree
            .reclaim(ReclaimRequest {
                reason: ReclaimReason::Shutdown,
                abort: AbortObservation::NotRequested,
                budget: ReclaimBudget::default(),
            })
            .await;

        assert_eq!(proof.tree_exit, TreeExit::Gone);
        assert_eq!(proof.class(), ReclaimClass::Reclaimed);
        assert_eq!(
            proof.cleanup,
            Cleanup::Done {
                escalated_to_kill: true
            }
        );
        assert_terminated(&fixture.tasklist, &fixture.taskkill, pid).await;
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::ffi::OsString;
    use std::fs;
    use std::path::Path;
    use std::time::{Duration, Instant};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::super::{
        AbortObservation, Cleanup, LeaderExit, ReclaimBudget, ReclaimClass, ReclaimReason, TreeExit,
    };
    use super::spawn::{SpawnSpec, StdioMode};
    use super::*;

    fn comm_basename(comm: &str) -> &str {
        comm.rsplit('/').next().unwrap_or(comm)
    }

    async fn wait_for_child_comm(
        dir: &tempfile::TempDir,
        expected: &str,
        pgid: u32,
    ) -> Result<(), String> {
        let pid_path = dir.path().join("child.pid");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            if let Ok(text) = fs::read_to_string(&pid_path)
                && let Ok(pid) = text.trim().parse::<u32>()
            {
                let output = std::process::Command::new("/bin/ps")
                    .args(["-o", "comm=", "-p", &pid.to_string()])
                    .output();
                if let Ok(output) = output {
                    let comm = String::from_utf8_lossy(&output.stdout);
                    if comm_basename(comm.trim()) == comm_basename(expected) {
                        return Ok(());
                    }
                }
            }
            if tokio::time::Instant::now() >= deadline {
                let _ = rustix::process::kill_process_group(
                    rustix::process::Pid::from_raw(pgid as i32).expect("valid pgid"),
                    rustix::process::Signal::KILL,
                );
                return Err(format!(
                    "child comm did not become {expected:?} before deadline (pgid {pgid})"
                ));
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    async fn reclaim_reaped_leader(
        script: &str,
        expected_survivor_comm: Option<&str>,
    ) -> ReclaimProof {
        let dir = tempfile::tempdir().unwrap();
        let spawned = Supervisor::new()
            .spawn_isolated(SpawnSpec {
                program: Path::new("/bin/sh"),
                args: &["-c".into(), script.into()],
                cwd: dir.path(),
                env: &[],
                stdin: StdioMode::Piped,
                stdout: StdioMode::Piped,
                stderr: StdioMode::Null,
            })
            .await
            .unwrap();
        let (mut tree, _stdio) = spawned.into_parts();
        for _ in 0..400 {
            if dir.path().join("ready").exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(dir.path().join("ready").exists());
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        loop {
            if tree.leader.try_wait().unwrap().is_some() {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "leader did not exit"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tree.leader_reaped = true;
        if let Some(expected) = expected_survivor_comm
            && let Err(detail) = wait_for_child_comm(&dir, expected, tree.id().pgid).await
        {
            panic!("{detail}");
        }
        tree.reclaim(ReclaimRequest {
            reason: ReclaimReason::Shutdown,
            abort: AbortObservation::NotRequested,
            budget: ReclaimBudget {
                term_grace: Duration::from_millis(15),
                kill_grace: Duration::from_millis(100),
                poll: Duration::from_millis(2),
            },
        })
        .await
    }

    #[tokio::test]
    async fn spawn_inherits_caller_env_and_isolated_spawn_does_not() {
        const CALLER_KEY: &str = "AGENTS_HUB_SUPERVISE_ENV_INHERIT_TEST";
        let saved = std::env::var_os(CALLER_KEY);
        // SAFETY: only this test mutates this process-local canary.
        unsafe {
            std::env::set_var(CALLER_KEY, "caller-secret-canary");
        }

        let dir = tempfile::tempdir().unwrap();
        let dir_path = dir.path();
        let script = "printf '%s' \"$AGENTS_HUB_SUPERVISE_ENV_INHERIT_TEST\" > \"$1\"; /usr/bin/env > \"$2\"";
        let run = |isolated: bool, name: String| async move {
            let value_path = dir_path.join(format!("{name}.value"));
            let env_path = dir_path.join(format!("{name}.env"));
            let args = vec![
                OsString::from("-c"),
                OsString::from(script),
                OsString::from("sh"),
                OsString::from(&value_path),
                OsString::from(&env_path),
            ];
            let explicit = if isolated {
                vec![
                    (CALLER_KEY.to_owned(), OsString::from("explicit-value")),
                    ("PATH".to_owned(), OsString::from("/usr/bin:/bin")),
                ]
            } else {
                Vec::new()
            };
            let spec = SpawnSpec {
                program: Path::new("/bin/sh"),
                args: &args,
                cwd: dir_path,
                env: &explicit,
                stdin: StdioMode::Null,
                stdout: StdioMode::Null,
                stderr: StdioMode::Null,
            };
            let spawned = if isolated {
                Supervisor::new().spawn_isolated(spec).await.unwrap()
            } else {
                Supervisor::new().spawn(spec).await.unwrap()
            };
            let (mut child, guard) = spawned.hand_over();
            let status = tokio::time::timeout(Duration::from_secs(3), child.wait())
                .await
                .expect("fixture child stalled")
                .expect("fixture child wait");
            assert!(status.success(), "fixture child failed: {status}");
            drop(guard);
            (value_path, env_path)
        };

        let (inherited_value, inherited_env) = run(false, "inherited".to_owned()).await;
        let (isolated_value, isolated_env) = run(true, "isolated".to_owned()).await;
        // SAFETY: only this test mutates this process-local canary.
        unsafe {
            match saved {
                Some(value) => std::env::set_var(CALLER_KEY, value),
                None => std::env::remove_var(CALLER_KEY),
            }
        }

        assert_eq!(
            fs::read_to_string(inherited_value).unwrap(),
            "caller-secret-canary"
        );
        assert_eq!(
            fs::read_to_string(isolated_value).unwrap(),
            "explicit-value"
        );
        let inherited = fs::read_to_string(inherited_env).unwrap();
        let isolated = fs::read_to_string(isolated_env).unwrap();
        assert!(inherited.contains("AGENTS_HUB_SUPERVISE_ENV_INHERIT_TEST=caller-secret-canary"));
        assert!(!isolated.contains("caller-secret-canary"));
        assert!(isolated.contains("AGENTS_HUB_SUPERVISE_ENV_INHERIT_TEST=explicit-value"));
    }

    #[tokio::test]
    async fn spawn_with_stderr_inherits_caller_env() {
        const CALLER_KEY: &str = "AGENTS_HUB_SUPERVISE_STDERR_ENV_TEST";
        let saved = std::env::var_os(CALLER_KEY);
        // SAFETY: only this test mutates this process-local canary.
        unsafe {
            std::env::set_var(CALLER_KEY, "stderr-caller-canary");
        }
        let dir = tempfile::tempdir().unwrap();
        let spawned = Supervisor::new()
            .spawn_with_stderr(SpawnSpec {
                program: Path::new("/bin/sh"),
                args: &[
                    "-c".into(),
                    "printf %s \"$AGENTS_HUB_SUPERVISE_STDERR_ENV_TEST\"".into(),
                ],
                cwd: dir.path(),
                env: &[],
                stdin: StdioMode::Piped,
                stdout: StdioMode::Piped,
                stderr: StdioMode::Piped,
            })
            .await
            .unwrap();
        let (spawned, stderr) = spawned;
        drop(stderr);
        let (tree, mut stdio) = spawned.into_parts();
        let mut output = String::new();
        stdio.stdout.read_to_string(&mut output).await.unwrap();
        // SAFETY: only this test mutates this process-local canary.
        unsafe {
            match saved {
                Some(value) => std::env::set_var(CALLER_KEY, value),
                None => std::env::remove_var(CALLER_KEY),
            }
        }
        assert_eq!(output, "stderr-caller-canary");
        let proof = tree
            .reclaim(ReclaimRequest {
                reason: ReclaimReason::Shutdown,
                abort: AbortObservation::NotRequested,
                budget: ReclaimBudget::default(),
            })
            .await;
        assert!(matches!(
            proof.tree_exit,
            TreeExit::Gone | TreeExit::ZombiesOnly
        ));
        assert!(matches!(proof.cleanup, Cleanup::Done { .. }), "{proof:?}");
    }

    #[tokio::test]
    async fn spawn_drains_stderr_without_stalling_the_child() {
        let dir = tempfile::tempdir().unwrap();
        let script = "i=0; while [ $i -lt 8192 ]; do printf '0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef' >&2; i=$((i+1)); done; read line; exit 0";
        let spawned = Supervisor::new()
            .spawn_isolated(SpawnSpec {
                program: Path::new("/bin/sh"),
                args: &["-c".into(), script.into()],
                cwd: dir.path(),
                env: &[],
                stdin: StdioMode::Piped,
                stdout: StdioMode::Piped,
                stderr: StdioMode::Piped,
            })
            .await
            .unwrap();
        let (mut tree, mut stdio) = spawned.into_parts();
        stdio.stdin.write_all(b"continue\n").await.unwrap();
        drop(stdio.stdin);
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let LeaderState::Exited(status) = tree.leader() {
                assert!(status.success(), "child failed: {status}");
                break;
            }
            assert!(
                Instant::now() < deadline,
                "undrained stderr stalled the child"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let proof = tree
            .reclaim(ReclaimRequest {
                reason: ReclaimReason::Shutdown,
                abort: AbortObservation::NotRequested,
                budget: ReclaimBudget::default(),
            })
            .await;
        assert!(matches!(
            proof.tree_exit,
            TreeExit::Gone | TreeExit::ZombiesOnly
        ));
        assert!(matches!(proof.cleanup, Cleanup::Done { .. }), "{proof:?}");
    }

    #[tokio::test]
    async fn already_reaped_leader_skips_group_signals_and_keeps_survivors() {
        let proof = reclaim_reaped_leader(
            "#!/bin/sh\ntrap '' TERM\n/bin/sleep 30 &\necho $! > child.pid\n: > ready\nexit 0\n",
            Some("sleep"),
        )
        .await;

        assert_eq!(proof.leader_exit, LeaderExit::NotObserved);
        match &proof.tree_exit {
            TreeExit::Alive { survivors } => {
                assert_eq!(survivors.len(), 1);
                assert_eq!(comm_basename(&survivors[0].comm), "sleep");
            }
            other => panic!("survivor evidence was not retained: {other:?}"),
        }
        assert_eq!(proof.class(), ReclaimClass::DescendantsAlive);
        assert!(matches!(proof.cleanup, Cleanup::Failed { .. }));

        if let TreeExit::Alive { survivors } = &proof.tree_exit {
            let _ = rustix::process::kill_process(
                rustix::process::Pid::from_raw(survivors[0].pid as i32).unwrap(),
                rustix::process::Signal::KILL,
            );
        }
    }

    #[tokio::test]
    async fn already_reaped_leader_without_survivors_is_unverified() {
        let proof = reclaim_reaped_leader("#!/bin/sh\n: > ready\nexit 0\n", None).await;
        assert_eq!(proof.leader_exit, LeaderExit::NotObserved);
        assert_eq!(proof.tree_exit, TreeExit::Unverified);
        assert_eq!(proof.class(), ReclaimClass::Unverified);
        assert!(matches!(proof.cleanup, Cleanup::Failed { .. }));
    }

    #[tokio::test]
    async fn reclaim_run_marks_leader_reaped_after_successful_reap() {
        let dir = tempfile::tempdir().unwrap();
        let spawned = Supervisor::new()
            .spawn_isolated(SpawnSpec {
                program: Path::new("/bin/sh"),
                args: &["-c".into(), ": > ready\nexit 0".into()],
                cwd: dir.path(),
                env: &[],
                stdin: StdioMode::Piped,
                stdout: StdioMode::Piped,
                stderr: StdioMode::Null,
            })
            .await
            .unwrap();
        let (mut tree, _stdio) = spawned.into_parts();
        for _ in 0..400 {
            if dir.path().join("ready").exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(dir.path().join("ready").exists());
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match tree.leader() {
                LeaderState::Exited(_) => break,
                LeaderState::Alive => {}
                other => panic!("unexpected leader state: {other:?}"),
            }
            assert!(Instant::now() < deadline, "leader did not exit");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(
            !tree.leader_reaped,
            "Unix observation must not reap the leader"
        );
        let proof = super::reclaim::run(
            tree.id,
            Some(&mut tree.leader),
            &mut tree.leader_reaped,
            tree.leader_observation_failed,
            ReclaimRequest {
                reason: ReclaimReason::Shutdown,
                abort: AbortObservation::NotRequested,
                budget: ReclaimBudget {
                    term_grace: Duration::from_millis(15),
                    kill_grace: Duration::from_millis(100),
                    poll: Duration::from_millis(2),
                },
            },
            &mut tree.job,
        )
        .await;
        assert!(
            tree.leader_reaped,
            "reclaim::run must update the shared leader-reaped state"
        );
        assert_eq!(proof.leader_exit, LeaderExit::Exited);
        tree.reclaimed = true;
    }

    #[tokio::test]
    async fn observation_failure_does_not_skip_group_reclaim_ladder() {
        use rustix::process::{Pid, Signal, WaitOptions, kill_process, waitpid};

        let dir = tempfile::tempdir().unwrap();
        let spawned = Supervisor::new()
            .spawn_isolated(SpawnSpec {
                program: Path::new("/bin/sh"),
                args: &[
                    "-c".into(),
                    "trap '' TERM\n/bin/sleep 30 &\n: > ready\nexec /bin/sleep 30\n".into(),
                ],
                cwd: dir.path(),
                env: &[],
                stdin: StdioMode::Piped,
                stdout: StdioMode::Piped,
                stderr: StdioMode::Null,
            })
            .await
            .unwrap();
        let (mut tree, _stdio) = spawned.into_parts();
        for _ in 0..400 {
            if dir.path().join("ready").exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(dir.path().join("ready").exists());

        let pid = Pid::from_raw(tree.id.pid as i32).unwrap();
        kill_process(pid, Signal::KILL).unwrap();
        let _ = waitpid(Some(pid), WaitOptions::empty()).unwrap();
        assert_eq!(tree.leader(), LeaderState::ObservationFailed);
        assert!(!tree.leader_reaped);

        let proof = tree
            .reclaim(ReclaimRequest {
                reason: ReclaimReason::Shutdown,
                abort: AbortObservation::NotRequested,
                budget: ReclaimBudget {
                    term_grace: Duration::from_millis(15),
                    kill_grace: Duration::from_millis(500),
                    poll: Duration::from_millis(2),
                },
            })
            .await;
        assert!(
            matches!(proof.tree_exit, TreeExit::Gone | TreeExit::ZombiesOnly),
            "observation failure must not skip the group reclaim ladder: {proof:?}"
        );
    }

    #[tokio::test]
    async fn unix_spawn_does_not_apply_windows_batch_refusal() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("tool.cmd");
        fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let args = vec![OsString::from("a&b"), OsString::from("%PATH%")];
        let spawned = Supervisor::new()
            .spawn(SpawnSpec {
                program: &script,
                args: &args,
                cwd: dir.path(),
                env: &[],
                stdin: StdioMode::Null,
                stdout: StdioMode::Null,
                stderr: StdioMode::Null,
            })
            .await
            .expect("unix spawn keeps batch-named executables");
        let (mut child, guard) = spawned.hand_over();
        let status = tokio::time::timeout(Duration::from_secs(3), child.wait())
            .await
            .expect("fixture child stalled")
            .expect("fixture child wait");
        assert!(status.success());
        drop(guard);
    }
}

#[cfg(all(test, windows, any(feature = "claude", feature = "codex")))]
mod spawn_command_tests {
    use super::*;

    #[tokio::test]
    async fn spawn_command_refuses_batch_metacharacter_arguments() {
        let mut command = tokio::process::Command::new("tool.cmd");
        command.arg("--mode").arg("a&b");
        let error = match Supervisor::new().spawn_command(command).await {
            Ok(_) => panic!("batch metacharacters are refused"),
            Err(error) => error,
        };
        assert_eq!(error.code, Refusal::InvalidInput);
    }
}
