//! `run` subcommand: one bounded streamed turn with proven reclaim.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use agents_hub::{
    AbortObservation, AcpAgentSpec, AgentsHub, ApprovalHandler, Cleanup, DiscoveryOptions,
    LeaderExit, ModelSelection, PermissionMode, ProbeEnv, ReclaimClass, ReclaimProof,
    ReclaimReason, Refusal, Refused, RuntimeHandle, RuntimeStatus, Session, SessionOptions,
    SessionProfile, TreeExit, TurnFrame, TurnOutcome, TurnRequest, TurnStream,
};
use serde_json::{Value, json};

use crate::approval::InteractiveApprovalHandler;
use crate::args::RunArgs;
use crate::error::{self, CliError};
use crate::json;
use crate::redact::{FlushedTool, RedactStream, Redactor, ToolStreamMap, redact_text};

/// Maximum wait for a cancelled turn to settle before reclaiming.
const CANCEL_GRACE: Duration = Duration::from_secs(2);

/// Runs one bounded turn against a selected, named or discovered runtime.
pub async fn run(args: RunArgs) -> Result<(), CliError> {
    if args.profile != SessionProfile::Agentic {
        return Err(CliError::usage("run supports only --profile agentic"));
    }
    let cwd = match args.cwd.clone() {
        Some(cwd) => cwd,
        None => std::env::current_dir().unwrap_or_else(|_| std::env::temp_dir()),
    };
    let hub = AgentsHub::new().with_cwd(cwd.clone());
    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);
    let runtime = tokio::select! {
        biased;
        _ = ctrl_c.as_mut() => return Err(interrupted_before_open(&hub, args.json).await),
        runtime = resolve_runtime(&hub, &args) => runtime?,
    };
    let options = session_options(&args, hub.cwd(), &cwd);
    let session = tokio::select! {
        biased;
        _ = ctrl_c.as_mut() => return Err(interrupted_before_open(&hub, args.json).await),
        session = hub.open_session(&runtime, options) => session?,
    };
    let control: Arc<dyn Session> = Arc::from(session);
    let request = TurnRequest::agentic(args.prompt);
    drive_turn(&hub, control, request, args.json, ctrl_c.as_mut()).await
}

async fn interrupted_before_open(hub: &AgentsHub, json_mode: bool) -> CliError {
    let mut renderer = Renderer::new(json_mode);
    match hub.close_all().await {
        Ok(proof) => {
            if let Err(error) = renderer.reclaim(&proof) {
                eprintln!("warning: {}", error.render());
            }
        }
        Err(error) => eprintln!("warning: {}", error::refusal_line(&error)),
    }
    CliError::Cancelled
}

fn session_options(args: &RunArgs, default_cwd: &Path, cwd: &Path) -> SessionOptions {
    let mut options = SessionOptions::new(default_cwd)
        .with_profile(args.profile)
        .with_permission_mode(args.permission)
        .with_cwd(cwd.to_path_buf())
        .with_model(args.model.clone().map(ModelSelection::new))
        .with_reasoning_effort(args.effort.clone());
    if let Some(timeout_ms) = args.timeout_ms {
        options = options.with_timeout(Some(Duration::from_millis(timeout_ms)));
    }
    if args.permission == PermissionMode::Interactive {
        let handler: Arc<dyn ApprovalHandler> = Arc::new(InteractiveApprovalHandler::new());
        options = options.with_approval_handler(Some(handler));
    }
    options
}

async fn resolve_runtime(hub: &AgentsHub, args: &RunArgs) -> Result<RuntimeHandle, CliError> {
    if let Some(program) = &args.acp {
        let id = args.agent.clone().unwrap_or_else(|| "acp".to_owned());
        let spec = AcpAgentSpec::new(id, program.clone()).with_argv(args.acp_args.clone());
        return Ok(hub.register_acp_agent(spec, &ProbeEnv::current()).await?);
    }
    if let Some(agent) = &args.agent {
        let runtime = hub
            .find_runtime_with_options(agent, DiscoveryOptions::new())
            .await?;
        return runtime.ok_or_else(|| {
            CliError::Refused(Refused::new(
                Refusal::NotInstalled,
                "agent runtime was not found or is not verified",
            ))
        });
    }
    let summaries = hub.discover_summary(DiscoveryOptions::new()).await?;
    for summary in summaries {
        if summary.status != RuntimeStatus::Verified {
            continue;
        }
        let Some(runtime) = summary.runtime else {
            continue;
        };
        if hub.supported_profiles(&runtime)?.contains(&args.profile) {
            return Ok(runtime);
        }
    }
    Err(CliError::Refused(Refused::new(
        Refusal::NotInstalled,
        "no verified runtime supports the requested profile",
    )))
}

