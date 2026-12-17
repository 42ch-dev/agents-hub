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
            poll: Duration::from_millis(1),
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
    /// Parent process id reported by the native process enumeration.
    pub ppid: u32,
    /// Executable name or path reported by the native process enumeration.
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

    use rustix::io::Errno;
    use rustix::process::{Pid, Signal};

    use super::{
        Cleanup, LeaderExit, ReclaimProof, ReclaimRequest, Survivor, TreeExit,
    };

    struct ProcEntry {
        zombie: bool,
        pid: u32,
        ppid: u32,
        comm: String,
    }

    enum GroupState {
        Gone,
        ZombiesOnly,
        Alive(Vec<Survivor>),
        Unverified(String),
    }

    struct Observation {
        state: GroupState,
        entries: Vec<ProcEntry>,
    }

    enum Probe {
        Present,
        Absent,
        Denied,
        Failed(String),
    }

    enum SignalError {
        Denied(String),
        Other(String),
    }

    fn pid_from_raw(raw: u32) -> Option<Pid> {
        Pid::from_raw(i32::try_from(raw).ok()?)
    }

    fn probe_group(pgid: u32) -> Probe {
        let Some(pid) = pid_from_raw(pgid) else {
            return Probe::Failed(format!("invalid process group id {pgid}"));
        };
        match rustix::process::test_kill_process_group(pid) {
            Ok(()) => Probe::Present,
            Err(Errno::SRCH) => Probe::Absent,
            Err(Errno::PERM) => Probe::Denied,
            Err(error) => Probe::Failed(format!(
                "process-group probe failed: {}",
                std::io::Error::from(error)
            )),
        }
    }

    fn observe_group(pgid: u32, leader_exited: bool) -> Observation {
        let entries = match enumerate_group(pgid) {
            Ok(entries) => entries,
            Err(error) => {
                return Observation {
                    state: GroupState::Unverified(error),
                    entries: Vec::new(),
                };
            }
        };
        let live: Vec<Survivor> = entries
            .iter()
            .filter(|entry| !entry.zombie)
            .map(|entry| Survivor {
                pid: entry.pid,
                ppid: entry.ppid,
                comm: entry.comm.clone(),
            })
            .collect();
        let state = match probe_group(pgid) {
            Probe::Present => {
                if live.is_empty() {
                    if entries.is_empty() {
                        GroupState::Unverified(format!(
                            "process group {pgid} probe succeeded but enumeration was empty"
                        ))
                    } else {
                        GroupState::ZombiesOnly
                    }
                } else {
                    GroupState::Alive(live)
                }
            }
            Probe::Absent => {
                if !live.is_empty() {
                    GroupState::Alive(live)
                } else if entries.is_empty() {
                    GroupState::Gone
                } else {
                    GroupState::ZombiesOnly
                }
            }
            Probe::Denied => {
                if !live.is_empty() {
                    // Enumeration is independent evidence; a denied probe must not erase it.
                    GroupState::Alive(live)
                } else if leader_exited {
                    if entries.is_empty() {
                        GroupState::Gone
                    } else {
                        GroupState::ZombiesOnly
                    }
                } else {
                    GroupState::Unverified(format!(
                        "process group {pgid} observation denied (EPERM)"
                    ))
                }
            }
            Probe::Failed(detail) => GroupState::Unverified(detail),
        };
        Observation { state, entries }
    }

    fn leader_exited_now(pid: u32) -> bool {
        use rustix::process::{WaitId, WaitIdOptions, waitid};

        let Some(pid) = pid_from_raw(pid) else {
            return false;
        };
        matches!(
            waitid(
                WaitId::Pid(pid),
                WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT | WaitIdOptions::EXITED,
            ),
            Ok(Some(_))
        )
    }

    fn send(pgid: u32, signal: Signal) -> Result<(), SignalError> {
        let Some(pid) = pid_from_raw(pgid) else {
            return Err(SignalError::Other(format!(
                "invalid process group id {pgid}"
            )));
        };
        match rustix::process::kill_process_group(pid, signal) {
            Ok(()) | Err(Errno::SRCH) => Ok(()),
            Err(Errno::PERM) => Err(SignalError::Denied(format!(
                "signal delivery denied (EPERM): {}",
                std::io::Error::from(Errno::PERM)
            ))),
            Err(error) => Err(SignalError::Other(format!(
                "signal failed: {}",
                std::io::Error::from(error)
            ))),
        }
    }

    async fn wait_clear(
        pgid: u32,
        leader_pid: u32,
        grace: Duration,
        poll: Duration,
    ) -> Option<Observation> {
        let start = Instant::now();
        loop {
            let observation = observe_group(pgid, leader_exited_now(leader_pid));
            if matches!(
                observation.state,
                GroupState::Gone | GroupState::ZombiesOnly
            ) {
                return Some(observation);
            }
            let elapsed = start.elapsed();
            if elapsed >= grace {
                return None;
            }
            tokio::time::sleep(poll.min(grace - elapsed)).await;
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

    fn observe_leader_entries(entries: &[ProcEntry], leader_pid: u32) -> LeaderExit {
        match entries.iter().find(|entry| entry.pid == leader_pid) {
            None => LeaderExit::Gone,
            Some(entry) if entry.zombie => LeaderExit::Exited,
            Some(_) => LeaderExit::NotObserved,
        }
    }

    fn unresolved_signal_error(
        error: Option<SignalError>,
        final_state: &GroupState,
        leader_exited: bool,
    ) -> Option<String> {
        match error {
            None => None,
            Some(SignalError::Denied(detail)) => {
                if leader_exited
                    && matches!(final_state, GroupState::Gone | GroupState::ZombiesOnly)
                {
                    None
                } else {
                    Some(detail)
                }
            }
            Some(SignalError::Other(detail)) => Some(detail),
        }
    }

    pub(crate) async fn run(
        id: crate::supervise::TreeId,
        mut leader: Option<&mut tokio::process::Child>,
        leader_reaped: bool,
        request: ReclaimRequest,
    ) -> ReclaimProof {
        let poll = request.budget.poll.max(Duration::from_millis(1));
        let leader_was_owned = leader.is_some();
        let mut signal_error: Option<SignalError> = None;
        let mut escalated = false;
        let mut clear: Option<Observation> = None;

        if !leader_reaped {
            let leader_exited = leader_exited_now(id.pid);
            let initial = observe_group(id.pgid, leader_exited);

            // Early-exit fast path: an exited leader with no live group members needs no signal.
            if matches!(initial.state, GroupState::Gone | GroupState::ZombiesOnly)
                && (leader_exited || !leader_was_owned)
            {
                let mut reap_failed = false;
                let leader_exit = match leader.as_deref_mut() {
                    Some(child) => {
                        if reap_leader(child, request.budget.kill_grace, poll).await {
                            LeaderExit::Exited
                        } else {
                            reap_failed = true;
                            LeaderExit::NotObserved
                        }
                    }
                    None => LeaderExit::NotObserved,
                };
                let tree_exit = match initial.state {
                    GroupState::Gone => TreeExit::Gone,
                    GroupState::ZombiesOnly => TreeExit::ZombiesOnly,
                    _ => unreachable!("fast path requires a cleared group"),
                };
                let cleanup = if reap_failed {
                    Cleanup::Failed {
                        detail: format!("leader process {} could not be reaped", id.pid),
                    }
                } else {
                    Cleanup::Done {
                        escalated_to_kill: false,
                    }
                };
                return ReclaimProof {
                    pgid: Some(id.pgid),
                    reason: request.reason,
                    leader_exit,
                    tree_exit,
                    abort: request.abort,
                    cleanup,
                };
            }

            if let Err(error) = send(id.pgid, Signal::TERM) {
                signal_error = Some(error);
            }
            clear = wait_clear(id.pgid, id.pid, request.budget.term_grace, poll).await;
            if clear.is_none() {
                escalated = true;
                if let Err(error) = send(id.pgid, Signal::KILL) {
                    signal_error.get_or_insert(error);
                }
                clear = wait_clear(id.pgid, id.pid, request.budget.kill_grace, poll).await;
            }
        }

        let group_clear = clear.is_some();
        let leader_exit = if leader_reaped {
            LeaderExit::NotObserved
        } else if group_clear {
            match leader.as_deref_mut() {
                Some(child) => {
                    if reap_leader(child, request.budget.kill_grace, poll).await {
                        LeaderExit::Exited
                    } else {
                        LeaderExit::NotObserved
                    }
                }
                None => observe_leader_entries(
                    &clear
                        .as_ref()
                        .expect("cleared group observation is present")
                        .entries,
                    id.pid,
                ),
            }
        } else {
            LeaderExit::NotObserved
        };

        let leader_exited_evidence = leader_reaped
            || matches!(leader_exit, LeaderExit::Exited | LeaderExit::Gone)
            || leader_exited_now(id.pid);
        let final_obs = observe_group(id.pgid, leader_exited_evidence);
        let mut tree_exit = match &final_obs.state {
            GroupState::Gone => TreeExit::Gone,
            GroupState::ZombiesOnly => TreeExit::ZombiesOnly,
            GroupState::Alive(survivors) => TreeExit::Alive {
                survivors: survivors.clone(),
            },
            GroupState::Unverified(_) => TreeExit::Unverified,
        };
        let tree_detail = match &final_obs.state {
            GroupState::Alive(survivors) => Some(format!(
                "{} live process(es) remain in process group {}",
                survivors.len(),
                id.pgid
            )),
            GroupState::Unverified(error) => Some(error.clone()),
            _ => None,
        };

        if leader_reaped && !matches!(tree_exit, TreeExit::Alive { .. }) {
            tree_exit = TreeExit::Unverified;
        }

        let signal_detail =
            unresolved_signal_error(signal_error, &final_obs.state, leader_exited_evidence);
        let cleanup = if let Some(detail) = tree_detail {
            Cleanup::Failed { detail }
        } else if leader_reaped {
            Cleanup::Failed {
                detail: format!(
                    "leader process {} was already reaped; process-group signaling skipped",
                    id.pid
                ),
            }
        } else if let Some(detail) = signal_detail {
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

    #[cfg(target_os = "macos")]
    fn enumerate_group(pgid: u32) -> Result<Vec<ProcEntry>, String> {
        macos::enumerate_group(pgid)
    }

    #[cfg(target_os = "linux")]
    fn enumerate_group(pgid: u32) -> Result<Vec<ProcEntry>, String> {
        linux::enumerate_group(pgid)
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    fn enumerate_group(pgid: u32) -> Result<Vec<ProcEntry>, String> {
        let _ = pgid;
        Err("native process-group enumeration is unsupported on this platform".to_string())
    }

    #[cfg(target_os = "macos")]
    mod macos {
        use std::ffi::c_void;

        use super::ProcEntry;

        const PROC_PGRP_ONLY: u32 = 2;
        const PROC_PIDTBSDINFO: i32 = 3;
        const PBI_STATUS_MIN: u32 = 1;
        const PBI_STATUS_MAX: u32 = 4;
        const PBI_STATUS_ZOMBIE: u32 = 5;
        const MAX_PIDS: usize = 65_536;

        unsafe extern "C" {
            fn __error() -> *mut i32;
            fn proc_listpids(
                type_: u32,
                typeinfo: u32,
                buffer: *mut c_void,
                buffersize: i32,
            ) -> i32;
            fn proc_pidinfo(
                pid: i32,
                flavor: i32,
                arg: u64,
                buffer: *mut c_void,
                buffersize: i32,
            ) -> i32;
            fn proc_pidpath(pid: i32, buffer: *mut c_void, buffersize: u32) -> i32;
        }

        #[repr(C)]
        #[derive(Clone, Copy, Default)]
        struct ProcBsdInfo {
            pbi_flags: u32,
            pbi_status: u32,
            pbi_xstatus: u32,
            pbi_pid: u32,
            pbi_ppid: u32,
            pbi_uid: u32,
            pbi_gid: u32,
            pbi_ruid: u32,
            pbi_rgid: u32,
            pbi_svuid: u32,
            pbi_svgid: u32,
            rfu_1: u32,
            pbi_comm: [u8; 16],
            pbi_name: [u8; 32],
            pbi_nfiles: u32,
            pbi_pgid: u32,
            pbi_pjobc: u32,
            e_tdev: u32,
            e_tpgid: u32,
            pbi_nice: i32,
            pbi_start_tvsec: u64,
            pbi_start_tvusec: u64,
        }

        // The C layout is fixed by the macOS SDK headers (sys/proc_info.h).
        const _: () =
            assert!(std::mem::size_of::<ProcBsdInfo>() == 136);

        fn clear_errno() {
            // SAFETY: __error() returns the thread-local errno pointer on macOS.
            unsafe { *__error() = 0 };
        }

        fn current_errno() -> i32 {
            // SAFETY: __error() returns the thread-local errno pointer on macOS.
            unsafe { *__error() }
        }

        fn c_string(bytes: &[u8]) -> String {
            let end = bytes.iter().position(|&byte| byte == 0).unwrap_or(bytes.len());
            String::from_utf8_lossy(&bytes[..end]).into_owned()
        }

        fn list_pids(pgid: u32) -> Result<Vec<u32>, String> {
            let mut capacity = 256usize;
            loop {
                let mut buffer = vec![0i32; capacity];
                let buffer_bytes = capacity * std::mem::size_of::<i32>();
                let byte_len = i32::try_from(buffer_bytes)
                    .map_err(|_| "process-group enumeration buffer too large".to_string())?;
                clear_errno();
                // SAFETY: buffer is valid for byte_len bytes and written only by the OS.
                let result = unsafe {
                    proc_listpids(
                        PROC_PGRP_ONLY,
                        pgid,
                        buffer.as_mut_ptr().cast(),
                        byte_len,
                    )
                };
                let errno = current_errno();
                if result < 0 {
                    return Err(format!(
                        "proc_listpids failed for process group {pgid}: {}",
                        std::io::Error::from_raw_os_error(errno)
                    ));
                }
                let used = result as usize;
                if used == 0 {
                    if errno == 0 || errno == rustix::io::Errno::SRCH.raw_os_error() {
                        return Ok(Vec::new());
                    }
                    return Err(format!(
                        "proc_listpids failed for process group {pgid}: {}",
                        std::io::Error::from_raw_os_error(errno)
                    ));
                }
                if used >= buffer_bytes {
                    if capacity >= MAX_PIDS {
                        return Err(format!(
                            "process group {pgid} enumeration exceeded {MAX_PIDS} pids"
                        ));
                    }
                    capacity = (capacity * 2).min(MAX_PIDS);
                    continue;
                }
                let count = used / std::mem::size_of::<i32>();
                return Ok(buffer[..count]
                    .iter()
                    .copied()
                    .filter(|pid| *pid > 0)
                    .map(|pid| pid as u32)
                    .collect());
            }
        }

        fn pid_path(pid: u32) -> Option<String> {
            let mut buffer = [0u8; 4096];
            clear_errno();
            // SAFETY: buffer is valid for buffer.len() bytes and written by the OS.
            let length = unsafe {
                proc_pidpath(pid as i32, buffer.as_mut_ptr().cast(), buffer.len() as u32)
            };
            if length <= 0 {
                return None;
            }
            let end = (length as usize).min(buffer.len());
            let bytes = &buffer[..end];
            let end = bytes.iter().position(|&byte| byte == 0).unwrap_or(bytes.len());
            Some(String::from_utf8_lossy(&bytes[..end]).into_owned())
        }

        fn inspect(pid: u32, pgid: u32) -> Result<Option<ProcEntry>, String> {
            let mut info = ProcBsdInfo::default();
            clear_errno();
            // SAFETY: info is a correctly sized ProcBsdInfo written by the OS.
            let written = unsafe {
                proc_pidinfo(
                    pid as i32,
                    PROC_PIDTBSDINFO,
                    0,
                    (&mut info as *mut ProcBsdInfo).cast(),
                    std::mem::size_of::<ProcBsdInfo>() as i32,
                )
            };
            let errno = current_errno();
            if written <= 0 {
                if errno == 0 || errno == rustix::io::Errno::SRCH.raw_os_error() {
                    // The pid was listed in the group but is no longer inspectable;
                    // macOS reports zombies as ESRCH, so this member is non-live.
                    return Ok(Some(ProcEntry {
                        zombie: true,
                        pid,
                        ppid: 0,
                        comm: String::new(),
                    }));
                }
                return Err(format!(
                    "proc_pidinfo({pid}) failed: {}",
                    std::io::Error::from_raw_os_error(errno)
                ));
            }
            if (written as usize) < std::mem::size_of::<ProcBsdInfo>() {
                return Err(format!(
                    "proc_pidinfo({pid}) returned short info ({written} bytes)"
                ));
            }
            if info.pbi_pid != pid || info.pbi_pgid != pgid {
                return Ok(None);
            }
            let zombie = match info.pbi_status {
                PBI_STATUS_ZOMBIE => true,
                PBI_STATUS_MIN..=PBI_STATUS_MAX => false,
                other => {
                    return Err(format!("unknown process state {other} for pid {pid}"));
                }
            };
            let comm = pid_path(pid).unwrap_or_else(|| {
                let comm = c_string(&info.pbi_comm);
                if comm.is_empty() {
                    c_string(&info.pbi_name)
                } else {
                    comm
                }
            });
            Ok(Some(ProcEntry {
                zombie,
                pid,
                ppid: info.pbi_ppid,
                comm,
            }))
        }

        pub(super) fn enumerate_group(pgid: u32) -> Result<Vec<ProcEntry>, String> {
            let mut entries = Vec::new();
            for pid in list_pids(pgid)? {
                if let Some(entry) = inspect(pid, pgid)? {
                    entries.push(entry);
                }
            }
            Ok(entries)
        }
    }

    #[cfg(target_os = "linux")]
    mod linux {
        use super::ProcEntry;

        pub(super) fn enumerate_group(pgid: u32) -> Result<Vec<ProcEntry>, String> {
            let proc_dir = std::fs::read_dir("/proc")
                .map_err(|error| format!("cannot read /proc: {error}"))?;
            let mut entries = Vec::new();
            for dir_entry in proc_dir {
                let dir_entry =
                    dir_entry.map_err(|error| format!("cannot read /proc entry: {error}"))?;
                let Some(name) = dir_entry.file_name().as_os_str().to_str().map(str::to_owned)
                else {
                    continue;
                };
                let Ok(pid) = name.parse::<u32>() else {
                    continue;
                };
                let stat_path = dir_entry.path().join("stat");
                let stat = match std::fs::read_to_string(&stat_path) {
                    Ok(stat) => stat,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(error) => {
                        return Err(format!("cannot read {}: {error}", stat_path.display()));
                    }
                };
                let Some((prefix, rest)) = stat.rsplit_once(')') else {
                    continue;
                };
                let Some(comm) = prefix.split_once('(').map(|(_, comm)| comm) else {
                    continue;
                };
                let mut fields = rest.split_whitespace();
                let (Some(state), Some(ppid), Some(pgrp)) =
                    (fields.next(), fields.next(), fields.next())
                else {
                    continue;
                };
                let Ok(ppid) = ppid.parse::<u32>() else {
                    continue;
                };
                let Ok(pgrp) = pgrp.parse::<u32>() else {
                    continue;
                };
                if pgrp != pgid {
                    continue;
                }
                let zombie = match state {
                    "Z" | "X" | "x" => true,
                    "R" | "S" | "D" | "T" | "t" | "I" | "K" | "W" | "P" => false,
                    other => {
                        return Err(format!("unknown process state {other} for pid {pid}"));
                    }
                };
                entries.push(ProcEntry {
                    zombie,
                    pid,
                    ppid,
                    comm: comm.to_string(),
                });
            }
            Ok(entries)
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
