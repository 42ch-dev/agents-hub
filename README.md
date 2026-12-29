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

Building on headless coding-agent CLIs usually means maintaining fragile subprocess glue, mismatched streaming protocols, and leaked child processes. `agents-hub` gives Rust and Native Shell apps one local kernel to discover agents, run supervised sessions, stream output, and prove cleanup on close.

## What you get

- **One interface for 26 local agents** — discover installed CLIs automatically and switch between 7 drivers without rewriting protocol glue.
- **Focused session modes** — run multi-turn coding tasks or strict structured-output jobs through the same handle; the sealed single-turn `PureReasoning` mode is advanced and currently provided only by `omp`, not a default first-run mode.
- **Live streaming & human approvals** — stream text, tool calls, and plans in real time, steer mid-turn, attach files/images, and pause on risky actions for approval.
- **Zero secrets in the kernel** — agents reuse their own logins and inherited environment; recognized auth failures return clean, sanitized errors.
- **Bounded runs & proven cleanup** — enforce one turn timeout, cancel cleanly, and get a process-tree reclaim proof every time a session closes.

Looking for exact types, capability matrices, or permission mappings? See [concepts and security](docs/concepts-and-security.md) and [supported harnesses](docs/supported-harnesses.md).

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/concept-dark.jpg">
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/concept-light.jpg">
    <img alt="WITHOUT agents-hub vs WITH agents-hub: turning tangled multi-CLI glue, fragile PATH/auth, blind permissions, and orphan processes into one typed session across 26 hosts, zero kernel secrets, fail-closed approvals, and proven tree reclaim" src="docs/assets/concept-light.jpg" width="100%">
  </picture>
</p>

## Quickstart

### Rust

Add `agents-hub` (default feature: `all-drivers`) and `tokio` with `macros` and `rt-multi-thread`. Replace `<version>` with the version on crates.io, or run `cargo add agents-hub`.

```toml
[dependencies]
agents-hub = "<version>"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

This snippet auto-discovers the first verified runtime that supports `SessionProfile::Agentic`, streams a live turn through `TurnStream`, prints text frames as they arrive, closes the session on both success and error paths, and inspects the reclaim proof before propagating any turn or close error. To pick a specific installed agent by id or alias instead, use `hub.find_runtime("codex")`; for a zero-CLI quick try, run the 30-line `mock-acp` test double (see [minimal ACP test double](docs/quickstart-rust.md#minimal-acp-test-double-mock-acp)). `SessionOptions::new` defaults to `SessionProfile::Agentic` and `PermissionMode::DenyAll`. For a full interactive example with human approval, see [`crates/agents-hub/examples/stream_and_approve.rs`](https://github.com/42ch-dev/agents-hub/blob/main/crates/agents-hub/examples/stream_and_approve.rs).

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
        eprintln!("No verified agentic runtime found. Install a supported CLI or try the mock-acp test double: docs/quickstart-rust.md#minimal-acp-test-double-mock-acp");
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

### Native Shell

[Native Shell](https://github.com/longbridge/nsh) is a native desktop/app shell that embeds JavaScript/TypeScript UI and Rust modules. `agents-hub-nshm` packages the kernel as a Rust module behind an opaque `AgentsHub` / `Session` boundary for TypeScript callers.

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
| Live-verified Tier-2 (single local host, 2026-12-29) | 3 hosts: `codex 0.180.0`, `opencode 2.6.6`, `omp 19.8.15` (all bindings) | Discovery/trust, Tier-1, `list_models`, clean reclaim, and conformance Tier-2 pass for `codex`, `opencode`, and `omp` (`acp`). |
| Live-verified Tier-1 + `list_models` (single local host, 2026-12-29) | 6 hosts: `kimi 2.7.2`, `pi 1.10.0`, `dsh 0.4.0-rc.1` (both bindings), `cursor-agent 2026.11.22-e9042b2`, `qodercli 1.1.103`, `agy 1.6.5` | Discovery/trust, Tier-1, `list_models`, and clean reclaim pass; Tier-2 is N/A in the conformance suite. |
| SDK-supported (`claude-codes`) | 1 host: `claude` | Supported through the `claude-codes` SDK (`native_sdk`; `permission_policy`, `structured_shot`, `StreamEvent` partial streaming, structured auth refusal), exercised by deterministic fixture tests in CI. |
| Unverified community ACP claims | 16 hosts: `hermes`, `devin`, `grok`, `qwen`, `copilot`, `amp`, `kiro-cli`, `kilo`, `vibe-acp`, `codebuddy`, `goose`, `gemini`, `mastracode`, `muse`, `command-code`, `prime-agent` | Unverified against real binaries; risk notes such as `qwen --experimental-skills` are documented under [community ACP claims](docs/supported-harnesses.md#unverified-community-acp-claims-16-hosts). |

> [!NOTE]
> CI executes deterministic fixture tests only and does not run real harness binaries.

### Driver × core capabilities

Hosts bind to one of 7 drivers, and not every driver supports every capability, so do not assume all 26 hosts expose all features:

| Driver | streaming | cancel | HITL approval (`permission_policy`) | steer | resume | multimodal | structured_shot | model catalog (`listModels`, host-level) |
|---|---|---|---|---|---|---|---|---|
| `acp` | yes | yes | yes | no | yes | yes | no | host-dependent |
| `claude` | yes | yes | yes | no | yes | yes | yes | no |
| `codex` | yes | yes | yes | yes | yes | yes | yes | yes |
| `dsh` | yes | yes | no | yes | yes | yes | no | yes |
| `omp-rpc` | yes | yes | no | no | no | no | no | yes |
| `omp-structured-shot` | yes | yes | no | no | no | no | yes | host-dependent |
| `pi-rpc` | yes | yes | no | yes | yes | no | no | yes |

`listModels` reads the verified host catalog binding, not the active profile: `acp` hosts can declare hub CLI catalogs (for example `opencode`, `kimi`, `cursor-agent`, `qodercli`, `agy`), and an `omp` host exposes its catalog across its bindings.

`PureReasoning` is an advanced mode currently provided only by `omp-rpc` (`omp`); it is not a default first-run mode.

## Dual hosts and features

Both crates share the same kernel, use Rust edition 2024, and ship under Apache-2.0.

| Host | Crate | Default features | MSRV | Floor |
|---|---|---|---|---|
| Rust | [`agents-hub`](crates/agents-hub/README.md) | `all-drivers` | `1.89` | — |
| Native Shell (NSHM) | [`agents-hub-nshm`](crates/agents-hub-nshm/README.md) | `[]` | `1.97` | `nsh-core` `0.11.1` |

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
