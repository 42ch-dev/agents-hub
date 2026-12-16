//! Reclaim proof facts and the platform reclaim ladder.

use std::time::Duration;

use serde::{Deserialize, Serialize};



/// Why the tree is being reclaimed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReclaimReason {
    /// The caller cancelled the session.
    Cancelled,
    /// The operation deadline elapsed.
    Timeout,
    /// The session is shutting down.
    Shutdown,
}

/// The abort is an observation the caller hands in; the supervisor never infers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AbortObservation {
    /// No abort was requested.
    NotRequested,
    /// An abort was requested by the caller.
    Requested,
    /// The abort was observed to complete.
    Observed,
}

/// What the caller asks the supervisor to reclaim and what it observed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReclaimRequest {
    /// Reason recorded on the proof.
    pub reason: ReclaimReason,
    /// Abort observation handed in by the caller.
    pub abort: AbortObservation,
    /// Grace and polling budget for the ladder.
    pub budget: ReclaimBudget,
}

/// Grace and polling budget for the TERM-then-KILL ladder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReclaimBudget {
    /// Time to wait for group exit after SIGTERM.
    pub term_grace: Duration,
    /// Time to wait for group exit after SIGKILL.
    pub kill_grace: Duration,
    /// Interval between group state polls.
    pub poll: Duration,
}

impl Default for ReclaimBudget {
    fn default() -> Self {
        Self {
            term_grace: Duration::from_secs(2),
            kill_grace: Duration::from_millis(500),
            poll: Duration::from_millis(20),
        }
    }
}

/// Fact 1: the leader process itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeaderExit {
    /// The leader could not be observed (or was still alive).
    NotObserved,
    /// The leader exited and was reaped during reclaim.
    Exited,
    /// The leader was already gone before reclaim observed it.
    Gone,
}

/// A live member of the reclaimed process group.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Survivor {
    /// Process id of the survivor.
    pub pid: u32,
    /// Parent process id reported by `ps`.
    pub ppid: u32,
    /// Executable name reported by `ps`.
    pub comm: String,
}

/// Fact 2: every descendant in the process group.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum TreeExit {
    /// No member of the group remains.
    Gone,
    /// Only unreaped zombies remain; counts as gone.
    ZombiesOnly,
    /// Live members remain; evidence is kept.
    Alive {
        /// Live members observed at the end of reclaim.
        survivors: Vec<Survivor>,
    },
    /// The platform cannot prove the tree exit.
    Unverified,
}

/// Fact 4: the cleanup result of the ladder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum Cleanup {
    /// Cleanup finished; `escalated_to_kill` records whether SIGKILL was needed.
    Done {
        /// Whether the ladder had to escalate from SIGTERM to SIGKILL.
        escalated_to_kill: bool,
    },
    /// Cleanup could not be completed or proven.
    Failed {
        /// Deterministic reason cleanup failed.
        detail: String,
    },
    /// Cleanup was skipped.
    Skipped,
}

/// The four separate facts of one reclaim, plus the request identity and group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReclaimProof {
    /// Process group id targeted by the ladder on Unix; `None` on Windows.
    pub pgid: Option<u32>,
    /// Reason handed in by the caller.
    pub reason: ReclaimReason,
    /// Fact 1: leader exit.
    pub leader_exit: LeaderExit,
    /// Fact 2: tree exit.
    pub tree_exit: TreeExit,
    /// Fact 3: handed-in abort observation.
    pub abort: AbortObservation,
    /// Fact 4: cleanup result.
    pub cleanup: Cleanup,
}

/// The refusal-facing classification derived from a proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReclaimClass {
    /// The tree was reclaimed.
    Reclaimed,
    /// Reclaim ran for a cancellation.
    Cancelled,
    /// Reclaim ran for a timeout.
    Timeout,
    /// Descendants survived reclaim.
    DescendantsAlive,
    /// Reclaim could not be proven.
    Unverified,
}

impl ReclaimProof {
    /// Classification order: reason (`Cancelled`, then `Timeout`), then tree state
    /// (`Alive`, then `Unverified`), otherwise `Reclaimed`. Survivors stay in
    /// `tree_exit` under every class.
    pub fn class(&self) -> ReclaimClass {
        match self.reason {
            ReclaimReason::Cancelled => ReclaimClass::Cancelled,
            ReclaimReason::Timeout => ReclaimClass::Timeout,
            ReclaimReason::Shutdown => match &self.tree_exit {
                TreeExit::Alive { .. } => ReclaimClass::DescendantsAlive,
                TreeExit::Unverified => ReclaimClass::Unverified,
                TreeExit::Gone | TreeExit::ZombiesOnly => ReclaimClass::Reclaimed,
            },
        }
    }
}

#[cfg(unix)]
mod unix {
    use std::time::{Duration, Instant};

    use super::{
        Cleanup, LeaderExit, ReclaimProof, ReclaimRequest, Survivor, TreeExit,
    };

