//! Interactive streaming example with terminal `[y/N]` approval.
//!
//! Run with:
//! `cargo run -p agents-hub --example stream_and_approve -- [agent] [prompt]`
//!
//! Without an `[agent]` argument, auto-discovers the first verified runtime
//! whose `agentic` profile supports approvals; with one, looks it up by
//! canonical id or alias. Probes it, streams one turn through `TurnStream`
//! printing frames live, routes permission requests to a terminal `[y/N]`
//! approval handler, and always closes the session with a reclaim proof.
//! Never prints credentials or environment values.

use std::io::{self, BufRead, Write};
use std::sync::Arc;

use agents_hub::{
    AgentsHub, ApprovalDecision, ApprovalHandler, ApprovalKind, ApprovalRequest, Discovered,
    PermissionMode, Refusal, Refused, Session, SessionOptions, SessionProfile, TurnFrame,
    TurnRequest,
};
use async_trait::async_trait;

const DEFAULT_PROMPT: &str = "List the files in the current directory in one sentence.";

struct TerminalApproval;

#[async_trait]
impl ApprovalHandler for TerminalApproval {
    async fn approve(&self, request: ApprovalRequest) -> Result<ApprovalDecision, Refused> {
        let kind = match request.kind {
            ApprovalKind::ToolCall => "tool_call",
            ApprovalKind::CommandExecution => "command_execution",
            ApprovalKind::FileChange => "file_change",
            ApprovalKind::Permissions => "permissions",
            ApprovalKind::UserInput => "user_input",
            _ => "other",
        };
        println!("\n[approval:{kind}] {}", request.title);
        for option in &request.options {
            println!(
                "  option {}: {} ({:?})",
                option.id, option.label, option.decision
            );
        }
        print!("[y/N] ");
        let _ = io::stdout().flush();
        let answer = tokio::task::spawn_blocking(|| {
            let mut line = String::new();
            io::stdin().lock().read_line(&mut line).map(|_| line)
        })
        .await
        .map_err(|_| Refused::from(Refusal::Internal))?
        .map_err(|_| Refused::from(Refusal::InvalidInput))?;
        match answer.trim().to_ascii_lowercase().as_str() {
            "y" | "yes" => Ok(ApprovalDecision::AllowOnce),
            _ => Ok(ApprovalDecision::DenyOnce),
        }
    }
}

fn print_frame(frame: TurnFrame) {
    match frame {
        TurnFrame::Text { delta } => {
            print!("{delta}");
            let _ = io::stdout().flush();
        }
        TurnFrame::Thought { delta } => print!("{delta}"),
        TurnFrame::ToolCall { name, input, .. } => println!("\n[tool_call] {name} {input}"),
        TurnFrame::ToolCallUpdate {
            output,
            status,
            is_error,
            exit_code,
            diff,
            ..
        } => println!(
            "\n[tool_call_update] status={status:?} is_error={is_error:?} exit_code={exit_code:?} output={output} diff={diff:?}"
        ),
        TurnFrame::Status { message } => println!("\n[status] {message}"),
        TurnFrame::Plan { text } => println!("\n[plan] {text}"),
        other => println!("\n[frame] {other:?}"),
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let agent = args.next();
    let prompt = args.next().unwrap_or_else(|| DEFAULT_PROMPT.to_owned());

    let cwd = std::env::current_dir()?;
    let hub = AgentsHub::new().with_cwd(cwd.clone());

    let (name, handle) = match agent {
        Some(agent) => match hub.find_runtime(&agent).await? {
            Some(handle) => (agent, handle),
            None => {
                println!("{agent}: no verified runtime found");
                return Ok(());
            }
        },
        None => {
            let report = hub.discover_default().await?;
            let mut verified = Vec::new();
            let mut chosen = None;
            for (name, verdict) in report.candidates {
                let Discovered::Verified(handle) = verdict else {
                    continue;
                };
                verified.push(name.clone());
                if chosen.is_some() {
                    continue;
                }
                if hub
                    .supported_profiles(&handle)?
                    .contains(&SessionProfile::Agentic)
                    && hub
                        .capabilities_for(&handle, SessionProfile::Agentic)?
                        .permission_policy
                {
                    chosen = Some((name, handle));
                }
            }
            let Some((name, handle)) = chosen else {
                if verified.is_empty() {
                    println!(
                        "no verified runtime found; install a supported CLI or try the mock-acp test double: docs/quickstart-rust.md#minimal-acp-test-double-mock-acp"
                    );
                } else {
                    println!(
                        "no verified agentic runtime supports approval prompts (verified: {})",
                        verified.join(", ")
                    );
                }
                return Ok(());
            };
            println!("{name}: auto-discovered verified runtime with approval support");
            (name, handle)
        }
    };

    let profiles = hub.supported_profiles(&handle)?;
    if !profiles.contains(&SessionProfile::Agentic) {
        println!("{name}: no agentic profile (profiles={profiles:?})");
        return Ok(());
    }
    let probe = hub.probe_for(&handle, SessionProfile::Agentic).await?;
    println!(
        "{name}: probe ok (profile={:?}, driver={:?}, host_auth={:?}, handshake={:?})",
        probe.profile, probe.driver, probe.host_auth, probe.handshake
    );

    let options = SessionOptions::new(cwd)
        .with_profile(SessionProfile::Agentic)
        .with_permission_mode(PermissionMode::Interactive)
        .with_approval_handler(Some(Arc::new(TerminalApproval) as Arc<dyn ApprovalHandler>));
    let session: Arc<dyn Session> = Arc::from(hub.open_session(&handle, options).await?);

    let mut stream = Arc::clone(&session).turn_stream(TurnRequest::agentic(prompt));
    let outcome = async move {
        while let Some(frame) = stream.next_frame().await? {
            print_frame(frame);
        }
        stream.finish().await
    }
    .await;
    println!();
    let proof = match session.close().await {
        Ok(proof) => proof,
        Err(close_error) => {
            return Err(std::io::Error::other(match outcome {
                Ok(_) => format!("close failed: {close_error}"),
                Err(turn_error) => {
                    format!("turn failed: {turn_error}; close failed: {close_error}")
                }
            })
            .into());
        }
    };
    println!(
        "closed: class={:?} reason={:?} tree_exit={:?} cleanup={:?}",
        proof.class(),
        proof.reason,
        proof.tree_exit,
        proof.cleanup
    );
    let outcome = outcome?;
    println!("outcome: stop={:?} usage={:?}", outcome.stop, outcome.usage);
    Ok(())
}
