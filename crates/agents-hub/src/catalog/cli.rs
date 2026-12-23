//! Read-only, zero-credential model catalog adapters for ACP CLIs.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::time::Duration;

use serde_json::Value;
use tokio::io::AsyncReadExt;

use crate::catalog::{CatalogCwd, safe_catalog_base_url, safe_catalog_model_id, safe_catalog_name};
use crate::supervise::{
    AbortObservation, ReclaimBudget, ReclaimReason, ReclaimRequest, SpawnSpec, StdioMode,
    Supervisor, classify_reclaim, ensure_reclaimed,
};
use crate::{ModelInfo, ProviderInfo, Refusal, Refused, VerifiedRuntime};

const CLI_BUDGET: Duration = Duration::from_secs(10);
const CLI_WAIT_BUDGET: Duration = Duration::from_secs(2);
const MAX_CLI_STDOUT_BYTES: usize = 4 * 1024 * 1024;
const MAX_OPENCODE_LINES: usize = 4096;

fn protocol_error(message: &str) -> Refused {
    Refused {
        code: Refusal::ProtocolError,
        message: message.to_owned(),
        source: None,
    }
}

fn reclaim_request(reason: ReclaimReason) -> ReclaimRequest {
    ReclaimRequest {
        reason,
        abort: AbortObservation::NotRequested,
        budget: ReclaimBudget::default(),
    }
}

async fn wait_child_bounded(
    child: &mut tokio::process::Child,
    budget: Duration,
) -> Result<std::process::ExitStatus, Refused> {
    match tokio::time::timeout(budget, child.wait()).await {
        Ok(Ok(status)) => Ok(status),
        Ok(Err(_)) => Err(protocol_error("catalog CLI process wait failed")),
        Err(_) => Err(protocol_error("catalog CLI process wait timed out")),
    }
}

async fn run_cli(runtime: &VerifiedRuntime, args: &[&str]) -> Result<Vec<u8>, Refused> {
    let cwd = CatalogCwd::new()?;
    let os_args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let spawned = Supervisor::new()
        .spawn(SpawnSpec {
            program: runtime.canonical.as_path(),
            args: &os_args,
            cwd: cwd.path(),
            env: &[],
            stdin: StdioMode::Null,
            stdout: StdioMode::Piped,
            stderr: StdioMode::Null,
        })
        .await
        .map_err(|error| Refused {
            code: Refusal::SpawnFailed,
            message: "catalog CLI process failed to start".to_owned(),
            source: Some(Box::new(error)),
        })?;
    let (mut child, guard) = spawned.hand_over();
    let Some(stdout) = child.stdout.take() else {
        let proof = guard
            .reclaim(reclaim_request(ReclaimReason::Shutdown))
            .await;
        let _ = wait_child_bounded(&mut child, CLI_WAIT_BUDGET).await;
        return Err(classify_reclaim(
            proof,
            Refused {
                code: Refusal::SpawnFailed,
                message: "catalog CLI process has no stdout pipe".to_owned(),
                source: None,
            },
        ));
    };
    let read = async {
        let mut stdout = stdout.take(MAX_CLI_STDOUT_BYTES as u64 + 1);
        let mut output = Vec::new();
        stdout
            .read_to_end(&mut output)
            .await
            .map_err(|_| protocol_error("catalog CLI output read failed"))?;
        if output.len() > MAX_CLI_STDOUT_BYTES {
            return Err(protocol_error("catalog CLI output exceeded byte cap"));
        }
        Ok(output)
    };
    let outcome = tokio::time::timeout(CLI_BUDGET, read).await;
    match outcome {
        Ok(Ok(output)) => {
            let proof = guard
                .reclaim(reclaim_request(ReclaimReason::Shutdown))
                .await;
            let status = match wait_child_bounded(&mut child, CLI_WAIT_BUDGET).await {
                Ok(status) => status,
                Err(error) => return Err(classify_reclaim(proof, error)),
            };
            if !status.success() {
                return Err(classify_reclaim(
                    proof,
                    protocol_error("catalog CLI exited unsuccessfully"),
                ));
            }
            ensure_reclaimed(&proof)?;
            Ok(output)
        }
        Ok(Err(error)) => {
            let proof = guard
                .reclaim(reclaim_request(ReclaimReason::Shutdown))
                .await;
            let _ = wait_child_bounded(&mut child, CLI_WAIT_BUDGET).await;
            Err(classify_reclaim(proof, error))
        }
        Err(_) => {
            let proof = guard.reclaim(reclaim_request(ReclaimReason::Timeout)).await;
            let _ = wait_child_bounded(&mut child, CLI_WAIT_BUDGET).await;
            Err(classify_reclaim(
                proof,
                Refused {
                    code: Refusal::Timeout,
                    message: "catalog CLI deadline elapsed".to_owned(),
                    source: None,
                },
            ))
        }
    }
}

