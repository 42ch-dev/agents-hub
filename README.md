<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/hero-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/hero-light.svg">
    <img alt="agents-hub: capability-typed local kernel and Native Shell boundary for headless coding-agent harnesses" src="docs/assets/hero-light.svg" width="100%">
  </picture>
</p>

<p align="center">
  <a href="https://crates.io/crates/agents-hub"><img alt="crates.io agents-hub" src="https://img.shields.io/crates/v/agents-hub?label=agents-hub&amp;color=c2410c"></a>
  <a href="https://crates.io/crates/agents-hub-nshm"><img alt="crates.io agents-hub-nshm" src="https://img.shields.io/crates/v/agents-hub-nshm?label=agents-hub-nshm&amp;color=2563eb"></a>
  <a href="https://docs.rs/agents-hub"><img alt="docs.rs" src="https://img.shields.io/docsrs/agents-hub?label=docs.rs"></a>
  <a href="https://github.com/42ch-dev/agents-hub/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/42ch-dev/agents-hub/actions/workflows/ci.yml/badge.svg?branch=main"></a>
  <a href="LICENSE"><img alt="License: Apache-2.0" src="https://img.shields.io/badge/license-Apache--2.0-047857"></a>
  <a href="docs/hosts-and-platforms.md#version-and-feature-facts"><img alt="MSRV" src="https://img.shields.io/crates/msrv/agents-hub?label=MSRV&amp;color=475569"></a>
</p>

<p align="center"><strong>English</strong> &middot; <a href="README.zh-CN.md">中文</a></p>

Integrating headless coding-agent CLIs directly means juggling fragile process spawning, inconsistent framing, and orphaned child trees. `agents-hub` gives Rust and Native Shell applications one capability-typed local kernel that discovers verified harnesses, streams bounded sessions over typed profiles, and proves process-tree reclaim on close.

## At a glance

| Area | Contract |
|---|---|
| Discovery & capabilities | Pure-Rust `PATH` discovery with verified opaque runtime handles, optional opt-in login-shell probe (real `HOME`), custom ACP agent registration, and sanitized failure reasons (`probeFailedReasons`, `untrustedReasons`). Probes handshakes without sending a model prompt and tracks per-binding host authentication status (`host_auth_status_for_binding`). |
| Profiles & models | Ordered multi-binding host routing (`SessionOptions.binding` / `ContractView.binding`) across `agentic`, `pure_reasoning` (consent destination + 8-step fail-closed prelude seal), and `structured_shot` (optional `instructions` on `omp-structured-shot`, `claude`, and `codex`). Includes `inspect_profile*`, `probe_for*`, one-shot `run_once` / `runOnce`, tiered model catalogs (`catalog`, `default_only`, `session_advertised`, `unavailable`), real (`kind: "real"`) vs `host_managed` providers, selection with optional `reasoning_effort` / `service_tier`, and open-session `advertised_models` / `current_model` / `set_model`. |
| Streaming & approvals | Ordered `text`, `thought`, `tool_call`, `tool_call_update` (optional `status`, `isError`, `exitCode`, `diff`), `status`, and `plan` frames with faithful payload passthrough and a 64 MiB per-turn guard returning `PROTOCOL_ERROR`. Supports interactive HITL approvals (`PermissionMode::Interactive`, `ApprovalHandler` / `onApproval`), multimodal `ContentBlock` / `attachments` (`text`, `image_base64`, `image_path`, `file_ref`), mid-turn `steer()`, `resumeToken()` / `resume`, `SandboxPolicy`, agentic `instructions` / `maxTurns` / `env`, MCP injection (`McpServerView` tagged union), rich `UsageView` fields, and `FrameSink` for closures, `()`, `Vec<TurnFrame>`, and `Mutex` / `Arc<Mutex<Vec<TurnFrame>>>` (no `Sync` required). |
| Supervision & reclaim | Single overall turn deadline (`SessionOptions.timeout` / `timeoutMs`), cooperative cancellation, supervised process-tree reclaim with a `ReclaimProof` (`Cleanup::NotNeeded` / `"not_needed"`), and forced `Drop` cleanup for unreclaimed trees. |
| Errors & lifecycle | Single failure channel (`Result::Err(Refused)` or rejected Promise) with `prompt_dispatched` / `promptDispatched` and actionable codes (`RATE_LIMITED`, `QUOTA_EXCEEDED`, `MODEL_NOT_FOUND`, `CONTEXT_OVERFLOW`, `HOST_AUTH_UNAVAILABLE`, `UNSUPPORTED`, `PROTOCOL_ERROR`, `HANDLE_CLOSED`). NSHM closes enums as `PropEnum` unions, exposes `Session.id()` / `capabilities()`, and validates only opaque metadata at the boundary. |

