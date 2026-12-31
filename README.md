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

Building on headless coding-agent CLIs usually means maintaining fragile subprocess glue, mismatched streaming protocols, and leaked child processes. `agents-hub` gives Rust, Native Shell, and stdio clients one local kernel to discover agents, run supervised sessions, stream output, and prove cleanup on close.

## What you get

- **One interface for 26 local agents** — discover installed CLIs automatically and switch between 7 drivers without rewriting protocol glue.
- **Built-in brand assets** — bundled presentation metadata and official SVG icons for all 26 harnesses, with a deterministic monogram fallback for custom entries, exposed as a static catalog on Rust and Native Shell boundaries without discovery or a session.
- **Focused session modes** — run multi-turn coding tasks or strict structured-output jobs through the same handle; the sealed single-turn `PureReasoning` mode is advanced and currently provided only by `omp`, not a default first-run mode.
- **Live streaming & human approvals** — stream text, tool calls, and plans in real time, steer mid-turn, attach files/images, and pause on risky actions for approval.
- **Zero secrets in the kernel** — agents reuse their own logins and inherited environment; recognized auth failures return clean, sanitized errors.
- **Bounded runs & proven cleanup** — enforce one turn timeout, cancel cleanly, and get a process-tree reclaim proof every time a session closes.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/concept-dark.jpg">
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/concept-light.jpg">
    <img alt="WITHOUT agents-hub vs WITH agents-hub: turning tangled multi-CLI glue, fragile PATH/auth, blind permissions, and orphan processes into one typed session across 26 hosts, zero kernel secrets, fail-closed approvals, and proven tree reclaim" src="docs/assets/concept-light.jpg" width="100%">
  </picture>
</p>

## Quickstart

### Standalone CLI (30 seconds)

Install the published `agents-hub` crate and run a prompt-free diagnosis:

```sh
cargo install agents-hub
agents-hub doctor
```

From a repository checkout, build the same binary with `cargo build -p agents-hub --bin agents-hub` and substitute `./target/debug/agents-hub` below.

Run one bounded turn against an installed harness by id or alias, or against any ACP stdio program. No harness installed? Use the bundled mock ACP test double:

```sh
agents-hub run --agent codex "Reply with OK"
agents-hub run --acp "$PWD/examples/stdio-clients/mock-acp" "Reply with OK"
```

`run` streams text live, supports `--permission interactive` (`[y/N]` approvals on stderr), cancels cooperatively on `Ctrl-C`, and always prints a `ReclaimProof`. `agents-hub harnesses [--json] [--agent <id>] [--include-icons]` prints the static harness presentation catalog without touching discovered runtimes. See the [CLI reference](docs/cli.md) for all flags, JSON NDJSON events, exit codes, and sanitization rules.

### Rust

Add `agents-hub` (default features `all-drivers`, `cli`, and `brand-assets`) and `tokio` with `macros` and `rt-multi-thread`. Replace `<version>` with the version on crates.io, or run `cargo add agents-hub`. For a library-only build, set `default-features = false`.