/// Reads the sanitized provider/model catalog from `kimi provider list --json`.
///
/// # Errors
///
/// Returns `TIMEOUT` when the CLI deadline elapses and `PROTOCOL_ERROR` when the
/// process fails or its output is not the expected JSON shape.
pub(crate) async fn list_kimi(runtime: &VerifiedRuntime) -> Result<Vec<ProviderInfo>, Refused> {
    let output = run_cli(runtime, &["provider", "list", "--json"]).await?;
    parse_kimi(&output)
}

/// Reads the sanitized provider/model catalog from `opencode models`.
///
/// # Errors
///
/// Returns `TIMEOUT` when the CLI deadline elapses and `PROTOCOL_ERROR` when the
/// process fails or its output is not the expected line shape.
pub(crate) async fn list_opencode(runtime: &VerifiedRuntime) -> Result<Vec<ProviderInfo>, Refused> {
    let output = run_cli(runtime, &["models"]).await?;
    parse_opencode(&output)
}

fn parse_kimi(output: &[u8]) -> Result<Vec<ProviderInfo>, Refused> {
    let value: Value = serde_json::from_slice(output)
        .map_err(|_| protocol_error("kimi catalog output is not JSON"))?;
    let object = value
        .as_object()
        .ok_or_else(|| protocol_error("kimi catalog output is not an object"))?;
    let providers = object
        .get("providers")
        .and_then(Value::as_object)
        .ok_or_else(|| protocol_error("kimi catalog output is missing providers"))?;
    let models = object
        .get("models")
        .and_then(Value::as_object)
        .ok_or_else(|| protocol_error("kimi catalog output is missing models"))?;
    let mut grouped: BTreeMap<String, (Option<String>, BTreeSet<String>)> = BTreeMap::new();
    for entry in models.values() {
        let Some(model) = entry.as_object() else {
            continue;
        };
        let Some(provider) = model.get("provider").and_then(Value::as_str) else {
            continue;
        };
        let Some(model_id) = model.get("model").and_then(Value::as_str) else {
            continue;
        };
        if !safe_catalog_name(provider) || !safe_catalog_model_id(model_id) {
            continue;
        }
        let slot = grouped.entry(provider.to_owned()).or_insert_with(|| {
            let base_url = providers
                .get(provider)
                .and_then(Value::as_object)
                .and_then(|provider_entry| provider_entry.get("baseUrl"))
                .and_then(Value::as_str)
                .filter(|url| safe_catalog_base_url(url))
                .map(str::to_owned);
            (base_url, BTreeSet::new())
        });
        slot.1.insert(model_id.to_owned());
    }
    Ok(grouped
        .into_iter()
        .map(|(id, (base_url, models))| ProviderInfo {
            id,
            models: models
                .into_iter()
                .map(|model_id| ModelInfo {
                    model_id,
                    api: None,
                    base_url: base_url.clone(),
                })
                .collect(),
        })
        .collect())
}