## Quickstart

### Rust

Add `agents-hub` (default feature: `all-drivers`) and `tokio` with `macros` and `rt-multi-thread`. Replace `<version>` with the version on crates.io, or run `cargo add agents-hub`.

```toml
[dependencies]
agents-hub = "<version>"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

This snippet scans `PATH` in pure Rust, opens the first verified runtime that supports `agentic`, runs one prompt into a `Vec<TurnFrame>` sink, and closes with a reclaim proof. `SessionOptions::new` defaults to `SessionProfile::Agentic` and `PermissionMode::DenyAll`.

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

Declare `agents-hub-nshm` in `nsh.json` with the driver features you need (default is `[]`). Replace `<version>` with the version on crates.io, and import the registered module name `"agents-hub"` from TypeScript.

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

The boundary exposes only `AgentsHub` and `Session`; host commands, paths, and process IDs stay inside the kernel. Replace `cwd` with your project directory.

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

- **Zero kernel credential handling.** The kernel never reads, maps, injects, or logs provider API keys or credential environment values. Harnesses authenticate from their stored login or inherited environment variables. Recognized auth failures return a sanitized `HOST_AUTH_UNAVAILABLE` refusal without copying child output into `Refused.message`.
- **Caller environment inheritance.** Production driver children inherit the caller process environment unchanged, with no `env_clear()` or allowlist scrubbing. You control which environment variables the caller process holds before launch.
- **Closed permission modes.** `DenyAll` is the default and rejects routed permission requests; `Default` fails closed; `AllowAll` and `Interactive` require declared `permission_policy`. `Interactive` routes each request to `ApprovalHandler` (Rust) or `onApproval` (Native Shell) and fails closed on a missing handler, error, timeout, or `Cancel`.

> [!IMPORTANT]
> In Native Shell apps, driver child environment inheritance is **not** filtered by the `nsh.json` JavaScript `process.env` allowlist.

See [credentials and process environment](docs/concepts-and-security.md#credentials-and-process-environment) and [permission mode rules](docs/concepts-and-security.md#permission-modes) for per-driver mappings (Codex sandbox pinning, Claude routing, and drivers without permission routing).

## Supported harnesses and verification tiers

The built-in manifest (`crates/agents-hub/harnesses.json`, schema version 2) declares **26 hosts** and **29 execution-profile bindings**: 23 `acp`, 3 `native_sdk` (`claude`, `codex`, `dsh`), 2 `rpc` (`omp-rpc`, `pi-rpc`), and 1 `headless` (`omp-structured-shot`). `dsh` declares ordered multi-binding fallback from `native_sdk` to `acp` (`--profile acp`).

Verification evidence is tracked separately from code-level capability support in [supported harnesses](docs/supported-harnesses.md) and [verification tiers](docs/supported-harnesses.md#verification-tiers):

| Tier | Hosts | Status |
|---|---|---|
| Live-verified (single host, single version) | `omp 19.8.14` (`acp`, `omp-rpc`, `omp-structured-shot`) | `omp-structured-shot` passes multi-turn, retry, cancel, timeout, and 10-cycle clean-reclaim soak (`Supported`). `omp-rpc` cancel measures `26–41 ms` vs `20 ms` host threshold. `acp` returns `-32603` on an empty private `HOME`. |
| Historical pending recheck | `codex`, `dsh`, `opencode`, `kimi`, `pi` | Previously verified; pending recheck against current releases. |
| Fixture-only | `claude` | Deterministic fixtures only (`permission_policy`, `structured_shot`, `StreamEvent` partial streaming, structured auth refusal). |
| Unverified community ACP claims | 19 hosts | Unverified against real binaries; risk notes such as `qwen --experimental-skills` are documented under [community ACP claims](docs/supported-harnesses.md#unverified-community-acp-claims-19-hosts). |

> [!NOTE]
> CI executes deterministic fixture tests only and does not run real harness binaries.

## Dual hosts and features

Both crates share the same kernel, use Rust edition 2024, and ship under Apache-2.0.

| Host | Crate | Default features | MSRV | Floor |
|---|---|---|---|---|
| Rust | [`agents-hub`](crates/agents-hub/README.md) | `all-drivers` | `1.89` | — |
| Native Shell (NSHM) | [`agents-hub-nshm`](crates/agents-hub-nshm/README.md) | `[]` | `1.97` | `nsh-core` `0.11.0` |

| Feature | `agents-hub` | `agents-hub-nshm` |
|---|---|---|
| `default` | `all-drivers` | `[]` (none) |
| `acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `omp-structured-shot`, `pi-rpc` | yes | forwarded to `agents-hub` |
| `all-drivers` | yes (7 drivers) | yes (7 drivers) |

