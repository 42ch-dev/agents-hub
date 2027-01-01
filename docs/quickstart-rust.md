# Quickstart: Rust (`agents-hub`)

This guide shows you how to run an agentic turn with `agents-hub` and then adapt discovery, profiles, permission modes, model selection, MCP servers, and custom ACP agents.

Prefer no Rust setup? The standalone `agents-hub` CLI (`doctor`, `run`, `serve`) and zero-dependency Node.js/Python clients cover the same kernel; see the [CLI reference](cli.md) and [stdio clients](../examples/stdio-clients/README.md).

To compile-check every Rust snippet in the public documentation, run `bash docs/check-rust-snippets.sh` from the repository root.

## Run your first agentic turn

Install the crate with `cargo add agents-hub`, or declare `agents-hub = "<version>"` with the version on crates.io. The default features enable all built-in drivers (`all-drivers`), the CLI (`cli`), and bundled harness brand assets (`brand-assets`). You also need `tokio` with the `macros` and `rt-multi-thread` features, Rust edition 2024, and MSRV `1.89` or newer. Log in to an installed harness before running this example, because each harness authenticates itself.

```toml
[dependencies]
agents-hub = "<version>"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

The snippet below scans your `PATH` in pure Rust, opens the first verified runtime that admits `agentic`, sends one prompt, and closes the session with a reclaim proof.

```rust,no_run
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

You should see one line with a stop reason, a frame count, and a reclaim class. `SessionOptions::new` defaults to `SessionProfile::Agentic` and `PermissionMode::DenyAll`, so routed permission prompts are rejected by default. If no installed harness verifies and admits `agentic`, the loop exits without printing a turn result. For a one-call open/stream/close helper that always verifies the reclaim proof, use `hub.stream_once` as shown in the [repository README](../README.md).

## Select driver features

Use `default-features = false` when you want the slim kernel without built-in drivers, and list only the driver features your app calls.

| Feature | Effect |
|---|---|
| `default` | Enables `all-drivers`, `cli`, and `brand-assets`. |
| `acp` | ACP over stdio driver. |
| `claude` | Claude Code SDK driver. |
| `codex` | Codex app-server driver. |
| `dsh` | DeepSeek Harness SDK driver. |
| `omp-rpc` | `omp --mode rpc` PureReasoning driver. |
| `omp-structured-shot` | `omp --mode json` StructuredShot driver over `headless`. |
| `pi-rpc` | Pi JSONL RPC driver. |
| `all-drivers` | Enables all seven drivers above. |
| `brand-assets` | Default. Bundles harness presentation metadata and official SVG icons and enables `agents_hub::brand`. |

Opening a session for a profile whose driver feature is disabled returns `UNSUPPORTED` and names the Cargo feature you need. To see discovery, probing, open, and close without sending a prompt, run `cargo run -p agents-hub --example discover_and_run` from the repository root.

## Discover harnesses

`hub.discover_default()` is shorthand for `hub.discover(&ProbeEnv::current())`. Both scan the merged caller `PATH` in pure Rust with `PathEnrichment` and do not spawn a login shell. Heuristic `PathEnrichment` directories are appended after the caller's `PATH`; explicit `extra_dirs` are prepended before it. On Windows, bare command names resolve through case-insensitive `PATHEXT` extensions (`.exe` first), and `.cmd`/`.bat` programs are invoked through a validated batch path.

- `DiscoveryOptions::new()` is the default pure-Rust scan. Use `.with_login_shell(true)` or `.with_extra_dirs(vec![...])` with `hub.discover_with_options(options).await`; `discover` and `discover_default` remain pure-Rust scans without extra directories or a login shell.
- `PathEnrichment::detect(home, env)` adds home-managed tool directories, Nix profile directories (`~/.nix-profile/bin`, `~/.local/state/nix/profile/bin`, `/etc/profiles/per-user/$USER/bin`, `/nix/var/nix/profiles/default/bin`, `/run/current-system/sw/bin`), and on macOS `/etc/paths` plus sorted `/etc/paths.d/*` entries.
- `ProbeEnv::current()` captures the process uid, `HOME`, `SHELL`, `PATH`, `USER`, `VOLTA_HOME`, `NVM_DIR`, `XDG_STATE_HOME`, `NIX_PROFILES`, `CARGO_HOME`, `PNPM_HOME`, `BUN_INSTALL`, `FNM_DIR`, `MISE_DATA_DIR`, and `ASDF_DATA_DIR`. Build a custom environment with `ProbeEnv::new(shell, home, uid, deadline, env)` and `with_*` builders.
- `Discovery::builtin_manifest()` returns the embedded schema-v2 `Manifest`. Pass it with `ProbeEnv` and `hub.registry()` to `Discovery::run` for direct manifest scanning. Each `Entry` carries `id`, optional `display_name`, optional `command`, `aliases`, ordered `bindings`, and optional `catalog`.
- `Discovery::run_with_login_shell(&manifest, &env, hub.registry())` is the explicit login-shell opt-in. It runs the user shell under the real `HOME` and probes the caller shell (`zsh`, `bash`, or `fish`, with `/bin/sh` fallback).
- `Discovered` variants in `report.candidates` are `Verified(RuntimeHandle)`, `NotInstalled`, `ProbeFailed(String)`, and `UntrustedFile(String)`. Only `Verified` values give you an opaque handle that `open_session` accepts. An unissued token returns `UNKNOWN_RUNTIME`. `verdict.trust_failure_reason()` returns `Option<TrustFailureReason>` for `UntrustedFile` and `None` otherwise.
- `hub.find_runtime("omp").await?` resolves a canonical entry id or alias (trimmed, case-insensitive) to `Option<RuntimeHandle>`; `hub.find_runtime_with_options(id, DiscoveryOptions)` accepts explicit discovery options. It returns `None` for unknown, not-installed, probe-failed, or untrusted entries. It resolves only manifest entries; custom ACP agents registered via `register_acp_agent` are returned directly by that call and are not merged into discovery.

