//! Deterministic ACP agent peer fixture driven by `FIXTURE_PLAN`.

use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Stdio as ProcStdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::v1::schema::{
    AgentCapabilities, CancelNotification, Content, ContentBlock, ContentChunk, Cost, Diff,
    InitializeRequest, InitializeResponse, LoadSessionRequest, LoadSessionResponse,
    McpCapabilities, NewSessionRequest, NewSessionResponse, PermissionOption, PermissionOptionKind,
    Plan as AcpPlan, PlanEntry, PlanEntryPriority, PlanEntryStatus, PromptCapabilities,
    PromptRequest, PromptResponse, RequestPermissionOutcome, RequestPermissionRequest,
    ResumeSessionRequest, ResumeSessionResponse, SessionCapabilities, SessionConfigOption,
    SessionConfigOptionCategory, SessionConfigSelectOption, SessionId, SessionNotification,
    SessionResumeCapabilities, SessionSystemPromptCapabilities, SessionUpdate,
    SetSessionConfigOptionRequest, SetSessionConfigOptionResponse, StopReason, Terminal,
    TextContent, ToolCallContent, ToolCallStatus as AcpToolCallStatus, ToolCallUpdate,
    ToolCallUpdateFields, UsageUpdate,
};
use agent_client_protocol::{Agent, Client, Result, Stdio};

#[derive(Clone, Copy, Debug)]
enum Plan {
    Echo {
        frames: usize,
        bytes: usize,
    },
    Stream,
    Permission {
        allow_once: bool,
        allow_always: bool,
    },
    Hang {
        ignore_cancel: bool,
    },
    Slow {
        seconds: u64,
    },
    Child {
        seconds: u64,
    },
    Silent,
    DelayInit {
        millis: u64,
    },
    DelayNew {
        millis: u64,
    },
    StallInit,
    Version {
        version: u16,
    },
    Malformed,
    Eof,
    LoadSession,
    OversizedLine,
    PaddedInit {
        bytes: usize,
    },
    Rich,
    PromptError,
}

#[derive(Clone, Copy, Default)]
struct Advertised {
    load_session: bool,
    resume_session: bool,
    http: bool,
    sse: bool,
    reject_load: bool,
    reject_resume: bool,
    reject_new: bool,
    model_config: bool,
    thought_config: bool,
    reject_thought: bool,
    system_prompt: bool,
    image: bool,
}

fn session_config_options(
    current_model: &str,
    current_thought: &str,
    advertised: Advertised,
) -> Vec<SessionConfigOption> {
    let mut options = vec![
        SessionConfigOption::select(
            "model-sel",
            "Model",
            current_model.to_owned(),
            vec![
                SessionConfigSelectOption::new("fixture-model-a", "Model A"),
                SessionConfigSelectOption::new("fixture-model-b", "Model B"),
            ],
        )
        .category(SessionConfigOptionCategory::Model),
    ];
    if advertised.thought_config {
        options.push(
            SessionConfigOption::select(
                "thought-sel",
                "Thought level",
                current_thought.to_owned(),
                vec![
                    SessionConfigSelectOption::new("off", "Off"),
                    SessionConfigSelectOption::new("none", "None"),
                    SessionConfigSelectOption::new("low", "Low"),
                    SessionConfigSelectOption::new("medium", "Medium"),
                    SessionConfigSelectOption::new("high", "High"),
                ],
            )
            .category(SessionConfigOptionCategory::ThoughtLevel),
        );
    }
    options
}

