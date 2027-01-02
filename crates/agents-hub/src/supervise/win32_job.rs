//! Owned Windows Job Object wrapper with kill-on-close containment.

use std::os::windows::io::RawHandle;
use std::time::{Duration, Instant};

use win32job::{ExtendedLimitInfo, Job, JobError};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::JobObjects::TerminateJobObject;

/// Windows creation flag that starts the child with its primary thread suspended.
pub(crate) const CREATE_SUSPENDED: u32 = 0x0000_0004;

/// Marks a command to start suspended so the child joins the Job Object before it runs.
///
/// `std::os::windows::process::CommandExt` only exposes a setter for `creation_flags`,
/// not a getter, so any unknown flags previously set on `command` cannot be preserved.
/// `super::spawn::apply_detached_hygiene` only sets `CREATE_NO_WINDOW`, which is included here.
pub(crate) fn prepare_suspended(command: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;

    command.creation_flags(super::spawn::CREATE_NO_WINDOW | CREATE_SUSPENDED);
}

/// Resumes every thread of a suspended process after it was assigned to a job.
pub(crate) fn resume_process(pid: u32) -> Result<(), String> {
    use std::mem::size_of;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::Threading::{OpenThread, ResumeThread, THREAD_SUSPEND_RESUME};

    // SAFETY: the snapshot handle is owned by this function and closed below.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err("failed to snapshot process threads".to_owned());
    }
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        cntUsage: 0,
        th32ThreadID: 0,
        th32OwnerProcessID: 0,
        tpBasePri: 0,
        tpDeltaPri: 0,
        dwFlags: 0,
    };
    let mut resumed = false;
    let mut result = Ok(());
    // SAFETY: entry is a valid THREADENTRY32 with dwSize initialized.
    let mut found = unsafe { Thread32First(snapshot, &mut entry) } != 0;
    while found {
        if entry.th32OwnerProcessID == pid {
            // SAFETY: the thread id comes from the OS snapshot.
            let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
            if thread.is_null() {
                result = Err("failed to open suspended thread".to_owned());
                break;
            }
            // SAFETY: thread is an owned handle opened with THREAD_SUSPEND_RESUME.
            let previous = unsafe { ResumeThread(thread) };
            // SAFETY: thread handle is owned by this function.
            unsafe {
                CloseHandle(thread);
            }
            if previous == u32::MAX {
                result = Err("failed to resume suspended thread".to_owned());
                break;
            }
            resumed = true;
        }
        // SAFETY: entry is a valid THREADENTRY32 reused across calls.
        found = unsafe { Thread32Next(snapshot, &mut entry) } != 0;
    }
    // SAFETY: snapshot handle is owned by this function.
    unsafe {
        CloseHandle(snapshot);
    }
    if result.is_ok() && !resumed {
        return Err("suspended process has no resumable thread".to_owned());
    }
    result
}

/// Owns a Job Object configured to kill its member processes when the last handle closes.
///
/// Dropping the wrapper closes the job handle, which terminates every assigned process.
pub(crate) struct Win32Job {
    job: Job,
}

impl Win32Job {
    /// Creates a Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` enabled.
    pub(crate) fn create() -> Result<Self, JobError> {
        let job = Job::create()?;
        let mut limits: ExtendedLimitInfo = job.query_extended_limit_info()?;
        limits.limit_kill_on_job_close();
        job.set_extended_limit_info(&limits)?;
        Ok(Self { job })
    }

    /// Binds an already spawned child process to this job.
    ///
    /// The wrapper retains the job handle until [`close`](Self::close) or drop.
    pub(crate) fn assign(&self, child: RawHandle) -> Result<(), JobError> {
        self.job.assign_process(child as isize)
    }

    /// Closes the job handle, terminating every process still assigned to it.
    pub(crate) fn close(self) {
        drop(self);
    }

