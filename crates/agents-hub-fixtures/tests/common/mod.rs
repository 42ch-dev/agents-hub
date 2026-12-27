#![cfg(unix)]
#![allow(dead_code)]
//! Shared fixture-test plumbing compiled into each driver integration test binary.

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::fs;
use std::future::Future;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use agents_hub::discovery::{Discovered, Discovery, ProbeEnv};
use agents_hub::manifest::Manifest;
use agents_hub::{
    ApprovalDecision, ApprovalHandler, ApprovalRequest, FrameSink, Refusal, Refused, RuntimeHandle,
    RuntimeRegistry, TurnFrame,
};
use agents_hub_dev::supervise::{Cleanup, ReclaimProof, TreeExit};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tempfile::TempDir;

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

pub struct HostEnv {
    saved: Vec<(&'static str, Option<OsString>)>,
}

impl HostEnv {
    /// Sets environment variables while the caller holds [`lock_env`] or [`fixture_lock`].
    pub fn set(vars: &[(&'static str, &str)]) -> Self {
        let mut saved = Vec::with_capacity(vars.len());
        for &(name, value) in vars {
            saved.push((name, std::env::var_os(name)));
            unsafe {
                std::env::set_var(name, value);
            }
        }
        Self { saved }
    }

    /// Removes environment variables while the caller holds [`lock_env`] or [`fixture_lock`].
    pub fn remove(vars: &[&'static str]) -> Self {
        let mut saved = Vec::with_capacity(vars.len());
        for &name in vars {
            saved.push((name, std::env::var_os(name)));
            unsafe {
                std::env::remove_var(name);
            }
        }
        Self { saved }
    }
}

impl Drop for HostEnv {
    fn drop(&mut self) {
        for (name, value) in self.saved.drain(..) {
            unsafe {
                match value {
                    Some(value) => std::env::set_var(name, value),
                    None => std::env::remove_var(name),
                }
            }
        }
    }
}

pub fn current_uid() -> u32 {
    ProbeEnv::current().uid
}

pub fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("permissions");
}

pub fn write_executable(path: &Path, script: &str) {
    fs::write(path, script).expect("write executable");
    set_mode(path, 0o755);
}

pub fn install_fixture(src: &str, target: &Path) {
    if fs::hard_link(src, target).is_err() {
        fs::copy(src, target).expect("copy fixture binary");
    }
    set_mode(target, 0o755);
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

pub fn setup_fixture_home(bin_name: &str, fixture_exe: &str) -> (TempDir, PathBuf) {
    let root = tempfile::tempdir().expect("temporary fixture");
    let home = root.path().join("home");
    let bin = home.join("bin");
    fs::create_dir_all(&bin).expect("fixture bin");
    write_rc(&home);
    install_fixture(fixture_exe, &bin.join(bin_name));
    (root, home)
}

pub fn probe_env_for(home: &Path) -> ProbeEnv {
    let mut env = HashMap::new();
    env.insert(
        "PATH".to_owned(),
        format!("{}/bin:/usr/bin:/bin", home.display()),
    );
    ProbeEnv::new(
        PathBuf::from("/bin/zsh"),
        home.to_path_buf(),
        current_uid(),
        Duration::from_secs(5),
        env,
    )
}

pub async fn discover_verified(
    manifest_json: &str,
    env: &ProbeEnv,
    registry: &RuntimeRegistry,
) -> RuntimeHandle {
    let manifest = Manifest::parse(manifest_json).expect("fixture manifest");
    let report = Discovery::run(&manifest, env, registry).await;
    report
        .candidates
        .into_iter()
        .map(|(_, verdict)| match verdict {
            Discovered::Verified(handle) => handle,
            other => panic!("fixture discovery failed: {other:?}"),
        })
        .next()
        .expect("verified fixture runtime")
}

pub fn read_pids_in(path: &Path) -> Vec<u32> {
    fs::read_to_string(path)
        .expect("fixture pids")
        .split_whitespace()
        .filter_map(|value| value.parse().ok())
        .collect()
}

pub fn prompt_lines_in(dir: &Path) -> Vec<String> {
    fs::read_to_string(dir.join("fixture-prompts.log"))
        .map(|content| {
            content
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub async fn wait_for_prompt_in(dir: &Path) {
    for _ in 0..1000 {
        if !prompt_lines_in(dir).is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("fixture never logged a prompt");
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> T {
    let bytes = fs::read(path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    serde_json::from_slice(&bytes)
        .unwrap_or_else(|error| panic!("parse {}: {error}", path.display()))
}

pub fn read_env_kv(path: &Path) -> BTreeMap<String, String> {
    fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
        .lines()
        .filter_map(|line| {
            let (key, value) = line.split_once('=')?;
            Some((key.to_owned(), value.to_owned()))
        })
        .collect()
}

pub async fn wait_for_json_file(path: &Path) -> Value {
    for _ in 0..1000 {
        if let Ok(text) = fs::read_to_string(path)
            && let Ok(value) = serde_json::from_str(&text)
        {
            return value;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("fixture never wrote complete JSON to {path:?}");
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

pub async fn wait_for_group_member(pgid: u32, member: u32) {
    for _ in 0..1000 {
        if group_members(pgid).contains(&member) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("fixture child {member} never joined group {pgid}");
}

pub fn assert_clean_proof(proof: &ReclaimProof) {
    assert!(
        matches!(proof.tree_exit, TreeExit::Gone | TreeExit::ZombiesOnly),
        "tree was not reclaimed: {proof:?}"
    );
    assert!(
        matches!(proof.cleanup, Cleanup::Done { .. }),
        "cleanup failed: {proof:?}"
    );
    if let Some(pgid) = proof.pgid {
        assert!(
            group_members(pgid).is_empty(),
            "process group {pgid} still has members: {:?}",
            group_members(pgid)
        );
    }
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

pub async fn wait_for_file_within(path: &Path, budget: Duration) {
    tokio::time::timeout(budget, async {
        while !path.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|error| {
        let entries = path
            .parent()
            .map(|parent| {
                fs::read_dir(parent)
                    .map(|entries| {
                        entries
                            .map(|entry| entry.map(|entry| entry.path()).unwrap_or_default())
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default()
            })
            .unwrap_or_default();
        panic!(
            "fixture never wrote {} within {budget:?}: {error}; entries={entries:?}",
            path.display()
        );
    });
}

#[derive(Default, Clone)]
pub struct Recorder(Arc<Mutex<Vec<TurnFrame>>>);

impl Recorder {
    pub fn frames(&self) -> Vec<TurnFrame> {
        self.0.lock().expect("recorder lock").clone()
    }

    pub fn take(&self) -> Vec<TurnFrame> {
        std::mem::take(&mut *self.0.lock().expect("recorder lock"))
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
