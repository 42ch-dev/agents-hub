//! Reclaim proof facts and the platform reclaim ladder.

#[cfg(any(unix, windows))]
use super::Survivor;
use super::tree::TreeJob;
use super::{Cleanup, LeaderExit, ReclaimProof, ReclaimRequest, TreeExit};

/// Enables Linux child-subreaper mode for the calling process so orphaned
/// descendants are reparented to this process instead of init.
///
/// Opt-in only: never called implicitly by the hub or any driver. Non-Linux
/// platforms return `Ok(())` without touching process state.
#[cfg(target_os = "linux")]
pub fn enable_child_subreaper() -> Result<(), crate::Refused> {
    use std::ffi::c_int;

    const PR_SET_CHILD_SUBREAPER: c_int = 36;

    unsafe extern "C" {
        fn prctl(option: c_int, ...) -> c_int;
    }

    // SAFETY: PR_SET_CHILD_SUBREAPER takes integer arguments and dereferences no pointers.
    let result = unsafe { prctl(PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) };
    if result == 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    Err(crate::Refused::new(
        crate::Refusal::Internal,
        format!("child subreaper could not be enabled: {error}"),
    )
    .with_stage(crate::FailureStage::Reclaim))
}

/// Non-Linux no-op for [`enable_child_subreaper`].
#[cfg(not(target_os = "linux"))]
pub fn enable_child_subreaper() -> Result<(), crate::Refused> {
    Ok(())
}