Before opening a session, you can inspect `hub.supported_profiles(&runtime)?`, call `hub.inspect_profile(&runtime, profile)?` or `hub.inspect_profile_binding(&runtime, binding_id, profile)?` for one unified binding row (including `supports_model_selection`, `supports_model_provider`, `supports_reasoning_effort`, `supports_service_tier`, and `host_auth`), or run `hub.probe_for(&runtime, profile).await?` or `hub.probe_for_binding(&runtime, binding_id, profile).await?` to complete a handshake without sending a model prompt. For a one-shot turn that always closes the session, use `hub.run_once(&runtime, options, request, &mut sink).await?` to receive `(TurnOutcome, ReclaimProof)`. An empty `cwd` in `SessionOptions` resolves to `hub.cwd()`. A missing or non-directory `cwd` returns `INVALID_INPUT`.

On multi-binding hosts such as `dsh` (`agentic` over `native_sdk`, `acp` fallback with `--profile acp`), use `SessionOptions::with_binding(Some("acp".to_owned()))` to target a specific binding instead of the first runnable binding owning `profile`.

## Read harness presentation and icons

With the default `brand-assets` feature, `agents_hub::brand` exposes static metadata and icons for the 26 built-in harnesses without discovery, spawning, or a session. The table is parsed once, and lookups by manifest id, command, or alias are case-insensitive and O(1).

```rust,no_run
use agents_hub::brand::{self, HarnessIconKind};

fn brand_example() {
    let catalog = brand::catalog();
    assert_eq!(catalog.len(), 26);
    let dsh = brand::get("DSH").expect("case-insensitive id, command, or alias");
    assert_eq!(dsh.display_name, "DeepSeek Harness");
    assert!(dsh.has_official_icon);
    let icon = brand::icon("dsh").expect("built-in icon");
    assert_eq!(icon.kind, HarnessIconKind::Official);
    assert!(icon.data_uri().starts_with("data:image/svg+xml;utf8,"));
    let custom = brand::icon_or_fallback("my-agent", Some("My Agent"));
    assert_eq!(custom.initials.as_deref(), Some("MA"));
    assert!(brand::get("not-a-harness").is_none());
}
```

`prime-agent` is the only built-in fallback entry (`PA`). `icon_or_fallback` resolves built-in keys first and derives a deterministic one- or two-character monogram for custom entries. `HarnessIcon::data_uri()` percent-encodes the SVG for HTML and CSS; discovery, doctor, and session payloads never include brand data.

## Choose a profile and request

Profile admission resolves the verified host binding for the requested profile, finds a registered driver for its transport, and checks `supported_profiles()`. Any mismatch returns `UNSUPPORTED` before a process spawns.

| Profile | Built-in drivers | Request |
|---|---|---|
| `agentic` | `acp`, `claude`, `codex`, `dsh`, `pi-rpc` | `TurnRequest::Agentic { prompt }` |
| `pure_reasoning` | `omp-rpc` | `TurnRequest::PureReasoning(PureReasoning)` |
| `structured_shot` | `claude`, `codex`, `omp-structured-shot` | `TurnRequest::StructuredShot(StructuredShotTask)` |

### Run a PureReasoning turn

Pass an explicit consent destination and a non-blank prompt to `PureReasoning::new`. Plain-text prompts are supported. Whitespace-only prompts return `INVALID_INPUT`, and blank destination fields return `CONSENT_MISSING`. Add `serde_json = "1"` to your dependencies for the `json!` macro.

