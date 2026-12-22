# Quickstart: Rust (`agents-hub`)

Add the `agents-hub` kernel crate, enable the drivers you need (or rely on the default
`all-drivers` set), discover installed harnesses, probe without sending a prompt, open a
bounded session, stream frames, and reclaim the process tree with a proof.

## Add the dependency

Use the current version with Rust edition 2024. `agents-hub` has measured MSRV `1.89`
(independent of `agents-hub-nshm`'s `1.97` `nsh-core` floor). The default feature set
is `all-drivers`; use `default-features = false` for the slim kernel-only build.

```toml
[dependencies]
agents-hub = { version = "0.1.0-alpha.0", features = ["all-drivers"] }
```

Path or git equivalent:

```toml
[dependencies]
agents-hub = { git = "https://github.com/42ch-dev/agents-hub", tag = "v0.1.0-alpha.0", features = ["all-drivers"] }
```

### Features

| Feature | Effect |
|---|---|
| `default = ["all-drivers"]` | Enables all seven drivers below. Use `default-features = false` for the kernel-only slim build. |
| `acp` | ACP over stdio driver. |
| `claude` | Native Claude Code SDK driver. |
| `codex` | Native Codex app-server driver. |
| `dsh` | Native DeepSeek Harness SDK driver. |
| `omp-rpc` | `omp --mode rpc` PureReasoning driver. |
| `omp-structured-shot` | **Experimental.** `omp --mode json` StructuredShot driver over `headless`. |
| `pi-rpc` | Pi JSONL RPC driver. |
| `all-drivers` | Enables all seven drivers above. |

Opening a session for a runtime whose driver feature is not enabled returns
`UNSUPPORTED`, and the refusal names the Cargo feature that supplies the driver.

## Minimal flow

`crates/agents-hub/examples/discover_and_run.rs` only discovers installed harnesses,
selects a supported profile, probes, opens one session and closes it with a reclaim
proof; it never sends a turn or touches credentials. The snippet below extends that
flow with `ProbeEnv::current()`, `hub.discover_default()` and one turn into a
`Vec<TurnFrame>` sink, then closes with a reclaim proof. A bare `Vec<TurnFrame>`
implements `FrameSink`, so no manual sink type is needed.

```rust
use std::time::Duration;

use agents_hub::discovery::Discovered;
use agents_hub::{
    AgentsHub, PermissionMode, SessionOptions, SessionProfile, StructuredShotTask,
    TurnRequest,
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cwd = std::env::current_dir()?;
    let hub = AgentsHub::new().with_cwd(cwd.clone());
    let report = hub.discover_default().await?;

    for (name, verdict) in report.candidates {
        let Discovered::Verified(handle) = verdict else {
            continue;
        };
        let Some(profile) = hub.supported_profiles(&handle)?.into_iter().next() else {
            continue;
        };
        match hub.probe_for(&handle, profile).await {
            Ok(probe) => println!(
                "{name}: {profile} host_auth={:?} handshake={:?}",
                probe.host_auth, probe.handshake
            ),
            Err(error) => {
                println!("{name}: probe refused {}: {}", error.code.as_str(), error.message);
                continue;
            }
        }

        let options = SessionOptions::new(cwd.clone())
            .with_profile(profile)
            .with_permission_mode(PermissionMode::Default)
            .with_timeout(Some(Duration::from_secs(120)));
        let session = match hub.open_session(&handle, options).await {
            Ok(session) => session,
            Err(error) => {
                println!("{name}: open refused {}: {}", error.code.as_str(), error.message);
                continue;
            }
        };

        let request = match profile {
            SessionProfile::Agentic => TurnRequest::Agentic {
                prompt: "Reply with OK".to_owned(),
            },
            SessionProfile::StructuredShot => TurnRequest::StructuredShot(
                StructuredShotTask::new(
                    "Reply with a boolean ok field",
                    serde_json::json!({
                        "type": "object",
                        "properties": { "ok": { "type": "boolean" } },
                        "required": ["ok"]
                    }),
                ),
            ),
            SessionProfile::PureReasoning => {
                println!(
                    "{name}: pure_reasoning needs an explicit consent Destination; \
                     see the PureReasoning section below"
                );
                let proof = session.close().await?;
                println!("{name}: reclaim class {:?}", proof.class());
                continue;
            }
            _ => {
                println!("{name}: unsupported profile {profile:?}; skipping");
                let proof = session.close().await?;
                println!("{name}: reclaim class {:?}", proof.class());
                continue;
            }
        };

        // Vec<TurnFrame> implements FrameSink directly.
        let mut frames = Vec::new();
        match session.turn(request, &mut frames).await {
            Ok(outcome) => println!(
                "{name}: stop={:?} usage={:?} frames={}",
                outcome.stop,
                outcome.usage,
                frames.len()
            ),
            Err(error) => println!(
                "{name}: turn refused {}: {}",
                error.code.as_str(),
                error.message
            ),
        }
        let proof = session.close().await?;
        println!("{name}: reclaim class {:?}", proof.class());
    }
    Ok(())
}
```

Add `serde_json = "1"` and `tokio = { version = "1", features = ["macros", "rt-multi-thread"] }`
to your own binary for this snippet.

## Discovery: pure Rust by default, login shell opt-in

```rust
use agents_hub::discovery::ProbeEnv;

let env = ProbeEnv::current();
let report = hub.discover(&env).await?;
// `hub.discover_default().await?` is shorthand for the same call.
```

`ProbeEnv::current()` captures the current process uid, `HOME`, `SHELL`, `PATH`,
`VOLTA_HOME` and `NVM_DIR`; `hub.discover_default()` is equivalent to
`hub.discover(&ProbeEnv::current())`.
- `Discovery::run(&manifest, &env, hub.registry())` scans the merged caller `PATH` (or
  `ProbeEnv.env["PATH"]` when provided) in pure Rust with cross-platform
  `PathEnrichment`, without spawning a login shell.
- `Discovery::run_with_login_shell(&manifest, &env, hub.registry())` is the explicit
  login-shell opt-in. It isolates a temporary `HOME`, probes `zsh`, `bash` and `fish`
  with `/bin/sh` fallback, and fixes the fish `set -gx PATH` syntax.
- `Discovery::builtin_manifest()` returns the built-in schema-v2 `Manifest`.
- `Discovered` has `Verified(RuntimeHandle)`, `NotInstalled`, `ProbeFailed(String)` and
  `UntrustedFile(String)` variants. Discovery verifies canonical executable identity,
  ownership/permissions and bounded shebang chains; handles are opaque tokens and
  unissued tokens return `UNKNOWN_RUNTIME`.
- `ProbeEnv` is constructible with `ProbeEnv::new(shell, home, uid, deadline, env)` and
  `with_shell` / `with_home` / `with_uid` / `with_deadline` / `with_env` builders.

## Profiles and requests

Profile admission resolves the verified host binding owning the requested profile, the
driver matching that binding's transport by `same_transport`, and requires the driver's
`supported_profiles()` to contain the profile; any miss returns `UNSUPPORTED` before
spawning. `hub.supported_profiles(&handle)` lists admitted profiles in
`SessionProfile::ALL` order.

| Profile | Built-in drivers | Request |
|---|---|---|
| `agentic` | `acp`, `claude`, `codex`, `dsh`, `pi-rpc` | `TurnRequest::Agentic { prompt }` |
| `pure_reasoning` | `omp-rpc` | `TurnRequest::PureReasoning(PureReasoning)` |
| `structured_shot` | `codex`, `omp-structured-shot` (**Experimental**) | `TurnRequest::StructuredShot(StructuredShotTask)` |

### Fail-closed PureReasoning

`PureReasoning::new(destination, prompt, output_schema)` accepts a plain-text prompt
(empty or whitespace-only returns `INVALID_INPUT`). The destination must carry
non-blank `provider`, `model_id`, `api` and `base_url` (shaped as `scheme://host`);
blank fields return `CONSENT_MISSING`. Build it with `Destination::new(...)` and
`with_provider` / `with_model_id` / `with_api` / `with_base_url`, or derive it from a
catalog entry with `Destination::from_model_info(provider, &model_info)`. On a turn,
the 8-step prelude seal checks session state, empty system prompt, empty tools, empty
history, readable session model, pinned single model, matching provider/model and
matching API/base URL (the `@` escaping and seal are unchanged). Any mismatch fails
closed with zero prompt writes and zero frames.

### Model selection and the single deadline

- `SessionOptions::model` is `Option<ModelSelection>`; build one with
  `ModelSelection::new(model_id).with_provider(Some("catalog-provider".to_owned()))`.
  `None` provider means the runtime default; a `Some` provider must be an exact catalog
  provider id. `model` is admitted on `agentic` and `structured_shot` sessions and
  rejected with `INVALID_INPUT` on `pure_reasoning`; it requires a driver whose
  `supports_model_selection()` is `true` (`codex`, `omp-structured-shot`, `dsh`,
  `claude`; `acp`, `omp-rpc` and `pi-rpc` report `false` for `0.1.0`). A provider
  override additionally requires `supports_model_provider()` (`codex`,
  `omp-structured-shot`, `dsh`). Codex catalogs read real host provider IDs through
  `modelProvider/list` plus paginated `model/list`, with a `-32601` fallback to
  `config/read`; no synthetic `codex` provider is emitted.
- `SessionOptions::timeout` is the sole overall turn deadline for hub, Native Shell and
  direct `Driver::open` calls. A zero timeout or unrepresentable checked deadline
  returns `INVALID_INPUT`; any positive `Duration` is accepted with no fixed upper cap.
  Drivers keep only protocol-step budgets (handshake, acknowledgement, cancel, reclaim,
  close), not whole-turn budgets. `StructuredShotTask` has no deadline field:
  `structured_shot` uses the session timeout when present and otherwise runs without a
  deadline.
- `SessionOptions` has public fields `profile`, `permission_mode`, `cwd`, `timeout`,
  `model`, `resume`, `mcp_servers`. `SessionOptions::new(cwd)` defaults to
  `SessionProfile::Agentic`, `PermissionMode::DenyAll`, no timeout/model/resume/MCP
  servers; builders are `with_profile`, `with_permission_mode`, `with_cwd`,
  `with_timeout`, `with_model`, `with_resume`, `with_mcp_servers`. Passing an empty
  `cwd` to `hub.open_session` uses `hub.cwd()`; missing or non-directory paths return
  `INVALID_INPUT`.
- `PermissionMode` is closed: `DenyAll` (default), `AllowAll` and `Default`. `Default`
  is accepted by every driver. ACP fails closed by selecting a reject option, or
  cancelling when no reject option is offered; native drivers preserve host/SDK
  default behavior. `AllowAll` on an `agentic` session requires `permission_policy`
  support (`acp`, `codex`) and otherwise returns `UNSUPPORTED` before spawn. On
  non-agentic profiles `AllowAll`, `resume` and MCP servers return `INVALID_INPUT`;
  `DenyAll` and `Default` are accepted.

## Frame sinks and outcomes

`Session::turn(&self, request, sink: &mut dyn FrameSink)` calls
`FrameSink::push(&mut self, frame: TurnFrame) -> Result<(), Refused>`. `FrameSink`
requires `Send` but **not** `Sync` and is implemented for:

- `()` (discard frames),
- `Vec<TurnFrame>` (push frames in order),
- closures `FnMut(TurnFrame) -> Result<(), Refused> + Send`,
- `Mutex<Vec<TurnFrame>>` and `Arc<Mutex<Vec<TurnFrame>>>`.

```rust
use agents_hub::{Refused, TurnFrame};

let mut frames = Vec::new();
let outcome = session
    .turn(TurnRequest::Agentic { prompt: "Hello".to_owned() }, &mut frames)
    .await?;

let mut count = 0usize;
let mut sink = |frame: TurnFrame| -> Result<(), Refused> {
    let _ = frame;
    count += 1;
    Ok(())
};
let outcome2 = session
    .turn(TurnRequest::Agentic { prompt: "Again".to_owned() }, &mut sink)
    .await?;
println!("{outcome:?} {outcome2:?} visited={count}");
```

`TurnFrame` is `#[non_exhaustive]` and carries ordered `Text { delta }`,
`Thought { delta }`, `ToolCall { id, name, input }`, `ToolCallUpdate { id, output }`
and `Status { message }` frames. Payload text, tool names and tool input/output pass
through faithfully; the Native Shell boundary validates only opaque metadata and fixes
the status vocabulary.

`TurnOutcome` has `stop: StopReason` (`EndTurn`, `MaxTurns`, `Cancelled`) and
`usage: Option<Usage>` (`input_tokens`, `output_tokens`). Failed turns use a single
failure channel: `Err(Refused)` in Rust, never a special stop variant. `Refused` carries
`code: Refusal`, sanitized `message` and optional `source`; use `error.code.as_str()`
for stable `SCREAMING_SNAKE_CASE` handling (`HOST_AUTH_UNAVAILABLE`, `TIMEOUT`,
`UNSUPPORTED`, `INVALID_INPUT`, `PROTOCOL_ERROR`, etc.). `Refusal::ALL`,
`Refusal::parse` and `Refusal::as_str` expose the full vocabulary.

## Reclaim and early-return safety

`session.cancel().await` requests cooperative cancellation during an active turn.
`session.close().await` returns a `ReclaimProof` (`reason`, `leader_exit`, `tree_exit`,
`abort`, `cleanup`, `class()`); inspect it instead of assuming cleanup succeeded.
`ProcessTree` and `TreeGuard` also implement `Drop`, which sends `killpg(pgid,
SIGKILL)` (or the platform equivalent) if a tree was not reclaimed, so early `?`
returns, panics and cancellation do not leave orphaned process trees. `Drop` reports
nothing and does not replace the explicit `ReclaimProof`; always await `close()` and
handle a failed/unverified proof.

## Resume and MCP servers

An agentic session can resume a runtime-native session/thread and attach validated MCP
servers:

```rust
use agents_hub::{
    McpServer, McpTransport, SessionOptions, SessionProfile, validate_mcp_server,
};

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
    .with_resume(Some("runtime-session-or-thread-id".to_owned()))
    .with_mcp_servers(vec![
        files,
        McpServer::new(
            "docs",
            McpTransport::Http {
                url: "http://127.0.0.1:8080/mcp".to_owned(),
            },
        ),
    ]);
```

- `SessionOptions.resume` is a caller-supplied runtime-native session or thread id
  (1 to 512 ASCII graphic bytes, `0x21..=0x7e`), accepted only on `agentic` sessions.
  A driver whose `support().resume` is not `Supported` returns `UNSUPPORTED` before
  spawning (for example, DSH resume is `NotImplemented` and `omp-rpc`/`pi-rpc` are
  sealed/unsupported; `acp`, `claude` and `codex` support resume).
- `McpTransport` has three shapes: `Stdio { command, args, env_keys }`, `Http { url }`
  and `Sse { url }`. `env_keys` holds caller-chosen environment variable names only
  (never values); reserved loader, fixture and base host names are rejected while
  credential-shaped names are allowed under the name-only contract. Values for listed
  names are supplied to that MCP child at spawn from the hub process environment and
  never appear in specs, Native Shell views, refusals, logs or child argv.
- `validate_mcp_server(&server)` enforces the per-server rules with `INVALID_INPUT`:
  at most 16 servers with unique names matching `[a-z0-9][a-z0-9-_]*` up to 64 bytes;
  stdio `command` is a bare program name or a trust-chain-verified absolute path of at
  most 256 bytes (not `.`/`..`, no NUL), `args` is at most 64 entries of at most 4096
  bytes each without NUL, `env_keys` is at most 32 unique `[A-Z_][A-Z0-9_]*` names of
  at most 128 bytes; `http`/`sse` URLs are 1 to 2048 bytes, `http` or `https`, have a
  host and contain no whitespace, control characters, userinfo or fragment. Refusal
  messages name the server and never echo a rejected token, program, argument, env key
  or URL.
- A driver whose `support().mcp_injection` or `support().resume` is not `Supported`
  returns `UNSUPPORTED` before spawn; codex accepts stdio MCP only, DSH has no MCP
  injection, and non-agentic profiles reject resume or MCP with `INVALID_INPUT`.
  `McpServer::new(name, transport)` / `with_name` / `with_transport` are available.

## Custom ACP agent

Register a custom ACP agent instead of editing the built-in manifest:

```rust
use agents_hub::discovery::ProbeEnv;
use agents_hub::{AcpAgentSpec, ClientInfo};

let handle = hub
    .register_acp_agent(
        AcpAgentSpec::new("my-agent", "my-agent")
            .with_argv(vec!["acp".to_owned()])
            .with_client_info(Some(ClientInfo::new("my-app", "0.1.0"))),
        &ProbeEnv::current(),
    )
    .await?;
```

`AcpAgentSpec` has `id`, `program`, `argv` and optional `client_info`;
`::new(id, program)`, `with_argv` and `with_client_info` build it.
`register_acp_agent` validates the specification, resolves a bare program on the caller
`PATH` (or accepts a trust-chain-verified absolute path), verifies executable trust,
wraps the specification as one `ProfileBinding { id: "acp", profiles:
[SessionProfile::Agentic], transport: Transport::Acp { args: spec.argv } }` with no
catalog binding, and returns one opaque `RuntimeHandle`. The custom ACP child inherits
the caller process environment like every other driver child.

## Custom drivers and extension points

A third-party crate can implement `Driver` and register it with
`AgentsHub::with_drivers` or `register_driver`, or use
`VerifiedRuntime::verify(entry_id, bindings, catalog, path)` with
`with_launch(client_info)` to register verified runtimes. `Driver::open` is the single
validated open entry; implement it with the public `open_bounded(driver, options, raw)`
helper to share admission and timeout enforcement. There is no public `open_raw`.
Manifest types (`Manifest`, `Entry`, `ProfileBinding`, `CatalogBinding`, `Probe`) are
constructible public data, and request types expose `::new()`/`with_*()` builders or
plain fields.

## Credentials and caller environment

The kernel handles zero provider secrets: it never reads, parses, maps, selects,
injects, forwards, accepts through views, or logs provider API keys or credential
environment values. Production driver children inherit the caller process environment
unchanged by default — no `env_clear()` or allowlist isolation — so callers own
environment hygiene. Environment-key-only providers such as `pi` and
`dsh deepseek-official` work when the caller environment supplies auth. Recognized
authentication failures return sanitized `HOST_AUTH_UNAVAILABLE` with a constant
per-host message and no child output copied into `Refused.message`. `acp` and `codex`
classify only structured codes; `pi-rpc`, `dsh` and `omp-rpc` classify explicit
auth-rejection RPC error frames, and `dsh`, `omp-rpc` and `omp-structured-shot` also
classify bounded drained-stderr auth-failure diagnostics. `claude` has no auth-specific
classifier yet. Installed `omp` ACP can remain `PROTOCOL_ERROR` and installed `codex`
can remain `TIMEOUT`; these are host limitations, not passes. No driver inspects
credential or host config files to guess auth, reclassifies `TIMEOUT`, or echoes child
stderr, peer text, argv, environment values or host paths into `Refused.message`. Rust
and Native Shell use `HostAuthStatus::{Unobserved, Ready, Unavailable}`, and Rust
exposes `AgentsHub::host_auth_status_for`. This changes `0.1.0-alpha.0` behavior
(`env_clear()` plus a non-secret allowlist). See
[concepts and security](concepts-and-security.md#credentials-and-process-environment).

## Run the repository example

From the repository root:

```sh
cargo run -p agents-hub --example discover_and_run --features all-drivers
```

When no supported harness is installed, the example prints the empty-install state
cleanly. See [supported harnesses](supported-harnesses.md) for the 26 built-in hosts,
capability support levels and verification tiers.
