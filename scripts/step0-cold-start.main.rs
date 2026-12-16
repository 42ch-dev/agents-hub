//! Step 0 cold-start measurement template.
//!
//! Invoked by `scripts/step0-cold-start.sh` inside a temporary crate:
//! `step0-cold-start <row> <runs> <warmup> <command> [args...]`
//! Rows stop at the handshake; no prompt is sent.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::schema::{InitializeRequest, InitializeResponse};
use agent_client_protocol::{ByteStreams, Client};
use tokio::process::Command;
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

const RUN_TIMEOUT: Duration = Duration::from_secs(20);

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 5 {
        eprintln!("usage: step0-cold-start <row> <runs> <warmup> <command> [args...]");
        std::process::exit(2);
    }
    let row = args[1].as_str();
    let runs: usize = args[2].parse().expect("runs must be an integer");
    let warmup: usize = args[3].parse().expect("warmup must be an integer");
    let command = args[4].clone();
    let command_args = &args[5..];

    for i in 1..=runs {
        let started = Instant::now();
        let result = tokio::time::timeout(RUN_TIMEOUT, run_once(row, &command, command_args)).await;
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        let outcome = match result {
            Ok(Ok(())) => Ok(()),
            Ok(Err(err)) => Err(err),
            Err(_) => Err(format!("timeout after {}s", RUN_TIMEOUT.as_secs())),
        };
        match outcome {
            Ok(()) => println!("run\t{i}\t{elapsed_ms:.3}\tok"),
            Err(err) => {
                println!(
                    "fail\t{i}\t{elapsed_ms:.3}\t{}",
                    err.replace(['\t', '\n'], " ")
                );
                std::process::exit(1);
            }
        }
        let _ = warmup; // the shell script excludes the first `warmup` rows from stats
    }
}

async fn run_once(row: &str, command: &str, args: &[String]) -> Result<(), String> {
    match row {
        "direct-acp" => direct_acp(command, args).await,
        "direct-codex" => direct_codex(command).await,
        "nexus-acp" => nexus_acp(command, args).await,
        other => Err(format!("unknown row '{other}'")),
    }
}

async fn direct_acp(command: &str, args: &[String]) -> Result<(), String> {
    let mut child = Command::new(command)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("spawn failed: {e}"))?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| "missing child stdin".to_string())?
        .compat_write();
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "missing child stdout".to_string())?
        .compat();
    let transport = ByteStreams::new(stdin, stdout);
    let result = Client
        .v1()
        .connect_with(transport, async |cx| {
            let _: InitializeResponse = cx
                .send_request(InitializeRequest::new(ProtocolVersion::V1))
                .block_task()
                .await?;
            Ok(())
        })
        .await
        .map_err(|e| format!("acp handshake failed: {e}"));
    let _ = child.kill().await;
    let _ = child.wait().await;
    result
}

async fn direct_codex(command: &str) -> Result<(), String> {
    let cwd = std::env::current_dir().map_err(|e| format!("cwd: {e}"))?;
    let builder = codex_codes::AppServerBuilder::new()
        .command(command)
        .working_directory(cwd);
    let mut client = codex_codes::AsyncClient::spawn(builder)
        .await
        .map_err(|e| format!("app-server spawn failed: {e}"))?;
    client
        .initialize(&codex_codes::InitializeParams {
            client_info: codex_codes::ClientInfo {
                name: "step0-cold-start".to_string(),
                version: env!("CARGO_PKG_VERSION").to_string(),
                title: None,
            },
            capabilities: None,
        })
        .await
        .map_err(|e| format!("app-server initialize failed: {e}"))?;
    drop(client);
    Ok(())
}

async fn nexus_acp(command: &str, args: &[String]) -> Result<(), String> {
    use nexus_agent_host::capability::model::{
        CapabilityDescriptor, ProbeRequest, ProtocolKind, ProviderHealth, SessionOwner,
    };
    use nexus_agent_host::config::TimeoutConfig;
    use nexus_agent_host::ids::ProviderId;
    use nexus_agent_host::providers::adapter_from_catalog_entry;
    use nexus_agent_host::{DiscoverySource, LaunchStrategy, ProviderCatalogEntry, TrustLevel};

    let cwd: PathBuf = std::env::current_dir().map_err(|e| format!("cwd: {e}"))?;
    let provider_id = ProviderId::new("step0-acp");
    let entry = ProviderCatalogEntry {
        provider_id: provider_id.clone(),
        display_name: "step0-acp".to_string(),
        protocol_kind: ProtocolKind::Acp,
        launch: LaunchStrategy::Acp {
            command: command.to_string(),
            args: args.to_vec(),
            env: HashMap::new(),
        },
        source: DiscoverySource::AcpRegistry,
        trust: TrustLevel::Registry,
        capabilities: CapabilityDescriptor::acp_full(),
        health: ProviderHealth {
            provider_id: provider_id.clone(),
            available: false,
            latency_ms: None,
            message: None,
        },
    };
    let adapter = adapter_from_catalog_entry(
        &entry,
        TimeoutConfig::default(),
        nexus_acp_host::LocalSetBridge::new(),
    )
    .map_err(|e| format!("adapter construction failed: {e}"))?;
    let health = adapter
        .probe(ProbeRequest {
            timeout_ms: 15_000,
            cwd: cwd.clone(),
            owner: SessionOwner {
                creator_id: "step0-cold-start".to_string(),
                workspace_root: cwd,
                orchestration_run_id: None,
            },
        })
        .await
        .map_err(|e| format!("probe call failed: {e}"))?;
    if health.available {
        Ok(())
    } else {
        Err(format!(
            "ProviderHealth.available=false: {}",
            health.message.unwrap_or_default()
        ))
    }
}
