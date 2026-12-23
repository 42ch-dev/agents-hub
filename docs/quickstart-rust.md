# Quickstart: Rust (`agents-hub`)

This guide shows you how to run an agentic turn with `agents-hub` and then adapt discovery, profiles, permission modes, model selection, MCP servers, and custom ACP agents.

## Run your first agentic turn

Install the crate with `cargo add agents-hub`, or declare `agents-hub = "<version>"` with the version on crates.io. The default `all-drivers` feature enables all built-in drivers. You also need `tokio` with the `macros` and `rt-multi-thread` features, Rust edition 2024, and MSRV `1.89` or newer. Log in to an installed harness before running this example, because each harness authenticates itself.

```toml
[dependencies]
agents-hub = "<version>"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

The snippet below scans your `PATH` in pure Rust, opens the first verified runtime that admits `agentic`, sends one prompt, and closes the session with a reclaim proof.

```rust
use std::time::Duration;
use agents_hub::{AgentsHub, Discovered, SessionOptions, SessionProfile, TurnFrame, TurnRequest};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let hub = AgentsHub::new().with_cwd(std::env::current_dir()?);
    let report = hub.discover_default().await?;
    for (_, verdict) in report.candidates {
        let Discovered::Verified(runtime) = verdict else { continue };
        if !hub.supported_profiles(&runtime)?.contains(&SessionProfile::Agentic) { continue; }
        let options = SessionOptions::new(hub.cwd()).with_timeout(Some(Duration::from_secs(60)));
        let session = hub.open_session(&runtime, options).await?;
        let mut frames = Vec::<TurnFrame>::new();
        let result = session
            .turn(TurnRequest::Agentic { prompt: "Reply with OK".to_owned() }, &mut frames)
            .await;
        let proof = session.close().await?;
        let outcome = result?;
        println!("stop={:?} frames={} reclaim={:?}", outcome.stop, frames.len(), proof.class());
        break;
    }
    Ok(())
}
```

You should see one line with a stop reason, a frame count, and a reclaim class. `SessionOptions::new` defaults to `SessionProfile::Agentic` and `PermissionMode::DenyAll`, so routed permission prompts are rejected by default. If no installed harness verifies and admits `agentic`, the loop exits without printing a turn result.

## Select driver features

Use `default-features = false` when you want the slim kernel without built-in drivers, and list only the driver features your app calls.

| Feature | Effect |
|---|---|
| `default` | Enables `all-drivers`. |
| `acp` | ACP over stdio driver. |
| `claude` | Claude Code SDK driver. |
| `codex` | Codex app-server driver. |
| `dsh` | DeepSeek Harness SDK driver. |
| `omp-rpc` | `omp --mode rpc` PureReasoning driver. |
| `omp-structured-shot` | Experimental. `omp --mode json` StructuredShot driver over `headless`. |
| `pi-rpc` | Pi JSONL RPC driver. |
| `all-drivers` | Enables all seven drivers above. |

Opening a session for a profile whose driver feature is disabled returns `UNSUPPORTED` and names the Cargo feature you need. To see discovery, probing, open, and close without sending a prompt, run `cargo run -p agents-hub --example discover_and_run` from the repository root.

## Discover harnesses

`hub.discover_default()` is shorthand for `hub.discover(&ProbeEnv::current())`. Both scan the merged caller `PATH` in pure Rust with `PathEnrichment` and do not spawn a login shell.

- `ProbeEnv::current()` captures the process uid, `HOME`, `SHELL`, `PATH`, `VOLTA_HOME`, and `NVM_DIR`. Build a custom environment with `ProbeEnv::new(shell, home, uid, deadline, env)` and `with_*` builders.
- `Discovery::builtin_manifest()` returns the embedded schema-v2 `Manifest`. Pass it with `ProbeEnv` and `hub.registry()` to `Discovery::run` for direct manifest scanning.
- `Discovery::run_with_login_shell(&manifest, &env, hub.registry())` is the explicit login-shell opt-in. It uses an isolated temporary `HOME` and probes `zsh`, `bash`, or `fish` with a `/bin/sh` fallback.
- `Discovered` variants in `report.candidates` are `Verified(RuntimeHandle)`, `NotInstalled`, `ProbeFailed(String)`, and `UntrustedFile(String)`. Only `Verified` values give you an opaque handle that `open_session` accepts. An unissued token returns `UNKNOWN_RUNTIME`.

Before opening a session, you can inspect `hub.supported_profiles(&runtime)?`, call `hub.inspect_profile(&runtime, profile)?` or `hub.inspect_profile_binding(&runtime, binding_id, profile)?` for one unified binding row (including `supports_model_selection`, `supports_model_provider`, and `host_auth`), or run `hub.probe_for(&runtime, profile).await?` to complete a handshake without sending a model prompt. For a one-shot turn that always closes the session, use `hub.run_once(&runtime, options, request, &mut sink).await?` to receive `(TurnOutcome, ReclaimProof)`. An empty `cwd` in `SessionOptions` resolves to `hub.cwd()`. A missing or non-directory `cwd` returns `INVALID_INPUT`.

On multi-binding hosts such as `dsh` (`agentic` over `native_sdk`, `acp` fallback with `--profile acp`), use `SessionOptions::with_binding(Some("acp".to_owned()))` to target a specific binding instead of the first runnable binding owning `profile`.

## Choose a profile and request

Profile admission resolves the verified host binding for the requested profile, finds a registered driver for its transport, and checks `supported_profiles()`. Any mismatch returns `UNSUPPORTED` before a process spawns.

| Profile | Built-in drivers | Request |
|---|---|---|
| `agentic` | `acp`, `claude`, `codex`, `dsh`, `pi-rpc` | `TurnRequest::Agentic { prompt }` |
| `pure_reasoning` | `omp-rpc` | `TurnRequest::PureReasoning(PureReasoning)` |
| `structured_shot` | `claude`, `codex`, `omp-structured-shot` (Experimental) | `TurnRequest::StructuredShot(StructuredShotTask)` |

### Run a PureReasoning turn

Pass an explicit consent destination and a non-blank prompt to `PureReasoning::new`. Plain-text prompts are supported. Whitespace-only prompts return `INVALID_INPUT`, and blank destination fields return `CONSENT_MISSING`. Add `serde_json = "1"` to your dependencies for the `json!` macro.

```rust
use agents_hub::{Destination, PureReasoning, SessionOptions, SessionProfile, TurnFrame, TurnRequest};

