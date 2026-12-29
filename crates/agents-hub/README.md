# agents-hub

<p>
  <a href="https://crates.io/crates/agents-hub"><img alt="crates.io" src="https://img.shields.io/crates/v/agents-hub?label=crates.io&amp;color=c2410c"></a>
  <a href="https://docs.rs/agents-hub"><img alt="docs.rs" src="https://img.shields.io/docsrs/agents-hub?label=docs.rs"></a>
  <a href="https://github.com/42ch-dev/agents-hub/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/42ch-dev/agents-hub/actions/workflows/ci.yml/badge.svg?branch=main"></a>
  <a href="https://github.com/42ch-dev/agents-hub/blob/main/docs/hosts-and-platforms.md#version-and-feature-facts"><img alt="MSRV" src="https://img.shields.io/crates/msrv/agents-hub?label=MSRV&amp;color=475569"></a>
  <a href="https://github.com/42ch-dev/agents-hub/blob/main/LICENSE"><img alt="License: Apache-2.0" src="https://img.shields.io/badge/license-Apache--2.0-047857"></a>
</p>

`agents-hub` is the capability-typed local harness kernel for Rust. It discovers verified coding-agent harnesses on your `PATH`, opens bounded headless sessions, streams ordered frames, and proves process-tree reclaim on close.

Run `cargo add agents-hub` to install with default `all-drivers`, or declare `agents-hub = "<version>"` (using the published version on crates.io). For a slim kernel-only build, set `default-features = false`. Rust edition 2024, MSRV `1.89`.

## Minimal example

Add `tokio` with `macros` and `rt-multi-thread` to your binary:

```rust,no_run
use std::sync::Arc;
use std::time::Duration;

use agents_hub::{AgentsHub, Discovered, Session, SessionOptions, SessionProfile, TurnFrame, TurnRequest};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let hub = AgentsHub::new().with_cwd(std::env::current_dir()?);
    let report = hub.discover_default().await?;
    let mut runtime = None;
    for (_, verdict) in report.candidates {
        if let Discovered::Verified(handle) = verdict {
            if hub.supported_profiles(&handle)?.contains(&SessionProfile::Agentic) {
                runtime = Some(handle);
                break;
            }
        }
    }
    let Some(runtime) = runtime else {
        eprintln!("No verified agentic runtime found. Install a supported CLI or try the mock-acp test double: https://github.com/42ch-dev/agents-hub/blob/main/docs/quickstart-rust.md#minimal-acp-test-double-mock-acp");
        return Ok(());
    };
    let options = SessionOptions::new(hub.cwd()).with_timeout(Some(Duration::from_secs(60)));
    let session: Arc<dyn Session> = Arc::from(hub.open_session(&runtime, options).await?);
    let mut stream = Arc::clone(&session).turn_stream(TurnRequest::agentic("Reply with OK".to_owned()));
    let outcome = async move {
        while let Some(frame) = stream.next_frame().await? {
            if let TurnFrame::Text { delta } = frame { print!("{delta}"); }
        }
        stream.finish().await
    }.await;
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
        "\nreclaim={:?} reason={:?} leader={:?} tree={:?} abort={:?} cleanup={:?}",
        proof.class(), proof.reason, proof.leader_exit, proof.tree_exit, proof.abort, proof.cleanup
    );
    let outcome = outcome?;
    println!("stop={:?}", outcome.stop);
    Ok(())
}
```