```toml
[dependencies]
agents-hub = "<version>"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

`hub.stream_once` opens a session, streams frames, closes the session on every path, and verifies the reclaim proof before returning:

```rust,no_run
use agents_hub::{AgentsHub, SessionOptions, TurnFrame, TurnRequest};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let hub = AgentsHub::new().with_cwd(std::env::current_dir()?);
    let runtime = hub.find_runtime("codex").await?.ok_or("codex is not verified on PATH")?;
    let options = SessionOptions::new(hub.cwd())
        .with_timeout(Some(std::time::Duration::from_secs(60)));
    let (outcome, proof) = hub.stream_once(&runtime, options, TurnRequest::agentic("Reply with OK".to_owned()), |frame| {
        if let TurnFrame::Text { delta } = frame { print!("{delta}"); }
        Ok(())
    }).await?;
    println!("\nstop={:?} reclaim={:?}", outcome.stop, proof.class());
    Ok(())
}
```

`SessionOptions::new` defaults to `SessionProfile::Agentic` and `PermissionMode::DenyAll`. Replace `"codex"` with any manifest id/alias or an ACP mock. For discovery, profiles, approvals, models, and custom drivers, see the [Rust quickstart](docs/quickstart-rust.md) and [`stream_and_approve.rs`](https://github.com/42ch-dev/agents-hub/blob/main/crates/agents-hub/examples/stream_and_approve.rs).

### Node.js, Python, and Native Shell

`agents-hub serve` exposes the same kernel as an NDJSON JSON-RPC 2.0 daemon over stdio. Zero-dependency clients and a smoke test live in [examples/stdio-clients/](examples/stdio-clients/README.md); the method-by-method contract (runtime/session methods, `session/frame`, bidirectional `session/approval_request`, errors, and shutdown reclaim) is in the [CLI reference](docs/cli.md#serve).

```sh
bash examples/stdio-clients/smoke.sh
```

Native Shell apps use the `agents-hub-nshm` boundary instead; see the [Native Shell quickstart](docs/quickstart-nshm.md) and [`agents-hub-nshm` crate README](crates/agents-hub-nshm/README.md).

## Security and permissions

- **Zero kernel credential handling.** The kernel never reads, maps, injects, or logs provider API keys or credential environment values. Harnesses authenticate from their stored login or inherited environment variables. Recognized auth failures return a sanitized `HOST_AUTH_UNAVAILABLE` refusal without copying child output into `Refused.message`.
- **Caller environment inheritance.** Production driver children inherit the caller process environment unchanged, with no `env_clear()` or allowlist scrubbing. You control which environment variables the caller process holds before launch.
- **Closed permission modes.** `DenyAll` is the default and rejects routed permission requests; `Default` fails closed; `AllowAll` and `Interactive` require declared `permission_policy`. `Interactive` routes each request to `ApprovalHandler` (Rust), `onApproval` (Native Shell), or `session/approval_request` (`serve`) and fails closed on a missing handler, error, timeout, or `Cancel`.

> [!IMPORTANT]
> In Native Shell apps, driver child environment inheritance is **not** filtered by the `nsh.json` JavaScript `process.env` allowlist.

The standalone CLI additionally redacts host paths, secret patterns, and sensitive environment values before writing stdio. See [credentials and process environment](docs/concepts-and-security.md#credentials-and-process-environment), [permission mode rules](docs/concepts-and-security.md#permission-modes), and [CLI security notes](docs/cli.md#security-and-sanitization).

## Supported harnesses and verification tiers

The built-in manifest (`crates/agents-hub/harnesses.json`, schema version 2) declares **26 hosts** and **29 execution-profile bindings**: 23 `acp`, 3 `native_sdk` (`claude`, `codex`, `dsh`), 2 `rpc` (`omp-rpc`, `pi-rpc`), and 1 `headless` (`omp-structured-shot`). `dsh` declares ordered multi-binding fallback from `native_sdk` to `acp` (`--profile acp`).

Every built-in entry also ships static presentation metadata (display name, short name, vendor, homepage, login and install hints, transports, profiles, light and dark accent colors, and an official or monogram icon) through `agents_hub::brand` and the static Native Shell methods; see [logos and presentation](docs/supported-harnesses.md#logos-and-presentation).

Verification evidence is tracked separately from code-level capability support in [supported harnesses](docs/supported-harnesses.md) and [verification tiers](docs/supported-harnesses.md#verification-tiers):

| Tier | Hosts | Status |
|---|---|---|
| Live-verified Full Turn (single local host, 2026-12-30) | 7 hosts: `agy 1.6.5`, `qodercli 1.1.103`, `kimi 2.7.2`, `pi 1.10.0`, `dsh 0.4.0-rc.1` (both bindings), `cursor-agent 2026.11.22-e9042b2`, `omp 19.8.16` (`acp`) | Discovery/trust, Tier-1, `list_models`, live streamed turn, cooperative cancel, and clean reclaim pass; `omp` `acp` Tier-2 loopback passes with cancel `2.603 ms`. `agy` and `omp` are newer than their pinned versions. |
| Tier-2 loopback baseline (single local host, 2026-12-30) | 2 hosts: `codex 0.180.0`, `opencode 2.6.6` | Tier-1 and Tier-2 loopback pass (`codex` `host_auth=ready`); live real-model turns timed out with 0 frames in 45s/60s after `prompt_dispatched=true`, with clean cancel and reclaim. |
| SDK-supported (`claude-codes`) | 1 host: `claude` | Supported through the `claude-codes` SDK (`native_sdk`; `permission_policy`, `structured_shot`, `StreamEvent` partial streaming, structured auth refusal), exercised by deterministic fixture tests in CI. |
| Unverified community ACP claims | 16 hosts: `hermes`, `devin`, `grok`, `qwen`, `copilot`, `amp`, `kiro-cli`, `kilo`, `vibe-acp`, `codebuddy`, `goose`, `gemini`, `mastracode`, `muse`, `command-code`, `prime-agent` | No real-binary verification; risk notes such as `qwen --experimental-skills` are documented under [community ACP claims](docs/supported-harnesses.md#unverified-community-acp-claims-16-hosts). |

`omp` `pure_reasoning` Tier-2 loopback passes with an advisory cancel latency (`25.141 ms` vs `20 ms`), and `omp` `structured_shot` passes Tier-1 while the generic loopback fixture lacks the `yield` tool call. See [verification tiers](docs/supported-harnesses.md#verification-tiers) for the full dated breakdown.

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

`listModels` reads the verified host catalog binding, not the active profile: `acp` hosts can declare hub CLI catalogs (for example `opencode`, `kimi`, `cursor-agent`, `qodercli`, `agy`), and an `omp` host exposes its catalog across its bindings. `PureReasoning` is an advanced mode currently provided only by `omp-rpc` (`omp`); it is not a default first-run mode.

## Dual hosts and features

Both crates share the same kernel, use Rust edition 2024, and ship under Apache-2.0. The `crates/agents-hub` crate also ships the `agents-hub` binary (`doctor`, `run`, and `serve`) behind its default `cli` feature.

| Host | Crate | Default features | MSRV | Floor |
|---|---|---|---|---|
| Rust | [`agents-hub`](crates/agents-hub/README.md) | `all-drivers`, `cli` | `1.89` | — |
| Native Shell (NSHM) | [`agents-hub-nshm`](crates/agents-hub-nshm/README.md) | `[]` | `1.97` | `nsh-core` `0.12.0` |

| Feature | `agents-hub` | `agents-hub-nshm` |
|---|---|---|
| `default` | `all-drivers`, `cli`, `brand-assets` | `[]` (none) |
| `brand-assets` | yes (bundled harness icons/metadata and `brand` module) | always enabled via `agents-hub` |
| `acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `omp-structured-shot`, `pi-rpc` | yes | forwarded to `agents-hub` |
| `all-drivers` | yes (7 drivers) | yes (7 drivers) |
| `cli` | yes (`agents-hub` binary) | no |

