# agents-hub

**English** | [中文](README.zh-CN.md)

`agents-hub` is a capability-typed local kernel and Native Shell boundary that discovers verified headless coding-agent harnesses, streams bounded sessions, and proves process-tree reclaim on close.

## Quickstart

### Rust

Run `cargo add agents-hub` to add the kernel with its default `all-drivers` feature set, or declare `agents-hub = "<version>"` using the version on crates.io. A binary that uses `#[tokio::main]` also needs `tokio` with the `macros` and `rt-multi-thread` features.

```toml
[dependencies]
agents-hub = "<version>"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

The example below scans your `PATH` in pure Rust, opens the first verified runtime that admits an `agentic` profile, runs one prompt into a `Vec<TurnFrame>` sink, and closes with a reclaim proof. `SessionOptions::new` defaults to `SessionProfile::Agentic` and `PermissionMode::DenyAll`.

```rust,no_run
use std::time::Duration;

use agents_hub::{AgentsHub, Discovered, SessionOptions, SessionProfile, TurnFrame, TurnRequest};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cwd = std::env::current_dir()?;
    let hub = AgentsHub::new();
    let report = hub.discover_default().await?;

    for (_, verdict) in report.candidates {
        let Discovered::Verified(runtime) = verdict else {
            continue;
        };
        if !hub.supported_profiles(&runtime)?.contains(&SessionProfile::Agentic) {
            continue;
        }
        let options = SessionOptions::new(cwd.clone()).with_timeout(Some(Duration::from_secs(60)));
        let session = match hub.open_session(&runtime, options).await {
            Ok(session) => session,
            Err(error) => {
                eprintln!("open refused: {} ({})", error.code.as_str(), error.message);
                continue;
            }
        };
        let mut frames = Vec::<TurnFrame>::new();
        match session
            .turn(TurnRequest::Agentic { prompt: "Reply with OK".to_owned() }, &mut frames)
            .await
        {
            Ok(outcome) => println!("stop={:?} frames={}", outcome.stop, frames.len()),
            Err(error) => eprintln!("turn refused: {}", error.code.as_str()),
        }
        let proof = session.close().await?;
        println!("reclaim={:?}", proof.class());
        break;
    }
    Ok(())
}
```

### Native Shell

Declare `agents-hub-nshm` in `nsh.json`. Its default feature set is `[]`, so enable `all-drivers` or the specific driver features you need. TypeScript imports the registered module name `"agents-hub"`, and `"version": "<version>"` refers to the crate version on crates.io.

```json
{
  "dependencies": {
    "agents-hub-nshm": {
      "version": "<version>",
      "features": ["all-drivers"]
    }
  }
}
```

The boundary exposes only `AgentsHub` and `Session`, so host commands, paths, and process IDs stay inside the kernel. Replace the `cwd` value with your project directory.

```ts
import { AgentsHub } from "agents-hub";