async fn drive_turn<F>(
    hub: &AgentsHub,
    session: Arc<dyn Session>,
    request: TurnRequest,
    json_mode: bool,
    mut ctrl_c: Pin<&mut F>,
) -> Result<(), CliError>
where
    F: Future<Output = std::io::Result<()>>,
{
    let mut renderer = Renderer::new(json_mode);
    let mut stream = Arc::clone(&session).turn_stream(request);
    let control = stream.session_arc();
    let mut interrupted = false;
    let mut turn_error: Option<Refused> = None;
    let mut output_error: Option<CliError> = None;
    let mut stream_ended = false;
    loop {
        tokio::select! {
            biased;
            _ = ctrl_c.as_mut() => {
                interrupted = true;
                break;
            }
            next = stream.next_frame() => {
                match next {
                    Ok(Some(frame)) => {
                        if let Err(error) = renderer.frame(frame) {
                            output_error = Some(error);
                            break;
                        }
                    }
                    Ok(None) => {
                        stream_ended = true;
                        break;
                    }
                    Err(error) => {
                        turn_error = Some(error);
                        break;
                    }
                }
            }
        }
    }
    if interrupted {
        let (ended, error) =
            cancel_with_grace(&control, &mut stream, &mut renderer, &mut output_error).await;
        stream_ended = ended;
        if turn_error.is_none() {
            turn_error = error;
        }
    }
    let outcome_result: Result<Option<TurnOutcome>, Refused> = if stream_ended {
        stream.finish().await.map(Some)
    } else {
        drop(stream);
        match turn_error {
            Some(error) => Err(error),
            None => Ok(None),
        }
    };
    let mut turn_failure: Option<Refused> = None;
    if interrupted {
        let usage = match &outcome_result {
            Ok(Some(outcome)) => outcome.usage,
            _ => None,
        };
        if let Err(error) = renderer.cancelled_outcome(usage) {
            output_error.get_or_insert(error);
        }
        if let Err(error) = &outcome_result
            && error.code != Refusal::Cancelled
            && error.code != Refusal::Timeout
        {
            eprintln!("warning: {}", error::refusal_line(error));
        }
    } else {
        match outcome_result {
            Ok(Some(outcome)) => {
                if let Err(error) = renderer.outcome(&outcome) {
                    output_error.get_or_insert(error);
                }
            }
            Ok(None) => {
                if let Err(error) = renderer.cancelled_outcome(None) {
                    output_error.get_or_insert(error);
                }
                turn_failure = Some(Refused::new(
                    Refusal::Internal,
                    "turn ended without an outcome",
                ));
            }
            Err(error) => {
                if let Err(output) = renderer.error_outcome(&error) {
                    output_error.get_or_insert(output);
                }
                turn_failure = Some(error);
            }
        }
    }
    if let Err(error) = renderer.finish_text() {
        output_error.get_or_insert(error);
    }

    let close_result = control.close().await;
    let mut reclaim_failure: Option<Refused> = None;
    match close_result {
        Ok(proof) => {
            let class = proof.class();
            if let Err(error) = renderer.reclaim(&proof) {
                output_error.get_or_insert(error);
            }
            match class {
                ReclaimClass::DescendantsAlive => {
                    reclaim_failure = Some(Refused::new(
                        Refusal::DescendantsAlive,
                        "descendant processes survived reclaim",
                    ));
                }
                ReclaimClass::Unverified => {
                    reclaim_failure = Some(Refused::new(
                        Refusal::ReclaimUnverified,
                        "process reclamation could not be proven",
                    ));
                }
                _ => {}
            }
        }
        Err(error) => {
            // The tracker still holds the session; retrying through the hub is the last
            // chance to prove reclaim before reporting the sanitized close refusal.
            reclaim_failure = match hub.close_all().await {
                Ok(proof) => {
                    let class = proof.class();
                    if let Err(error) = renderer.reclaim(&proof) {
                        output_error.get_or_insert(error);
                    }
                    match class {
                        ReclaimClass::DescendantsAlive => Some(Refused::new(
                            Refusal::DescendantsAlive,
                            "descendant processes survived reclaim",
                        )),
                        ReclaimClass::Unverified => Some(Refused::new(
                            Refusal::ReclaimUnverified,
                            "process reclamation could not be proven",
                        )),
                        _ => None,
                    }
                }
                Err(_) => Some(error),
            };
        }
    }

    if let Some(error) = reclaim_failure {
        return Err(error.into());
    }
    if let Some(error) = turn_failure {
        return Err(error.into());
    }
    if interrupted {
        return Err(CliError::Cancelled);
    }
    if let Some(error) = output_error {
        return Err(error);
    }
    Ok(())
}