let destination = Destination::new("openai", "model-id", "responses", "https://api.example.com/v1");
let task = PureReasoning::new(destination, "Return a short summary".to_owned(), serde_json::json!({
    "type": "object",
    "properties": { "summary": { "type": "string" } },
    "required": ["summary"]
}))?;
let options = SessionOptions::new(cwd).with_profile(SessionProfile::PureReasoning);
let session = hub.open_session(&runtime, options).await?;
let mut frames = Vec::<TurnFrame>::new();
let result = session.turn(TurnRequest::PureReasoning(task), &mut frames).await;
let proof = session.close().await?;
println!("stop={:?} reclaim={:?}", result?.stop, proof.class());
```

`base_url` must be non-blank. Before the prompt is written, the 8-step prelude seal verifies zero tools, zero context, and an exact match between your `base_url` and the session's model base URL. A mismatch fails closed with zero prompt writes and zero frames. See [concepts and security](concepts-and-security.md) for the seal contract. `Destination::from_model_info` derives a destination from a catalog entry and requires `base_url` in `scheme://host` form.

### Run a StructuredShot turn

Build a `StructuredShotTask::new(prompt, output_schema)` and pass `TurnRequest::StructuredShot(task)` on a `structured_shot` session. Only an outer `result.details.status` of `"success"` with terminal `details.data` completes the `omp-structured-shot` task. Returned data passes through verbatim. `omp-structured-shot` carries the Experimental label even though its `output_schema` support level is `Supported`.

## Set permission modes

`PermissionMode` has three variants: `DenyAll` (the default), `AllowAll`, and `Default`. `DenyAll` and `Default` are accepted by every driver at open time; `AllowAll` is accepted at open only for `acp`, `claude`, and `codex` on an `agentic` session, and other drivers return `UNSUPPORTED` before spawn. Behavior differs by driver family.

