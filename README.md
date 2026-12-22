# agents-hub

**English** | [中文](README.zh-CN.md)

`agents-hub` is a capability-typed local harness kernel and Native Shell boundary for
headless coding-agent harnesses. It discovers installed harnesses from a declarative
manifest, verifies executable trust, issues opaque runtime handles, runs bounded
sessions with ordered streaming frames, and proves process-tree reclaim on close —
without a PTY or TUI.

Current version: `0.1.0-alpha.0` (GitHub pre-release / tag `v0.1.0-alpha.0`).
Apache-2.0 licensed. Rust edition 2024. `agents-hub` MSRV `1.89`; `agents-hub-nshm`
MSRV `1.97` (the `nsh-core` 0.10.1 floor).

## Design priority: adopter friction comes first

The permanent design rule is to minimize third-party library adopter friction — never
burden integrators for internal ceremony or speculative defensive rules. Every public
contract kept is forced by a real failure or a genuine hard invariant. This is why
production driver children inherit the caller process environment unchanged, discovery
scans the caller `PATH` in pure Rust (a login-shell probe is explicit opt-in), and
`agents-hub` defaults to the out-of-the-box `all-drivers` feature set so the first call
works without naming every driver feature.

## Credentials and process environment

- **Zero kernel secret handling.** The kernel never reads, parses, maps, selects,
  injects, forwards, accepts through DTOs or Native Shell views, or logs provider API
  keys or credential environment values. There is no hardcoded provider-to-environment
  key mapping and no credential vault or proxy.
- **Caller-process environment inheritance.** Production driver children inherit the
  caller process environment by default — there is no `env_clear()` or allowlist secret
  isolation. A spawned harness and its tools see every variable the caller holds,
  secrets included. Callers own environment hygiene and control what they launch
  `agents-hub` with. In Native Shell apps, this native driver-child inheritance is
  **not** filtered by the `nsh.json` JavaScript `process.env` allowlist.
- **Host-owned authentication.** A harness authenticates from its own stored login or
  from the inherited caller environment. Environment-key-only providers such as `pi` and
  `dsh deepseek-official` work when the caller environment supplies auth. Recognized
  authentication failures return a sanitized `HOST_AUTH_UNAVAILABLE` refusal with a
  constant per-host message and no child output copied into `Refused.message`.
  Classification has two tiers: `acp` and `codex` use only structured codes — ACP
  `-32000 AuthRequired`, and Codex `codexErrorInfo: unauthorized` from a terminal turn
  error, non-retrying error notification or JSON-RPC error `data`; `pi-rpc`, `dsh` and
  `omp-rpc` classify explicit auth-rejection RPC error frames, while `dsh`, `omp-rpc`
  and `omp-structured-shot` also classify bounded drained-stderr auth-failure
  diagnostics. `claude` has no auth-specific classifier and can surface
  `PROTOCOL_ERROR` or `TIMEOUT`. Installed `omp` ACP can remain a generic
  `PROTOCOL_ERROR` (about 2 ms, no `-32000`) and installed `codex` can remain `TIMEOUT`
  (80–90 s, no `unauthorized` event); these are host limitations, not passes. Across all
  drivers, the kernel never inspects credential or host config files to guess auth,
  never reclassifies `TIMEOUT` as `HOST_AUTH_UNAVAILABLE`, and never echoes child
  stderr, peer text, argv, environment values or host paths into `Refused.message`.
  Rust and Native Shell report `HostAuthStatus::{Unobserved, Ready, Unavailable}` per
  runtime binding; Rust exposes `AgentsHub::host_auth_status_for`. Authentication
  unavailability is never `CapabilitySupport::ProtocolUnsupported`.
- **Alpha behavior change.** This differs from `0.1.0-alpha.0`, which used `env_clear()`
  plus a non-secret allowlist to scrub driver children. MCP stdio `env_keys` remains a
  separate, caller-named contract for the caller's own MCP servers.

