<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/hero-dark.svg"><source media="(prefers-color-scheme: light)" srcset="docs/assets/hero-light.svg"><img alt="agents-hub: capability-typed local kernel and Native Shell boundary for headless coding-agent harnesses" src="docs/assets/hero-light.svg" width="100%"></picture>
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
- **Built-in brand assets** — bundled presentation metadata and official SVG icons for all 26 harnesses, with a deterministic monogram fallback for custom entries.
- **Focused session modes** — run multi-turn coding tasks or strict structured-output jobs through the same handle.
- **Live streaming & human approvals** — stream text, tool calls, and plans in real time, steer mid-turn, attach files/images, and pause on risky actions for approval.
- **Zero secrets in the kernel** — agents reuse their own logins and inherited environment; recognized auth failures return clean, sanitized errors.
- **Bounded runs & proven cleanup** — enforce one turn timeout, cancel cleanly, and get a process-tree reclaim proof every time a session closes.

<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/concept-dark.jpg"><source media="(prefers-color-scheme: light)" srcset="docs/assets/concept-light.jpg"><img alt="WITHOUT agents-hub vs WITH agents-hub: turning tangled multi-CLI glue, fragile PATH/auth, blind permissions, and orphan processes into one typed session across 26 hosts, zero kernel secrets, fail-closed approvals, and proven tree reclaim" src="docs/assets/concept-light.jpg" width="100%"></picture>
</p>

## Quickstart

### Standalone CLI (30 seconds)

Install the published `agents-hub` crate and run a prompt-free diagnosis:

```sh
cargo install agents-hub
agents-hub doctor
```

From a repository checkout, build the same binary with `cargo build -p agents-hub --bin agents-hub` and substitute `./target/debug/agents-hub` below. Run one bounded turn against an installed harness, or against the mock ACP test double — `examples/stdio-clients/mock-acp` requires a repository checkout and is not shipped in the published crate:

```sh
agents-hub run --agent codex "Reply with OK"
agents-hub run --acp "$PWD/examples/stdio-clients/mock-acp" "Reply with OK"
```

See the [CLI reference](docs/cli.md) for flags, NDJSON events, `--permission interactive`, exit codes, and sanitization rules.

### Rust

Add `agents-hub` and `tokio` (replace `<version>` with the version on crates.io, or run `cargo add agents-hub`; for a library-only build, set `default-features = false`):

```toml
[dependencies]
agents-hub = "<version>"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

`hub.stream_once` opens a session, streams frames, closes the session on every path, and verifies the reclaim proof before returning; for discovery, profiles, approvals, models, and custom drivers, see the [Rust quickstart](docs/quickstart-rust.md) and [`stream_and_approve.rs`](https://github.com/42ch-dev/agents-hub/blob/main/crates/agents-hub/examples/stream_and_approve.rs):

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

### Other languages and Native Shell

Node.js and Python clients talk to `agents-hub serve` over an NDJSON JSON-RPC 2.0 stdio daemon; zero-dependency clients and `mock-acp` live in [examples/stdio-clients/](examples/stdio-clients/README.md). Native Shell apps use the `agents-hub-nshm` boundary — see the [Native Shell quickstart](docs/quickstart-nshm.md).

## Security and permissions

- **Zero kernel credential handling.** The kernel never reads, maps, injects, or logs provider API keys or credential environment values; harnesses authenticate from their stored login or inherited environment, and recognized auth failures return a sanitized refusal.
- **Caller environment inheritance.** Driver children inherit the caller process environment unchanged, with no `env_clear()` or allowlist scrubbing.
- **Closed permission modes.** `DenyAll` is the default and rejects routed permission requests; `Default` fails closed; `AllowAll` and `Interactive` require a declared `permission_policy` and fail closed on a missing handler, error, timeout, or `Cancel`. See [concepts and security](docs/concepts-and-security.md) for credentials, permission modes, profiles, and reclaim proofs.

> [!IMPORTANT]
> In Native Shell apps, driver child environment inheritance is **not** filtered by the `nsh.json` JavaScript `process.env` allowlist.

## Supported harnesses and platforms

- **26 built-in harnesses across 7 drivers** — `claude`, `codex`, `dsh`, `omp`, `pi`, and 21 ACP hosts, with bundled logos and presentation metadata; see [supported harnesses](docs/supported-harnesses.md).
- **Linux, macOS, and Windows** — Rust and Native Shell crates, plus the [`apps/workbench`](apps/workbench/README.md) desktop UI; see [hosts and platforms](docs/hosts-and-platforms.md).
- **Headless by design** — no PTY/TUI, no hosted proxy, and no credential vault.

## For Agents

Coding agents should read the detailed specs and contracts under `docs/` instead of inferring rules from this human README.

- [docs/cli.md](docs/cli.md) — CLI flags, NDJSON events, `serve` JSON-RPC 2.0 protocol, exit codes, sanitization.
- [docs/quickstart-rust.md](docs/quickstart-rust.md) — Rust SDK lifecycle, feature flags, approvals, catalogs, steering, custom drivers.
- [docs/quickstart-nshm.md](docs/quickstart-nshm.md) — Native Shell (`agents-hub-nshm`) setup, TypeScript boundary, static brand APIs.
- [docs/supported-harnesses.md](docs/supported-harnesses.md) — 26-host manifest table, 7-driver capability matrix, catalog recipes, verification tiers, logos/presentation.
- [docs/concepts-and-security.md](docs/concepts-and-security.md) — credentials, env inheritance, permission modes, profiles, reclaim proofs.
- [docs/hosts-and-platforms.md](docs/hosts-and-platforms.md) — MSRV, Cargo feature matrix, CI workflows, platform behavior, known limitations.
- [examples/stdio-clients/README.md](examples/stdio-clients/README.md) — zero-dependency Node.js/Python clients and `mock-acp`.
- [crates/agents-hub/README.md](crates/agents-hub/README.md) & [crates/agents-hub-nshm/README.md](crates/agents-hub-nshm/README.md) — crate-level API & feature references.

## License

Apache-2.0 — see [LICENSE](LICENSE) and [NOTICE](NOTICE).