```rust,no_run
use agents_hub::{
    AgentsHub, Destination, PureReasoning, RuntimeHandle, SessionOptions, SessionProfile,
    TurnFrame, TurnRequest,
};

async fn pure_reasoning_example(
    hub: &AgentsHub,
    runtime: &RuntimeHandle,
    cwd: std::path::PathBuf,
) -> Result<(), Box<dyn std::error::Error>> {
    let destination = Destination::new("openai", "model-id", "responses", "https://api.example.com/v1");
    let task = PureReasoning::new(destination, "Return a short summary".to_owned(), serde_json::json!({
        "type": "object",
        "properties": { "summary": { "type": "string" } },
        "required": ["summary"]
    }))?;
    let options = SessionOptions::new(cwd).with_profile(SessionProfile::PureReasoning);
    let session = hub.open_session(runtime, options).await?;
    let mut frames = Vec::<TurnFrame>::new();
    let result = session.turn(TurnRequest::PureReasoning(task), &mut frames).await;
    let proof = session.close().await?;
    println!("stop={:?} reclaim={:?}", result?.stop, proof.class());
    Ok(())
}
```

`base_url` must be non-blank. Before the prompt is written, the 8-step prelude seal verifies zero tools, zero context, and an exact match between your `base_url` and the session's model base URL. A mismatch fails closed with zero prompt writes and zero frames. See [concepts and security](concepts-and-security.md) for the seal contract. `Destination::from_model_info` derives a destination from a catalog entry and requires `base_url` in `scheme://host` form. For caller-supplied pure-reasoning instructions, chain `.with_instructions(Some("Answer concisely".to_owned()))` on `PureReasoning` (mirrored by `TurnRequestView.instructions` in Native Shell): omitted or `None` sends an empty wire string. `agentic` turns reject instructions with `INVALID_INPUT`.

### Run a StructuredShot turn

Build a `StructuredShotTask::new(prompt, output_schema)` and pass `TurnRequest::StructuredShot(task)` on a `structured_shot` session. Chain `.with_instructions(Some("Answer in short JSON fields".to_owned()))` to add optional task-scoped instructions: `omp-structured-shot` and `claude` pass them as the sealed `--system-prompt` argument for each ephemeral process, and `codex` starts an ephemeral per-turn thread with `developer_instructions` so instructions never leak between turns or sessions. Only an outer `result.details.status` of `"success"` with terminal `details.data` completes the `omp-structured-shot` task. Returned data passes through verbatim. `omp-structured-shot` reports `output_schema` as `Supported`.

Codex maps a JSON-RPC `-32602` (`InvalidParams`) structured-schema rejection to `INVALID_INPUT`. Keep `output_schema` values inside the portable strict-object JSON Schema subset accepted by all three drivers: `type: "object"`, `additionalProperties: false`, every declared property listed in `required`, nullable fields expressed as `["<type>", "null"]`, and no `oneOf` + `const` discriminator idioms. There are no per-keyword schema dialect capability flags.

## Set permission modes

`PermissionMode` has four variants: `DenyAll` (the default), `AllowAll`, `Default`, and `Interactive`. `DenyAll` and `Default` are accepted by every driver at open time; `AllowAll` and `Interactive` require `permission_policy` on an `agentic` session (`acp`, `claude`, `codex`) and otherwise return `UNSUPPORTED` before spawn. On non-agentic profiles, `AllowAll`, `Interactive`, `resume`, MCP servers, `instructions`, and `max_turns` return `INVALID_INPUT`, while `DenyAll` and `Default` are accepted.