`SessionOptions::new` defaults to `SessionProfile::Agentic` and `PermissionMode::DenyAll`. An empty `cwd` passed to `open_session` falls back to `hub.cwd()`. See the [Rust quickstart](https://github.com/42ch-dev/agents-hub/blob/main/docs/quickstart-rust.md) for a walkthrough that checks `supported_profiles` and handles turn refusals explicitly.

## Features

| Feature | Driver |
|---|---|
| `acp` | ACP over stdio. |
| `claude` | Claude Code SDK. |
| `codex` | Codex app-server. |
| `dsh` | DeepSeek Harness SDK. |
| `omp-rpc` | `omp --mode rpc` PureReasoning. |
| `omp-structured-shot` | `omp --mode json` StructuredShot over the `headless` transport. |
| `pi-rpc` | Pi JSONL RPC. |
| `all-drivers` | Default. Enables all seven drivers above. |

The embedded `harnesses.json` manifest (schema version 2) declares 26 hosts and 29 execution-profile bindings. Opening a profile whose driver feature is disabled returns `UNSUPPORTED` and names the required Cargo feature.

## Contract highlights

- **Discovery:** `hub.discover_default()` and `hub.discover(&env)` scan the merged caller `PATH` in pure Rust with `PathEnrichment` (appending heuristic directories, prepending explicit `extra_dirs`; Nix profiles and macOS `/etc/paths` + `/etc/paths.d/*` included). Use `DiscoveryOptions` with `hub.discover_with_options(options)` for opt-in `login_shell` probing (runs the user shell under the real `HOME`) or `extra_dirs`. On Windows, bare commands resolve through case-insensitive `PATHEXT` (`.exe` first) with validated `.cmd`/`.bat` invocation.
- **Session profiles:**
  - `agentic`: multi-turn tool sessions on `acp`, `claude`, `codex`, `dsh`, and `pi-rpc` (`TurnRequest::Agentic { prompt }`).
  - `pure_reasoning`: sealed single-turn reasoning on `omp-rpc` (`TurnRequest::PureReasoning(PureReasoning)`) with an explicit consent `Destination`, output schema, and fail-closed prelude seal.
  - `structured_shot`: structured-output tasks on `claude`, `codex`, and `omp-structured-shot` (`TurnRequest::StructuredShot(StructuredShotTask::new(prompt, output_schema))`); `.with_instructions(Some(...))` maps to each driver's sealed instruction surface, and portable schemas stay in strict-object JSON Schema (`type: "object"`, `additionalProperties: false`, all properties `required`, nullable `["<type>", "null"]`, no `oneOf` + `const`).
- **Options & lifecycle:** `SessionOptions` carries `profile`, `binding`, `permission_mode`, `approval_handler`, `sandbox_policy`, `instructions`, `max_turns`, `env`, `cwd`, `timeout` (the sole turn deadline, positive `Duration`, no cap), `model`, `reasoning_effort`, `resume`, and `mcp_servers`. `inspect_profile*`, `run_once`, multimodal turns, `resume_token`, `steer`, structured `ToolCallUpdate`, `Plan`, rich `usage`, `prompt_dispatched`, and `Cleanup::NotNeeded` follow [session options](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md#session-options-and-the-single-deadline) and [frames and opaque boundary](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md#frames-payload-fidelity-and-the-opaque-boundary). Always await session.close() on every exit path and inspect the returned ReclaimProof.
- **Streaming, lookup and shutdown:** `session.turn_stream(request)` / `TurnStream::from_arc` provide a bounded pull-based async stream (`next_frame`, `finish`, `cancel`, `steer`, `session_arc`); `hub.find_runtime` resolves an id or alias to a verified runtime; `hub.close_all()` closes every open hub session and aggregates reclaim proofs. `error.code.is_retryable()` and `error.code.recovery_class()` classify all 29 `Refusal` codes. See the [refusal cheat sheet](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md#refusal-code-cheat-sheet) and [Rust quickstart](https://github.com/42ch-dev/agents-hub/blob/main/docs/quickstart-rust.md).
- **Model catalogs:** `AgentsHub::list_models(runtime)` reads only the verified host catalog binding; `agents_hub::classify` exposes `catalog_tier` / `catalog_reason` / `catalog_source` / `catalog_available`, refusals report `model catalog is <tier> (<reason>)`, and `advertised_models()` / `current_model()` cover `session_advertised` tiers. See the [catalog contract](https://github.com/42ch-dev/agents-hub/blob/main/docs/supported-harnesses.md#catalog-recipes-and-availability).
- **Permission modes:** `PermissionMode` is closed to `DenyAll` (default), `AllowAll`, `Default`, and `Interactive`. `AllowAll` and `Interactive` require `permission_policy` on an `agentic` session (`acp`, `claude`, `codex`); `Interactive` routes to `ApprovalHandler::approve` (`with_approval_handler`) and fails closed on missing handler, error, timeout, or `Cancel`. Non-agentic profiles return `INVALID_INPUT` for `AllowAll`, `Interactive`, `resume`, MCP servers, `instructions`, and `max_turns`. See [permission mode rules](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md#permission-modes).
- **Security:** Zero kernel credential handling. Driver children inherit the caller process environment unchanged; hosts authenticate themselves. Recognized auth failures return sanitized `HOST_AUTH_UNAVAILABLE`, and `host_auth_status_for` / `host_auth_status_for_binding` report `HostAuthStatus`. See [credentials and process environment](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md#credentials-and-process-environment).

## Documentation

- [Repository README](https://github.com/42ch-dev/agents-hub/blob/main/README.md)
- [Rust quickstart](https://github.com/42ch-dev/agents-hub/blob/main/docs/quickstart-rust.md)
- [Supported harnesses and capability matrix](https://github.com/42ch-dev/agents-hub/blob/main/docs/supported-harnesses.md)
- [Concepts and security](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md)
- [Hosts and platforms](https://github.com/42ch-dev/agents-hub/blob/main/docs/hosts-and-platforms.md)
- [Native Shell crate](https://github.com/42ch-dev/agents-hub/tree/main/crates/agents-hub-nshm)

## License

Apache-2.0 — see [LICENSE](https://github.com/42ch-dev/agents-hub/blob/main/LICENSE) and [NOTICE](https://github.com/42ch-dev/agents-hub/blob/main/NOTICE).
