#![cfg(unix)]
#![allow(dead_code)]
//! Shared fixture-test plumbing compiled into each driver integration test binary.

use std::fs;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use agents_hub::discovery::ProbeEnv;
use agents_hub::{
    ApprovalDecision, ApprovalHandler, ApprovalRequest, FrameSink, Refusal, Refused, TurnFrame,
};

static ENV_LOCK: Mutex<()> = Mutex::new(());
static FIXTURE_LOCK: Mutex<()> = Mutex::new(());

pub fn lock_env() -> MutexGuard<'static, ()> {
    ENV_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub fn fixture_lock() -> MutexGuard<'static, ()> {
    FIXTURE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner())
}

pub fn current_uid() -> u32 {
    ProbeEnv::current().uid
}

pub fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("permissions");
}

pub fn write_rc(home: &Path) {
    let posix = "export PATH=\"$HOME/bin:/usr/bin:/bin\"\n";
    for name in [".zshrc", ".bashrc", ".bash_profile", ".profile"] {
        fs::write(home.join(name), posix).expect("rc file");
    }
    fs::create_dir_all(home.join(".config/fish")).expect("fish config dir");
    fs::write(
        home.join(".config/fish/config.fish"),
        "set -gx PATH \"$HOME/bin\" /usr/bin /bin $PATH\n",
    )
    .expect("fish config");
}

pub fn assert_error_chain_redacted(error: &Refused, forbidden: &[&str]) {
    let mut current: Option<&(dyn std::error::Error + 'static)> = Some(error);
    for _ in 0..16 {
        let Some(error) = current else {
            return;
        };
        for text in [format!("{error}"), format!("{error:?}")] {
            for token in forbidden {
                assert!(
                    !text.contains(token),
                    "error chain leaked {token:?}: {text}"
                );
            }
        }
        current = error.source();
    }
    panic!("error chain exceeded depth bound");
}

pub fn group_members(pgid: u32) -> Vec<u32> {
    let output = Command::new("/bin/ps")
        .args(["-axo", "pgid=,stat=,pid="])
        .output()
        .expect("ps");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let group: u32 = fields.next()?.parse().ok()?;
            let stat = fields.next()?;
            let pid: u32 = fields.next()?.parse().ok()?;
            (group == pgid && !stat.starts_with('Z')).then_some(pid)
        })
        .collect()
}

pub async fn assert_no_group_members(pgid: u32) {
    for _ in 0..500 {
        if group_members(pgid).is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("fixture process group {pgid} survived");
}

pub async fn wait_for_file(path: &Path) {
    for _ in 0..1000 {
        if path.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("fixture never wrote {path:?}");
}

#[derive(Default, Clone)]
pub struct Recorder(Arc<Mutex<Vec<TurnFrame>>>);

impl Recorder {
    pub fn frames(&self) -> Vec<TurnFrame> {
        self.0.lock().expect("recorder lock").clone()
    }
}

impl FrameSink for Recorder {
    fn push(&mut self, frame: TurnFrame) -> Result<(), Refused> {
        self.0.lock().expect("recorder lock").push(frame);
        Ok(())
    }
}

#[derive(Clone)]
pub enum ApprovalReply {
    Decision(ApprovalDecision),
    Error,
}

pub struct ScriptedApprovalHandler {
    replies: Mutex<Vec<ApprovalReply>>,
    requests: Mutex<Vec<ApprovalRequest>>,
}

impl ScriptedApprovalHandler {
    pub fn new(replies: Vec<ApprovalReply>) -> Self {
        Self {
            replies: Mutex::new(replies),
            requests: Mutex::new(Vec::new()),
        }
    }

    pub fn requests(&self) -> Vec<ApprovalRequest> {
        self.requests.lock().expect("requests lock").clone()
    }
}

impl ApprovalHandler for ScriptedApprovalHandler {
    fn approve<'life0, 'async_trait>(
        &'life0 self,
        request: ApprovalRequest,
    ) -> Pin<Box<dyn Future<Output = Result<ApprovalDecision, Refused>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            self.requests.lock().expect("requests lock").push(request);
            let reply = {
                let mut replies = self.replies.lock().expect("replies lock");
                if replies.len() > 1 {
                    replies.remove(0)
                } else {
                    replies.first().cloned().unwrap_or(ApprovalReply::Error)
                }
            };
            match reply {
                ApprovalReply::Decision(decision) => Ok(decision),
                ApprovalReply::Error => Err(Refused::new(Refusal::InvalidInput, "handler failed")),
            }
        })
    }
}
