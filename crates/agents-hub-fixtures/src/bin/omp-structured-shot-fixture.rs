//! Deterministic fixture for the isolated omp StructuredShot headless driver.
//!
//! Every observation is written below the caller-owned fixture cwd. The fixture
//! never writes to `HOME`, reads credentials, or contacts a provider.

use std::env;
use std::error::Error;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process;
use std::thread;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::process::{Child, Command, Stdio};

use serde_json::{Map, Value, json};

const RAW_ENV_CANARY: &str = "raw-env-canary";
const RAW_STDERR_CANARY: &str = "raw-stderr-canary";
const RAW_TEXT_CANARY: &str = "raw-host-text-canary";

#[cfg(not(unix))]
fn main() {}

#[cfg(unix)]
fn main() {
    let code = run().unwrap_or_else(|error| {
        eprintln!("omp structured shot fixture failed: {error}");
        1
    });
    process::exit(code);
}

fn run() -> Result<i32, Box<dyn Error>> {
    let args: Vec<String> = env::args().collect();
    let cwd = env::current_dir()?;
    let scenario = fs::read_to_string(cwd.join("fixture-scenario"))?
        .trim()
        .to_owned();

    write_json(&cwd.join("fixture-args.json"), &json!(args))?;
    let env_map = env::vars_os()
        .map(|(key, value)| {
            (
                key.to_string_lossy().into_owned(),
                Value::String(value.to_string_lossy().into_owned()),
            )
        })
        .collect::<Map<String, Value>>();
    write_json(&cwd.join("fixture-env.json"), &Value::Object(env_map))?;

    let schema_path = schema_path(&args)?;
    let schema_metadata = fs::metadata(&schema_path)?;
    let schema_text = fs::read_to_string(&schema_path)?;
    let schema: Value = serde_json::from_str(&schema_text)?;
    let guard = schema_path
        .parent()
        .ok_or_else(|| invalid_data("schema path has no parent"))?;
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| invalid_data("HOME is missing"))?;
    let home_metadata = fs::metadata(&home)?;
    let overlay_path = optional_flag(&args, "--config").map(PathBuf::from);
    let (overlay_mode, overlay_content, overlay_in_guard) = match &overlay_path {
        Some(path) => (
            Some(mode(&fs::metadata(path)?)),
            Some(fs::read_to_string(path)?),
            path.starts_with(guard),
        ),
        None => (None, None, false),
    };
    let model_arg = optional_flag(&args, "--model").map(str::to_owned);
    write_json(
        &cwd.join("fixture-schema-observation.json"),
        &json!({
            "cwd": cwd.to_string_lossy().into_owned(),
            "schema_path": schema_path.to_string_lossy().into_owned(),
            "schema": schema,
            "file_mode": mode(&schema_metadata),
            "directory_mode": mode(&guard.metadata()?),
            "overlay_path": overlay_path.as_ref().map(|p| p.to_string_lossy().into_owned()),
            "overlay_mode": overlay_mode,
            "overlay_content": overlay_content,
            "overlay_in_guard": overlay_in_guard,
            "model_arg": model_arg,
            "home": home.to_string_lossy().into_owned(),
            "home_mode": mode(&home_metadata),
            "home_in_guard": home.starts_with(guard),
        }),
    )?;

    #[cfg(unix)]
    let _child = if scenario == "hang" {
        Some(spawn_descendant()?)
    } else {
        None
    };
    #[cfg(not(unix))]
    let _child: Option<()> = None;
    let mut pids = vec![process::id()];
    #[cfg(unix)]
    if let Some(child) = _child.as_ref() {
        pids.push(child.id());
    }
    fs::write(
        cwd.join("fixture-pids"),
        format!(
            "{}\n",
            pids.iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        ),
    )?;

    let mut prompt = Vec::new();
    io::stdin().read_to_end(&mut prompt)?;
    fs::write(cwd.join("fixture-stdin.bin"), &prompt)?;
    fs::write(cwd.join("fixture-stdin-eof"), b"")?;

    let mut transcript = OpenOptions::new()
        .create(true)
        .append(true)
        .open(cwd.join("fixture-stdout.ndjson"))?;
    emit(
        &mut transcript,
        &json!({
            "type": "session",
            "version": 3,
            "id": "fixture-session",
            "timestamp": "2026-01-01T00:00:00.000Z",
            "cwd": cwd.to_string_lossy().into_owned(),
            "hostPath": cwd.to_string_lossy().into_owned(),
            "argv": &args,
            "pid": process::id(),
            "env": {
                "HOME": home.to_string_lossy().into_owned(),
                "PATH": env::var_os("PATH").map(|value| value.to_string_lossy().into_owned()),
                "RAW_SECRET": RAW_ENV_CANARY,
            },
        }),
    )?;

    match scenario.as_str() {
        "success" => {
            emit_raw(&mut transcript, &cwd, &args, &home)?;
            emit(
                &mut transcript,
                &json!({
                    "type": "message_update",
                    "assistantMessageEvent": {
                        "type": "text_delta",
                        "delta": RAW_TEXT_CANARY,
                    },
                }),
            )?;
            emit(
                &mut transcript,
                &json!({
                    "type": "tool_execution_end",
                    "toolName": "read",
                    "isError": false,
                    "result": {"details": {"ignored": "non-yield"}},
                }),
            )?;
            emit(
                &mut transcript,
                &json!({
                    "type": "tool_execution_end",
                    "toolName": "yield",
                    "isError": true,
                    "result": {"details": {"status": "aborted"}},
                }),
            )?;
            emit(
                &mut transcript,
                &json!({
                    "type": "tool_execution_end",
                    "toolName": "yield",
                    "isError": false,
                    "result": {"details": {"status": "success", "data": {"ignored": "decoy-yield"}}},
                }),
            )?;
            emit(
                &mut transcript,
                &json!({
                    "type": "tool_execution_end",
                    "toolName": "yield",
                    "isError": false,
                    "result": {"details": {"status": "success", "data": yielded()}},
                }),
            )?;
            emit(
                &mut transcript,
                &json!({"type": "agent_end", "messages": []}),
            )?;
            finish(&cwd, 0)
        }
        "envelope-success" => {
            emit_raw(&mut transcript, &cwd, &args, &home)?;
            emit(&mut transcript, &json!({"type": "agent_start"}))?;
            emit(
                &mut transcript,
                &json!({
                    "type": "tool_execution_end",
                    "toolName": "yield",
                    "isError": false,
                    "result": {"details": {"status": "success", "data": yielded()}},
                }),
            )?;
            emit(
                &mut transcript,
                &json!({"type": "agent_end", "messages": []}),
            )?;
            finish(&cwd, 0)
        }
        "envelope-approved" | "envelope-nested-success" | "envelope-extra-sibling" => {
            let payload = match scenario.as_str() {
                "envelope-approved" => json!({"status": "approved"}),
                "envelope-nested-success" => json!({"status": "success", "data": 1}),
                "envelope-extra-sibling" => yielded(),
                _ => unreachable!(),
            };
            let mut details = json!({"status": "success", "data": payload});
            if scenario == "envelope-extra-sibling" {
                details["extra"] = json!(true);
            }
            emit_raw(&mut transcript, &cwd, &args, &home)?;
            emit(&mut transcript, &json!({"type": "agent_start"}))?;
            emit(
                &mut transcript,
                &json!({
                    "type": "tool_execution_end",
                    "toolName": "yield",
                    "isError": false,
                    "result": {"details": details},
                }),
            )?;
            emit(
                &mut transcript,
                &json!({"type": "agent_end", "messages": []}),
            )?;
            finish(&cwd, 0)
        }
        "envelope-aborted" => {
            emit_raw(&mut transcript, &cwd, &args, &home)?;
            emit(&mut transcript, &json!({"type": "agent_start"}))?;
            emit(
                &mut transcript,
                &json!({
                    "type": "tool_execution_end",
                    "toolName": "yield",
                    "isError": false,
                    "result": {"details": {"status": "aborted", "error": "boom"}},
                }),
            )?;
            emit(
                &mut transcript,
                &json!({"type": "agent_end", "messages": []}),
            )?;
            finish(&cwd, 0)
        }
        "multi-agent-end" => {
            emit_raw(&mut transcript, &cwd, &args, &home)?;
            emit(&mut transcript, &json!({"type": "agent_start"}))?;
            emit(
                &mut transcript,
                &json!({"type": "agent_end", "messages": []}),
            )?;
            emit(&mut transcript, &json!({"type": "agent_start"}))?;
            emit(
                &mut transcript,
                &json!({
                    "type": "tool_execution_end",
                    "toolName": "yield",
                    "isError": false,
                    "result": {"details": {"status": "success", "data": yielded()}},
                }),
            )?;
            emit(
                &mut transcript,
                &json!({"type": "agent_end", "messages": []}),
            )?;
            finish(&cwd, 0)
        }
        "auth-error-stderr" => {
            emit_raw(&mut transcript, &cwd, &args, &home)?;
            eprintln!(
                "401 Unauthorized: Bearer test-bearer-token-0000 OPENAI_API_KEY=sk-test-not-real-0000 {}/.omp/logs/debug.log {RAW_STDERR_CANARY}",
                home.display()
            );
            finish(&cwd, 1)
        }
        "rate-limit-stderr" => {
            emit_raw(&mut transcript, &cwd, &args, &home)?;
            eprintln!(
                "429 Too Many Requests: rate limit exceeded API_KEY=sk-test-not-real-0000 {RAW_STDERR_CANARY}"
            );
            finish(&cwd, 1)
        }
        "missing-yield" => {
            emit_raw(&mut transcript, &cwd, &args, &home)?;
            emit(
                &mut transcript,
                &json!({
                    "type": "tool_execution_end",
                    "toolName": "yield",
                    "isError": true,
                    "result": {"details": {"status": "aborted"}},
                }),
            )?;
            emit(
                &mut transcript,
                &json!({"type": "agent_end", "messages": []}),
            )?;
            finish(&cwd, 4)
        }
        "exit-four-with-valid-yield" => {
            emit_raw(&mut transcript, &cwd, &args, &home)?;
            emit(
                &mut transcript,
                &json!({
                    "type": "tool_execution_end",
                    "toolName": "yield",
                    "isError": false,
                    "result": {"details": {"status": "success", "data": yielded()}},
                }),
            )?;
            emit(
                &mut transcript,
                &json!({"type": "agent_end", "messages": []}),
            )?;
            finish(&cwd, 4)
        }
        "invalid-schema" => {
            emit_raw(&mut transcript, &cwd, &args, &home)?;
            emit_error(&mut transcript, &cwd, &args, &home, &schema_path)?;
            eprintln!(
                "invalid schema {} {RAW_STDERR_CANARY}",
                schema_path.display()
            );
            finish(&cwd, 2)
        }
        "request-error" => {
            emit_raw(&mut transcript, &cwd, &args, &home)?;
            emit_error(&mut transcript, &cwd, &args, &home, &schema_path)?;
            eprintln!(
                "request failed {} {RAW_STDERR_CANARY}",
                schema_path.display()
            );
            finish(&cwd, 1)
        }
        "cost-cap" => {
            emit_raw(&mut transcript, &cwd, &args, &home)?;
            emit_error(&mut transcript, &cwd, &args, &home, &schema_path)?;
            eprintln!(
                "cost cap reached {} {RAW_STDERR_CANARY}",
                schema_path.display()
            );
            finish(&cwd, 3)
        }
        "hang" => {
            emit_raw(&mut transcript, &cwd, &args, &home)?;
            fs::write(cwd.join("fixture-ready"), b"ready")?;
            hang()
        }
        other => Err(invalid_data(format!("unknown fixture scenario: {other}")).into()),
    }
}