pub(crate) fn kill_now(id: crate::supervise::TreeId) -> Result<(), String> {
    #[cfg(unix)]
    {
        if let Some(pgid) = i32::try_from(id.pgid).ok().filter(|pgid| *pgid > 0)
            && let Some(pid) = rustix::process::Pid::from_raw(pgid)
        {
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        }
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = id;
        Ok(())
    }
    #[cfg(windows)]
    {
        let status = std::process::Command::new(taskkill_path())
            .arg("/PID")
            .arg(id.pid.to_string())
            .args(["/T", "/F"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        match status {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(format!("taskkill exited with {status}")),
            Err(error) => Err(format!("taskkill failed: {error}")),
        }
    }
}

#[cfg(unix)]
mod unix {
    use std::collections::BTreeMap;
    use std::time::{Duration, Instant};

    use rustix::io::Errno;
    use rustix::process::{Pid, Signal};

    use super::{Cleanup, LeaderExit, ReclaimProof, ReclaimRequest, Survivor, TreeExit};

    #[derive(Debug)]
    struct ProcEntry {
        zombie: bool,
        pid: u32,
        ppid: u32,
        comm: String,
    }

    #[derive(Debug)]
    enum GroupState {
        Gone,
        ZombiesOnly,
        Alive(Vec<Survivor>),
        Unverified(String),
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

    #[derive(Debug)]
    enum PidInspection {
        Live(ProcEntry),
        Zombie,
        Absent,
    }

    #[derive(Default)]
    struct ObservedSurvivors {
        live: BTreeMap<u32, Survivor>,
    }

    impl ObservedSurvivors {
        fn record(&mut self, survivors: &[Survivor]) {
            for survivor in survivors {
                self.live.insert(survivor.pid, survivor.clone());
            }
        }

        fn pids(&self) -> Vec<u32> {
            self.live.keys().copied().collect()
        }
    }

    struct GroupSnapshot {
        entries: Vec<ProcEntry>,
        direct: BTreeMap<u32, Result<PidInspection, String>>,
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

    async fn observe_group(
        pgid: u32,
        leader_pid: u32,
        leader_exited: bool,
        tracked: &mut ObservedSurvivors,
        verify_tracked: bool,
        resolve_comm: bool,
    ) -> GroupState {
        // `/proc` reads and `proc_pidinfo` calls are blocking syscalls; keep them
        // off Tokio worker threads so polling never stalls unrelated tasks.
        let known_pids = if verify_tracked {
            tracked.pids()
        } else {
            Vec::new()
        };
        let snapshot = match tokio::task::spawn_blocking(move || {
            let entries = enumerate_group(pgid, leader_pid, resolve_comm)?;
            let mut direct = BTreeMap::new();
            if verify_tracked {
                for pid in known_pids {
                    if entries.iter().any(|entry| entry.pid == pid) {
                        continue;
                    }
                    direct.insert(pid, inspect_pid(pid, resolve_comm));
                }
            }
            Ok(GroupSnapshot { entries, direct })
        })
        .await
        {
            Ok(Ok(snapshot)) => snapshot,
            Ok(Err(error)) => return GroupState::Unverified(error),
            Err(error) => {
                return GroupState::Unverified(format!(
                    "process-group enumeration task failed: {error}"
                ));
            }
        };
        classify_group(
            pgid,
            snapshot.entries,
            probe_group(pgid),
            leader_exited,
            tracked,
            &snapshot.direct,
            verify_tracked,
        )
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "reclaim observation classification"
    )]
    fn classify_group(
        pgid: u32,
        entries: Vec<ProcEntry>,
        probe: Probe,
        leader_exited: bool,
        tracked: &mut ObservedSurvivors,
        direct: &BTreeMap<u32, Result<PidInspection, String>>,
        verify_tracked: bool,
    ) -> GroupState {
        let mut live: Vec<Survivor> = entries
            .iter()
            .filter(|entry| !entry.zombie)
            .map(|entry| Survivor::new(entry.pid, entry.ppid, entry.comm.clone()))
            .collect();
        tracked.record(&live);
        let mut zombies = entries.iter().any(|entry| entry.zombie);
        if verify_tracked {
            for &pid in tracked.live.keys() {
                if entries.iter().any(|entry| entry.pid == pid) {
                    continue;
                }
                match direct.get(&pid) {
                    Some(Ok(PidInspection::Live(entry))) => {
                        live.push(Survivor::new(entry.pid, entry.ppid, entry.comm.clone()));
                    }
                    Some(Ok(PidInspection::Zombie)) => zombies = true,
                    Some(Ok(PidInspection::Absent)) => {}
                    Some(Err(detail)) => {
                        return GroupState::Unverified(format!(
                            "previously observed survivor {pid} could not be verified: {detail}"
                        ));
                    }
                    None => {
                        return GroupState::Unverified(format!(
                            "previously observed survivor {pid} could not be accounted for"
                        ));
                    }
                }
            }
        }
        match probe {
            Probe::Present => {
                if live.is_empty() {
                    if entries.is_empty() && !zombies {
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
                } else if entries.is_empty() && !zombies {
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
                    if entries.is_empty() && !zombies {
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
        }
    }

    fn leader_exited_now(pid: u32) -> bool {
        use rustix::io::Errno;
        use rustix::process::{WaitId, WaitIdOptions, waitid};

        let Some(pid) = pid_from_raw(pid) else {
            return false;
        };
        loop {
            match waitid(
                WaitId::Pid(pid),
                WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT | WaitIdOptions::EXITED,
            ) {
                Ok(Some(_)) => return true,
                Ok(None) => return false,
                Err(Errno::INTR) => continue,
                Err(_) => return false,
            }
        }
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

    /// Backoff intervals between group-clear observations.
    const CLEAR_BACKOFF_MS: [u64; 5] = [1, 2, 5, 10, 25];

    fn next_clear_wait(step: usize, poll: Duration, remaining: Duration) -> Duration {
        let interval =
            Duration::from_millis(CLEAR_BACKOFF_MS[step.min(CLEAR_BACKOFF_MS.len() - 1)]);
        interval.min(poll).min(remaining)
    }

    async fn wait_clear(
        pgid: u32,
        leader_pid: u32,
        grace: Duration,
        poll: Duration,
        tracked: &mut ObservedSurvivors,
    ) -> bool {
        let start = Instant::now();
        let mut step = 0usize;
        loop {
            // Intermediate polls skip `proc_pidpath` on macOS; final observation
            // resolves full command paths for survivor reporting.
            let state = observe_group(
                pgid,
                leader_pid,
                leader_exited_now(leader_pid),
                tracked,
                false,
                false,
            )
            .await;
            if matches!(state, GroupState::Gone | GroupState::ZombiesOnly) {
                return true;
            }
            let elapsed = start.elapsed();
            if elapsed >= grace {
                return false;
            }
            tokio::time::sleep(next_clear_wait(step, poll, grace - elapsed)).await;
            step += 1;
        }
    }

    async fn reap_leader(child: &mut tokio::process::Child, grace: Duration) -> bool {
        matches!(tokio::time::timeout(grace, child.wait()).await, Ok(Ok(_)))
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
        leader_reaped: &mut bool,
        leader_observation_failed: bool,
        request: ReclaimRequest,
        _job: &mut super::TreeJob,
    ) -> ReclaimProof {
        let poll = request.budget.poll.max(Duration::from_millis(1));
        let leader_was_owned = leader.is_some();
        let leader_reaped_before = *leader_reaped;
        let mut signal_error: Option<SignalError> = None;
        let mut escalated = false;
        let mut group_clear = false;
        let mut tracked = ObservedSurvivors::default();

        if !leader_reaped_before {
            // An observation failure leaves the leader owned and unreaped; do not
            // use a failed observation as evidence that the group is already clear.
            let leader_exited = !leader_observation_failed && leader_exited_now(id.pid);
            let initial =
                observe_group(id.pgid, id.pid, leader_exited, &mut tracked, false, false).await;

            if matches!(initial, GroupState::Gone | GroupState::ZombiesOnly)
                && (leader_exited || !leader_was_owned)
            {
                let mut reap_failed = false;
                let leader_exit = match leader.as_deref_mut() {
                    Some(child) => {
                        if reap_leader(child, request.budget.kill_grace).await {
                            *leader_reaped = true;
                            LeaderExit::Exited
                        } else {
                            reap_failed = true;
                            LeaderExit::NotObserved
                        }
                    }
                    None => LeaderExit::NotObserved,
                };
                let tree_exit = match initial {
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
                return ReclaimProof::new(
                    Some(id.pgid),
                    request.reason,
                    leader_exit,
                    tree_exit,
                    request.abort,
                    cleanup,
                );
            }

            if let Err(error) = send(id.pgid, Signal::TERM) {
                signal_error = Some(error);
            }
            group_clear = wait_clear(
                id.pgid,
                id.pid,
                request.budget.term_grace,
                poll,
                &mut tracked,
            )
            .await;
            if !group_clear {
                escalated = true;
                if let Err(error) = send(id.pgid, Signal::KILL) {
                    signal_error.get_or_insert(error);
                }
                group_clear = wait_clear(
                    id.pgid,
                    id.pid,
                    request.budget.kill_grace,
                    poll,
                    &mut tracked,
                )
                .await;
            }
        }

        let leader_exit = if leader_reaped_before {
            LeaderExit::NotObserved
        } else if group_clear {
            match leader {
                Some(child) => {
                    if reap_leader(child, request.budget.kill_grace).await {
                        *leader_reaped = true;
                        LeaderExit::Exited
                    } else {
                        LeaderExit::NotObserved
                    }
                }
                None => LeaderExit::NotObserved,
            }
        } else {
            LeaderExit::NotObserved
        };

        let leader_exited_evidence = leader_reaped_before
            || matches!(leader_exit, LeaderExit::Exited | LeaderExit::Gone)
            || leader_exited_now(id.pid);
        let final_state = observe_group(
            id.pgid,
            id.pid,
            leader_exited_evidence,
            &mut tracked,
            true,
            true,
        )
        .await;
        let mut tree_exit = match &final_state {
            GroupState::Gone => TreeExit::Gone,
            GroupState::ZombiesOnly => TreeExit::ZombiesOnly,
            GroupState::Alive(survivors) => TreeExit::Alive {
                survivors: survivors.clone(),
            },
            GroupState::Unverified(_) => TreeExit::Unverified,
        };
        let tree_detail = match &final_state {
            GroupState::Alive(survivors) => Some(format!(
                "{} live process(es) remain in process group {}",
                survivors.len(),
                id.pgid
            )),
            GroupState::Unverified(error) => Some(error.clone()),
            _ => None,
        };

        if leader_reaped_before && !matches!(tree_exit, TreeExit::Alive { .. }) {
            tree_exit = TreeExit::Unverified;
        }

        let signal_detail =
            unresolved_signal_error(signal_error, &final_state, leader_exited_evidence);
        let cleanup = if let Some(detail) = tree_detail {
            Cleanup::Failed { detail }
        } else if leader_reaped_before {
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

        ReclaimProof::new(
            Some(id.pgid),
            request.reason,
            leader_exit,
            tree_exit,
            request.abort,
            cleanup,
        )
    }

    #[cfg(target_os = "macos")]
    fn enumerate_group(
        pgid: u32,
        leader_pid: u32,
        resolve_comm: bool,
    ) -> Result<Vec<ProcEntry>, String> {
        let _ = leader_pid;
        macos::enumerate_group(pgid, resolve_comm)
    }

    #[cfg(target_os = "linux")]
    fn enumerate_group(
        pgid: u32,
        leader_pid: u32,
        resolve_comm: bool,
    ) -> Result<Vec<ProcEntry>, String> {
        let _ = resolve_comm;
        linux::enumerate_group(pgid, leader_pid)
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    fn enumerate_group(
        pgid: u32,
        leader_pid: u32,
        resolve_comm: bool,
    ) -> Result<Vec<ProcEntry>, String> {
        let _ = (pgid, leader_pid, resolve_comm);
        Err("native process-group enumeration is unsupported on this platform".to_string())
    }

    #[cfg(target_os = "macos")]
    fn inspect_pid(pid: u32, resolve_comm: bool) -> Result<PidInspection, String> {
        macos::inspect_pid(pid, resolve_comm)
    }

    #[cfg(target_os = "linux")]
    fn inspect_pid(pid: u32, resolve_comm: bool) -> Result<PidInspection, String> {
        let _ = resolve_comm;
        linux::inspect_pid(pid)
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    fn inspect_pid(pid: u32, resolve_comm: bool) -> Result<PidInspection, String> {
        let _ = (pid, resolve_comm);
        Err("native process inspection is unsupported on this platform".to_string())
    }

    #[cfg(any(target_os = "linux", test))]
    fn is_absent_proc_error(error: &std::io::Error) -> bool {
        error.kind() == std::io::ErrorKind::NotFound
            || error.raw_os_error() == Some(rustix::io::Errno::SRCH.raw_os_error())
    }

    /// `/proc` entries that may disappear or be hidden while scanning are
    /// skipped; tracked survivors are still inspected fail-closed elsewhere.
    #[cfg(any(target_os = "linux", test))]
    fn is_enumeration_skip_error(error: &std::io::Error) -> bool {
        is_absent_proc_error(error)
            || error.kind() == std::io::ErrorKind::PermissionDenied
            || error.raw_os_error() == Some(rustix::io::Errno::ACCESS.raw_os_error())
    }

    /// Minimal `/proc/<pid>/stat` membership fields; no `comm`/`state` allocation.
    #[cfg(any(target_os = "linux", test))]
    #[derive(Clone, Copy, Debug)]
    struct ProcHeader {
        pid: u32,
        ppid: u32,
        pgrp: i64,
    }

    #[cfg(any(target_os = "linux", test))]
    struct ProcStatParts<'a> {
        comm: &'a [u8],
        state: &'a [u8],
        ppid: &'a [u8],
        pgrp: &'a [u8],
    }

    #[cfg(any(target_os = "linux", test))]
    fn split_proc_stat<'a>(pid: u32, stat: &'a [u8]) -> Result<ProcStatParts<'a>, String> {
        let Some(open) = stat.iter().position(|&byte| byte == b'(') else {
            return Err(format!("malformed stat for pid {pid}: missing '('"));
        };
        let Some(close) = stat.iter().rposition(|&byte| byte == b')') else {
            return Err(format!("malformed stat for pid {pid}: missing ')'"));
        };
        if close < open {
            return Err(format!("malformed stat for pid {pid}: missing ')'"));
        }
        let comm = &stat[open + 1..close];
        let rest = &stat[close + 1..];
        let mut fields = rest
            .split(|byte: &u8| byte.is_ascii_whitespace())
            .filter(|field| !field.is_empty());
        let (Some(state), Some(ppid), Some(pgrp)) = (fields.next(), fields.next(), fields.next())
        else {
            return Err(format!(
                "malformed stat for pid {pid}: missing state/ppid/pgrp"
            ));
        };
        Ok(ProcStatParts {
            comm,
            state,
            ppid,
            pgrp,
        })
    }

    #[cfg(any(target_os = "linux", test))]
    fn parse_proc_pid_fields(pid: u32, ppid: &[u8], pgrp: &[u8]) -> Result<ProcHeader, String> {
        // A task dying during enumeration reports pgrp -1; it cannot belong to a live target group.
        let pgrp = std::str::from_utf8(pgrp)
            .ok()
            .and_then(|value| value.parse::<i64>().ok())
            .ok_or_else(|| format!("malformed stat for pid {pid}: invalid pgrp"))?;
        let ppid = std::str::from_utf8(ppid)
            .ok()
            .and_then(|value| value.parse::<u32>().ok())
            .ok_or_else(|| format!("malformed stat for pid {pid}: invalid ppid"))?;
        Ok(ProcHeader { pid, ppid, pgrp })
    }

    #[cfg(any(target_os = "linux", test))]
    fn parse_proc_stat_header(pid: u32, stat: &[u8]) -> Result<ProcHeader, String> {
        let parts = split_proc_stat(pid, stat)?;
        parse_proc_pid_fields(pid, parts.ppid, parts.pgrp)
    }

    /// Raw `/proc/<pid>/stat` fields needed to decide tree membership. `comm`
    /// is a kernel byte field that may contain `)`, spaces and non-UTF-8 bytes,
    /// so only a matched target's name is lossily converted for the survivor
    /// record. The state byte stays unvalidated until membership is known.
    #[cfg(any(target_os = "linux", test))]
    struct ParsedProc {
        pid: u32,
        ppid: u32,
        #[cfg(test)]
        pgrp: i64,
        state: Vec<u8>,
        comm: String,
    }

    #[cfg(any(target_os = "linux", test))]
    impl ParsedProc {
        fn into_entry(self) -> Result<ProcEntry, String> {
            let zombie = match self.state.as_slice() {
                b"Z" | b"X" | b"x" => true,
                b"R" | b"S" | b"D" | b"T" | b"t" | b"I" | b"K" | b"W" | b"P" => false,
                other => {
                    return Err(format!(
                        "unknown process state {} for pid {}",
                        String::from_utf8_lossy(other),
                        self.pid
                    ));
                }
            };
            Ok(ProcEntry {
                zombie,
                pid: self.pid,
                ppid: self.ppid,
                comm: self.comm,
            })
        }
    }

    #[cfg(any(target_os = "linux", test))]
    fn parse_proc_stat_raw(pid: u32, stat: &[u8]) -> Result<ParsedProc, String> {
        let parts = split_proc_stat(pid, stat)?;
        let header = parse_proc_pid_fields(pid, parts.ppid, parts.pgrp)?;
        Ok(ParsedProc {
            pid: header.pid,
            ppid: header.ppid,
            #[cfg(test)]
            pgrp: header.pgrp,
            state: parts.state.to_vec(),
            comm: String::from_utf8_lossy(parts.comm).into_owned(),
        })
    }

    #[cfg(test)]
    fn parse_proc_stat(pid: u32, stat: &[u8], pgid: u32) -> Result<Option<ProcEntry>, String> {
        let parsed = parse_proc_stat_raw(pid, stat)?;
        if parsed.pgrp != i64::from(pgid) {
            return Ok(None);
        }
        Ok(Some(parsed.into_entry()?))
    }

    #[cfg(any(target_os = "linux", test))]
    fn descends_from_leader(
        pid: u32,
        leader_pid: u32,
        parents: &std::collections::BTreeMap<u32, u32>,
    ) -> bool {
        let mut current = pid;
        let mut remaining = parents.len();
        while let Some(&ppid) = parents.get(&current) {
            if ppid == leader_pid {
                return true;
            }
            if ppid == 0 || ppid == current || remaining == 0 {
                return false;
            }
            current = ppid;
            remaining -= 1;
        }
        false
    }

    /// Selects process-group members plus any process whose PPID chain reaches
    /// the leader, then validates state for the selected tree members.
    #[cfg(test)]
    fn select_tree_entries(
        pgid: u32,
        leader_pid: u32,
        parsed: Vec<ParsedProc>,
    ) -> Result<Vec<ProcEntry>, String> {
        let parents: std::collections::BTreeMap<u32, u32> =
            parsed.iter().map(|entry| (entry.pid, entry.ppid)).collect();
        let target_pgrp = i64::from(pgid);
        let mut entries = Vec::new();
        for proc_entry in parsed {
            let in_ancestry = proc_entry.pid == leader_pid
                || descends_from_leader(proc_entry.pid, leader_pid, &parents);
            if proc_entry.pgrp != target_pgrp && !in_ancestry {
                continue;
            }
            entries.push(proc_entry.into_entry()?);
        }
        Ok(entries)
    }

    /// Selects matching headers first so full stat parsing and `comm`/`state`
    /// allocation happen only for candidates.
    #[cfg(any(target_os = "linux", test))]
    fn select_tree_headers(pgid: u32, leader_pid: u32, headers: &[ProcHeader]) -> Vec<ProcHeader> {
        let parents: std::collections::BTreeMap<u32, u32> = headers
            .iter()
            .map(|header| (header.pid, header.ppid))
            .collect();
        let target_pgrp = i64::from(pgid);
        headers
            .iter()
            .copied()
            .filter(|header| {
                header.pgrp == target_pgrp
                    || header.pid == leader_pid
                    || descends_from_leader(header.pid, leader_pid, &parents)
            })
            .collect()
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
        const _: () = assert!(std::mem::size_of::<ProcBsdInfo>() == 136);

        fn clear_errno() {
            // SAFETY: __error() returns the thread-local errno pointer on macOS.
            unsafe { *__error() = 0 };
        }

        fn current_errno() -> i32 {
            // SAFETY: __error() returns the thread-local errno pointer on macOS.
            unsafe { *__error() }
        }

        fn c_string(bytes: &[u8]) -> String {
            let end = bytes
                .iter()
                .position(|&byte| byte == 0)
                .unwrap_or(bytes.len());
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
                    proc_listpids(PROC_PGRP_ONLY, pgid, buffer.as_mut_ptr().cast(), byte_len)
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
            let end = bytes
                .iter()
                .position(|&byte| byte == 0)
                .unwrap_or(bytes.len());
            Some(String::from_utf8_lossy(&bytes[..end]).into_owned())
        }

        fn read_bsd_info(pid: u32) -> Result<Option<ProcBsdInfo>, String> {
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
                    return Ok(None);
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
            Ok(Some(info))
        }

        fn comm_from_info(info: &ProcBsdInfo) -> String {
            let comm = c_string(&info.pbi_comm);
            if comm.is_empty() {
                c_string(&info.pbi_name)
            } else {
                comm
            }
        }

        fn proc_entry(
            pid: u32,
            info: &ProcBsdInfo,
            resolve_comm: bool,
        ) -> Result<ProcEntry, String> {
            let zombie = match info.pbi_status {
                PBI_STATUS_ZOMBIE => true,
                PBI_STATUS_MIN..=PBI_STATUS_MAX => false,
                other => {
                    return Err(format!("unknown process state {other} for pid {pid}"));
                }
            };
            let comm = if resolve_comm {
                pid_path(pid).unwrap_or_else(|| comm_from_info(info))
            } else {
                comm_from_info(info)
            };
            Ok(ProcEntry {
                zombie,
                pid,
                ppid: info.pbi_ppid,
                comm,
            })
        }

        fn inspect(pid: u32, pgid: u32, resolve_comm: bool) -> Result<Option<ProcEntry>, String> {
            let Some(info) = read_bsd_info(pid)? else {
                // The pid was listed in the group but is no longer inspectable;
                // macOS reports zombies as ESRCH, so this member is non-live.
                return Ok(Some(ProcEntry {
                    zombie: true,
                    pid,
                    ppid: 0,
                    comm: String::new(),
                }));
            };
            if info.pbi_pid != pid || info.pbi_pgid != pgid {
                return Ok(None);
            }
            Ok(Some(proc_entry(pid, &info, resolve_comm)?))
        }

        pub(super) fn inspect_pid(
            pid: u32,
            resolve_comm: bool,
        ) -> Result<super::PidInspection, String> {
            let Some(info) = read_bsd_info(pid)? else {
                return Ok(super::PidInspection::Absent);
            };
            if info.pbi_pid != pid {
                return Ok(super::PidInspection::Absent);
            }
            let entry = proc_entry(pid, &info, resolve_comm)?;
            if entry.zombie {
                Ok(super::PidInspection::Zombie)
            } else {
                Ok(super::PidInspection::Live(entry))
            }
        }

        pub(super) fn enumerate_group(
            pgid: u32,
            resolve_comm: bool,
        ) -> Result<Vec<ProcEntry>, String> {
            let mut entries = Vec::new();
            for pid in list_pids(pgid)? {
                if let Some(entry) = inspect(pid, pgid, resolve_comm)? {
                    entries.push(entry);
                }
            }
            Ok(entries)
        }
    }

    /// Fills a fixed stat buffer, retrying interrupted reads and skipping errors
    /// selected by `skip`.
    #[cfg(any(target_os = "linux", test))]
    fn read_stat_buffer(
        reader: &mut impl std::io::Read,
        path: &std::path::Path,
        skip: impl Fn(&std::io::Error) -> bool,
        buffer: &mut [u8],
    ) -> Result<Option<usize>, String> {
        let mut filled = 0;
        loop {
            if filled == buffer.len() {
                return Err(format!("{} exceeds {} bytes", path.display(), buffer.len()));
            }
            match reader.read(&mut buffer[filled..]) {
                Ok(0) => return Ok(Some(filled)),
                Ok(count) => filled += count,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) if skip(&error) => return Ok(None),
                Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
            }
        }
    }

    #[cfg(target_os = "linux")]
    mod linux {
        use std::path::Path;

        use super::{
            PidInspection, ProcEntry, ProcHeader, is_absent_proc_error, is_enumeration_skip_error,
            parse_proc_stat_header, parse_proc_stat_raw, read_stat_buffer, select_tree_headers,
        };

        const PROC_STAT_BUFFER_BYTES: usize = 4096;

        /// Reads `/proc/<pid>/stat` into a fixed stack buffer without heap
        /// allocation, skipping errors selected by `skip`.
        fn read_proc_stat<T>(
            path: &Path,
            skip: impl Fn(&std::io::Error) -> bool,
            parse: impl FnOnce(&[u8]) -> Result<T, String>,
        ) -> Result<Option<T>, String> {
            let mut file = match std::fs::File::open(path) {
                Ok(file) => file,
                Err(error) if skip(&error) => return Ok(None),
                Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
            };
            let mut buffer = [0_u8; PROC_STAT_BUFFER_BYTES];
            let Some(filled) = read_stat_buffer(&mut file, path, &skip, &mut buffer)? else {
                return Ok(None);
            };
            parse(&buffer[..filled]).map(Some)
        }

        pub(super) fn enumerate_group(
            pgid: u32,
            leader_pid: u32,
        ) -> Result<Vec<ProcEntry>, String> {
            let proc_dir = std::fs::read_dir("/proc")
                .map_err(|error| format!("cannot read /proc: {error}"))?;
            let mut headers: Vec<ProcHeader> = Vec::new();
            for dir_entry in proc_dir {
                let dir_entry =
                    dir_entry.map_err(|error| format!("cannot read /proc entry: {error}"))?;
                let Some(name) = dir_entry
                    .file_name()
                    .as_os_str()
                    .to_str()
                    .map(str::to_owned)
                else {
                    continue;
                };
                let Ok(pid) = name.parse::<u32>() else {
                    continue;
                };
                let stat_path = dir_entry.path().join("stat");
                let Some(header) = read_proc_stat(&stat_path, is_enumeration_skip_error, |stat| {
                    parse_proc_stat_header(pid, stat)
                })?
                else {
                    continue;
                };
                headers.push(header);
            }
            let selected = select_tree_headers(pgid, leader_pid, &headers);
            let mut entries = Vec::with_capacity(selected.len());
            for header in selected {
                let stat_path = Path::new("/proc").join(header.pid.to_string()).join("stat");
                let Some(parsed) = read_proc_stat(&stat_path, is_enumeration_skip_error, |stat| {
                    parse_proc_stat_raw(header.pid, stat)
                })?
                else {
                    continue;
                };
                entries.push(parsed.into_entry()?);
            }
            Ok(entries)
        }

        pub(super) fn inspect_pid(pid: u32) -> Result<PidInspection, String> {
            let stat_path = format!("/proc/{pid}/stat");
            // Tracked survivors fail closed: only an absent pid is not an error.
            let Some(parsed) =
                read_proc_stat(Path::new(&stat_path), is_absent_proc_error, |stat| {
                    parse_proc_stat_raw(pid, stat)
                })?
            else {
                return Ok(PidInspection::Absent);
            };
            let entry = parsed.into_entry()?;
            if entry.zombie {
                Ok(PidInspection::Zombie)
            } else {
                Ok(PidInspection::Live(entry))
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use std::collections::BTreeMap;
        use std::time::Duration;

        use super::{
            GroupState, ObservedSurvivors, PidInspection, Probe, ProcEntry, classify_group,
            is_absent_proc_error, is_enumeration_skip_error, next_clear_wait, parse_proc_stat,
            parse_proc_stat_header, parse_proc_stat_raw, read_stat_buffer, reap_leader,
            select_tree_entries, select_tree_headers,
        };

        fn live_entry(pid: u32, ppid: u32, comm: &str) -> ProcEntry {
            ProcEntry {
                zombie: false,
                pid,
                ppid,
                comm: comm.to_owned(),
            }
        }

        #[test]
        fn reparented_observed_survivor_is_rechecked_on_final_observation() {
            let mut tracked = ObservedSurvivors::default();
            let initial = classify_group(
                100,
                vec![live_entry(101, 100, "detached-child")],
                Probe::Present,
                false,
                &mut tracked,
                &BTreeMap::new(),
                false,
            );
            match initial {
                GroupState::Alive(survivors) => {
                    assert_eq!(survivors.len(), 1);
                    assert_eq!(survivors[0].pid, 101);
                }
                other => panic!("initial survivor must be live, got {other:?}"),
            }

            // The leader exited and the detached child was reparented outside
            // both the original process group and the leader ancestry, so
            // enumeration no longer returns it. The final observation must
            // re-check the previously observed pid directly.
            let mut direct = BTreeMap::new();
            direct.insert(
                101,
                Ok(PidInspection::Live(live_entry(101, 1, "detached-child"))),
            );
            let final_state = classify_group(
                100,
                Vec::new(),
                Probe::Absent,
                true,
                &mut tracked,
                &direct,
                true,
            );
            match final_state {
                GroupState::Alive(survivors) => {
                    assert_eq!(survivors.len(), 1);
                    assert_eq!(survivors[0].pid, 101);
                    assert_eq!(survivors[0].ppid, 1);
                }
                other => panic!("reparented survivor must not prove Gone: {other:?}"),
            }
        }

        #[test]
        fn tracked_survivor_recheck_accounts_for_absent_zombie_and_unverified_pids() {
            for (inspection, expect_gone) in [
                (Ok(PidInspection::Absent), true),
                (Ok(PidInspection::Zombie), false),
            ] {
                let mut tracked = ObservedSurvivors::default();
                classify_group(
                    100,
                    vec![live_entry(101, 100, "child")],
                    Probe::Present,
                    false,
                    &mut tracked,
                    &BTreeMap::new(),
                    false,
                );
                let mut direct = BTreeMap::new();
                direct.insert(101, inspection);
                let final_state = classify_group(
                    100,
                    Vec::new(),
                    Probe::Absent,
                    true,
                    &mut tracked,
                    &direct,
                    true,
                );
                match final_state {
                    GroupState::Gone => assert!(expect_gone),
                    GroupState::ZombiesOnly => assert!(!expect_gone),
                    other => panic!("unexpected final state: {other:?}"),
                }
            }

            let mut tracked = ObservedSurvivors::default();
            classify_group(
                100,
                vec![live_entry(101, 100, "child")],
                Probe::Present,
                false,
                &mut tracked,
                &BTreeMap::new(),
                false,
            );
            let final_state = classify_group(
                100,
                Vec::new(),
                Probe::Absent,
                true,
                &mut tracked,
                &BTreeMap::new(),
                true,
            );
            assert!(
                matches!(final_state, GroupState::Unverified(_)),
                "unaccounted survivor must fail closed"
            );

            let mut direct = BTreeMap::new();
            direct.insert(101, Err("permission denied".to_owned()));
            let final_state = classify_group(
                100,
                Vec::new(),
                Probe::Absent,
                true,
                &mut tracked,
                &direct,
                true,
            );
            assert!(
                matches!(final_state, GroupState::Unverified(_)),
                "direct inspection failure must fail closed"
            );
        }

        fn stat_line(pid: u32, comm: &[u8], state: &[u8], ppid: u32, pgrp: i64) -> Vec<u8> {
            let mut line = format!("{pid} (").into_bytes();
            line.extend_from_slice(comm);
            line.extend_from_slice(b") ");
            line.extend_from_slice(state);
            line.extend_from_slice(format!(" {ppid} {pgrp} 0 -1 0\n").as_bytes());
            line
        }

        #[test]
        fn proc_stat_handles_non_utf8_and_paren_comm_for_unrelated_and_target() {
            let unrelated = stat_line(99, &[b'a', 0xff, b'b'], b"S", 1, 7);
            assert!(
                parse_proc_stat(99, &unrelated, 4242)
                    .expect("unrelated process must parse")
                    .is_none()
            );

            let mut comm = b"bad".to_vec();
            comm.extend_from_slice(&[0xff, 0xfe]);
            comm.extend_from_slice(b")name");
            let target = stat_line(1234, &comm, b"R", 77, 4242);
            let entry = parse_proc_stat(1234, &target, 4242)
                .expect("target process must parse")
                .expect("target process must match group");
            assert_eq!(entry.pid, 1234);
            assert_eq!(entry.ppid, 77);
            assert!(!entry.zombie);
            assert!(entry.comm.contains('\u{fffd}'));
            assert!(entry.comm.ends_with(")name"));
        }

        #[test]
        fn proc_stat_skips_dying_and_unrelated_entries_but_keeps_target_checks() {
            let dead = stat_line(77, b"claude_driver-6", b"X", 0, -1);
            assert!(
                parse_proc_stat(77, &dead, 4242)
                    .expect("dying entry must parse")
                    .is_none()
            );
            let unrelated = stat_line(88, b"future", b"Q", 1, 7);
            assert!(
                parse_proc_stat(88, &unrelated, 4242)
                    .expect("unrelated entry must parse")
                    .is_none()
            );
            let target_unknown = stat_line(123, b"target", b"Q", 1, 4242);
            assert!(
                parse_proc_stat(123, &target_unknown, 4242).is_err(),
                "unknown target state must fail closed"
            );
            let malformed_pgrp = b"55 (bad) S 1 nope 0 0\n";
            assert!(
                parse_proc_stat(55, malformed_pgrp, 4242).is_err(),
                "unparseable pgrp must fail closed"
            );
        }

        #[test]
        fn read_stat_buffer_retries_interrupted_reads() {
            struct InterruptOnce {
                remaining: &'static [u8],
                interrupt: bool,
            }

            impl std::io::Read for InterruptOnce {
                fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                    if self.interrupt {
                        self.interrupt = false;
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::Interrupted,
                            "interrupted",
                        ));
                    }
                    let count = self.remaining.len().min(buffer.len());
                    buffer[..count].copy_from_slice(&self.remaining[..count]);
                    self.remaining = &self.remaining[count..];
                    Ok(count)
                }
            }

            let mut reader = InterruptOnce {
                remaining: b"42 (proc) S 1 4242\n",
                interrupt: true,
            };
            let mut buffer = [0_u8; 64];
            let filled = read_stat_buffer(
                &mut reader,
                std::path::Path::new("/proc/42/stat"),
                |_| false,
                &mut buffer,
            )
            .expect("interrupted read retries")
            .expect("data is not skipped");
            assert_eq!(&buffer[..filled], b"42 (proc) S 1 4242\n");
            assert!(!reader.interrupt);
        }

        #[test]
        fn descendant_ancestry_selects_parent_child_grandchild_and_skips_unrelated() {
            let lines = [
                (100u32, stat_line(100, b"leader", b"S", 1, 100)),
                (101, stat_line(101, b"child", b"S", 100, 555)),
                (102, stat_line(102, b"grandchild", b"S", 101, 666)),
                (900, stat_line(900, b"unrelated", b"S", 1, 7)),
            ];
            let parsed: Vec<_> = lines
                .iter()
                .map(|(pid, line)| parse_proc_stat_raw(*pid, line).expect("stat must parse"))
                .collect();
            let entries = select_tree_entries(100, 100, parsed).expect("tree selection");
            let mut pids: Vec<u32> = entries.iter().map(|entry| entry.pid).collect();
            pids.sort_unstable();
            assert_eq!(pids, vec![100, 101, 102]);
            assert!(entries.iter().all(|entry| !entry.zombie));
        }

        #[test]
        fn descendant_ancestry_keeps_zombies_and_skips_dying_unrelated() {
            let lines = [
                (100u32, stat_line(100, b"leader", b"S", 1, 100)),
                (101, stat_line(101, b"zombie-child", b"Z", 100, 555)),
                (102, stat_line(102, b"dying-child", b"X", 100, -1)),
                (900, stat_line(900, b"dying-unrelated", b"X", 1, -1)),
            ];
            let parsed: Vec<_> = lines
                .iter()
                .map(|(pid, line)| parse_proc_stat_raw(*pid, line).expect("stat must parse"))
                .collect();
            let entries = select_tree_entries(100, 100, parsed).expect("tree selection");
            let mut pids: Vec<u32> = entries.iter().map(|entry| entry.pid).collect();
            pids.sort_unstable();
            assert_eq!(pids, vec![100, 101, 102]);
            assert!(entries.iter().any(|entry| entry.pid == 101 && entry.zombie));
            assert!(entries.iter().any(|entry| entry.pid == 102 && entry.zombie));
        }

        #[test]
        fn descendant_ancestry_fails_closed_only_for_selected_entries() {
            let descendant = parse_proc_stat_raw(101, &stat_line(101, b"child", b"Q", 100, 555))
                .expect("stat must parse");
            let error = select_tree_entries(100, 100, vec![descendant])
                .expect_err("unknown descendant state must fail closed");
            assert!(error.contains("unknown process state"), "{error}");

            let unrelated = parse_proc_stat_raw(900, &stat_line(900, b"other", b"Q", 1, 7))
                .expect("stat must parse");
            let entries =
                select_tree_entries(100, 100, vec![unrelated]).expect("unrelated state is ignored");
            assert!(entries.is_empty());
        }

        #[test]
        fn proc_stat_zombie_and_missing_fields_fail_closed() {
            let zombie = stat_line(55, b"z", b"Z", 1, 4242);
            let entry = parse_proc_stat(55, &zombie, 4242)
                .expect("zombie must parse")
                .expect("zombie must match group");
            assert!(entry.zombie);

            let missing = b"55 (short) S 1\n";
            let error = parse_proc_stat(55, missing, 4242).expect_err("missing pgrp must fail");
            assert!(error.contains("missing state/ppid/pgrp"), "{error}");
            let malformed = b"55 (no-close S 1 4242\n";
            let error = parse_proc_stat(55, malformed, 4242).expect_err("missing ')' must fail");
            assert!(error.contains("missing ')'"), "{error}");
        }

        #[test]
        fn proc_stat_header_exposes_membership_and_rejects_malformed_inputs() {
            let line = stat_line(1234, b"bad)name", b"R", 77, 4242);
            let header = parse_proc_stat_header(1234, &line).expect("valid header");
            assert_eq!(header.pid, 1234);
            assert_eq!(header.ppid, 77);
            assert_eq!(header.pgrp, 4242);

            for malformed in [
                b"1234 bad) S 1 4242\n".as_slice(),
                b"1234 (bad S 1 4242\n".as_slice(),
                b"1234 (bad) S 1 nope 0 0\n".as_slice(),
                b"1234 (bad) S x 4242 0 0\n".as_slice(),
            ] {
                assert!(
                    parse_proc_stat_header(1234, malformed).is_err(),
                    "{}",
                    String::from_utf8_lossy(malformed)
                );
            }
        }

        #[test]
        fn enumeration_skips_permission_denied_but_inspection_stays_fail_closed() {
            let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
            let eacces =
                std::io::Error::from_raw_os_error(rustix::io::Errno::ACCESS.raw_os_error());
            let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
            let esrch = std::io::Error::from_raw_os_error(rustix::io::Errno::SRCH.raw_os_error());
            let other = std::io::Error::from(std::io::ErrorKind::InvalidData);
            for error in [&denied, &eacces, &missing, &esrch] {
                assert!(is_enumeration_skip_error(error), "{error}");
            }
            assert!(!is_enumeration_skip_error(&other));
            for error in [&denied, &eacces] {
                assert!(
                    !is_absent_proc_error(error),
                    "inspection must fail closed: {error}"
                );
            }
            assert!(is_absent_proc_error(&missing));
            assert!(is_absent_proc_error(&esrch));
        }

        #[test]
        fn wait_clear_backoff_follows_schedule_clamped_by_poll_and_grace() {
            let poll = Duration::from_millis(25);
            let remaining = Duration::from_secs(1);
            let schedule: Vec<Duration> = (0..7)
                .map(|step| next_clear_wait(step, poll, remaining))
                .collect();
            assert_eq!(
                schedule,
                vec![
                    Duration::from_millis(1),
                    Duration::from_millis(2),
                    Duration::from_millis(5),
                    Duration::from_millis(10),
                    Duration::from_millis(25),
                    Duration::from_millis(25),
                    Duration::from_millis(25),
                ]
            );
            assert_eq!(
                next_clear_wait(4, Duration::from_millis(10), remaining),
                Duration::from_millis(10)
            );
            assert_eq!(
                next_clear_wait(4, Duration::from_secs(1), Duration::from_millis(3)),
                Duration::from_millis(3)
            );
            assert_eq!(
                next_clear_wait(0, Duration::from_secs(1), Duration::ZERO),
                Duration::ZERO
            );
        }

        #[tokio::test]
        async fn reap_leader_is_event_driven_for_immediate_exit_and_timeout() {
            let mut exited = tokio::process::Command::new("/bin/sh")
                .arg("-c")
                .arg("exit 0")
                .spawn()
                .expect("spawn exiting leader");
            assert!(reap_leader(&mut exited, Duration::from_secs(2)).await);

            let mut running = tokio::process::Command::new("/bin/sh")
                .arg("-c")
                .arg("exec /bin/sleep 30")
                .spawn()
                .expect("spawn running leader");
            assert!(!reap_leader(&mut running, Duration::from_millis(20)).await);
            let _ = running.kill().await;
            let _ = running.wait().await;
        }

        #[test]
        fn select_tree_headers_matches_tree_selection() {
            let lines = [
                (100u32, stat_line(100, b"leader", b"S", 1, 100)),
                (101, stat_line(101, b"child", b"S", 100, 555)),
                (102, stat_line(102, b"grandchild", b"S", 101, 666)),
                (900, stat_line(900, b"unrelated", b"S", 1, 7)),
            ];
            let headers: Vec<_> = lines
                .iter()
                .map(|(pid, line)| parse_proc_stat_header(*pid, line).expect("header"))
                .collect();
            let mut pids: Vec<u32> = select_tree_headers(100, 100, &headers)
                .into_iter()
                .map(|header| header.pid)
                .collect();
            pids.sort_unstable();
            assert_eq!(pids, vec![100, 101, 102]);
        }
    }
}

#[cfg(unix)]
pub(crate) use unix::run;

#[cfg(windows)]
pub(crate) async fn run(
    id: crate::supervise::TreeId,
    leader: Option<&mut tokio::process::Child>,
    leader_reaped: &mut bool,
    _leader_observation_failed: bool,
    request: ReclaimRequest,
    job: &mut TreeJob,
) -> ReclaimProof {
    use std::time::{Duration, Instant};

    let poll = request.budget.poll.max(Duration::from_millis(1));
    let observation = job
        .terminate_and_observe(id, request.budget.kill_grace, poll)
        .await;

    let leader_exit = if *leader_reaped {
        LeaderExit::Gone
    } else if let Some(child) = leader {
        let start = Instant::now();
        let mut observed = LeaderExit::NotObserved;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => {
                    *leader_reaped = true;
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

    let (tree_exit, cleanup) = classify_job_observation(observation);
    ReclaimProof::new(
        None,
        request.reason,
        leader_exit,
        tree_exit,
        request.abort,
        cleanup,
    )
}

#[cfg(windows)]
fn classify_job_observation(observation: Result<Vec<u32>, String>) -> (TreeExit, Cleanup) {
    match observation {
        Ok(pids) if pids.is_empty() => (
            TreeExit::Gone,
            Cleanup::Done {
                escalated_to_kill: true,
            },
        ),
        Ok(pids) => {
            let count = pids.len();
            (
                TreeExit::Alive {
                    survivors: survivors_for_pids(&pids),
                },
                Cleanup::Failed {
                    detail: format!("{count} live process(es) remain in job object"),
                },
            )
        }
        Err(detail) => (TreeExit::Unverified, Cleanup::Failed { detail }),
    }
}

#[cfg(windows)]
fn survivors_for_pids(pids: &[u32]) -> Vec<Survivor> {
    const UNKNOWN_PPID: u32 = 0;
    const UNKNOWN_COMM: &str = "unknown";

    let processes = process_metadata();
    pids.iter()
        .map(|&pid| {
            let (ppid, comm) = processes
                .as_ref()
                .and_then(|map| map.get(&pid))
                .cloned()
                .unwrap_or_else(|| (UNKNOWN_PPID, UNKNOWN_COMM.to_owned()));
            Survivor::new(pid, ppid, comm)
        })
        .collect()
}

#[cfg(windows)]
fn process_metadata() -> Option<std::collections::BTreeMap<u32, (u32, String)>> {
    use std::collections::BTreeMap;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    struct OwnedHandle(HANDLE);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            // SAFETY: snapshot handles are owned and closed exactly once.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    // SAFETY: a process snapshot with pid 0 returns a new owned handle.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot.is_null() || snapshot == INVALID_HANDLE_VALUE {
        return None;
    }
    let snapshot = OwnedHandle(snapshot);
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: entry is initialized with its byte size and snapshot is open.
    if unsafe { Process32FirstW(snapshot.0, &mut entry) } == 0 {
        return None;
    }
    let mut processes = BTreeMap::new();
    loop {
        let end = entry
            .szExeFile
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(entry.szExeFile.len());
        let comm = String::from_utf16_lossy(&entry.szExeFile[..end]);
        processes.insert(entry.th32ProcessID, (entry.th32ParentProcessID, comm));
        // SAFETY: entry remains valid and snapshot stays open for the loop.
        if unsafe { Process32NextW(snapshot.0, &mut entry) } == 0 {
            break;
        }
    }
    Some(processes)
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
    leader_reaped: &mut bool,
    leader_observation_failed: bool,
    request: ReclaimRequest,
    _job: &mut TreeJob,
) -> ReclaimProof {
    let _ = (leader, leader_reaped, leader_observation_failed);
    ReclaimProof::new(
        Some(id.pgid),
        request.reason,
        LeaderExit::NotObserved,
        TreeExit::Unverified,
        request.abort,
        Cleanup::Failed {
            detail: "reclaim is unsupported on this platform".to_owned(),
        },
    )
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[test]
    fn observation_classifies_gone_and_failure() {
        let (tree_exit, cleanup) = classify_job_observation(Ok(Vec::new()));
        assert_eq!(tree_exit, TreeExit::Gone);
        assert_eq!(
            cleanup,
            Cleanup::Done {
                escalated_to_kill: true
            }
        );

        let (tree_exit, cleanup) =
            classify_job_observation(Err("failed to terminate job object".to_owned()));
        assert_eq!(tree_exit, TreeExit::Unverified);
        assert_eq!(
            cleanup,
            Cleanup::Failed {
                detail: "failed to terminate job object".to_owned()
            }
        );
    }

    #[test]
    fn observation_reports_live_pid_with_real_metadata() {
        let pid = std::process::id();
        let (tree_exit, cleanup) = classify_job_observation(Ok(vec![pid]));
        match tree_exit {
            TreeExit::Alive { survivors } => {
                assert_eq!(survivors.len(), 1);
                assert_eq!(survivors[0].pid, pid);
                assert_ne!(survivors[0].ppid, 0);
                assert_ne!(survivors[0].comm, "unknown");
                assert!(!survivors[0].comm.is_empty());
            }
            other => panic!("expected alive tree exit, got {other:?}"),
        }
        assert!(matches!(cleanup, Cleanup::Failed { .. }));
    }
}