/// Cancels cooperatively within a bounded grace window and honors a second SIGINT.
async fn cancel_with_grace(
    control: &Arc<dyn Session>,
    stream: &mut TurnStream,
    renderer: &mut Renderer,
    output_error: &mut Option<CliError>,
) -> (bool, Option<Refused>) {
    let cancel = control.cancel();
    tokio::pin!(cancel);
    let deadline = tokio::time::sleep(CANCEL_GRACE);
    tokio::pin!(deadline);
    let second_ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(second_ctrl_c);
    let mut cancel_pending = true;
    loop {
        tokio::select! {
            biased;
            _ = &mut second_ctrl_c => return (false, None),
            _ = &mut deadline => return (false, None),
            result = &mut cancel, if cancel_pending => {
                cancel_pending = false;
                if let Err(error) = result {
                    // Cancellation could not be confirmed; close still reclaims the tree.
                    if error.code != Refusal::Cancelled && error.code != Refusal::Timeout {
                        eprintln!("warning: {}", error::refusal_line(&error));
                    }
                    return (false, None);
                }
            }
            next = stream.next_frame() => {
                match next {
                    Ok(Some(frame)) => {
                        if let Err(error) = renderer.frame(frame) {
                            *output_error = Some(error);
                            return (false, None);
                        }
                    }
                    Ok(None) => return (true, None),
                    Err(error) => return (false, Some(error)),
                }
            }
        }
    }
}

struct Renderer {
    json: bool,
    text_open: bool,
    redactor: Arc<Redactor>,
    text: RedactStream,
    thought: RedactStream,
    tools: ToolStreamMap,
}

impl Renderer {
    fn new(json: bool) -> Self {
        let redactor = Redactor::shared();
        Self {
            json,
            text_open: false,
            text: RedactStream::with_redactor(Arc::clone(&redactor)),
            thought: RedactStream::with_redactor(Arc::clone(&redactor)),
            tools: ToolStreamMap::new(Arc::clone(&redactor)),
            redactor,
        }
    }

    fn frame(&mut self, frame: TurnFrame) -> Result<(), CliError> {
        if self.json {
            let mut value = serde_json::to_value(&frame).map_err(|_| CliError::Output)?;
            let kind = value
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            match kind.as_str() {
                "text" => {
                    let delta = value["delta"].as_str().unwrap_or_default().to_owned();
                    let flushed = self.text.push(&delta);
                    if flushed.is_empty() {
                        return Ok(());
                    }
                    value["delta"] = Value::String(flushed);
                }
                "thought" => {
                    let delta = value["delta"].as_str().unwrap_or_default().to_owned();
                    let flushed = self.thought.push(&delta);
                    if flushed.is_empty() {
                        return Ok(());
                    }
                    value["delta"] = Value::String(flushed);
                }
                "tool_call_update" => {
                    self.flush_text_streams()?;
                    let id = value["id"].as_str().unwrap_or_default().to_owned();
                    let output = value["output"].as_str().unwrap_or_default().to_owned();
                    let diff = value.get("diff").and_then(Value::as_str).map(str::to_owned);
                    let terminal = matches!(
                        value["status"].as_str(),
                        Some("completed" | "failed")
                    );
                    let (evicted, output, diff) =
                        self.tools.push(&id, &output, diff.as_deref(), terminal);
                    for tool in evicted {
                        self.write_tool_flush(tool)?;
                    }
                    value["output"] = Value::String(output);
                    if let Some(diff) = diff {
                        value["diff"] = Value::String(diff);
                    }
                }
                _ => self.flush_text_streams()?,
            }
            if let Value::Object(map) = &mut value {
                map.insert("type".to_owned(), Value::String("frame".to_owned()));
            }
            self.redact_frame_value(&mut value);
            return self.write_json(&value);
        }
        match frame {
            TurnFrame::Text { delta } => {
                let flushed = self.text.push(&delta);
                if flushed.is_empty() {
                    Ok(())
                } else {
                    self.write_text(&flushed)
                }
            }
            TurnFrame::Thought { delta } => {
                let flushed = self.thought.push(&delta);
                if !flushed.is_empty() {
                    eprintln!("[thought] {flushed}");
                }
                Ok(())
            }
            other => {
                self.flush_text_streams()?;
                self.human_frame(other)
            }
        }
    }