- `DenyAll` rejects routed permission requests; `Default` fails closed (ACP rejects or cancels).
- `AllowAll` accepts routed permission requests.
- `Interactive` routes each request to `SessionOptions.approval_handler` (`with_approval_handler`); `ApprovalHandler::approve(&self, ApprovalRequest) -> Result<ApprovalDecision, Refused>` returns `ApprovalDecision::{AllowOnce, AllowAlways, DenyOnce, DenyAlways, Cancel, UserInput { text }}` and is fail-closed on a missing handler, handler error, timeout, or `Cancel`. See [interactive approvals](concepts-and-security.md#interactive-approvals).

Per-driver mapping (Codex sandbox pinning, Claude routing, drivers without permission routing) is defined once in the [permission mode rules](concepts-and-security.md#permission-modes).

## Set timeouts and models

- `SessionOptions.timeout` is the sole overall turn deadline for hub, Native Shell, and direct `Driver::open` calls. Use `.with_timeout(Some(Duration::from_secs(120)))`. Zero or unrepresentable durations return `INVALID_INPUT`. Any positive `Duration` is accepted with no fixed upper cap. Drivers keep separate protocol-step budgets for handshake, cancel, and close. `StructuredShotTask` has no per-task deadline field.
- `SessionOptions.sandbox_policy` (`with_sandbox_policy`) takes `SandboxPolicy::{HostDefault, ReadOnly, WorkspaceWrite, FullAccess}`; `HostDefault` leaves host configuration untouched, and drivers map an explicit policy honestly onto native sandbox controls or refuse when they cannot enforce it.
- `SessionOptions.instructions` (`with_instructions`) and `SessionOptions.max_turns` (`with_max_turns`) are admitted only on `agentic` sessions.
- `SessionOptions.env` (`with_env`) overlays `(key, value)` environment variables on the inherited caller environment for the session and is admitted on any profile (only `AllowAll`, `Interactive`, `instructions`, `max_turns`, `resume`, and `mcp_servers` are agentic-only). Values are redacted from `Debug` output and never cross back through views or refusals. Each driver that applies an overlay reports `supports_session_env() == true`; `omp-structured-shot` applies `SessionOptions.env` to every fresh `omp --mode json` process it spawns.
- `SessionOptions.reasoning_effort` (`with_reasoning_effort(Some("high".to_owned()))`) overrides reasoning effort without selecting a model. It is valid only on `agentic` and `structured_shot` sessions, requires `supports_reasoning_effort()`, must satisfy `safe_catalog_name` (`INVALID_INPUT` otherwise; `UNSUPPORTED` when the driver lacks support), and is rejected with `INVALID_INPUT` if both `SessionOptions.reasoning_effort` and `model.reasoning_effort` are set.
- `SessionOptions.approval_handler` (`with_approval_handler`) supplies the `Interactive` approval handler.
- `SessionOptions.model` is `Option<ModelSelection>`. Build one with `ModelSelection::new(model_id)` and optional `with_provider`, `with_reasoning_effort`, and `with_service_tier`; omitted fields use the runtime default.
  - Admitted on `agentic` and `structured_shot`; returns `INVALID_INPUT` on `pure_reasoning`.
  - Requires `supports_model_selection()` (and `supports_model_provider()` for a provider override), with `safe_catalog_name` validation (`INVALID_INPUT` when unsafe) and `UNSUPPORTED` for unsupported overrides.
  - Catalog membership is not required: pass a real provider ID (`ProviderKind::Real`) when you have one, never `"host_managed"`, and omit `provider` for a `host_managed`-only or uncatalogued destination. Provider overrides are independent of `customizable` and `catalog_available`.
  - Full model-selection and `set_model` rules are in [session profiles and support levels](concepts-and-security.md#session-profiles-and-support-levels).

## Read model catalogs and session models

`hub.list_models(&runtime).await` reads the verified host catalog binding, never the active execution profile.

- `agents_hub::classify(&entry, &discovered, &hub)` yields an `Adaptation` with `catalog_tier` (`catalog`, `default_only`, `session_advertised`, `unavailable`), `catalog_reason`, `catalog_source`, and `catalog_available` (`true` only for `Catalog`). `default_only` catalogs such as `dsh` resolve through `list_models` (`default_provider`/`default_model`).
- Catalog refusals are `Refusal::Unsupported` with message `model catalog is <tier> (<reason>)`. On `session_advertised`, query `advertised_models()` / `current_model()`; on an unbound catalog, fall back to a manual `ModelSelection` when `supports_model_selection()` is true. See [supported harnesses](supported-harnesses.md#catalog-recipes-and-availability) for the full catalog and recipe contract.
- `Session::set_model(selection)` switches an open session in place on `acp`, `codex`, and `pi-rpc` (other built-in drivers return `UNSUPPORTED`). `advertised_models()` and `current_model()` read open-session models independently of headless `list_models`; `ModelInfo.provider` is additive and sanitized. Per-driver `set_model` rules are in [session profiles and support levels](concepts-and-security.md#session-profiles-and-support-levels).

```rust,no_run
use agents_hub::{AgentsHub, ModelSelection, Refusal, RuntimeHandle, SessionOptions};

async fn model_selection_example(
    hub: &AgentsHub,
    runtime: &RuntimeHandle,
) -> Result<(), Box<dyn std::error::Error>> {
    let options = SessionOptions::new(hub.cwd())
        .with_timeout(Some(std::time::Duration::from_secs(60)))
        .with_model(Some(ModelSelection::new("my-model"))); // provider omitted -> runtime default
    let session = hub.open_session(runtime, options).await?;
    let advertised = session.advertised_models().await.unwrap_or_default();
    let current = session.current_model().await.ok().flatten();
    println!("session models={} current={:?}", advertised.len(), current.map(|m| m.model_id));
    // Switch an open session in place (ACP, Codex or PiRPC; other drivers return UNSUPPORTED).
    session.set_model(ModelSelection::new("my-model")).await?;
    let _proof = session.close().await?;

    if let Err(error) = hub.list_models(runtime).await {
        if error.code == Refusal::Unsupported {
            // error.message is "model catalog is <tier> (<reason>)"; fall back to
            // session.advertised_models() or a supports_model_selection() override.
            eprintln!("catalog tier refusal: {}", error.message);
        }
    }
    Ok(())
}
```

## Stream frames and handle refusals

`session.turn(&self, request, sink: &mut dyn FrameSink)` pushes ordered frames into any `FrameSink`. The trait requires `Send` but not `Sync` and is implemented for `()`, `Vec<TurnFrame>`, closures `FnMut(TurnFrame) -> Result<(), Refused> + Send`, `Mutex<Vec<TurnFrame>>`, and `Arc<Mutex<Vec<TurnFrame>>>`.

```rust,no_run
use agents_hub::{Refused, Session, TurnFrame, TurnRequest};

async fn frames_example(session: &dyn Session) -> Result<(), Box<dyn std::error::Error>> {
    let mut count = 0usize;
    let mut sink = |_frame: TurnFrame| -> Result<(), Refused> {
        count += 1;
        Ok(())
    };
    let outcome = session
        .turn(TurnRequest::Agentic { prompt: "Summarize the repository".to_owned() }, &mut sink)
        .await?;
    println!("stop={:?} visited={count}", outcome.stop);
    Ok(())
}
```

- **`TurnFrame`** is `#[non_exhaustive]` with `Text { delta }`, `Thought { delta }`, `ToolCall { id, name, input }`, `ToolCallUpdate { id, output, status, is_error, exit_code, diff }`, `Status { message }`, and `Plan { text }` variants. `status` is an optional `ToolCallStatus` (`Pending`, `Running`, `Completed`, `Failed`). Model text and tool payloads pass through faithfully.
- **`TurnOutcome`** carries `stop` (`EndTurn`, `MaxTurns`, or `Cancelled`) and optional `usage` (`input_tokens`, `output_tokens`, and optional `cache_read_tokens`, `cache_write_tokens`, `reasoning_tokens`, `cost_usd`, `context_window_used`, `context_window_size`). Failed turns return `Err(Refused)` and never resolve with a refused stop variant.
- **`Refused`** carries `code`, `message`, optional `source`, and `prompt_dispatched` (`true` only when prompt bytes were already written or sent; `false` for preflight, admission, seal, and spawn refusals; set or read with `with_prompt_dispatched`). Read `error.code.as_str()` for stable codes such as `HOST_AUTH_UNAVAILABLE`, `HANDLE_CLOSED`, `TIMEOUT`, `UNSUPPORTED`, `INVALID_INPUT`, and `PROTOCOL_ERROR`, plus actionable upstream codes `RATE_LIMITED`, `QUOTA_EXCEEDED`, `MODEL_NOT_FOUND`, and `CONTEXT_OVERFLOW` classified from a bounded sanitized error summary. `Refusal::ALL` and `Refusal::parse` expose the full vocabulary; `error.code.recovery_class()` returns `RecoveryClass::{Retry, CallerAction, ExternalAction, Permanent}` and `error.code.is_retryable()` is `true` only for `RecoveryClass::Retry`. Native Shell exposes `AgentsHub.refusalRecoveryClass(error)`, `AgentsHub.refusalRetryable(error)`, and `AgentsHub.refusalTrustReason(error)`. See the [refusal cheat sheet](concepts-and-security.md#refusal-code-cheat-sheet).

### Stream a turn with `TurnStream`

`Session::turn_stream` and `TurnStream::from_arc` start one turn on a detached producer and return a pull-based async stream. The stream owns an `Arc` session handle; it buffers at most `TURN_STREAM_CAPACITY` (16) frames and applies backpressure to the producer while the buffer is full.

```rust,no_run
use std::sync::Arc;
use agents_hub::{AgentsHub, RuntimeHandle, Session, SessionOptions, TurnRequest};

async fn stream_example(hub: &AgentsHub, runtime: &RuntimeHandle) -> Result<(), Box<dyn std::error::Error>> {
    let session: Arc<dyn Session> = Arc::from(hub.open_session(runtime, SessionOptions::new(hub.cwd())).await?);
    let mut stream = Arc::clone(&session).turn_stream(TurnRequest::agentic("Summarize the repository"));
    let control = stream.session_arc();
    let outcome = async move {
        while let Some(frame) = stream.next_frame().await? {
            println!("frame={frame:?}");
        }
        stream.finish().await
    }.await;
    drop(control);
    let proof = match session.close().await {
        Ok(proof) => proof,
        Err(close_error) => {
            return Err(std::io::Error::other(match outcome {
                Ok(_) => format!("close failed: {close_error}"),
                Err(turn_error) => format!("turn failed: {turn_error}; close failed: {close_error}"),
            }).into());
        }
    };
    println!(
        "reclaim={:?} reason={:?} leader={:?} tree={:?} abort={:?} cleanup={:?}",
        proof.class(), proof.reason, proof.leader_exit, proof.tree_exit, proof.abort, proof.cleanup
    );
    let outcome = outcome?;
    println!("stop={:?}", outcome.stop);
    Ok(())
}
```

The snippet captures the turn result, always awaits `session.close()`, inspects every `ReclaimProof` field plus `class()`, and reports turn and close refusals together before returning. `next_frame()` returns `Ok(Some(frame))` in order, `Ok(None)` after a successful completion, or the turn refusal after any buffered frames are delivered. `finish(self)` drives the turn to completion, discards unconsumed frames, and returns `TurnOutcome`.
- `capacity()` and `buffered_frames()` report the bounded queue; `session_arc()` returns the queue-aware cloneable handle so external `cancel()` and `steer()` can signal the stream.
- `cancel()` and `steer()` wait for the turn's first poll so they target an active turn. A full buffer does not block `cancel`; `steer` waits for capacity so no frames are lost.
- `TurnStream` owns an `Arc` session. Dropping it sends a non-blocking stop signal and aborts the stored blocking task without joining a worker thread. Without a current Tokio runtime, a dedicated thread drives the same producer until the stop signal ends it.

## Cancel and close sessions

Call `session.cancel().await` to request cooperative cancellation of an active turn. Cancelling an idle session or a turn that was already cancelled returns `INVALID_INPUT`. Always call `session.close().await` on every exit path and inspect the returned `ReclaimProof` (`reason`, `leader_exit`, `tree_exit`, `abort`, `cleanup`, and `class()`). `Cleanup` has `Done`, `Failed`, and `NotNeeded`: a lazy driver that never spawned a process (such as an idle `claude`, `omp-rpc`, or `omp-structured-shot` structured-shot session) reports `NotNeeded`, and its proof classifies as `Reclaimed`.

As a fallback, the kernel's process-tree `Drop` guard sends `killpg(pgid, SIGKILL)` or the platform equivalent if a tree was never reclaimed. That fallback covers early `?` returns and panics, but it does not return a `ReclaimProof`, so do not rely on it as your normal close path.

`AgentsHub::close_all().await` closes every session opened through that hub and returns an aggregated `ReclaimProof` (an empty set is a clean `Cleanup::NotNeeded` proof; multiple proofs report conservative tree state). Sessions already closed or dropped are skipped. If one close fails, every remaining session is still attempted, the first refusal is returned, and the failed sessions stay tracked so a later `close_all()` can retry them.

## Resume sessions and attach MCP servers

Use `.with_resume(Some(token))` and `.with_mcp_servers(servers)` on an `agentic` session to continue a runtime thread and attach MCP tools.

```rust,no_run
use agents_hub::{McpServer, McpTransport, SessionOptions, SessionProfile, validate_mcp_server};

fn mcp_example(cwd: std::path::PathBuf) -> Result<SessionOptions, Box<dyn std::error::Error>> {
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
                McpTransport::Http {
                    url: "http://127.0.0.1:8080/mcp".to_owned(),
                    header_env_keys: Vec::new(),
                },
            ),
        ]);
    Ok(options)
}
```

- `resume` is 1–512 ASCII graphic bytes and requires `resume` support (`acp`, `claude`, `codex`, `dsh`, `pi-rpc`).
- `McpTransport` is `Stdio { command, args, env_keys }`, `Http { url, header_env_keys }`, or `Sse { url, header_env_keys }`; names only, values stay in the kernel (`_` becomes `-` for header names). Limits match [MCP `env_keys`](concepts-and-security.md#mcp-env_keys): at most 16 servers, `INVALID_INPUT` on format errors, `UNTRUSTED_FILE` on an untrusted absolute program. Non-empty `mcp_servers` requires `support().mcp_injection == Supported` (`UNSUPPORTED` otherwise; Codex accepts stdio only, `dsh` none).

## Interactive approvals, multimodal input and steering

- **Interactive approvals:** open an `agentic` session with `.with_permission_mode(PermissionMode::Interactive)` and `.with_approval_handler(Some(Arc::new(handler)))`; `ApprovalHandler::approve` receives `ApprovalRequest` and returns `ApprovalDecision`, fail-closed on a missing handler, error, timeout, or `Cancel`. See [interactive approvals](concepts-and-security.md#interactive-approvals).
- **Multimodal turns:** send `TurnRequest::Multimodal { content }` (or `TurnRequest::multimodal(blocks)`) with `ContentBlock::{Text, ImageBase64, ImagePath, FileRef}` on an `agentic` session; plain text uses `TurnRequest::Agentic { prompt }`.
- **Resume token and steering:** `Session::resume_token()` returns the native token for `SessionOptions.resume`; `Session::steer(prompt)` delivers a mid-turn steering prompt (`codex`, `dsh`, and `pi-rpc`; other drivers return `UNSUPPORTED`).

## Register a custom ACP agent

Register a custom ACP executable at runtime without editing `harnesses.json`.

```rust,no_run
use agents_hub::discovery::ProbeEnv;
use agents_hub::{AcpAgentSpec, AgentsHub, ClientInfo, RuntimeHandle};

async fn register_acp_agent_example(
    hub: &AgentsHub,
) -> Result<RuntimeHandle, Box<dyn std::error::Error>> {
    let handle = hub
        .register_acp_agent(
            AcpAgentSpec::new("my-agent", "my-agent")
                .with_argv(vec!["acp".to_owned()])
                .with_client_info(Some(ClientInfo::new("my-app", "1.0.0"))),
            &ProbeEnv::current(),
        )
        .await?;
    Ok(handle)
}
```

`AcpAgentSpec::new(id, program)` takes a bare program name resolved on the caller `PATH` by pure-Rust discovery or a trust-chain-verified absolute path. It builds one `agentic` profile binding with `Transport::Acp` and returns an opaque `RuntimeHandle`. The child inherits the caller process environment like other driver children.

## Security and caller environment

Driver children inherit your process environment unchanged, so control variables before launch. The kernel never reads credential files or logs secrets; recognized authentication failures return sanitized `HOST_AUTH_UNAVAILABLE`, and `host_auth_status_for` / `host_auth_status_for_binding` report `HostAuthStatus`. Read [credentials and process environment](concepts-and-security.md#credentials-and-process-environment) for the full policy and auth classification tiers.

For the built-in host list and driver capability matrix, see [supported harnesses](supported-harnesses.md) and [hosts and platforms](hosts-and-platforms.md).

## Minimal custom `Driver`

Implement `Driver` (`crates/agents-hub/src/contracts.rs`) with the required `id`, `transport`, `declared`, `probe`, and `open` methods, then register it with `AgentsHub::with_drivers(vec![Arc::new(driver)], cwd)` or `hub.register_driver(Arc::new(driver))`. Call `open_bounded(self, options, raw)` inside `open` so shared admission and the single session timeout wrapper apply.

`Driver` is annotated with `#[async_trait]`; in your own crate add `async-trait = "0.1"` and write `async fn` methods. This snippet spells out the boxed-future signatures so it compiles without an extra doc-check dependency.

```rust,no_run
use std::sync::Arc;
use std::time::Duration;

use agents_hub::{
    open_bounded, AgentsHub, Capabilities, Driver, DriverId, HostAuthStatus, ProbeReport,
    Refusal, Refused, RuntimeHandle, RuntimeRegistry, Session, SessionOptions, SessionProfile,
    Transport,
};

type BoxFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

struct EchoDriver;

impl Driver for EchoDriver {
    fn id(&self) -> DriverId { DriverId::Acp }
    fn transport(&self) -> Transport { Transport::Acp { args: Vec::new() } }
    fn declared(&self) -> Capabilities {
        Capabilities { streaming: true, cancel: true, ..Capabilities::default() }
    }
    fn probe<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        runtime: &'life1 RuntimeHandle,
        _registry: &'life2 RuntimeRegistry,
        profile: SessionProfile,
    ) -> BoxFuture<'async_trait, Result<ProbeReport, Refused>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            let support = self.support();
            Ok(ProbeReport::new(
                runtime.clone(),
                DriverId::Acp,
                profile,
                support.to_capabilities(),
                support,
                self.supported_profiles(),
                self.pure_reasoning_support(),
                self.structured_shot_support(),
                HostAuthStatus::Unobserved,
                Duration::ZERO,
            ))
        })
    }
    fn open<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        _runtime: &'life1 RuntimeHandle,
        _registry: &'life2 RuntimeRegistry,
        options: SessionOptions,
    ) -> BoxFuture<'async_trait, Result<Box<dyn Session>, Refused>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            open_bounded(self, options, |_options| async {
                Err(Refused::new(Refusal::HandleClosed, "raw open not implemented in this example"))
            }).await
        })
    }
}

fn main() {
    let _hub = AgentsHub::with_drivers(vec![Arc::new(EchoDriver)], std::env::temp_dir());
}
```

The raw closure returns a refusal to stay minimal; a real driver returns its live `Box<dyn Session>` and implements `Session::{id, capabilities, attest, turn, cancel, close}`, pushing each `TurnFrame` through `FrameSink::push`. `open_bounded` runs shared option admission and applies `SessionOptions.timeout` once for direct `Driver::open` calls; the hub omits its own wrapper when it invoked the driver.

## Minimal ACP test double (`mock-acp`)

`register_acp_agent` verifies the executable and spawns it as an ACP stdio peer. A tiny newline-delimited JSON-RPC mock lets you test discovery, probe, and a turn without a real harness binary. Save it as `mock-acp`, make it executable (`chmod 755 mock-acp`), and place it on `PATH` (or pass its trust-verified absolute path).

```js
#!/usr/bin/env node
let buffer = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk) => {
  buffer += chunk;
  let index;
  while ((index = buffer.indexOf("\n")) !== -1) {
    const line = buffer.slice(0, index).trim();
    buffer = buffer.slice(index + 1);
    if (!line) continue;
    const request = JSON.parse(line);
    if (request.id === undefined) continue;
    const reply = (result) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: request.id, result }) + "\n");
    if (request.method === "initialize") {
      reply({ protocolVersion: 1, agentCapabilities: {} });
    } else if (request.method === "session/new") {
      reply({ sessionId: "mock-session" });
    } else if (request.method === "session/prompt") {
      process.stdout.write(JSON.stringify({
        jsonrpc: "2.0",
        method: "session/update",
        params: {
          sessionId: "mock-session",
          update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "OK" } },
        },
      }) + "\n");
      reply({ stopReason: "end_turn" });
    } else {
      reply({});
    }
  }
});
```

Then register and use it:

```rust,no_run
use agents_hub::discovery::ProbeEnv;
use agents_hub::{AcpAgentSpec, AgentsHub, Session, SessionOptions, TurnRequest};

async fn mock_acp_example(hub: &AgentsHub) -> Result<(), Box<dyn std::error::Error>> {
    let runtime = hub
        .register_acp_agent(AcpAgentSpec::new("mock-agent", "mock-acp"), &ProbeEnv::current())
        .await?;
    let session = hub.open_session(&runtime, SessionOptions::new(hub.cwd())).await?;
    let mut frames = Vec::<agents_hub::TurnFrame>::new();
    session.turn(TurnRequest::agentic("Hello"), &mut frames).await?;
    let _proof = session.close().await?;
    Ok(())
}
```

ACP v1 stdio keeps `streaming`, `cancel`, `permission_policy`, and `mcp_injection` (stdio) `Supported` even when `initialize` advertises no optional `agentCapabilities`. An empty `agentCapabilities: {}` narrows only `resume` to `protocol_unsupported`; HTTP/SSE MCP transport selection stays gated on advertised `mcpCapabilities`. `session/update` with `sessionUpdate: "agent_message_chunk"` and `content: { type: "text", text }` maps to `TurnFrame::Text { delta }`.

## Troubleshooting

### `UNTRUSTED_FILE` and `TrustFailureReason`

Discovery returns `Discovered::UntrustedFile(reason)` and issues no handle when executable trust verification fails. `Discovered::trust_failure_reason()` maps the detail back to `Option<TrustFailureReason>`; Native Shell reports the same literal on `DiscoveryFailureView.trustReason` (filled for `untrustedReasons`, `null` for `probeFailedReasons`) and on a thrown `UNTRUSTED_FILE` refusal's `trustReason`.

| `TrustFailureReason` | Meaning | Diagnosis and fix |
|---|---|---|
| `unreadable` | File metadata or bytes could not be read. | Check the resolved path and permissions; run as a user that can stat and read the file. |
| `not_regular_file` | The path is not a regular file. | Point the entry at the real executable, not a directory, socket, or device. |
| `not_executable` | No execute bit is set. | `chmod +x <path>` for your account. |
| `world_writable` | Mode has the world-write bit (`0o002`). | Remove world write (`chmod o-w <path>`); a user-private group (`0o020`) is not world-writable. |
| `foreign_owner` | Unix owner is neither root nor the calling user. | Install or `chown` the executable to your user (or root); reinstall via your package manager. |
| `identity_unobservable` | File identity could not be observed after canonicalization. | Check the filesystem supports inode/size/mtime metadata; reinstall on a local filesystem. |
| `identity_changed` | File identity changed between trust verification and launch revalidation. | Re-run discovery after upgrading the harness; avoid replacing binaries during launch. |
| `shebang_chain_too_deep` | A shebang interpreter chain exceeds four files. | Point the launcher at a direct interpreter or fewer wrapper scripts. |
| `shebang_line_too_long` | A shebang line exceeds 4096 bytes. | Shorten the interpreter line or invoke the interpreter directly. |
| `shebang_not_utf8` | The shebang line is not valid UTF-8. | Fix the script header encoding. |
| `empty_shebang` | A shebang line has no interpreter. | Add an interpreter path or remove the empty shebang. |
| `shebang_not_absolute` | The shebang interpreter path is not absolute. | Use an absolute path such as `#!/bin/sh` or `#!/usr/bin/env node`. |
| `dacl_unreadable` | Windows security descriptor or DACL could not be read. | Run with an account that can read the file's security descriptor. |
| `untrusted_dacl` | Windows DACL grants write access to an untrusted trustee. | Remove write ACEs for trustees outside you, `SYSTEM`, `Administrators`, and `TrustedInstaller`; reinstall via a trusted installer. |
| `untrusted_owner` | Windows file owner is not a trusted owner. | Take ownership (`takeown /F <path>`) or reinstall; trusted owners are you, `SYSTEM`, `Administrators`, and `TrustedInstaller`. |
| `unsupported_platform` | This platform cannot evaluate executable trust. | Run on Unix or Windows, or use a platform that implements trust checks. |

### `PROBE_FAILED` cold-start

`PROBE_FAILED` means the runtime probe could not complete a clean handshake (`is_retryable() == true`, `RecoveryClass::Retry`).

- The current ACP line derives the total handshake budget from every stage budget plus a reclaim cleanup margin (`STARTUP_BUDGET + INITIALIZE_BUDGET + SESSION_BUDGET + HANDSHAKE_CLEANUP_MARGIN`), so a slow first `initialize` no longer starves `session/new` below its own stage budget.
- Retry once after a cold start: a first launch can be slower than warm startup. Do not loop blindly; inspect `probe_for` versus `open_session` refusal details to see which stage failed.
- If persistent, check host login/authentication (the host owns credentials), verify the standalone binary starts from the same `PATH` and environment you launch with, and compare `probe_for(&runtime, profile)` with `open_session(&runtime, options)`.

See the [refusal code cheat sheet](concepts-and-security.md#refusal-code-cheat-sheet) for all 29 codes and their recovery classes.