- `DenyAll` rejects every permission request the driver routes.
- `AllowAll` accepts permission requests the driver routes. On an `agentic` session, it requires `driver.declared().permission_policy` (`acp`, `claude`, and `codex` declare it) and otherwise returns `UNSUPPORTED` before spawn.
- `Default` fails closed on ACP by selecting a reject option, or cancelling when no reject option is offered. Codex sets `approval_policy: OnRequest` and declines or denies requests under both `DenyAll` and `Default`. Only `AllowAll` accepts Codex permission requests. Drivers without permission routing (`dsh`, `omp-rpc`, `omp-structured-shot`, and `pi-rpc`) preserve host or SDK defaults.

On non-agentic profiles, `AllowAll`, `resume`, and MCP servers return `INVALID_INPUT`, while `DenyAll` and `Default` are accepted. There are no JavaScript permission callbacks. Read the [permission mode rules](concepts-and-security.md#permission-modes) for details.

## Set timeouts and models

- `SessionOptions.timeout` is the sole overall turn deadline for hub, Native Shell, and direct `Driver::open` calls. Use `.with_timeout(Some(Duration::from_secs(120)))`. Zero or unrepresentable durations return `INVALID_INPUT`. Any positive `Duration` is accepted with no fixed upper cap. Drivers keep separate protocol-step budgets for handshake, cancel, and close. `StructuredShotTask` has no per-task deadline field.
- `SessionOptions.model` is `Option<ModelSelection>`. Build one with `ModelSelection::new(model_id).with_provider(Some("catalog-provider".to_owned()))`. An omitted provider (`None`) selects the runtime default.
- Model selection is admitted on `agentic` and `structured_shot` and rejected with `INVALID_INPUT` on `pure_reasoning`. It requires `supports_model_selection()` to be true, which holds for `acp`, `claude`, `codex`, `dsh`, `omp-structured-shot`, and `pi-rpc`. A provider override also requires `supports_model_provider()` (`codex`, `dsh`, `omp-structured-shot`, and `pi-rpc`).
- A provider override must be an exact catalog provider ID. Unsafe or malformed catalog names return `INVALID_INPUT` at admission; unknown provider IDs are deferred to driver-side handling. Codex catalogs query `modelProvider/list` and paginated `model/list`, falling back once to `config/read` on `-32601`. Provider IDs always come from the host.

## Stream frames and handle refusals

`session.turn(&self, request, sink: &mut dyn FrameSink)` pushes ordered frames into any `FrameSink`. The trait requires `Send` but not `Sync` and is implemented for `()`, `Vec<TurnFrame>`, closures `FnMut(TurnFrame) -> Result<(), Refused> + Send`, `Mutex<Vec<TurnFrame>>`, and `Arc<Mutex<Vec<TurnFrame>>>`.

```rust
use agents_hub::{Refused, TurnFrame};

let mut count = 0usize;
let mut sink = |frame: TurnFrame| -> Result<(), Refused> {
    count += 1;
    Ok(())
};
let outcome = session
    .turn(TurnRequest::Agentic { prompt: "Summarize the repository".to_owned() }, &mut sink)
    .await?;
println!("stop={:?} visited={count}", outcome.stop);
```

`TurnFrame` is `#[non_exhaustive]` with `Text { delta }`, `Thought { delta }`, `ToolCall { id, name, input }`, `ToolCallUpdate { id, output }`, and `Status { message }` variants. Model text and tool payloads pass through faithfully.

`TurnOutcome` carries `stop` (`EndTurn`, `MaxTurns`, or `Cancelled`) and optional `usage` (`input_tokens`, `output_tokens`). Failed turns return `Err(Refused)` and never resolve with a refused stop variant. Read `error.code.as_str()` for stable codes such as `HOST_AUTH_UNAVAILABLE`, `TIMEOUT`, `UNSUPPORTED`, `INVALID_INPUT`, and `PROTOCOL_ERROR`. `Refusal::ALL` and `Refusal::parse` expose the full vocabulary.

## Cancel and close sessions

Call `session.cancel().await` to request cooperative cancellation of an active turn. Always call `session.close().await` on every exit path and inspect the returned `ReclaimProof` (`reason`, `leader_exit`, `tree_exit`, `abort`, `cleanup`, and `class()`).

As a fallback, the kernel's process-tree `Drop` guard sends `killpg(pgid, SIGKILL)` or the platform equivalent if a tree was never reclaimed. That fallback covers early `?` returns and panics, but it does not return a `ReclaimProof`, so do not rely on it as your normal close path.

## Resume sessions and attach MCP servers

Use `.with_resume(Some(token))` and `.with_mcp_servers(servers)` on an `agentic` session to continue a runtime thread and attach MCP tools.

```rust
use agents_hub::{McpServer, McpTransport, SessionOptions, SessionProfile, validate_mcp_server};

let files = McpServer::new(
    "files",
    McpTransport::Stdio {
        command: "mcp-server-files".to_owned(),
        args: vec!["--read-only".to_owned()],
        env_keys: vec!["MCP_WORKSPACE".to_owned()],
    },
);
validate_mcp_server(&files)?;

let options = SessionOptions::new(cwd)
    .with_profile(SessionProfile::Agentic)
    .with_resume(Some("runtime-session-id".to_owned()))
    .with_mcp_servers(vec![
        files,
        McpServer::new(
            "docs",
            McpTransport::Http { url: "http://127.0.0.1:8080/mcp".to_owned() },
        ),
    ]);
```

- `resume` takes 1 to 512 ASCII graphic bytes (`0x21..=0x7e`). It requires `support().resume == CapabilitySupport::Supported`, otherwise admission returns `UNSUPPORTED`. `acp`, `claude`, `codex`, `dsh`, and `pi-rpc` support resume, while `omp-rpc` and `omp-structured-shot` do not.
- `McpTransport` is `Stdio { command, args, env_keys }`, `Http { url }`, or `Sse { url }`. `env_keys` lists environment variable names only, and values are read from the hub process for that MCP child at spawn.
- `validate_mcp_server` validates one server: a lowercase name matching `[a-z0-9][a-z0-9-_]*`, bounded `args` and `env_keys`, bare program names or trust-verified absolute paths, and `http` or `https` URLs without userinfo or fragments. Session admission (`validate_mcp_servers`) separately enforces at most 16 servers with unique names. Format violations return `INVALID_INPUT`, while an untrusted absolute `program` returns `UNTRUSTED_FILE`.
- Non-empty `mcp_servers` requires `support().mcp_injection == CapabilitySupport::Supported`, or admission returns `UNSUPPORTED`. Codex accepts stdio MCP only, and `dsh` does not support MCP injection.

## Register a custom ACP agent

Register a custom ACP executable at runtime without editing `harnesses.json`.

```rust
use agents_hub::discovery::ProbeEnv;
use agents_hub::{AcpAgentSpec, ClientInfo};

let handle = hub
    .register_acp_agent(
        AcpAgentSpec::new("my-agent", "my-agent")
            .with_argv(vec!["acp".to_owned()])
            .with_client_info(Some(ClientInfo::new("my-app", "1.0.0"))),
        &ProbeEnv::current(),
    )
    .await?;
```

`AcpAgentSpec::new(id, program)` takes a bare program name on the caller `PATH` or a trust-chain-verified absolute path. It builds one `agentic` profile binding with `Transport::Acp` and returns an opaque `RuntimeHandle`. The child inherits the caller process environment like other driver children.

## Security and caller environment

Driver children inherit your process environment unchanged, so control which variables your process holds before launch. The kernel never reads credential files or logs provider secrets. Recognized authentication failures return `HOST_AUTH_UNAVAILABLE` with a constant per-host message, and `hub.host_auth_status_for` / `hub.host_auth_status_for_binding` report `HostAuthStatus`. Read [credentials and process environment](concepts-and-security.md#credentials-and-process-environment) for the full policy and auth classification tiers.

For the built-in host list and driver capability matrix, see [supported harnesses](supported-harnesses.md) and [hosts and platforms](hosts-and-platforms.md).