    /// Returns the process ids currently assigned to the job.
    pub(crate) fn query_process_ids(&self) -> Result<Vec<u32>, JobError> {
        let mut ids = Vec::new();
        for pid in self.job.query_process_id_list()? {
            ids.push(u32::try_from(pid).map_err(|_| {
                JobError::GetInfoFailed(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "process id exceeds u32",
                ))
            })?);
        }
        ids.sort_unstable();
        ids.dedup();
        Ok(ids)
    }

    /// Terminates every process in the job and polls the job's pid list until it
    /// is empty or `grace` elapses. The handle stays open for observation; the
    /// caller closes it afterwards, keeping kill-on-close containment intact.
    pub(crate) async fn terminate_and_observe(
        &self,
        grace: Duration,
        poll: Duration,
    ) -> Result<Vec<u32>, String> {
        // SAFETY: `self` keeps the job handle open for the duration of the call.
        if unsafe { TerminateJobObject(self.job.handle() as HANDLE, 1) } == 0 {
            let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
            return Err(format!("failed to terminate job object (os error {code})"));
        }
        let poll = poll.max(Duration::from_millis(1));
        let start = Instant::now();
        loop {
            let remaining = self.query_process_ids().map_err(|error| {
                let io = std::io::Error::from(error);
                match io.raw_os_error() {
                    Some(code) => format!("failed to query job object (os error {code})"),
                    None => "failed to query job object".to_owned(),
                }
            })?;
            if remaining.is_empty() {
                return Ok(remaining);
            }
            let elapsed = start.elapsed();
            if elapsed >= grace {
                return Ok(remaining);
            }
            tokio::time::sleep(poll.min(grace - elapsed)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::windows::io::AsRawHandle;
    use std::path::PathBuf;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use win32job::JobError;

    use super::Win32Job;

    fn powershell() -> PathBuf {
        let root = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        root.join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe")
    }

    fn spawn_long_running() -> Child {
        Command::new(powershell())
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep -Seconds 30",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("powershell.exe must spawn")
    }

    fn assert_terminated(child: &mut Child) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match child.try_wait().expect("child wait must succeed") {
                Some(_) => return,
                None if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("assigned child survived job close");
                }
                None => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }

    fn assert_current_process_alive() {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(()).is_ok());
        rx.recv_timeout(Duration::from_secs(1))
            .expect("current process must survive job close");
    }

    async fn wait_for_job_pid(job: &Win32Job, pid: u32) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let pids = job.query_process_ids().expect("job query must succeed");
            if pids.contains(&pid) {
                return;
            }
            if Instant::now() >= deadline {
                panic!("job never reported pid {pid}: {pids:?}");
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[test]
    fn assign_rejects_invalid_handle_and_job_keeps_ownership() {
        let job = Win32Job::create().expect("job creation must succeed");
        let error = job
            .assign(std::ptr::null_mut())
            .expect_err("null process handle must fail assignment");
        assert!(matches!(error, JobError::AssignFailed(_)), "{error:?}");

        let mut child = spawn_long_running();
        job.assign(child.as_raw_handle())
            .expect("job must remain usable after a failed assignment");
        assert!(
            child.try_wait().expect("child wait must succeed").is_none(),
            "child must still be running before job drop"
        );
        drop(job);
        assert_terminated(&mut child);
        assert_current_process_alive();
    }

    #[test]
    fn close_terminates_assigned_child() {
        let job = Win32Job::create().expect("job creation must succeed");
        let mut child = spawn_long_running();
        job.assign(child.as_raw_handle())
            .expect("child assignment must succeed");
        assert!(
            child.try_wait().expect("child wait must succeed").is_none(),
            "child must still be running before job close"
        );
        job.close();
        assert_terminated(&mut child);
        assert_current_process_alive();
    }

    #[tokio::test]
    async fn query_process_ids_and_terminate_observe_clear_job() {
        let job = Win32Job::create().expect("job creation must succeed");
        let mut child = spawn_long_running();
        let pid = child.id();
        job.assign(child.as_raw_handle())
            .expect("child assignment must succeed");
        wait_for_job_pid(&job, pid).await;

        let remaining = job
            .terminate_and_observe(Duration::from_secs(5), Duration::from_millis(10))
            .await
            .expect("terminate and observe must succeed");

        assert!(remaining.is_empty(), "remaining pids: {remaining:?}");
        assert!(
            job.query_process_ids()
                .expect("query after terminate must succeed")
                .is_empty()
        );
        assert_terminated(&mut child);
        job.close();
        assert_current_process_alive();
    }
}
