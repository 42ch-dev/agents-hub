//! Owned Windows Job Object wrapper with kill-on-close containment.

use std::os::windows::io::RawHandle;

use win32job::{ExtendedLimitInfo, Job, JobError};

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
            child
                .try_wait()
                .expect("child wait must succeed")
                .is_none(),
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
            child
                .try_wait()
                .expect("child wait must succeed")
                .is_none(),
            "child must still be running before job close"
        );
        job.close();
        assert_terminated(&mut child);
        assert_current_process_alive();
    }
}