fn parse_plan() -> std::result::Result<(Plan, bool, Advertised), String> {
    let raw = std::env::var("FIXTURE_PLAN").unwrap_or_else(|_| "echo 3 8".to_owned());
    let ignore_term = raw.split_whitespace().any(|token| token == "ignore-term");
    let tokens: Vec<&str> = raw
        .split_whitespace()
        .filter(|token| *token != "ignore-term")
        .collect();
    let mut advertised = Advertised::default();
    let plan = if tokens.is_empty() {
        Plan::Echo {
            frames: 1,
            bytes: 8,
        }
    } else {
        match tokens[0] {
            "caps" => {
                advertised.load_session = tokens.contains(&"load-session");
                advertised.resume_session = tokens.contains(&"resume-cap");
                advertised.http = tokens.contains(&"http");
                advertised.sse = tokens.contains(&"sse");
                advertised.reject_load = tokens.contains(&"reject-load");
                advertised.reject_resume = tokens.contains(&"reject-resume");
                advertised.reject_new = tokens.contains(&"reject-new");
                advertised.model_config = tokens.contains(&"model-config");
                advertised.thought_config = tokens.contains(&"thought-config");
                advertised.reject_thought = tokens.contains(&"reject-thought-config");
                advertised.system_prompt = tokens.contains(&"system-prompt");
                advertised.image = tokens.contains(&"image");
                Plan::Echo {
                    frames: 1,
                    bytes: 8,
                }
            }
            "echo" => Plan::Echo {
                frames: tokens
                    .get(1)
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(3),
                bytes: tokens
                    .get(2)
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(8),
            },
            "stream" => Plan::Stream,
            "rich" => Plan::Rich,
            "prompt-error" => Plan::PromptError,
            "permission" => Plan::Permission {
                allow_once: true,
                allow_always: false,
            },
            "permission-allow-always-only" => Plan::Permission {
                allow_once: false,
                allow_always: true,
            },
            "permission-with-always" => Plan::Permission {
                allow_once: true,
                allow_always: true,
            },
            "silent" => Plan::Silent,
            "delay-init" => Plan::DelayInit {
                millis: tokens
                    .get(1)
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(1000),
            },
            "delay-new" => Plan::DelayNew {
                millis: tokens
                    .get(1)
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(1000),
            },
            "stall-init" => Plan::StallInit,
            "version" => Plan::Version {
                version: tokens
                    .get(1)
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(2),
            },
            "malformed" => Plan::Malformed,
            "eof" => Plan::Eof,
            "load-session" => {
                advertised.load_session = true;
                Plan::LoadSession
            }
            "oversized-line" => Plan::OversizedLine,
            "padded-init" => Plan::PaddedInit {
                bytes: tokens
                    .get(1)
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(900_000),
            },
            "hang" => Plan::Hang {
                ignore_cancel: false,
            },
            "hang-ignore-cancel" => Plan::Hang {
                ignore_cancel: true,
            },
            "slow" => Plan::Slow {
                seconds: tokens
                    .get(1)
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(45),
            },
            "child" => Plan::Child {
                seconds: tokens
                    .get(1)
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(30),
            },
            "ignore-term" => Plan::Echo {
                frames: 1,
                bytes: 8,
            },
            other => return Err(format!("unknown FIXTURE_PLAN `{other}`")),
        }
    };
    Ok((plan, ignore_term, advertised))
}

#[cfg(unix)]
fn ignore_sigterm() {
    unsafe extern "C" {
        fn signal(signum: i32, handler: *const u8) -> *const u8;
    }
    const SIGTERM: i32 = 15;
    // SIG_IGN is the integer value 1 cast to a signal handler pointer.
    unsafe {
        signal(SIGTERM, std::ptr::dangling::<u8>());
    }
}

#[cfg(not(unix))]
fn ignore_sigterm() {}

fn record_request(path: &Option<PathBuf>, method: &str, params: &impl serde::Serialize) {
    let Some(path) = path else {
        return;
    };
    let Ok(params) = serde_json::to_value(params) else {
        return;
    };
    let line = serde_json::json!({"method": method, "params": params});
    record_line(path, &line.to_string());
}

fn record_line(path: &PathBuf, line: &str) {
    let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) else {
        return;
    };
    let _ = writeln!(file, "{line}");
}

fn init_pid_file() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os("FIXTURE_PID_FILE")?);
    let _ = fs::write(&path, format!("leader={}\n", std::process::id()));
    Some(path)
}

struct State {
    plan: Plan,
    pending: Mutex<Option<agent_client_protocol::v1::Responder<PromptResponse>>>,
    pid_file: Option<PathBuf>,
    prompts_file: Option<PathBuf>,
    permissions_file: Option<PathBuf>,
}

fn first_initialize_id() -> String {
    use std::io::BufRead as _;
    let mut line = String::new();
    let _ = std::io::stdin().lock().read_line(&mut line);
    line.find("\"id\":")
        .map(|index| {
            let rest = line[index + 5..].trim_start();
            if let Some(stripped) = rest.strip_prefix('"') {
                stripped
                    .split_once('"')
                    .map(|(value, _)| format!("\"{value}\""))
                    .unwrap_or_else(|| "null".to_owned())
            } else {
                rest.split([',', '}'])
                    .next()
                    .unwrap_or("null")
                    .trim()
                    .to_owned()
            }
        })
        .unwrap_or_else(|| "null".to_owned())
}