    fn human_frame(&mut self, frame: TurnFrame) -> Result<(), CliError> {
        match frame {
            TurnFrame::ToolCall { id, name, .. } => {
                eprintln!("[tool] {} id={}", redact_text(&name), redact_text(&id));
                Ok(())
            }
            TurnFrame::ToolCallUpdate { id, status, .. } => {
                let status = status.map_or("update", |status| match status {
                    agents_hub::ToolCallStatus::Pending => "pending",
                    agents_hub::ToolCallStatus::Running => "running",
                    agents_hub::ToolCallStatus::Completed => "completed",
                    agents_hub::ToolCallStatus::Failed => "failed",
                    _ => "update",
                });
                eprintln!("[tool] id={} status={status}", redact_text(&id));
                Ok(())
            }
            TurnFrame::Status { message } => {
                eprintln!("[status] {}", redact_text(&message));
                Ok(())
            }
            TurnFrame::Plan { text } => {
                eprintln!("[plan] {}", redact_text(&text));
                Ok(())
            }
            TurnFrame::Usage { usage } => {
                let usage = usage.to_usage();
                let mut line = format!(
                    "[usage] input_tokens={} output_tokens={}",
                    usage.input_tokens, usage.output_tokens
                );
                if let Some(tokens) = usage.cache_read_tokens {
                    line.push_str(&format!(" cache_read_tokens={tokens}"));
                }
                if let Some(tokens) = usage.cache_write_tokens {
                    line.push_str(&format!(" cache_write_tokens={tokens}"));
                }
                if let Some(tokens) = usage.reasoning_tokens {
                    line.push_str(&format!(" reasoning_tokens={tokens}"));
                }
                if let Some(cost) = usage.cost_usd {
                    line.push_str(&format!(" cost_usd={cost}"));
                }
                if let Some(used) = usage.context_window_used {
                    line.push_str(&format!(" context_window_used={used}"));
                }
                if let Some(size) = usage.context_window_size {
                    line.push_str(&format!(" context_window_size={size}"));
                }
                eprintln!("{line}");
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn flush_streams(&mut self) -> Result<(), CliError> {
        self.flush_text_streams()?;
        let flushed = self.tools.flush_all();
        if self.json {
            for tool in flushed {
                self.write_tool_flush(tool)?;
            }
        }
        Ok(())
    }

    fn flush_text_streams(&mut self) -> Result<(), CliError> {
        let text = self.text.finish();
        let thought = self.thought.finish();
        if self.json {
            if !text.is_empty() {
                self.write_json(&json!({"type": "frame", "kind": "text", "delta": text}))?;
            }
            if !thought.is_empty() {
                self.write_json(&json!({"type": "frame", "kind": "thought", "delta": thought}))?;
            }
        } else {
            if !text.is_empty() {
                self.write_text(&text)?;
            }
            if !thought.is_empty() {
                eprintln!("[thought] {thought}");
            }
        }
        Ok(())
    }

    fn write_tool_flush(&mut self, tool: FlushedTool) -> Result<(), CliError> {
        let mut value = json!({
            "type": "frame",
            "kind": "tool_call_update",
            "id": tool.id,
            "output": tool.output,
            "status": Value::Null,
            "is_error": Value::Null,
            "exit_code": Value::Null,
            "diff": tool.diff,
        });
        self.redact_frame_value(&mut value);
        self.write_json(&value)
    }

    fn redact_frame_value(&self, value: &mut Value) {
        let Some(map) = value.as_object_mut() else {
            return;
        };
        for (key, field) in map.iter_mut() {
            match key.as_str() {
                "type" | "kind" | "status" | "stop" | "is_error" | "exit_code" | "usage"
                | "class" | "reason" | "leader" | "tree" | "abort" | "cleanup" | "delta"
                | "output" | "diff" => {}
                _ => self.redactor.json(field),
            }
        }
    }

    fn write_text(&mut self, delta: &str) -> Result<(), CliError> {
        json::write_fragment(delta)?;
        if !delta.is_empty() {
            self.text_open = !delta.ends_with('\n');
        }
        Ok(())
    }

    fn finish_text(&mut self) -> Result<(), CliError> {
        self.flush_streams()?;
        if self.text_open && !self.json {
            self.text_open = false;
            json::write_line("")?;
        }
        Ok(())
    }

    fn outcome(&mut self, outcome: &TurnOutcome) -> Result<(), CliError> {
        self.flush_streams()?;
        if self.json {
            self.write_json(&json!({
                "type": "outcome",
                "status": "ok",
                "stop": outcome.stop,
                "usage": outcome.usage,
            }))
        } else {
            eprintln!("outcome: stop={}", stop_literal(outcome.stop));
            Ok(())
        }
    }

    fn cancelled_outcome(&mut self, usage: Option<agents_hub::Usage>) -> Result<(), CliError> {
        self.flush_streams()?;
        if self.json {
            self.write_json(&json!({
                "type": "outcome",
                "status": "cancelled",
                "stop": "cancelled",
                "usage": usage,
            }))
        } else {
            eprintln!("outcome: cancelled");
            Ok(())
        }
    }

    fn error_outcome(&mut self, error: &Refused) -> Result<(), CliError> {
        self.flush_streams()?;
        if self.json {
            self.write_json(&json!({
                "type": "outcome",
                "status": "error",
                "error": error::refusal_json(error),
            }))
        } else {
            Ok(())
        }
    }

    fn reclaim(&mut self, proof: &ReclaimProof) -> Result<(), CliError> {
        self.flush_streams()?;
        if self.json {
            return self.write_json(&reclaim_value(proof));
        }
        json::write_line(&format!(
            "reclaim: class={} reason={} leader={} tree={} abort={} cleanup={}",
            class_literal(proof.class()),
            reason_literal(proof.reason),
            leader_literal(proof.leader_exit),
            tree_literal(&proof.tree_exit),
            abort_literal(proof.abort),
            cleanup_literal(&proof.cleanup),
        ))
    }

    fn write_json(&mut self, value: &Value) -> Result<(), CliError> {
        let text = serde_json::to_string(value).map_err(|_| CliError::Output)?;
        json::write_line(&text)
    }
}

fn reclaim_value(proof: &ReclaimProof) -> Value {
    json!({
        "type": "reclaim",
        "class": class_literal(proof.class()),
        "reason": reason_literal(proof.reason),
        "leader": leader_literal(proof.leader_exit),
        "tree": tree_literal(&proof.tree_exit),
        "abort": abort_literal(proof.abort),
        "cleanup": cleanup_literal(&proof.cleanup),
    })
}

fn class_literal(class: ReclaimClass) -> &'static str {
    match class {
        ReclaimClass::Reclaimed => "reclaimed",
        ReclaimClass::Cancelled => "cancelled",
        ReclaimClass::Timeout => "timeout",
        ReclaimClass::DescendantsAlive => "descendants_alive",
        ReclaimClass::Unverified => "unverified",
        _ => "unknown",
    }
}

fn reason_literal(reason: ReclaimReason) -> &'static str {
    match reason {
        ReclaimReason::Cancelled => "cancelled",
        ReclaimReason::Timeout => "timeout",
        ReclaimReason::Shutdown => "shutdown",
        _ => "unknown",
    }
}

fn leader_literal(leader: LeaderExit) -> &'static str {
    match leader {
        LeaderExit::NotObserved => "not_observed",
        LeaderExit::Exited => "exited",
        LeaderExit::Gone => "gone",
        _ => "unknown",
    }
}

fn tree_literal(tree: &TreeExit) -> &'static str {
    match tree {
        TreeExit::Gone => "gone",
        TreeExit::ZombiesOnly => "zombies_only",
        TreeExit::Alive { .. } => "alive",
        TreeExit::Unverified => "unverified",
        _ => "unknown",
    }
}

fn abort_literal(abort: AbortObservation) -> &'static str {
    match abort {
        AbortObservation::NotRequested => "not_requested",
        AbortObservation::Requested => "requested",
        _ => "unknown",
    }
}

fn cleanup_literal(cleanup: &Cleanup) -> &'static str {
    match cleanup {
        Cleanup::Done { .. } => "done",
        Cleanup::Failed { .. } => "failed",
        Cleanup::NotNeeded => "not_needed",
        _ => "unknown",
    }
}

fn stop_literal(stop: agents_hub::StopReason) -> &'static str {
    match stop {
        agents_hub::StopReason::EndTurn => "end_turn",
        agents_hub::StopReason::MaxTurns => "max_turns",
        agents_hub::StopReason::Cancelled => "cancelled",
        _ => "unknown",
    }
}
