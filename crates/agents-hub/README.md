# agents-hub

`agents-hub` is the local harness kernel for Rust. It discovers verified coding-agent harnesses on your `PATH`, opens bounded headless sessions, streams ordered frames, and proves process-tree reclaim on close.

Run `cargo add agents-hub` to install the crate with its default `all-drivers` feature set. You can also declare `agents-hub = "<version>"` with the version published on crates.io. The crate uses Rust edition 2024 and has MSRV `1.89`. For a slim kernel-only build, use `agents-hub = { version = "<version>", default-features = false }`.

## Minimal example

This example discovers installed harnesses, opens the first runtime that admits an `agentic` profile, runs one turn, and closes the session with a reclaim proof. Add `tokio` with the `macros` and `rt-multi-thread` features to your binary.

```rust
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

`SessionOptions::new` defaults to `SessionProfile::Agentic` and `PermissionMode::DenyAll`. An empty `cwd` passed to `open_session` uses `hub.cwd()`. See the [Rust quickstart](https://github.com/42ch-dev/agents-hub/blob/main/docs/quickstart-rust.md) for a walkthrough that checks `supported_profiles` and handles turn refusals explicitly.

## Features

`default` enables `all-drivers`. Use `default-features = false` to build only the kernel, then enable the drivers you need.

| Feature | Driver |
|---|---|
| `acp` | ACP over stdio. |
| `claude` | Claude Code SDK. |
| `codex` | Codex app-server. |
| `dsh` | DeepSeek Harness SDK. |
| `omp-rpc` | `omp --mode rpc` PureReasoning. |
| `omp-structured-shot` | Experimental. `omp --mode json` StructuredShot over the `headless` transport. |
| `pi-rpc` | Pi JSONL RPC. |
| `all-drivers` | Enables all seven drivers above. |

The embedded `harnesses.json` manifest uses schema version 2 and declares 26 hosts with 29 execution-profile bindings. Opening a profile whose driver feature is disabled returns `UNSUPPORTED`, and the refusal names the Cargo feature that supplies the driver.

## Session profiles and options

Sessions run under one of three profiles:

- `agentic`: multi-turn tool sessions on `acp`, `claude`, `codex`, `dsh`, and `pi-rpc`. Requests use `TurnRequest::Agentic { prompt }`.
- `pure_reasoning`: sealed single-turn reasoning on `omp-rpc`. Requests use `TurnRequest::PureReasoning(PureReasoning)` with an explicit consent `Destination` and output schema. A prelude seal checks the destination and session state before sending any prompt.
- `structured_shot`: structured-output tasks on `claude`, `codex`, and `omp-structured-shot` (Experimental). Requests use `TurnRequest::StructuredShot(StructuredShotTask::new(prompt, output_schema))`.

`SessionOptions.timeout` is the only overall turn deadline. Zero or unrepresentable values return `INVALID_INPUT`, and any positive `Duration` is accepted with no fixed upper cap. `SessionOptions.model` is admitted on `agentic` and `structured_shot` when the driver supports model selection, and is rejected with `INVALID_INPUT` on `pure_reasoning`. A `Some(provider)` model override additionally requires `supports_model_provider` (`codex`, `dsh`, `omp-structured-shot`, and `pi-rpc`), returning `UNSUPPORTED` otherwise, and an exact catalog provider ID, returning `INVALID_INPUT` otherwise. `SessionOptions.binding` selects one named manifest binding when more than one binding owns the profile; a blank, unknown, or wrong-profile id returns `INVALID_INPUT`, and omitting it uses the first runnable binding in manifest order.

`AgentsHub::inspect_profile` and `AgentsHub::inspect_profile_binding` return one unified `ProfileBindingAdaptation` row for a verified runtime without spawning a driver, including `supports_model_provider`. `inspect_profile_binding` selects a named binding and returns `INVALID_INPUT` for a blank, unknown, or wrong-profile id. `AgentsHub::run_once` opens a session, runs one turn through the supplied `FrameSink`, and always closes the session, returning the turn outcome and reclaim proof.

`Session::turn` accepts any `FrameSink`, including `()`, `Vec<TurnFrame>`, closures `FnMut(TurnFrame) -> Result<(), Refused> + Send`, and mutex-wrapped frame vectors. Failed turns return `Err(Refused)` and never use a special stop variant. Always await `session.close()` and inspect its `ReclaimProof`. If an unreclaimed process tree is dropped, the kernel's `Drop` guard kills the process group as a fallback.

## Permission modes

`PermissionMode` is closed to three values:

- `DenyAll` (default) rejects every permission request the driver routes.
- `AllowAll` accepts permission requests the driver routes. On an `agentic` session, `AllowAll` requires `permission_policy` support (`acp`, `claude`, or `codex`) and otherwise returns `UNSUPPORTED` before spawn.
- `Default` fails closed on ACP by selecting a reject option, or cancelling when no reject option is offered. Codex sets `approval_policy: OnRequest` and declines or denies requests under both `DenyAll` and `Default`; Claude declines permission requests under both `DenyAll` and `Default`. Only `AllowAll` accepts Codex or Claude permission requests. Drivers without permission routing (`dsh`, `omp-rpc`, `omp-structured-shot`, and `pi-rpc`) preserve host or SDK defaults.

On non-agentic profiles, `AllowAll`, `resume`, and MCP servers return `INVALID_INPUT`. Read the [permission mode rules](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md#permission-modes) for the full policy.

## Security and credentials

- The kernel never reads, maps, injects, or logs provider credentials or credential files.
- Driver children inherit the caller process environment unchanged. You own environment hygiene before launching your process.
- Hosts own authentication through their stored login or inherited environment. Recognized authentication failures return `HOST_AUTH_UNAVAILABLE` with a constant per-host message and no child output in `Refused.message`. `AgentsHub::host_auth_status_for` reports the recorded `HostAuthStatus` for the first runnable binding owning the profile, and `AgentsHub::host_auth_status_for_binding` reports it for a named binding.

Read [credentials and process environment](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md#credentials-and-process-environment) for the authoritative security policy.

## Documentation

- [Repository README](https://github.com/42ch-dev/agents-hub/blob/main/README.md)
- [Rust quickstart](https://github.com/42ch-dev/agents-hub/blob/main/docs/quickstart-rust.md)
- [Supported harnesses and capability matrix](https://github.com/42ch-dev/agents-hub/blob/main/docs/supported-harnesses.md)
- [Concepts and security](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md)
- [Hosts and platforms](https://github.com/42ch-dev/agents-hub/blob/main/docs/hosts-and-platforms.md)
- [Native Shell crate](https://github.com/42ch-dev/agents-hub/tree/main/crates/agents-hub-nshm)

## License

Apache-2.0. See the repository [LICENSE](https://github.com/42ch-dev/agents-hub/blob/main/LICENSE) and [NOTICE](https://github.com/42ch-dev/agents-hub/blob/main/NOTICE).