fn echo_text(index: usize, bytes: usize) -> String {
    let mut text = format!("f{index}:");
    if text.len() >= bytes {
        text.truncate(bytes);
    } else {
        while text.len() < bytes {
            text.push('x');
        }
    }
    text
}

fn send_text(cx: &ConnectionTo<Client>, session_id: &SessionId, text: String) -> Result<()> {
    cx.send_notification(SessionNotification::new(
        session_id.clone(),
        SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(TextContent::new(
            text,
        )))),
    ))
}

fn handle_prompt(
    prompt: PromptRequest,
    responder: agent_client_protocol::v1::Responder<PromptResponse>,
    cx: ConnectionTo<Client>,
    state: Arc<State>,
) -> Result<()> {
    record_request(&state.prompts_file, "session/prompt", &prompt);
    let session_id = prompt.session_id.clone();
    match state.plan {
        Plan::Echo { frames, bytes } => {
            for index in 0..frames {
                send_text(&cx, &session_id, echo_text(index, bytes))?;
            }
            responder.respond(PromptResponse::new(StopReason::EndTurn))?;
            Ok(())
        }
        Plan::Stream => {
            for update in [
                SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                    TextContent::new("first".to_owned()),
                ))),
                SessionUpdate::AgentThoughtChunk(ContentChunk::new(ContentBlock::Text(
                    TextContent::new("thought".to_owned()),
                ))),
                SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                    TextContent::new("second".to_owned()),
                ))),
            ] {
                cx.send_notification(SessionNotification::new(session_id.clone(), update))?;
            }
            responder.respond(PromptResponse::new(StopReason::EndTurn))?;
            Ok(())
        }
        Plan::Permission {
            allow_once,
            allow_always,
        } => {
            cx.clone().spawn(async move {
                let mut fields = ToolCallUpdateFields::default();
                fields.title = Some("Run the fixture tool".to_owned());
                fields.name = Some("fixture.tool".to_owned());
                let mut options = vec![PermissionOption::new(
                    "deny-once",
                    "Deny",
                    PermissionOptionKind::RejectOnce,
                )];
                if allow_once {
                    options.push(PermissionOption::new(
                        "allow-once",
                        "Allow once",
                        PermissionOptionKind::AllowOnce,
                    ));
                }
                if allow_always {
                    options.push(PermissionOption::new(
                        "allow-always",
                        "Allow always",
                        PermissionOptionKind::AllowAlways,
                    ));
                }
                let request = RequestPermissionRequest::new(
                    session_id,
                    ToolCallUpdate::new("fixture-call-1", fields),
                    options,
                );
                let selected = match cx.send_request(request).block_task().await {
                    Ok(response) => match response.outcome {
                        RequestPermissionOutcome::Selected(selected) => {
                            Some(selected.option_id.0.as_ref().to_owned())
                        }
                        _ => None,
                    },
                    Err(_) => None,
                };
                if let Some(path) = &state.permissions_file {
                    record_line(path, &format!("selected={}", selected.as_deref().unwrap_or("cancelled")));
                }
                let stop = match selected.as_deref() {
                    Some("allow-once") if allow_once => StopReason::EndTurn,
                    Some("allow-always") if allow_always => StopReason::EndTurn,
                    _ => StopReason::Cancelled,
                };
                responder.respond(PromptResponse::new(stop))?;
                Ok(())
            })?;
            Ok(())
        }
        Plan::Rich => {
            let plan = AcpPlan::new(vec![
                PlanEntry::new("inspect", PlanEntryPriority::High, PlanEntryStatus::Pending),
                PlanEntry::new("fix", PlanEntryPriority::Medium, PlanEntryStatus::InProgress),
            ]);
            cx.send_notification(SessionNotification::new(
                session_id.clone(),
                SessionUpdate::Plan(plan),
            ))?;
            let mut started = ToolCallUpdateFields::default();
            started.status = Some(AcpToolCallStatus::InProgress);
            cx.send_notification(SessionNotification::new(
                session_id.clone(),
                SessionUpdate::ToolCallUpdate(ToolCallUpdate::new("call-1", started)),
            ))?;
            let mut completed = ToolCallUpdateFields::default();
            completed.status = Some(AcpToolCallStatus::Completed);
            completed.content = Some(vec![
                ToolCallContent::Diff(Diff::new("/tmp/fixture.rs", "new line").old_text("old line")),
                ToolCallContent::Content(Content::new(ContentBlock::Text(TextContent::new(
                    "done",
                )))),
            ]);
            completed.raw_output = Some(serde_json::json!({"exitCode": 0}));
            cx.send_notification(SessionNotification::new(
                session_id.clone(),
                SessionUpdate::ToolCallUpdate(ToolCallUpdate::new("call-1", completed)),
            ))?;
            let mut failed = ToolCallUpdateFields::default();
            failed.status = Some(AcpToolCallStatus::Failed);
            failed.content = Some(vec![ToolCallContent::Terminal(Terminal::new("term-1"))]);
            cx.send_notification(SessionNotification::new(
                session_id.clone(),
                SessionUpdate::ToolCallUpdate(ToolCallUpdate::new("call-2", failed)),
            ))?;
            let usage = UsageUpdate::new(1200, 8192).cost(Cost::new(0.25, "USD"));
            cx.send_notification(SessionNotification::new(
                session_id.clone(),
                SessionUpdate::UsageUpdate(usage),
            ))?;
            responder.respond(PromptResponse::new(StopReason::EndTurn))?;
            Ok(())
        }
        Plan::PromptError => responder.respond_with_internal_error(
            "429 Too Many Requests: rate limit exceeded for API_KEY=sk-live-secret path=/Users/private/.config"
                .to_owned(),
        ),
        Plan::Hang { .. } => {
            *state.pending.lock().expect("pending lock") = Some(responder);
            Ok(())
        }
        Plan::Silent => Ok(()),
        Plan::Slow { seconds } => {
            *state.pending.lock().expect("pending lock") = Some(responder);
            let slow_state = Arc::clone(&state);
            cx.clone().spawn(async move {
                tokio::time::sleep(Duration::from_secs(seconds)).await;
                let Some(responder) = slow_state.pending.lock().expect("pending lock").take()
                else {
                    return Ok(());
                };
                send_text(&cx, &session_id, echo_text(0, 11))?;
                responder.respond(PromptResponse::new(StopReason::EndTurn))?;
                Ok(())
            })?;
            Ok(())
        }
        Plan::DelayInit { .. }
        | Plan::DelayNew { .. }
        | Plan::StallInit
        | Plan::Version { .. }
        | Plan::Malformed
        | Plan::Eof
        | Plan::LoadSession
        | Plan::OversizedLine
        | Plan::PaddedInit { .. } => {
            responder.respond(PromptResponse::new(StopReason::EndTurn))?;
            Ok(())
        }
        Plan::Child { seconds } => {
            if let Ok(child) = Command::new("/bin/sh")
                .arg("-c")
                .arg(format!("trap '' TERM; exec /bin/sleep {seconds}"))
                .stdin(ProcStdio::null())
                .stdout(ProcStdio::null())
                .stderr(ProcStdio::null())
                .spawn()
                && let Some(path) = &state.pid_file
            {
                record_line(path, &format!("child={}", child.id()));
            }
            send_text(&cx, &session_id, echo_text(0, 8))?;
            responder.respond(PromptResponse::new(StopReason::EndTurn))?;
            Ok(())
        }
    }
}