const hub = await AgentsHub.open({ cwd: "/path/to/project" });
try {
  const discovery = await hub.discover();
  const runtime = discovery.runtimes.find((candidate) =>
    discovery.adaptations.some(
      (row) => row.entry === candidate.entry && row.supportedProfiles.includes("agentic"),
    ),
  );
  if (!runtime) throw new Error("No trusted runtime with an agentic binding was found");

  const session = await hub.openSession(runtime, {
    profile: "agentic",
    timeoutMs: 60_000,
  });
  try {
    const deltas: string[] = [];
    const outcome = await session.turn({ prompt: "Reply with OK" }, (frame) => {
      if (frame.kind === "text") deltas.push(frame.delta);
    });
    console.log(deltas.join(""), outcome.stop.reason);
  } finally {
    const proof = await session.close();
    console.log("reclaim:", proof.class);
  }
} finally {
  await hub.close();
}
```

## Security and permissions

- **Zero kernel credential handling.** The kernel never reads, maps, injects, or logs provider API keys or credential environment values. Harnesses authenticate from their own stored login or from inherited environment variables. Recognized authentication failures return a sanitized `HOST_AUTH_UNAVAILABLE` refusal that never copies child output into `Refused.message`.
- **Caller environment inheritance.** Production driver children inherit the caller process environment unchanged, with no `env_clear()` and no allowlist scrubbing. In Native Shell apps, this inheritance is not filtered by the `nsh.json` JavaScript `process.env` allowlist. You control which environment variables the caller process holds before launch.
- **Closed permission modes.** `DenyAll` is the default and rejects every permission request the driver routes. `Default` fails closed on ACP by selecting a reject option or cancelling when none is offered. `Interactive` routes each request to the session's `ApprovalHandler` (Rust) or `onApproval` callback (Native Shell) and is fail-closed: a missing handler, handler error, timeout or `Cancel` denies or cancels. Codex sets `AskForApproval::Never` for `DenyAll` and `AskForApproval::OnRequest` for `Default`, `AllowAll`, and `Interactive`, with `ApprovalsReviewer::User` on thread start, resume and structured-shot turns so host auto-review cannot widen the client policy; under `DenyAll` without an explicit `SandboxPolicy` it also pins a read-only sandbox. Only `AllowAll` accepts Codex approval requests, `Interactive` asks the approval handler, and `Default` declines or denies them. Claude routes tool permission requests and denies them under `DenyAll` and `Default`; only `AllowAll` allows them. `acp`, `claude`, and `codex` declare `permission_policy` and route permission decisions; drivers without permission routing (`dsh`, `omp-rpc`, `omp-structured-shot`, and `pi-rpc`) preserve host or SDK defaults and refuse `AllowAll` and `Interactive`.

Read the full [credentials and process environment policy](docs/concepts-and-security.md#credentials-and-process-environment) and [permission mode rules](docs/concepts-and-security.md#permission-modes).

## What it does

- Keeps adopter integration low-friction: pure-Rust `PATH` discovery, verified opaque runtime handles, and default `all-drivers` support. A login-shell probe that runs the user shell under the real `HOME` is available only as an explicit opt-in.
- Declares driver capabilities and support levels up front, probes handshakes without a model prompt, and routes sessions through ordered multi-binding host definitions (`SessionOptions.binding` / `ContractView.binding`) with per-binding `host_auth_status_for_binding` tracking.
- Supports three session profiles: `agentic`, `pure_reasoning`, and `structured_shot`, including `claude` `permission_policy`, `structured_shot`, `StreamEvent` partial streaming, and structured auth refusal.
- Streams ordered `text`, `thought`, `tool_call`, `tool_call_update`, `status`, and `plan` frames; `tool_call_update` carries optional structured `status`, `isError`, `exitCode`, and `diff` alongside output. Model and tool payloads pass through faithfully, and only opaque metadata is validated at the Native Shell boundary; an explicit 64 MiB per-turn frame memory guard returns `PROTOCOL_ERROR` instead of silently truncating frames.
- Applies one overall turn deadline (`SessionOptions.timeout` or `timeoutMs`), cooperative cancellation, supervised process-tree reclaim with a `ReclaimProof`, and forced `Drop` cleanup for unreclaimed trees.
- Binds `pure_reasoning` turns to a consent destination and runs an 8-step prelude seal that fails closed with zero prompt writes on mismatch.
- Uses a single failure channel: `Result::Err(Refused)` in Rust or a rejected Promise in Native Shell. Also provides `inspect_profile` / `inspect_profile_binding`, `probe_for` / `probe_for_binding`, one-shot `run_once` / `runOnce`, layered model catalog discovery with tiered catalogs (`catalog`, `default_only`, `session_advertised`, and `unavailable` — `default_only` still lists default models), real (`kind: "real"`) versus `host_managed` providers, model and provider selection plus optional `reasoning_effort` / `service_tier` (`supports_model_selection` / `supportsModelSelection`, `supports_model_provider` / `supportsModelProvider`, `supports_reasoning_effort` / `supportsReasoningEffort`, `supports_service_tier` / `supportsServiceTier`), open-session `advertised_models` / `current_model` / `set_model` (NSHM `advertisedModels` / `currentModel` / `setModel`), `Refused.prompt_dispatched` (NSHM `promptDispatched`), `Cleanup::NotNeeded` (NSHM `"not_needed"`), `DiscoveryOptions` / `discover_with_options` (NSHM `discover(options?)`), structured-shot optional `instructions` across `omp-structured-shot`, `claude` and `codex`, resume, MCP injection, and custom ACP agent registration. NSHM closes its enums as `PropEnum` string-literal unions, uses a tagged `McpServerView` union, exposes `Session.id()` / `capabilities()`, adds `FrameView` `"plan"`, and rejects disposed hub/session calls with `HANDLE_CLOSED`. The current surface adds interactive HITL approvals (`PermissionMode::Interactive`, `ApprovalHandler` / `onApproval`, `ApprovalRequestView`, `ApprovalOptionView`, `ApprovalDecisionView`), multimodal `ContentBlock` / `TurnRequestView.attachments` (`text`, `image_base64`, `image_path`, `file_ref`), closed-loop `resumeToken()` / `resume`, mid-turn `steer()`, `SandboxPolicy` (`SandboxPolicyView`), agentic `instructions` / `maxTurns` and `env`, rich `UsageView` fields (`cacheReadTokens`, `cacheWriteTokens`, `reasoningTokens`, `costUsd`, `contextWindowUsed`, `contextWindowSize`), actionable refusal codes (`RATE_LIMITED`, `QUOTA_EXCEEDED`, `MODEL_NOT_FOUND`, `CONTEXT_OVERFLOW`), and sanitized discovery failure reasons (`probeFailedReasons`, `untrustedReasons`).
- Implements `FrameSink` for closures, `()`, `Vec<TurnFrame>`, and `Mutex` or `Arc<Mutex<Vec<TurnFrame>>>` without requiring `Sync`.

## Non-goals

- No PTY, terminal UI, or interactive TUI transport layer.
- No hosted service, credential vault, or provider proxy. Harnesses own and store their credentials.
- No arbitrary permission-callback hooks. Permission policy is a closed mode enum; `Interactive` routes per-request approvals through one fail-closed `onApproval` callback.

## Dual hosts: Rust and Native Shell

| Host | Crate | Role |
|---|---|---|
| Rust | [`agents-hub`](crates/agents-hub/README.md) | Kernel contracts, manifest and discovery runtime, supervision and reclaim proofs, host traits, and feature-gated drivers. |
| Native Shell (NSHM) | [`agents-hub-nshm`](crates/agents-hub-nshm/README.md) | Opaque Native Shell 0.11 module boundary exposing only `AgentsHub` and `Session`. |

Both crates share the same kernel. Apache-2.0 licensed, Rust edition 2024. `agents-hub` has MSRV `1.89`, and `agents-hub-nshm` has MSRV `1.97` because of its `nsh-core` 0.11.0 floor.

## Features

`agents-hub` defaults to `all-drivers` so the first session works out of the box. Use `default-features = false` for the slim kernel-only build. `agents-hub-nshm` forwards each driver feature explicitly and defaults to `[]`.

| Feature | `agents-hub` | `agents-hub-nshm` |
|---|---|---|
| `default` | `all-drivers` | `[]` (none) |
| `acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `omp-structured-shot`, `pi-rpc` | yes | forwarded to `agents-hub` |
| `all-drivers` | yes (all seven drivers) | yes (all seven drivers) |
| `omp-structured-shot` tier label | **Experimental** | **Experimental** |