Use `default-features = false` on `agents-hub` for a slim kernel-only build. Opening a session whose driver feature is disabled returns `UNSUPPORTED` and names the required Cargo feature. Published crates ship no test-only Cargo features or mock artifacts.

## Platforms and CI

- **Runtime support:** Linux, macOS, and Windows. PR CI runs on `ubuntu-latest`; `macos.yml`, `windows.yml`, and `nix.yml` run on pushes to `main`, daily schedule, and manual dispatch. See [hosts and platforms](docs/hosts-and-platforms.md) for triggers.
- **Windows coverage:** `windows.yml` checks clippy, `agents-hub-nshm`, and Windows library/integration tests on `windows-latest`, covering NTFS DACL/SID trust, `PATHEXT`/`.cmd` discovery with validated batch invocation, and Win32 Job Object supervision with PID-list reclaim observation.
- **Discovery shells:** Default discovery scans `PATH` in pure Rust (Windows resolves `PATHEXT`, `.exe` first, and validates `.cmd`/`.bat` argv). Opt-in login-shell probing runs the user shell under the real `HOME` (`zsh`, `bash`, `fish`, `/bin/sh` fallback).

## Desktop workbench

[`apps/workbench`](apps/workbench/README.md) is the Native Shell 0.11 desktop app (`dev.42ch.agents-hub.workbench`) for interactive discovery, profile inspection, probes, and all three profiles. It surfaces per-binding `hostAuth` badges, `PermissionMode` selection (`none` / `denyAll` default / `default` / `allowAll` / `interactive`), HITL approval prompts, multimodal attachments, resume tokens and Resume, `SandboxPolicy` / `instructions` / `maxTurns`, mid-turn `steer()`, `Plan` / structured `tool_call_update` / rich `UsageView` rendering, sanitized discovery failure reasons, `agentic` and `structured_shot` model selection, turn `usage` summaries, and a binding selector. Its **Loopback / Mock** mode uses the unpublished `crates/agents-hub-dev` crate and a `127.0.0.1`-only script; production drivers contain no loopback URL inference or synthetic `models.yml` branches. [`examples/mstar-factory-desktop`](examples/mstar-factory-desktop/README.md) demonstrates `mcpServers` wiring on `agentic` sessions.

## Non-goals

- No PTY, terminal UI, or interactive TUI transport layer.
- No hosted service, credential vault, or provider proxy; harnesses own their credentials.
- No arbitrary permission-callback hooks; `PermissionMode` is closed, and `Interactive` routes approvals through a single fail-closed `onApproval` / `ApprovalHandler` callback.

## Known limitations

See [known limitations and roadmap](docs/hosts-and-platforms.md#known-limitations-and-roadmap) for the authoritative list: off-PR `windows.yml` verification, Unix process-group reclaim scope, the unpublished `crates/agents-hub-dev` testing crate, optional Nix tooling, no PTY/TUI transport, and no PowerShell or `cmd` login-shell probe.

## Documentation

| Guide | Purpose |
|---|---|
| [Rust quickstart](docs/quickstart-rust.md) | First turn, feature flags, catalogs, approvals, and steering in Rust. |
| [Native Shell quickstart](docs/quickstart-nshm.md) | Module setup, `AgentsHub`/`Session` lifecycle, and TypeScript examples. |
| [Concepts and security](docs/concepts-and-security.md) | Credentials, environment inheritance, permission modes, profiles, and reclaim proofs. |
| [Hosts and platforms](docs/hosts-and-platforms.md) | Version/MSRV facts, CI workflows, workbench, and known limitations. |
| [Supported harnesses](docs/supported-harnesses.md) | Manifest table, capability matrix, catalog recipes, and verification tiers. |
| [`agents-hub` crate README](crates/agents-hub/README.md) | Rust crate API overview and feature reference. |
| [`agents-hub-nshm` crate README](crates/agents-hub-nshm/README.md) | Native Shell crate contract and feature reference. |

## License

Apache-2.0 — see [LICENSE](LICENSE) and [NOTICE](NOTICE).
