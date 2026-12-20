# agents-hub

**English** | [中文](README.zh-CN.md)

`agents-hub` is a capability-typed local harness kernel and Native Shell boundary for
headless coding-agent harnesses. It discovers installed harnesses from a declarative
manifest, verifies executables, issues opaque runtime handles, runs bounded sessions
with ordered streaming frames, and proves process-tree reclaim on close — without a
PTY or TUI.

Current version: `0.1.0-alpha.0` (GitHub pre-release / tag `v0.1.0-alpha.0`).
Apache-2.0 licensed. The workspace uses Rust edition 2024 with MSRV `1.97`.

## What it does

- Manifest-driven discovery across login shells with executable trust verification
  and opaque runtime handles.
- Honest driver capability declarations and handshake probes before any session opens.
- Three session profiles: `agentic`, `pure_reasoning` and `structured_shot`.
- Ordered streaming frames (`text`, `thought`, `tool_call`, `tool_call_update`,
  `status`), cooperative cancellation, and supervised process-tree reclaim with a
  `ReclaimProof`.
- Closed `PermissionMode` (`DenyAll` default, `AllowAll` gated by driver
  `permission_policy`), deterministic refusal codes, model catalogs, and custom ACP
  agent registration.

## Non-goals

- No PTY, terminal UI or interactive TUI transport layer.
- No hosted service, credential vault or provider proxy.
- No permission callbacks in the Native Shell boundary; permission policy is a closed
  static mode.
- No Windows support today and no PowerShell/`cmd` discovery probe.
- No model provider; harnesses keep their own credentials.

## Dual hosts: Rust and Native Shell

| Host | Crate | Role |
|---|---|---|
| Rust | [`agents-hub`](crates/agents-hub/README.md) | Kernel contracts, discovery, supervision, host traits and feature-gated drivers. |
| Native Shell (NSHM) | [`agents-hub-nshm`](crates/agents-hub-nshm/README.md) | Opaque Native Shell 0.10 module boundary exposing only `AgentsHub` and `Session`. |

Use `agents-hub` for Rust services, CLIs or embedding; use `agents-hub-nshm` for Native
Shell 0.10 apps that need the opaque JavaScript boundary. Both wrap the same kernel.

## Features

Only `agents-hub` has `all-drivers`. `agents-hub-nshm` forwards each driver feature
explicitly and adds the test-only `fixture` feature; it has no `all-drivers` feature.

| Feature | `agents-hub` | `agents-hub-nshm` |
|---|---|---|
| `default = []` | yes (no built-in drivers) | yes (no built-in drivers) |
| `acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `omp-structured-shot`, `pi-rpc` | yes | forwarded to `agents-hub` |
| `all-drivers` | yes (all seven drivers) | no |
| `fixture` | no | yes (test-only scripted fixtures) |
| Native Shell 0.10 (`nsh-core`) | no | yes |

## Supported harnesses

The built-in manifest declares **26 harnesses** with **28 execution-profile bindings**:
22 `acp`, 3 `native_sdk` (`claude`, `codex`, `dsh`), 2 `rpc` (`omp-rpc`, `pi-rpc`),
and 1 `headless` (`omp-structured-shot`). See
[docs/supported-harnesses.md](docs/supported-harnesses.md) for the full manifest table,
driver capability matrix, verification tiers and custom ACP registration.

Verification is tiered: all 26 entries are **manifest-declared**; deterministic fixture
tests are **fixture-verified**; **real-binary verification** runs per host through the
conformance matrix only where binaries are installed. Absent or `unsupported` results
are never passes, CI does not run real harness binaries, `claude` real conformance
currently reports `unsupported`, and `pig` is detection-only (not a built-in harness).
`omp-structured-shot` is **Supported** for schema-constrained output from deterministic
fixture evidence; live authenticated `omp` yield and authentication-environment behavior
remain **unverified**.

## OS, shells and CI

- **Linux and macOS** are supported in code (`cfg(unix)`); CI runs jobs on
  `ubuntu-latest` only.
- **Windows** does not compile today and is not supported:
  `crates/agents-hub/src/handles.rs` calls `rustix::process::geteuid()` unconditionally
  while `rustix` is Unix-only, and the Windows reclaim path uses `taskkill` with
  `TreeExit::Unverified`.
- Shell discovery probes `zsh`, `bash` and `fish` with a `/bin/sh` fallback; there is
  no PowerShell or `cmd` probe.

See [docs/hosts-and-platforms.md](docs/hosts-and-platforms.md) for the version/feature
table, platform matrix and workbench details.

## Quickstarts

- [Rust quickstart](docs/quickstart-rust.md) — dependency, features,
  discovery/probe/session flow, custom ACP agent, example command.
- [Native Shell quickstart](docs/quickstart-nshm.md) — `nsh.json` dependency,
  TypeScript discovery/session flow and refusal handling.
- [Concepts and security](docs/concepts-and-security.md) — permission modes, session
  profiles, fail-closed PureReasoning, loopback zero-cost mode, trust checks and the
  opaque boundary.

## Desktop workbench

[`apps/workbench`](apps/workbench/README.md) is the Native Shell 0.10 desktop app
`dev.42ch.agents-hub.workbench` for interactive discovery, capability inspection,
probes and Agentic/PureReasoning sessions. StructuredShot support in the Workbench
is not yet available. The existing build targets the previous structured-output
API and is not compatible with the new NSHM contract until its migration lands.
Its zero-cost Loopback/Mock mode uses the `127.0.0.1`-only helper at
`apps/workbench/scripts/loopback-server.ts`.

## Documentation

- [Hosts and platforms](docs/hosts-and-platforms.md)
- [Supported harnesses](docs/supported-harnesses.md)
- [Rust quickstart](docs/quickstart-rust.md)
- [Native Shell quickstart](docs/quickstart-nshm.md)
- [Concepts and security](docs/concepts-and-security.md)
- [`agents-hub` crate README](crates/agents-hub/README.md)
- [`agents-hub-nshm` crate README](crates/agents-hub-nshm/README.md)

## License and notice

Apache-2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