async fn run() -> Result<()> {
    let (plan, ignore_term, advertised) = match parse_plan() {
        Ok(value) => value,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    if let Some(path) = std::env::var_os("FIXTURE_ENV_FILE") {
        let env: serde_json::Map<String, serde_json::Value> = std::env::vars_os()
            .map(|(key, value)| {
                (
                    key.to_string_lossy().into_owned(),
                    serde_json::Value::String(value.to_string_lossy().into_owned()),
                )
            })
            .collect();
        let _ = fs::write(
            PathBuf::from(path),
            serde_json::Value::Object(env).to_string(),
        );
    }
    if ignore_term {
        ignore_sigterm();
    }
    if matches!(plan, Plan::Silent) {
        init_pid_file();
        std::thread::sleep(Duration::from_secs(60));
    }
    if matches!(plan, Plan::Eof) {
        init_pid_file();
        return Ok(());
    }
    if matches!(plan, Plan::Malformed) {
        use std::io::Write as _;
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(b"not-json\n");
        let _ = out.flush();
        std::thread::sleep(Duration::from_millis(200));
        return Ok(());
    }
    if matches!(plan, Plan::OversizedLine) {
        use std::io::Write as _;
        let id = first_initialize_id();
        let body = format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"protocolVersion\":1,\"agentCapabilities\":{{}}}}}}"
        );
        let pad = 1024 * 1024 + 512 - body.len();
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(body.as_bytes());
        let _ = out.write_all(&vec![b' '; pad]);
        let _ = out.flush();
        std::thread::sleep(Duration::from_secs(8));
        let _ = out.write_all(b"\n");
        let _ = out.flush();
        return Ok(());
    }
    if let Plan::PaddedInit { bytes } = plan {
        use std::io::Write as _;
        let id = first_initialize_id();
        let body = format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"protocolVersion\":1,\"agentCapabilities\":{{}}}}}}"
        );
        let pad = bytes.saturating_sub(body.len());
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(body.as_bytes());
        let _ = out.write_all(&vec![b' '; pad]);
        let _ = out.write_all(b"\n");
        let _ = out.flush();
        std::thread::sleep(Duration::from_secs(2));
        return Ok(());
    }
    if matches!(plan, Plan::StallInit) {
        use std::io::Write as _;
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(b"{\"jsonrpc\":\"2.0\"");
        let _ = out.flush();
        std::thread::sleep(Duration::from_secs(60));
        return Ok(());
    }
    if let Plan::Version { version } = plan {
        use std::io::{BufRead as _, Write as _};
        let mut line = String::new();
        let _ = std::io::stdin().lock().read_line(&mut line);
        let id = line
            .find("\"id\":")
            .map(|index| {
                let rest = line[index + 5..].trim_start();
                if let Some(stripped) = rest.strip_prefix('"') {
                    stripped
                        .split_once('"')
                        .map(|(value, _)| format!("\"{value}\""))
                        .unwrap_or_else(|| "null".to_owned())
                } else {
                    rest.split([',', '}'])
                        .next()
                        .unwrap_or("null")
                        .trim()
                        .to_owned()
                }
            })
            .unwrap_or_else(|| "null".to_owned());
        let mut out = std::io::stdout().lock();
        let _ = writeln!(
            out,
            "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"protocolVersion\":{version},\"agentCapabilities\":{{}}}}}}"
        );
        let _ = out.flush();
        std::thread::sleep(Duration::from_secs(5));
        return Ok(());
    }
    let pid_file = init_pid_file();
    let requests_file = std::env::var_os("FIXTURE_REQUESTS_FILE").map(PathBuf::from);
    let state = Arc::new(State {
        plan,
        pending: Mutex::new(None),
        pid_file,
        prompts_file: std::env::var_os("FIXTURE_PROMPTS_FILE").map(PathBuf::from),
        permissions_file: std::env::var_os("FIXTURE_PERMISSIONS_FILE").map(PathBuf::from),
    });
    let prompt_state = state.clone();
    let cancel_state = state.clone();
    let init_plan = plan;
    let new_plan = plan;
    let new_requests = requests_file.clone();
    let load_requests = requests_file.clone();
    let resume_requests = requests_file.clone();
    let config_requests = requests_file;
    let config_state = Arc::new(Mutex::new((
        "fixture-model-a".to_owned(),
        "medium".to_owned(),
    )));
    let new_config_state = Arc::clone(&config_state);
    let load_config_state = Arc::clone(&config_state);
    let resume_config_state = Arc::clone(&config_state);
    let set_config_state = Arc::clone(&config_state);
    Agent
        .v1()
        .name("agents-hub-acp-fixture")
        .on_receive_request(
            async move |initialize: InitializeRequest, responder, _cx| {
                if let Plan::DelayInit { millis } = init_plan {
                    tokio::time::sleep(Duration::from_millis(millis)).await;
                }
                if let Some(path) = std::env::var_os("FIXTURE_PID_FILE") {
                    let path = PathBuf::from(path);
                    record_line(
                        &path,
                        &format!("initialize_version={}", initialize.protocol_version),
                    );
                    if let Some(info) = initialize.client_info.as_ref() {
                        record_line(
                            &path,
                            &format!("client_info={}@{}", info.name, info.version),
                        );
                    }
                }
                let mut session_caps = SessionCapabilities::new();
                if advertised.resume_session {
                    session_caps = session_caps.resume(SessionResumeCapabilities::new());
                }
                if advertised.system_prompt {
                    session_caps =
                        session_caps.system_prompt(SessionSystemPromptCapabilities::new());
                }
                let capabilities = AgentCapabilities::new()
                    .load_session(advertised.load_session)
                    .session_capabilities(session_caps)
                    .prompt_capabilities(PromptCapabilities::new().image(advertised.image))
                    .mcp_capabilities(
                        McpCapabilities::new()
                            .http(advertised.http)
                            .sse(advertised.sse),
                    );
                responder.respond(
                    InitializeResponse::new(initialize.protocol_version)
                        .agent_capabilities(capabilities),
                )
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |new_session: NewSessionRequest, responder, _cx| {
                if let Plan::DelayNew { millis } = new_plan {
                    tokio::time::sleep(Duration::from_millis(millis)).await;
                }
                record_request(&new_requests, "session/new", &new_session);
                if advertised.reject_new {
                    responder.respond_with_internal_error(format!(
                        "fixture rejects session/new mcp={}",
                        serde_json::to_string(&new_session.mcp_servers).unwrap_or_default()
                    ))
                } else {
                    let mut response = NewSessionResponse::new(SessionId::new("fixture-session"));
                    if advertised.model_config || advertised.thought_config {
                        let (model, thought) =
                            new_config_state.lock().expect("config state").clone();
                        response = response
                            .config_options(session_config_options(&model, &thought, advertised));
                    }
                    responder.respond(response)
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |load_session: LoadSessionRequest, responder, _cx| {
                record_request(&load_requests, "session/load", &load_session);
                if advertised.reject_load {
                    responder.respond_with_internal_error(format!(
                        "fixture rejects session/load session={}",
                        load_session.session_id
                    ))
                } else {
                    let mut response = LoadSessionResponse::new();
                    if advertised.model_config || advertised.thought_config {
                        let (model, thought) =
                            load_config_state.lock().expect("config state").clone();
                        response = response
                            .config_options(session_config_options(&model, &thought, advertised));
                    }
                    responder.respond(response)
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |resume_session: ResumeSessionRequest, responder, _cx| {
                record_request(&resume_requests, "session/resume", &resume_session);
                if advertised.reject_resume {
                    responder.respond_with_internal_error(format!(
                        "fixture rejects session/resume session={}",
                        resume_session.session_id
                    ))
                } else {
                    let mut response = ResumeSessionResponse::new();
                    if advertised.model_config || advertised.thought_config {
                        let (model, thought) =
                            resume_config_state.lock().expect("config state").clone();
                        response = response
                            .config_options(session_config_options(&model, &thought, advertised));
                    }
                    responder.respond(response)
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |set_opt: SetSessionConfigOptionRequest, responder, _cx| {
                record_request(&config_requests, "session/set_config_option", &set_opt);
                if set_opt.config_id.0.as_ref() == "thought-sel" && advertised.reject_thought {
                    responder
                        .respond_with_internal_error("fixture rejects thought level".to_owned())
                } else {
                    {
                        let mut state = set_config_state.lock().expect("config state");
                        let value = set_opt
                            .value
                            .as_value_id()
                            .map(|id| id.0.as_ref())
                            .unwrap_or("");
                        match set_opt.config_id.0.as_ref() {
                            "model-sel" => state.0 = value.to_owned(),
                            "thought-sel" => state.1 = value.to_owned(),
                            _ => {}
                        }
                    }
                    let (model, thought) = set_config_state.lock().expect("config state").clone();
                    responder.respond(SetSessionConfigOptionResponse::new(session_config_options(
                        &model, &thought, advertised,
                    )))
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |prompt: PromptRequest, responder, cx| {
                handle_prompt(prompt, responder, cx, prompt_state.clone())
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_notification(
            async move |_cancel: CancelNotification, _cx| {
                let plan = cancel_state.plan;
                if matches!(
                    plan,
                    Plan::Hang {
                        ignore_cancel: false
                    } | Plan::Slow { .. }
                ) && let Some(responder) =
                    cancel_state.pending.lock().expect("pending lock").take()
                {
                    let _ = responder.respond(PromptResponse::new(StopReason::Cancelled));
                }
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .connect_to(Stdio::new())
        .await
}

fn main() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    if let Err(error) = runtime.block_on(run()) {
        eprintln!("acp-peer-fixture: {error}");
        std::process::exit(1);
    }
}
