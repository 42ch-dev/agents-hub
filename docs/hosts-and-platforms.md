# Hosts and platforms

<!-- version-pin-exempt: observed-environment -->

`agents-hub` ships a Rust kernel crate (`agents-hub`) and an opaque Native Shell
boundary crate (`agents-hub-nshm`). This page records version and feature facts, host
roles, platform support, the desktop workbench, and the workspace crate layout.

## Version and feature facts

| Fact | Value |
|---|---|
| Workspace version | `0.1.0-alpha.0` |
| MSRV (rust-version) | `1.97` |
| Rust edition | `2024` |
| agents-hub default features | `none` |
| agents-hub features | `acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `omp-structured-shot`, `pi-rpc`, `all-drivers` |
| agents-hub-nshm features | `acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `omp-structured-shot`, `pi-rpc`, `fixture` |
| nsh-core | `0.10.1` |

## Rust and Native Shell hosts

| Host | Crate | Surface |
|---|---|---|
| Rust | `agents-hub` | Kernel contracts, manifest and discovery runtime, executable trust and opaque runtime handles, supervision and reclaim proofs, host traits, and feature-gated drivers (`acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `omp-structured-shot`, `pi-rpc`, `all-drivers`). |
| Native Shell | `agents-hub-nshm` | Opaque Native Shell 0.10 module exposing only `AgentsHub` and `Session`. It forwards driver features explicitly (`acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `omp-structured-shot`, `pi-rpc`) and adds the test-only `fixture` feature; there is no `all-drivers` feature. |

Choose the Rust crate `agents-hub` for Rust services, CLIs and applications that embed
the kernel in-process. Choose `agents-hub-nshm` for Native Shell 0.10 apps that need the
opaque JavaScript boundary and must not see host details such as commands, paths,
processes, environment or credentials. Both hosts wrap the same kernel, manifest,
discovery and driver implementations.

## OS, architecture, shells and CI

| Platform | Status | Details |
|---|---|---|
| Linux (`x86_64`, `aarch64`) | Supported in code | Unix process-group supervision and Linux process-group enumeration; CI jobs run on `ubuntu-latest`. |
| macOS (`x86_64`, `aarch64`) | Supported in code | Unix process-group supervision and macOS process-group enumeration; CI does not run macOS jobs. |
| Windows | Not supported; does not compile today | `crates/agents-hub/src/handles.rs` calls `rustix::process::geteuid()` unconditionally (lines 289 and 391), while `rustix` is declared under `[target.'cfg(unix)'.dependencies]` only. The `#[cfg(windows)]` reclaim path in `crates/agents-hub/src/supervise/reclaim.rs` shells out to `taskkill` and reports `TreeExit::Unverified`. |

Shell discovery probes the login shells `zsh`, `bash` and `fish` (with `/bin/sh` as the
POSIX fallback). It does not probe PowerShell or `cmd`. Windows compilation and shell
probing are not fixed in this documentation pass.

## Desktop workbench

[`apps/workbench`](../apps/workbench/README.md) is the Native Shell 0.10 desktop
acceptance app `dev.42ch.agents-hub.workbench` (manifest name `agents-hub-workbench`).
It discovers runtimes, inspects capabilities, probes runtimes, and runs Agentic,
PureReasoning, and StructuredShot sessions with streaming frames, refusal cards and
reclaim proofs. In **Real (default)** mode it uses the host catalog destination and
forwards the selected catalog `model` to `StructuredShot` sessions when supported by
the binding driver (`codex`, `omp_structured_shot`, `dsh`, `claude`).

Key paths:

- `apps/workbench/nsh.json` — Native Shell app manifest and `agents-hub-nshm`
  dependency.
- `apps/workbench/App.tsx` — app entry that mounts the workbench UI.
- `apps/workbench/src/workbench.tsx` — workbench component and session flows.
- `apps/workbench/scripts/loopback-server.ts` — standalone loopback helper.

Run `nsh check`, `nsh test --release` or `nsh dev` from `apps/workbench`.
`omp-structured-shot` is **Supported** for `output_schema` from deterministic
fixture evidence (with `--model` selection, no-fallback overlay, multi-`agent_end`
retry recovery, `result.details` envelope unwrapping, and sanitized stderr);
real-machine live verification passed for `omp` (`list_models`, host-auth
`pure_reasoning`, bare unwrapped `structured_shot`, and `agentic` ACP within the
`30s` session budget) and `dsh` (`agentic` `Official` via `--profile sdk --dump-config`),
with clean `ReclaimProof`s. `codex` `list_models` passed (turns stalled past `60s`
on this host after `thread/start` and `turn/start` succeeded); `opencode`
`list_models` passed (`opencode acp` requires provider auth env vars not forwarded
by `AcpDriver` for `0.1.0`); `kimi` `list_models` passed (upstream `kimi 2.7.2` ACP
returned `end_turn` with zero message chunks); `claude` and `pi` are absent on this
host (fixture-verified only).

The app's zero-cost Loopback/Mock mode uses the standalone helper
`apps/workbench/scripts/loopback-server.ts`, which binds `127.0.0.1` only and
speaks deterministic OpenAI/Anthropic frames. The app grants only `${dataDir}`
filesystem writes plus the optional `AGENTS_HUB_LOOPBACK_BASE_URL` and
`AGENTS_HUB_LOOPBACK_MODEL` environment variables. The app manifest enables
`agents-hub-nshm` features `acp`, `claude`, `codex`, `dsh`, `omp-rpc`,
`omp-structured-shot`, `pi-rpc` and `fixture`.

## Workspace crate map

| Crate | Publishable | Role |
|---|---|---|
| `crates/agents-hub` | yes | Kernel contracts, discovery, supervision, drivers and examples. |
| `crates/agents-hub-nshm` | yes | Opaque Native Shell 0.10 boundary over `agents-hub`. |
| `crates/agents-hub-fixtures` | no (`publish = false`) | Deterministic fixture binaries and fixture-driven driver tests. |
| `crates/agents-hub-conformance` | no (`publish = false`) | Black-box conformance suite and real-binary runner. |
| `crates/agents-hub-loopback` | no (`publish = false`) | Test-only deterministic OpenAI/Anthropic loopback fixture. |

## Examples and fixtures

- `crates/agents-hub/examples/discover_and_run.rs` — minimal Rust discover,
  capabilities, probe, session open/close example (run with
  `cargo run -p agents-hub --example discover_and_run --features all-drivers`).
- `examples/mind-viewer-pure-reasoning` — Native Shell PureReasoning prototype; see
  [its README](../examples/mind-viewer-pure-reasoning/README.md).
- `examples/mstar-factory-desktop` — Native Shell probe, AgenticSession and reclaim
  prototype; see [its README](../examples/mstar-factory-desktop/README.md).
- `fixtures/agents-hub-consumer` — Native Shell boundary and latency tests.
- `apps/workbench` — Native Shell 0.10 desktop acceptance workbench; see
  [its README](../apps/workbench/README.md).
