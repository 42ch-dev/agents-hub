#![cfg(all(unix, feature = "acp"))]
// Tests serialize fixture processes with a process-wide lock held across awaits.
#![allow(clippy::await_holding_lock)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use agents_hub::{
    AcpDriver, AcpTimeouts, Driver, FrameSink, PermissionMode, ProfileBinding, Refusal, Refused,
    RuntimeHandle, RuntimeRegistry, Session, SessionOptions, SessionProfile, StopReason, Transport,
    TurnFrame, TurnRequest, VerifiedRuntime,
};
use tempfile::TempDir;

static FIXTURE_LOCK: Mutex<()> = Mutex::new(());

const CANCEL_PEER_TEMPLATE: &str = r#"#!/bin/sh
PLAN="__PLAN__"
PROMPT_ID=__PROMPT_ID__
PROMPTS_LOG=__PROMPTS_LOG__
CANCELS_LOG=__CANCELS_LOG__
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | /usr/bin/sed -n 's/.*"id":"\([^"]*\)".*/"\1"/p; s/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1,"agentCapabilities":{}}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"fixture-session"}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      if [ "$PLAN" = "echo" ]; then
        printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id"
      else
        printf '%s\n' "$id" > "$PROMPT_ID"
        printf 'prompt\n' >> "$PROMPTS_LOG"
        printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture-session","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"partial"}}}}\n'
      fi
      ;;
    *'"method":"session/cancel"'*)
      printf 'cancel\n' >> "$CANCELS_LOG"
      if [ "$PLAN" = "delayed-cancel" ]; then
        ( sleep 0.4; printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"cancelled"}}\n' "$(cat "$PROMPT_ID")" ) &
      fi
      ;;
  esac
done
"#;

struct Peer {
    _root: TempDir,
    _guard: MutexGuard<'static, ()>,
    cwd: PathBuf,
    registry: RuntimeRegistry,
    runtime: RuntimeHandle,
    driver: AcpDriver,
    prompts_log: PathBuf,
    cancels_log: PathBuf,
}

impl Peer {
    async fn new(plan: &str) -> Self {
        let guard = FIXTURE_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let root = tempfile::tempdir().expect("temp root");
        let cwd = root.path().join("work");
        fs::create_dir_all(&cwd).expect("work dir");
        let prompt_id = root.path().join("prompt-id");
        let prompts_log = root.path().join("prompts.log");
        let cancels_log = root.path().join("cancels.log");
        let quoted =
            |path: &Path| format!("'{}'", path.display().to_string().replace('\'', "'\\''"));
        let script = root.path().join("acp-cancel-peer");
        fs::write(
            &script,
            CANCEL_PEER_TEMPLATE
                .replace("__PLAN__", plan)
                .replace("__PROMPT_ID__", &quoted(&prompt_id))
                .replace("__PROMPTS_LOG__", &quoted(&prompts_log))
                .replace("__CANCELS_LOG__", &quoted(&cancels_log)),
        )
        .expect("write peer script");
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("peer mode");
        let bindings = vec![ProfileBinding::new(
            "acp".to_owned(),
            vec![SessionProfile::Agentic],
            Transport::Acp { args: Vec::new() },
        )];
        let verified =
            VerifiedRuntime::verify("acp-cancel-peer".to_owned(), bindings, None, &script)
                .expect("verify cancel peer");
        let registry = RuntimeRegistry::new();
        let runtime = registry.issue(verified);
        let driver =
            AcpDriver::with_timeouts(AcpTimeouts::new().with_cancel_wait(Duration::from_secs(3)));
        Self {
            _root: root,
            _guard: guard,
            cwd,
            registry,
            runtime,
            driver,
            prompts_log,
            cancels_log,
        }
    }

    async fn open(&self) -> Arc<dyn Session> {
        Arc::from(
            self.driver
                .open(
                    &self.runtime,
                    &self.registry,
                    SessionOptions::new(self.cwd.clone())
                        .with_permission_mode(PermissionMode::DenyAll),
                )
                .await
                .expect("open cancel peer session"),
        )
    }

    fn prompts(&self) -> usize {
        fs::read_to_string(&self.prompts_log)
            .map(|text| text.lines().count())
            .unwrap_or(0)
    }

    fn cancels(&self) -> usize {
        fs::read_to_string(&self.cancels_log)
            .map(|text| text.lines().count())
            .unwrap_or(0)
    }
}

struct NullSink;

impl FrameSink for NullSink {
    fn push(&mut self, _frame: TurnFrame) -> Result<(), Refused> {
        Ok(())
    }
}

async fn wait_until(mut condition: impl FnMut() -> bool, label: &str) {
    for _ in 0..500 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("fixture never reached {label}");
}

#[tokio::test]
async fn idle_cancel_is_invalid_input() {
    let peer = Peer::new("echo").await;
    let session = peer.open().await;
    let idle = session
        .cancel()
        .await
        .expect_err("cancel before any turn must be refused");
    assert_eq!(idle.code, Refusal::InvalidInput);
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".to_owned(),
            },
            &mut NullSink,
        )
        .await
        .expect("echo turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let between = session
        .cancel()
        .await
        .expect_err("cancel between turns must be refused");
    assert_eq!(between.code, Refusal::InvalidInput);
    session.close().await.expect("close");
}

#[tokio::test]
async fn duplicate_cancel_during_active_turn_is_invalid_input_and_first_cancel_works() {
    let peer = Peer::new("delayed-cancel").await;
    let session = peer.open().await;
    let turn = tokio::spawn({
        let session = Arc::clone(&session);
        async move {
            session
                .turn(
                    TurnRequest::Agentic {
                        prompt: "hold".to_owned(),
                    },
                    &mut NullSink,
                )
                .await
        }
    });
    wait_until(|| peer.prompts() > 0, "prompt receipt").await;
    let first_cancel = tokio::spawn({
        let session = Arc::clone(&session);
        async move { session.cancel().await }
    });
    wait_until(|| peer.cancels() > 0, "first cancel notification").await;
    let duplicate = session.cancel().await;
    let first = first_cancel.await.expect("first cancel join");
    let outcome = tokio::time::timeout(Duration::from_secs(3), turn)
        .await
        .expect("turn settles after cancelled")
        .expect("turn join");
    session.close().await.expect("close");
    assert_eq!(
        duplicate
            .expect_err("duplicate cancel must be refused")
            .code,
        Refusal::InvalidInput
    );
    first.expect("first cancel must succeed");
    assert_eq!(outcome.expect("cancelled turn").stop, StopReason::Cancelled);
}