fn parse_opencode(output: &[u8]) -> Result<Vec<ProviderInfo>, Refused> {
    let text = std::str::from_utf8(output)
        .map_err(|_| protocol_error("opencode catalog output is not UTF-8"))?;
    let mut order: Vec<String> = Vec::new();
    let mut grouped: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut saw_nonblank = false;
    let mut saw_structural = false;
    for (index, line) in text.lines().enumerate() {
        if index >= MAX_OPENCODE_LINES {
            return Err(protocol_error("opencode catalog output exceeded line cap"));
        }
        if line.trim().is_empty() {
            continue;
        }
        saw_nonblank = true;
        let segments: Vec<&str> = line.split('/').collect();
        if !(2..=3).contains(&segments.len())
            || segments.iter().any(|segment| segment.trim().is_empty())
        {
            continue;
        }
        saw_structural = true;
        let provider = segments[0];
        if !safe_catalog_name(provider) || !safe_catalog_model_id(line) {
            continue;
        }
        if !grouped.contains_key(provider) {
            order.push(provider.to_owned());
        }
        grouped
            .entry(provider.to_owned())
            .or_default()
            .insert(line.to_owned());
    }
    if saw_nonblank && !saw_structural {
        return Err(protocol_error(
            "opencode catalog output has no valid models",
        ));
    }
    Ok(order
        .into_iter()
        .map(|id| {
            let models = grouped
                .remove(&id)
                .unwrap_or_default()
                .into_iter()
                .map(|model_id| ModelInfo {
                    model_id,
                    api: None,
                    base_url: None,
                })
                .collect();
            ProviderInfo { id, models }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AbortObservation, Cleanup, LeaderExit, ReclaimProof, ReclaimReason, TreeExit};

    fn proof(tree_exit: TreeExit, cleanup: Cleanup, reason: ReclaimReason) -> ReclaimProof {
        ReclaimProof {
            pgid: Some(42),
            reason,
            leader_exit: LeaderExit::NotObserved,
            tree_exit,
            abort: AbortObservation::NotRequested,
            cleanup,
        }
    }

    #[test]
    fn reclaim_failure_overrides_each_primary_cli_failure_and_keeps_its_cause() {
        for cause in [
            Refusal::SpawnFailed,
            Refusal::ProtocolError,
            Refusal::Timeout,
        ] {
            let error = classify_reclaim(
                proof(
                    TreeExit::Alive {
                        survivors: Vec::new(),
                    },
                    Cleanup::Failed {
                        detail: "fixture".to_owned(),
                    },
                    ReclaimReason::Shutdown,
                ),
                Refused {
                    code: cause,
                    message: "primary".to_owned(),
                    source: None,
                },
            );
            assert_eq!(error.code, Refusal::DescendantsAlive);
            assert_eq!(
                error
                    .source
                    .as_ref()
                    .and_then(|source| source.downcast_ref::<Refused>())
                    .map(|cause| cause.code),
                Some(cause)
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn normal_path_reclaims_before_reaping_the_leader() {
        use std::os::unix::fs::PermissionsExt;

        use crate::{ProfileBinding, SessionProfile, Transport, VerifiedRuntime};

        let dir = tempfile::tempdir().expect("tempdir");
        let marker = dir.path().join("reclaim-order");
        let script = dir.path().join("catalog-cli");
        std::fs::write(
            &script,
            r#"#!/bin/sh
set -eu
marker="$1"
leader_pid=$$
observe_term() {
    if kill -0 "$leader_pid" 2>/dev/null; then
        printf 'unreaped\n' > "$marker"
    else
        printf 'reaped\n' > "$marker"
    fi
    exit 0
}
trap 'exit 0' TERM
(
    trap 'observe_term' TERM
    exec >/dev/null 2>&1
    while :; do sleep 1; done
) &
exec 1>&-
sleep 1
exit 0
"#,
        )
        .expect("write fixture");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fixture");
        let runtime = VerifiedRuntime::verify(
            "fixture".to_owned(),
            vec![ProfileBinding::new(
                "acp".to_owned(),
                vec![SessionProfile::Agentic],
                Transport::Acp { args: Vec::new() },
            )],
            None,
            &script,
        )
        .expect("verify fixture");

        let output = run_cli(&runtime, &[marker.to_str().expect("utf-8 marker path")])
            .await
            .expect("normal path succeeds");
        assert!(output.is_empty());
        assert_eq!(
            std::fs::read_to_string(&marker).expect("reclaim ordering marker"),
            "unreaped\n"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn wait_child_bounded_times_out_deterministically() {
        let mut child = tokio::process::Command::new("/bin/sleep")
            .arg("30")
            .kill_on_drop(true)
            .spawn()
            .expect("spawn sleep");
        let error = wait_child_bounded(&mut child, Duration::from_millis(50))
            .await
            .expect_err("wait must be bounded");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert_eq!(error.message, "catalog CLI process wait timed out");
        let _ = child.kill().await;

        let mut child = tokio::process::Command::new("/bin/sh")
            .args(["-c", "exit 0"])
            .spawn()
            .expect("spawn sh");
        let status = wait_child_bounded(&mut child, Duration::from_secs(2))
            .await
            .expect("child exits");
        assert!(status.success());
    }

    #[test]
    fn clean_reclaim_keeps_the_primary_cli_failure() {
        let cause = Refused {
            code: Refusal::ProtocolError,
            message: "primary".to_owned(),
            source: None,
        };
        let error = classify_reclaim(
            proof(
                TreeExit::Gone,
                Cleanup::Done {
                    escalated_to_kill: false,
                },
                ReclaimReason::Shutdown,
            ),
            Refused {
                code: cause.code,
                message: cause.message.clone(),
                source: None,
            },
        );
        assert_eq!(error.code, cause.code);
        assert_eq!(error.message, cause.message);
    }
}