Use `default-features = false` on `agents-hub` for a slim kernel-only build without drivers, the CLI binary, or the `brand` module. Opening a session whose driver feature is disabled returns `UNSUPPORTED` and names the required Cargo feature. Published crates ship no test-only Cargo features or mock artifacts.

## Platforms and scope

- **Runtime support:** Linux, macOS, and Windows. PR CI runs on `ubuntu-latest`; `macos.yml`, `windows.yml`, and `nix.yml` run on pushes to `main`, daily schedule, and manual dispatch. See [hosts and platforms](docs/hosts-and-platforms.md).
- **Windows coverage:** NTFS DACL/SID trust, `PATHEXT`/`.cmd` discovery with validated batch invocation, and Win32 Job Object supervision with PID-list reclaim observation.
- **Discovery shells:** Default discovery scans `PATH` in pure Rust; opt-in login-shell probing runs the user shell under the real `HOME` (`zsh`, `bash`, `fish`, `/bin/sh` fallback).
- **Desktop workbench:** [`apps/workbench`](apps/workbench/README.md) is the Native Shell desktop UI for discovery, probes, sessions, approvals, and reclaim proofs.
- **Known limitations:** see [known limitations and roadmap](docs/hosts-and-platforms.md#known-limitations-and-roadmap).

## Non-goals

- No PTY, terminal UI, or interactive TUI transport layer.
- No hosted service, credential vault, or provider proxy; harnesses own their credentials.
- No arbitrary permission-callback hooks; `PermissionMode` is closed, and `Interactive` routes approvals through a single fail-closed `onApproval` / `ApprovalHandler` / `session/approval_request` boundary.

## Documentation

| Guide | Purpose |
|---|---|
| [CLI reference](docs/cli.md) | `agents-hub` `doctor`, `run`, and `serve` JSON-RPC 2.0 contract, security notes, and stdio clients. |
| [Stdio clients](examples/stdio-clients/README.md) | Zero-dependency Node.js and Python clients plus `mock-acp` and `smoke.sh`. |
| [Rust quickstart](docs/quickstart-rust.md) | First turn, feature flags, catalogs, approvals, and steering in Rust. |
| [Native Shell quickstart](docs/quickstart-nshm.md) | Module setup, `AgentsHub`/`Session` lifecycle, and TypeScript examples. |
| [Concepts and security](docs/concepts-and-security.md) | Credentials, environment inheritance, permission modes, profiles, and reclaim proofs. |
| [Hosts and platforms](docs/hosts-and-platforms.md) | Version/MSRV facts, CI workflows, workbench, and known limitations. |
| [Supported harnesses](docs/supported-harnesses.md) | Manifest table, capability matrix, catalog recipes, and verification tiers. |
| [`agents-hub` crate README](crates/agents-hub/README.md) | Rust crate API overview and feature reference. |
| [`agents-hub-nshm` crate README](crates/agents-hub-nshm/README.md) | Native Shell crate contract and feature reference. |

## License

Apache-2.0 — see [LICENSE](LICENSE) and [NOTICE](NOTICE).