    struct ProcEntry {
        stat: String,
        pid: u32,
        ppid: u32,
        comm: String,
    }

    impl ProcEntry {
        fn is_zombie(&self) -> bool {
            self.stat.starts_with('Z')
        }
    }

    enum GroupState {
        Gone,
        ZombiesOnly,
        Alive(Vec<Survivor>),
    }

    struct Scan {
        state: GroupState,
        entries: Vec<ProcEntry>,
    }

    fn ps_path() -> Option<&'static str> {
        ["/bin/ps", "/usr/bin/ps"]
            .into_iter()
            .find(|path| std::path::Path::new(path).exists())
    }

    fn scan_group(pgid: u32) -> Result<Scan, String> {
        let ps = ps_path().ok_or_else(|| "no ps executable at /bin/ps or /usr/bin/ps".to_string())?;
        let output = std::process::Command::new(ps)
            .args(["-axo", "pgid=,stat=,pid=,ppid=,comm="])
            .output()
            .map_err(|error| format!("ps failed: {error}"))?;
        if !output.status.success() {
            return Err(format!("ps exited with {}", output.status));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let mut entries = Vec::new();
        for line in text.lines() {
            let mut fields = line.split_whitespace();
            let (Some(group), Some(stat), Some(pid), Some(ppid)) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let Ok(group) = group.parse::<u32>() else {
                continue;
            };
            if group != pgid {
                continue;
            }
            let Ok(pid) = pid.parse::<u32>() else {
                continue;
            };
            let Ok(ppid) = ppid.parse::<u32>() else {
                continue;
            };
            let comm = fields.collect::<Vec<_>>().join(" ");
            entries.push(ProcEntry {
                stat: stat.to_string(),
                pid,
                ppid,
                comm,
            });
        }
        let live: Vec<Survivor> = entries
            .iter()
            .filter(|entry| !entry.is_zombie())
            .map(|entry| Survivor {
                pid: entry.pid,
                ppid: entry.ppid,
                comm: entry.comm.clone(),
            })
            .collect();
        let state = if entries.is_empty() {
            GroupState::Gone
        } else if live.is_empty() {
            GroupState::ZombiesOnly
        } else {
            GroupState::Alive(live)
        };
        Ok(Scan { state, entries })
    }

    fn send(pgid: u32, signal: rustix::process::Signal) -> Result<(), String> {
        use rustix::io::Errno;
        use rustix::process::{Pid, kill_process_group};

        let pid = Pid::from_raw(pgid as i32)
            .ok_or_else(|| format!("invalid process group id {pgid}"))?;
        match kill_process_group(pid, signal) {
            Ok(()) | Err(Errno::SRCH) => Ok(()),
            Err(error) => Err(format!("signal failed: {}", std::io::Error::from(error))),
        }
    }

    async fn wait_clear(pgid: u32, grace: Duration, poll: Duration) -> Option<Scan> {
        let start = Instant::now();
        loop {
            match scan_group(pgid) {
                Ok(scan) => match &scan.state {
                    GroupState::Gone | GroupState::ZombiesOnly => return Some(scan),
                    GroupState::Alive(_) => {
                        if start.elapsed() >= grace {
                            return None;
                        }
                    }
                },
                Err(_) => {
                    if start.elapsed() >= grace {
                        return None;
                    }
                }
            }
            tokio::time::sleep(poll).await;
        }
    }

    async fn reap_leader(
        child: &mut tokio::process::Child,
        grace: Duration,
        poll: Duration,
    ) -> bool {
        let start = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(_)) => return true,
                Ok(None) => {
                    if start.elapsed() >= grace {
                        return false;
                    }
                }
                Err(_) => return false,
            }
            tokio::time::sleep(poll).await;
        }
    }

    fn observe_leader(scan: Option<&Scan>, leader_pid: u32) -> LeaderExit {
        let Some(scan) = scan else {
            return LeaderExit::NotObserved;
        };
        match scan.entries.iter().find(|entry| entry.pid == leader_pid) {
            None => LeaderExit::Gone,
            Some(entry) if entry.is_zombie() => LeaderExit::Exited,
            Some(_) => LeaderExit::NotObserved,
        }
    }

    pub(crate) async fn run(
        id: crate::supervise::TreeId,
        leader: Option<&mut tokio::process::Child>,
        leader_reaped: bool,
        request: ReclaimRequest,
    ) -> ReclaimProof {
        use rustix::process::Signal;

        let poll = request.budget.poll.max(Duration::from_millis(1));
        let leader_was_owned = leader.is_some();
        let mut signal_error: Option<String> = None;
        let mut escalated = false;
        let clear = if leader_reaped {
            // A reaped leader no longer pins its pgid against reuse.
            None
        } else {
            if let Err(error) = send(id.pgid, Signal::TERM) {
                signal_error.get_or_insert(error);
            }
            let mut clear = wait_clear(id.pgid, request.budget.term_grace, poll).await;
            if clear.is_none() {
                escalated = true;
                if let Err(error) = send(id.pgid, Signal::KILL) {
                    signal_error.get_or_insert(error);
                }
                clear = wait_clear(id.pgid, request.budget.kill_grace, poll).await;
            }
            clear
        };
        let group_clear = clear.is_some();

        let leader_exit = if leader_reaped {
            LeaderExit::NotObserved
        } else if group_clear {
            match leader {
                Some(child) => {
                    if reap_leader(child, request.budget.kill_grace, poll).await {
                        LeaderExit::Exited
                    } else {
                        LeaderExit::NotObserved
                    }
                }
                None => observe_leader(clear.as_ref(), id.pid),
            }
        } else {
            LeaderExit::NotObserved
        };

        let (mut tree_exit, tree_detail) = match scan_group(id.pgid) {
            Ok(scan) => match scan.state {
                GroupState::Gone => (TreeExit::Gone, None),
                GroupState::ZombiesOnly => (TreeExit::ZombiesOnly, None),
                GroupState::Alive(survivors) => {
                    let detail = format!(
                        "{} live process(es) remain in process group {}",
                        survivors.len(),
                        id.pgid
                    );
                    (TreeExit::Alive { survivors }, Some(detail))
                }
            },
            Err(error) => (TreeExit::Unverified, Some(error)),
        };

        if leader_reaped && !matches!(tree_exit, TreeExit::Alive { .. }) {
            tree_exit = TreeExit::Unverified;
        }

        let cleanup = if let Some(detail) = tree_detail {
            Cleanup::Failed { detail }
        } else if leader_reaped {
            Cleanup::Failed {
                detail: format!(
                    "leader process {} was already reaped; process-group signaling skipped",
                    id.pid
                ),
            }
        } else if let Some(detail) = signal_error {
            Cleanup::Failed { detail }
        } else if leader_was_owned && leader_exit == LeaderExit::NotObserved {
            Cleanup::Failed {
                detail: format!("leader process {} could not be reaped", id.pid),
            }
        } else {
            Cleanup::Done {
                escalated_to_kill: escalated,
            }
        };

        ReclaimProof {
            pgid: Some(id.pgid),
            reason: request.reason,
            leader_exit,
            tree_exit,
            abort: request.abort,
            cleanup,
        }
    }
}

