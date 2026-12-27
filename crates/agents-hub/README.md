# agents-hub

`agents-hub` is the local harness kernel for Rust. It discovers verified coding-agent harnesses on your `PATH`, opens bounded headless sessions, streams ordered frames, and proves process-tree reclaim on close.

Run `cargo add agents-hub` to install the crate with its default `all-drivers` feature set. You can also declare `agents-hub = "<version>"` with the version published on crates.io. The crate uses Rust edition 2024 and has MSRV `1.89`. For a slim kernel-only build, use `agents-hub = { version = "<version>", default-features = false }`.

## Minimal example

This example discovers installed harnesses, opens the first runtime that admits an `agentic` profile, runs one turn, and closes the session with a reclaim proof. Add `tokio` with the `macros` and `rt-multi-thread` features to your binary.

```rust,no_run
use std::time::Duration;

use agents_hub::{AgentsHub, Discovered, SessionOptions, TurnFrame, TurnRequest};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let hub = AgentsHub::new().with_cwd(std::env::current_dir()?);
    let report = hub.discover_default().await?;

    for (_, verdict) in report.candidates {
        let Discovered::Verified(runtime) = verdict else { continue };
        let options = SessionOptions::new(hub.cwd())
            .with_timeout(Some(Duration::from_secs(60)));
        let session = match hub.open_session(&runtime, options).await {
            Ok(session) => session,
            Err(error) => {
                eprintln!("open refused: {}", error.code.as_str());
                continue;
            }
        };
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

`SessionOptions::new` defaults to `SessionProfile::Agentic` and `PermissionMode::DenyAll`. An empty `cwd` passed to `open_session` uses `hub.cwd()`. `hub.discover_default()` and `hub.discover(&env)` scan the merged caller `PATH` in pure Rust with `PathEnrichment` (heuristic directories appended after the caller `PATH`, explicit `extra_dirs` prepended; Nix profile directories and macOS `/etc/paths` + `/etc/paths.d/*` included); use `DiscoveryOptions` with `hub.discover_with_options(options)` for `login_shell` (runs the user shell under the real `HOME`) or `extra_dirs`. On Windows, bare commands resolve through case-insensitive `PATHEXT` extensions (`.exe` first), and `.cmd`/`.bat` programs are invoked through a validated batch path. The former dead `Entry.probe` field is removed. See the [Rust quickstart](https://github.com/42ch-dev/agents-hub/blob/main/docs/quickstart-rust.md) for a walkthrough that checks `supported_profiles` and handles turn refusals explicitly.

## Features

`default` enables `all-drivers`. Use `default-features = false` to build only the kernel, then enable the drivers you need.

| Feature | Driver |
|---|---|
| `acp` | ACP over stdio. |
| `claude` | Claude Code SDK. |
| `codex` | Codex app-server. |
| `dsh` | DeepSeek Harness SDK. |
| `omp-rpc` | `omp --mode rpc` PureReasoning. |
| `omp-structured-shot` | `omp --mode json` StructuredShot over the `headless` transport. |
| `pi-rpc` | Pi JSONL RPC. |
| `all-drivers` | Enables all seven drivers above. |

The embedded `harnesses.json` manifest uses schema version 2 and declares 26 hosts with 29 execution-profile bindings. Opening a profile whose driver feature is disabled returns `UNSUPPORTED`, and the refusal names the Cargo feature that supplies the driver.

## Session profiles and options

Sessions run under one of three profiles:

- `agentic`: multi-turn tool sessions on `acp`, `claude`, `codex`, `dsh`, and `pi-rpc`. Requests use `TurnRequest::Agentic { prompt }`.
- `pure_reasoning`: sealed single-turn reasoning on `omp-rpc`. Requests use `TurnRequest::PureReasoning(PureReasoning)` with an explicit consent `Destination` and output schema. A prelude seal checks the destination and session state before sending any prompt.
- `structured_shot`: structured-output tasks on `claude`, `codex`, and `omp-structured-shot`. Requests use `TurnRequest::StructuredShot(StructuredShotTask::new(prompt, output_schema))`; task-scoped `.with_instructions(Some(...))` maps to each driver's sealed instruction surface, and portable schemas stay in the strict-object JSON Schema subset (`type: "object"`, `additionalProperties: false`, all properties `required`, nullable `["<type>", "null"]`, no `oneOf` + `const`).

`SessionOptions` carries `profile`, `binding`, `permission_mode`, `approval_handler`, `sandbox_policy`, `instructions`, `max_turns`, `env`, `cwd`, `timeout`, `model`, `resume`, and `mcp_servers`; `timeout` is the sole turn deadline (positive `Duration`, no cap) and `model` follows the binding's model-selection/provider/effort/tier flags. `inspect_profile*`, `run_once`, multimodal turns, `resume_token`, `steer`, structured `ToolCallUpdate`, `Plan`, rich `usage`, `prompt_dispatched`, and `Cleanup::NotNeeded` follow the [session options](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md#session-options-and-the-single-deadline) and [frames and opaque boundary](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md#frames-payload-fidelity-and-the-opaque-boundary) contracts. Always await `session.close()` and inspect its `ReclaimProof`.

## Model catalogs and session models

`AgentsHub::list_models(runtime)` reads only the verified host catalog binding; `agents_hub::classify` exposes `catalog_tier`/`catalog_reason`/`catalog_source`/`catalog_available`, refusals use `model catalog is <tier> (<reason>)`, and `advertised_models()` / `current_model()` cover `session_advertised` tiers. See the [catalog contract](https://github.com/42ch-dev/agents-hub/blob/main/docs/supported-harnesses.md#catalog-recipes-and-availability).

## Permission modes

`PermissionMode` is closed to `DenyAll` (default), `AllowAll`, `Default`, and `Interactive`. `AllowAll` and `Interactive` require `permission_policy` on an `agentic` session (`acp`, `claude`, `codex`); `Interactive` routes to `ApprovalHandler::approve` (`with_approval_handler`) and is fail-closed on a missing handler, error, timeout, or `Cancel`. Non-agentic profiles return `INVALID_INPUT` for `AllowAll`, `Interactive`, `resume`, MCP servers, `instructions`, and `max_turns`. Per-driver mapping is in the [permission mode rules](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md#permission-modes).

## Security and credentials

The kernel handles no provider secrets: driver children inherit the caller process environment unchanged (you own environment hygiene), and hosts authenticate themselves. Recognized auth failures return sanitized `HOST_AUTH_UNAVAILABLE`; `host_auth_status_for` / `host_auth_status_for_binding` report `HostAuthStatus`. See [credentials and process environment](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md#credentials-and-process-environment).

## Documentation

- [Repository README](https://github.com/42ch-dev/agents-hub/blob/main/README.md)
- [Rust quickstart](https://github.com/42ch-dev/agents-hub/blob/main/docs/quickstart-rust.md)
- [Supported harnesses and capability matrix](https://github.com/42ch-dev/agents-hub/blob/main/docs/supported-harnesses.md)
- [Concepts and security](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md)
- [Hosts and platforms](https://github.com/42ch-dev/agents-hub/blob/main/docs/hosts-and-platforms.md)
- [Native Shell crate](https://github.com/42ch-dev/agents-hub/tree/main/crates/agents-hub-nshm)

## License

Apache-2.0. See the repository [LICENSE](https://github.com/42ch-dev/agents-hub/blob/main/LICENSE) and [NOTICE](https://github.com/42ch-dev/agents-hub/blob/main/NOTICE).