fn yielded() -> Value {
    json!({
        "answer": 42,
        "nested": {"ok": true},
        "items": ["alpha", 3, true],
    })
}

fn optional_flag<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let index = args.iter().position(|arg| arg == flag)?;
    args.get(index + 1).map(String::as_str)
}

fn schema_path(args: &[String]) -> Result<PathBuf, io::Error> {
    optional_flag(args, "--output-schema")
        .map(PathBuf::from)
        .ok_or_else(|| invalid_data("--output-schema is missing or has no value"))
}

#[cfg(unix)]
fn spawn_descendant() -> io::Result<Child> {
    Command::new("/bin/sleep")
        .arg("30")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

fn emit_raw(
    transcript: &mut impl Write,
    cwd: &Path,
    args: &[String],
    home: &Path,
) -> io::Result<()> {
    emit(
        transcript,
        &json!({
            "type": "host_raw",
            "cwd": cwd.to_string_lossy().into_owned(),
            "argv": args,
            "pid": process::id(),
            "env": {
                "HOME": home.to_string_lossy().into_owned(),
                "PATH": env::var_os("PATH").map(|value| value.to_string_lossy().into_owned()),
                "RAW_SECRET": RAW_ENV_CANARY,
            },
            "stderr": RAW_STDERR_CANARY,
        }),
    )
}

fn emit_error(
    transcript: &mut impl Write,
    cwd: &Path,
    args: &[String],
    home: &Path,
    schema_path: &Path,
) -> io::Result<()> {
    emit(
        transcript,
        &json!({
            "type": "error",
            "message": format!(
                "{RAW_STDERR_CANARY} {} {} {} {}",
                cwd.display(),
                schema_path.display(),
                home.display(),
                process::id(),
            ),
            "argv": args,
        }),
    )
}

fn emit(transcript: &mut impl Write, value: &Value) -> io::Result<()> {
    let line = value.to_string();
    transcript.write_all(line.as_bytes())?;
    transcript.write_all(b"\n")?;
    transcript.flush()?;
    let stdout = io::stdout();
    let mut stdout = stdout.lock();
    stdout.write_all(line.as_bytes())?;
    stdout.write_all(b"\n")?;
    stdout.flush()
}

fn finish(cwd: &Path, code: i32) -> Result<i32, Box<dyn Error>> {
    fs::write(cwd.join("fixture-exit-code"), code.to_string())?;
    Ok(code)
}

fn write_json(path: &Path, value: &Value) -> Result<(), Box<dyn Error>> {
    fs::write(path, serde_json::to_vec(value)?)?;
    Ok(())
}

#[cfg(unix)]
fn mode(metadata: &fs::Metadata) -> u32 {
    metadata.permissions().mode() & 0o777
}

#[cfg(not(unix))]
fn mode(_metadata: &fs::Metadata) -> u32 {
    0
}

fn invalid_data(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn hang() -> ! {
    loop {
        thread::park();
    }
}