#[cfg(unix)]
pub(crate) use unix::run;

#[cfg(windows)]
pub(crate) async fn run(
    id: crate::supervise::TreeId,
    leader: Option<&mut tokio::process::Child>,
    leader_reaped: bool,
    request: ReclaimRequest,
) -> ReclaimProof {
    use std::time::Instant;

    let poll = request.budget.poll.max(Duration::from_millis(1));
    let cleanup = match tokio::process::Command::new(taskkill_path())
        .arg("/PID")
        .arg(id.pid.to_string())
        .args(["/T", "/F"])
        .output()
        .await
    {
        Ok(output) if output.status.success() => Cleanup::Done {
            escalated_to_kill: true,
        },
        Ok(output) => Cleanup::Failed {
            detail: format!("taskkill exited with {}", output.status),
        },
        Err(error) => Cleanup::Failed {
            detail: format!("taskkill failed: {error}"),
        },
    };

    let leader_exit = if leader_reaped {
        LeaderExit::Gone
    } else if let Some(child) = leader {
        let start = Instant::now();
        let mut observed = LeaderExit::NotObserved;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => {
                    observed = LeaderExit::Exited;
                    break;
                }
                Ok(None) => {
                    if start.elapsed() >= request.budget.kill_grace {
                        break;
                    }
                    tokio::time::sleep(poll).await;
                }
                Err(_) => break,
            }
        }
        observed
    } else {
        LeaderExit::NotObserved
    };

    ReclaimProof {
        pgid: None,
        reason: request.reason,
        leader_exit,
        tree_exit: TreeExit::Unverified,
        abort: request.abort,
        cleanup,
    }
}

#[cfg(windows)]
fn taskkill_path() -> std::ffi::OsString {
    use std::path::PathBuf;

    let Some(system_root) = std::env::var_os("SystemRoot") else {
        return PathBuf::from(r"C:\Windows\System32\taskkill.exe").into_os_string();
    };
    let mut path = PathBuf::from(system_root);
    path.push("System32");
    path.push("taskkill.exe");
    path.into_os_string()
}

#[cfg(not(any(unix, windows)))]
pub(crate) async fn run(
    id: crate::supervise::TreeId,
    leader: Option<&mut tokio::process::Child>,
    leader_reaped: bool,
    request: ReclaimRequest,
) -> ReclaimProof {
    let _ = (leader, leader_reaped);
    ReclaimProof {
        pgid: Some(id.pgid),
        reason: request.reason,
        leader_exit: LeaderExit::NotObserved,
        tree_exit: TreeExit::Unverified,
        abort: request.abort,
        cleanup: Cleanup::Skipped,
    }
}