Opening a session for a runtime whose driver feature is disabled returns `UNSUPPORTED`, and the refusal names the Cargo feature that supplies the driver. Published crates ship no test-only Cargo features or mock artifacts.

## Supported harnesses

The built-in manifest (`crates/agents-hub/harnesses.json`, schema version 2) declares 26 hosts and 29 execution-profile bindings: 23 `acp`, 3 `native_sdk` (`claude`, `codex`, and `dsh`), 2 `rpc` (`omp-rpc` and `pi-rpc`), and 1 `headless` (`omp-structured-shot`, **Experimental**). `dsh` declares ordered multi-binding routing with a primary `native_sdk` binding and an `acp` fallback (`--profile acp`).

See [Supported harnesses](docs/supported-harnesses.md) for the manifest table and capability matrix. Verification tiers use three labels:

- **Supported**: the binding driver is implemented for the profile and covered by deterministic fixture tests. Live-binary evidence, when available, is recorded in the release verification log.
- **Experimental**: implemented and usable, but not yet committed to stability. `omp-structured-shot` is **Experimental** even where its `output_schema` code-level support is `CapabilitySupport::Supported`.
- **Detection-only**: discovery can find and trust-verify the executable, but no session wire behavior is asserted. `pig` is Detection-only and is not a built-in harness.