See [Concepts and security](docs/concepts-and-security.md) for the full contract.

## What it does

- Pure-Rust discovery over the merged caller `PATH` (or an explicit `ProbeEnv`),
  cross-platform `PathEnrichment`, and file-level executable trust verification with
  opaque runtime handles. An isolated login-shell probe is available only as an
  explicit opt-in.
- Honest driver capability declarations, support levels and handshake probes before any
  session opens, routed through verified host profile bindings.
- Three session profiles: `agentic`, `pure_reasoning` and `structured_shot`.
- Ordered streaming frames (`text`, `thought`, `tool_call`, `tool_call_update`,
  `status`); model/tool payload content passes through faithfully while only opaque
  metadata is validated at the Native Shell boundary.
- One overall turn deadline (`SessionOptions.timeout` / Native Shell `timeoutMs`),
  cooperative cancellation, and supervised process-tree reclaim with a `ReclaimProof`
  plus a synchronous `Drop` safety net for unreclaimed trees.
- Closed `PermissionMode` (`DenyAll` default, `AllowAll` when the driver routes
  permission policy, and `Default` to preserve host/SDK defaults; ACP fails closed by
  rejecting or cancelling), deterministic refusal codes,
  single failure channel (`Result::Err(Refused)` / rejected Promise), read-only model
  catalogs, explicit model selection, resume and MCP injection, and custom ACP agent
  registration.
- Low-boilerplate Rust entry points: `ProbeEnv::current()`, `hub.discover_default()`,
  constructible request builders, and `FrameSink` implemented for closures, `()`,
  `Vec<TurnFrame>` and `Mutex`/`Arc<Mutex<Vec<TurnFrame>>>` without requiring `Sync`.

## Non-goals

- No PTY, terminal UI or interactive TUI transport layer.
- No hosted service, credential vault or provider proxy; the kernel is not a model
  provider and never handles provider secrets. Harnesses authenticate and keep their own
  credentials.
- No permission callbacks in the Native Shell boundary; permission policy is a closed
  static mode.
- No Windows support today and no PowerShell/`cmd` discovery probe.

## Dual hosts: Rust and Native Shell

| Host | Crate | Role |
|---|---|---|
| Rust | [`agents-hub`](crates/agents-hub/README.md) | Kernel contracts, manifest and discovery runtime, supervision and reclaim proofs, host traits, and feature-gated drivers. |
| Native Shell (NSHM) | [`agents-hub-nshm`](crates/agents-hub-nshm/README.md) | Opaque Native Shell 0.10 module boundary exposing only `AgentsHub` and `Session`. |

Use `agents-hub` for Rust services, CLIs or embedding; use `agents-hub-nshm` for Native
Shell 0.10 apps that need the opaque JavaScript boundary. Both wrap the same kernel.

## Features

`agents-hub` defaults to `all-drivers` for an out-of-the-box working setup; use
`default-features = false` for the slim kernel-only build. `agents-hub-nshm` forwards
each driver feature explicitly and also provides `all-drivers`; its default remains
`[]` for a slim build. Published crates ship no test-only Cargo features or mock
artifacts.