CI does not execute real harness binaries. Dated live verification results belong in the release verification log.

## OS, shells, and CI

- Linux, macOS, and Windows support runtime sessions. PR CI runs on Ubuntu Linux (`ubuntu-latest`); macOS, Windows, and Nix run in dedicated off-PR workflows (`macos.yml`, `windows.yml`, and `nix.yml`) on pushes to `main`, the daily schedule, and manual dispatch. See [Hosts and platforms](docs/hosts-and-platforms.md) for current CI triggers.
- The Windows workflow verifies clippy, the `agents-hub-nshm` check, and Windows library and integration tests on `windows-latest`, covering NTFS DACL/SID executable trust, `PATHEXT`/`.cmd` discovery with validated batch invocation, and Win32 Job Object supervision with PID-list reclaim observation.
- Default discovery scans the caller `PATH` in pure Rust. On Windows it resolves `PATHEXT` extensions (`.exe` first) and validates `.cmd`/`.bat` argv. The opt-in login-shell probe runs the user shell under the real `HOME` and covers `zsh`, `bash`, and `fish` with a `/bin/sh` fallback.

## Desktop workbench

[`apps/workbench`](apps/workbench/README.md) is the Native Shell 0.11 desktop app `dev.42ch.agents-hub.workbench` for interactive discovery, profile inspection, probes, and all three session profiles. It displays per-binding `hostAuth` badges, the `PermissionMode` selector (`none` / `denyAll` default / `default` / `allowAll` / `interactive`), HITL approval prompts, multimodal attachments, resume token + Resume, `SandboxPolicy`/`instructions`/`maxTurns`, mid-turn `steer()`, `Plan`/structured `tool_call_update`/rich `UsageView` rendering, sanitized discovery failure reasons, `agentic` and `structured_shot` model selection, turn `usage` summaries, and a binding selector when multiple bindings own a profile. Its **Loopback / Mock** mode uses the non-published `crates/agents-hub-dev` crate and a `127.0.0.1`-only helper script for local development. Production drivers contain no loopback URL inference or synthetic `models.yml` branches. [`examples/mstar-factory-desktop`](examples/mstar-factory-desktop/README.md) demonstrates `mcpServers` wiring on `agentic` sessions.

## Known limitations

- Windows runtime support is verified by the off-PR `windows.yml` workflow on `windows-latest` (NTFS DACL/SID executable trust, `PATHEXT`/`.cmd` discovery with validated batch invocation, and Win32 Job Object supervision with PID-list reclaim observation). There is no PTY or TUI transport and no PowerShell or `cmd` login-shell probe.
- On Unix, process reclaim is process-group scoped: a descendant that calls `setsid()` escapes the supervised process group and is not observed or signalled by the group-scoped reclaim ladder.
- Native Shell testing helpers live only in the non-published workspace crate `crates/agents-hub-dev` (`publish = false`); no standalone testing crate is published to crates.io. Its `supervise` module re-includes `crates/agents-hub/src/supervise/{reclaim,request,spawn,tree}.rs` (and `win32_job.rs` on Windows) through `#[path]` attributes.
- `flake.nix` pins a fenix Rust `1.97.0` toolchain source and commits a `flake.lock`; its devShell provides pinned Rust/Node and basic build tooling (not the 26 harness CLIs), and the dedicated off-PR `nix.yml` workflow validates locked metadata, flake checks, and the dev shell on Ubuntu Linux. `nix develop` remains optional tooling outside PR CI.

## Documentation

- [Rust quickstart](docs/quickstart-rust.md)
- [Native Shell quickstart](docs/quickstart-nshm.md)
- [Concepts and security](docs/concepts-and-security.md)
- [Hosts and platforms](docs/hosts-and-platforms.md)
- [Supported harnesses](docs/supported-harnesses.md)
- [`agents-hub` crate README](crates/agents-hub/README.md)
- [`agents-hub-nshm` crate README](crates/agents-hub-nshm/README.md)

## License and notice

Apache-2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