| Feature | `agents-hub` | `agents-hub-nshm` |
|---|---|---|
| `default` | `all-drivers` | `[]` (none) |
| `acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `omp-structured-shot`, `pi-rpc` | yes | forwarded to `agents-hub` |
| `all-drivers` | yes (all seven drivers) | yes (all seven drivers) |
| `omp-structured-shot` tier label | **Experimental** | **Experimental** |

Opening a session for a runtime whose driver feature is not enabled returns
`UNSUPPORTED` and the refusal names the Cargo feature that supplies the driver.

## Supported harnesses

The built-in manifest (`crates/agents-hub/harnesses.json`, schema version 2) declares
**26 hosts** with **28 execution-profile bindings**: 22 `acp`, 3 `native_sdk`
(`claude`, `codex`, `dsh`), 2 `rpc` (`omp-rpc`, `pi-rpc`), and 1 `headless`
(`omp-structured-shot`, **Experimental**). See
[docs/supported-harnesses.md](docs/supported-harnesses.md)
for the full manifest table, the driver capability matrix, support-level tables,
verification tiers and custom ACP registration.

Verification tiers use three labels only:

- **Supported** — a built-in host whose binding driver is implemented for the profile
  and covered by deterministic fixture tests (live-binary evidence, when available, is
  recorded in the release verification log rather than asserted here).
- **Experimental** — implemented and usable but not yet committed to stability.
  `omp-structured-shot` is **Experimental** in every tier context; its code-level
  `CapabilitySupport::Supported` level for `output_schema` is unchanged.
- **Detection-only** — discovery can find and trust-verify the executable, but no
  session wire behavior is asserted here. Absent or `unsupported` results are never
  passes. `pig` is Detection-only and is not a built-in harness.

CI does not execute real harness binaries. Dated live verification results belong in
the release verification log, not these contract pages.

## OS, shells and CI

- **Linux and macOS** are supported in code (`cfg(unix)`). CI runs on Linux runners
  plus a `macos-latest` job for the macOS process-group/reclaim path.
- **Windows** does not compile today and is not supported: Unix-only process identity
  and reclaim paths are used unconditionally.
- Shell discovery scans the caller `PATH` in pure Rust. The optional opt-in login-shell
  probe covers `zsh`, `bash` and `fish` with a `/bin/sh` fallback; there is no
  PowerShell or `cmd` probe.
- **Optional Nix container-mode tooling is deferred.** `flake.nix` pins a fenix Rust
  `1.97.0` toolchain source, but no committed `flake.lock` exists and `nix develop` is
  unvalidated. This is an explicit post-0.1.0 deferral for optional container-mode use
  only, not a crate-publish dependency; do not rely on a locked or validated Nix shell.

See [docs/hosts-and-platforms.md](docs/hosts-and-platforms.md) for per-crate
version/feature facts, platform support, optional Nix limitations and workbench details.

## Quickstarts

- [Rust quickstart](docs/quickstart-rust.md) — dependency, features,
  `ProbeEnv::current()` / `discover_default()`, closure and `Vec` frame sinks,
  discovery/probe/session flow, custom ACP agent, example command.
- [Native Shell quickstart](docs/quickstart-nshm.md) — `nsh.json` dependency,
  TypeScript discovery, `inspectProfile`, probe/session/outcome flow and tolerant
  refusal handling.
- [Concepts and security](docs/concepts-and-security.md) — adopter-friction priority,
  credentials and caller-environment inheritance, permission modes, session profiles,
  single deadline, fail-closed PureReasoning, payload fidelity, trust checks and the
  opaque boundary.

## Desktop workbench

[`apps/workbench`](apps/workbench/README.md) is the Native Shell 0.10 desktop app
`dev.42ch.agents-hub.workbench` for interactive discovery, profile and capability
inspection, probes and Agentic, PureReasoning, and StructuredShot sessions. In **Real
(default)** mode it uses the host catalog destination and passes the selected catalog
`model` to `StructuredShot` sessions when the binding driver supports model selection.
Its **Loopback / Mock** mode is a development-only mechanism supplied by the
non-published `crates/agents-hub-dev` crate together with the standalone
`127.0.0.1`-only helper at `apps/workbench/scripts/loopback-server.ts`; production
drivers contain no loopback URL inference, isolated-`HOME` rewriting, synthetic
`models.yml` or debug-only branches.

## Known limitations and roadmap

- A standalone published `agents-hub-nshm-testing` crate for testing Native Shell apps
  without a Rust entry point is planned for `0.2.0`; it is not part of `0.1.0` and no
  testing crate is published in this release.
- Optional Nix container-mode `flake.lock` generation and `nix develop` validation are
  deferred post-0.1.0 as described above.
- Windows is not supported and there is no PTY/TUI transport.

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
