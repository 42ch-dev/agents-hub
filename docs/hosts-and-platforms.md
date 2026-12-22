# Hosts and platforms

<!-- version-pin-exempt: observed-environment -->

`agents-hub` ships a Rust kernel crate (`agents-hub`) and an opaque Native Shell
boundary crate (`agents-hub-nshm`). This page records version and feature facts, host
roles, platform support, optional Nix tooling limits, the desktop workbench, the
workspace crate layout and known limitations.

## Version and feature facts

| Fact | Value |
|---|---|
| Workspace version | `0.1.0-alpha.0` |
| Rust edition | `2024` |
| agents-hub MSRV (rust-version) | `1.89` |
| agents-hub-nshm MSRV (rust-version) | `1.97` |
| agents-hub default features | `all-drivers` |
| agents-hub features | `acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `omp-structured-shot`, `pi-rpc`, `all-drivers` |
| agents-hub-nshm default features | `none` |
| agents-hub-nshm features | `acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `omp-structured-shot`, `pi-rpc`, `all-drivers` |
| nsh-core | `0.10.1` |

The MSRVs are intentionally distinct per published crate: `agents-hub` is a pure-Rust
kernel with measured MSRV `1.89`, while `agents-hub-nshm` requires `1.97` for its
`nsh-core` 0.10.1 dependency. CI reads each manifest's own `rust-version` rather than
assuming one workspace floor. `agents-hub` defaults to the working `all-drivers` set;
`default-features = false` gives the slim kernel-only build. `agents-hub-nshm` keeps
`default = []` and exposes `all-drivers` alongside the individual forwarded driver
features. `omp-structured-shot` is **Experimental** wherever tiers are discussed.

## Rust and Native Shell hosts

| Host | Crate | Surface |
|---|---|---|
| Rust | `agents-hub` | Kernel contracts, manifest and pure-Rust discovery runtime, executable trust and opaque runtime handles, supervision and reclaim proofs, host traits, and feature-gated drivers (`acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `omp-structured-shot`, `pi-rpc`, `all-drivers`). |
| Native Shell | `agents-hub-nshm` | Opaque Native Shell 0.10 module exposing only `AgentsHub` and `Session`. It forwards driver features (`acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `omp-structured-shot`, `pi-rpc`) and provides `all-drivers`. |

Choose the Rust crate `agents-hub` for Rust services, CLIs and applications that embed
the kernel in-process. Choose `agents-hub-nshm` for Native Shell 0.10 apps that need the
opaque JavaScript boundary and must not see host details such as commands, paths,
processes, environment or credentials. Both hosts wrap the same kernel, manifest,
discovery and driver implementations, and both publish with docs.rs `all-features`
metadata and `docsrs` doc-cfg annotations.

Driver children on both hosts inherit the caller process environment unchanged; the
kernel handles no provider secrets. In Native Shell apps this native inheritance is not
filtered by the `nsh.json` JavaScript `process.env` allowlist. See
[Concepts and security](concepts-and-security.md) for the full disclosure and
caller-owned hygiene contract.

## OS, architecture, shells and CI

| Platform | Status | Details |
|---|---|---|
| Linux (`x86_64`, `aarch64`) | Supported in code | Unix process-group supervision and process-group enumeration; CI jobs run on `ubuntu-latest` runners. |
| macOS (`x86_64`, `aarch64`) | Supported in code | Unix process-group supervision and process-group enumeration; CI includes a `macos-latest` lane covering the macOS process/reclaim path. |
| Windows | Not supported; does not compile today | Unix-only process identity and process-group reclaim paths are compiled unconditionally on Unix targets; there is no Windows support lane or shell probe. |

Discovery scans the merged caller `PATH` (or an explicit `ProbeEnv` `PATH` override)
in pure Rust and applies cross-platform `PathEnrichment`. Login-shell probing (`zsh`,
`bash`, `fish`, with `/bin/sh` fallback) is available only as an explicit opt-in through
`Discovery::run_with_login_shell`; it uses an isolated temporary `HOME` and runs no
shell by default. There is no PowerShell or `cmd` probe.

### Optional Nix container-mode tooling

`flake.nix` pins a fenix Rust `1.97.0` toolchain source, but **no committed
`flake.lock` exists and `nix develop` is unvalidated**. This is an explicit post-0.1.0
deferral for optional container-mode tooling only; it is not a crate-publish
dependency and must not be described as a locked or validated Nix shell. The
`container` mode of the real-binary matrix relies on that optional tooling and remains
a deferred path.

## Release verification

The dated `0.1.0` verification log and known issues are recorded in
[CHANGELOG.md](../CHANGELOG.md). The log preserves installed-host evidence on macOS
`arm64` (8 determinate scenarios: 7 passed, 1 honestly blocked, 0 failed, 0 not-run;
4 targeted host-auth retest scenarios passed, two recording disclosed evidence gaps),
workspace verification for commit `11962fa4b2f05a938174fabf7988bfd82f06783d` (733
workspace tests passed, 0 failed, 4 expected ignored; 11/11 per-feature clippy
configurations for each published crate; warning-free rustdoc; measured MSRVs `1.89`
and `1.97`), and the explicit gaps.

Authentication classification has two tiers. `acp` and `codex` use only structured
codes: ACP `-32000 AuthRequired`, and Codex `codexErrorInfo: unauthorized` from a
terminal turn error, non-retrying error notification or JSON-RPC error `data`.
`pi-rpc`, `dsh` and `omp-rpc` classify explicit auth-rejection RPC error frames, while
`dsh`, `omp-rpc` and `omp-structured-shot` also classify bounded drained-stderr
auth-failure diagnostics. `claude` has no auth-specific classifier yet. Installed
`omp` ACP can remain `PROTOCOL_ERROR` and installed `codex` can remain `TIMEOUT`; these
are host limitations, not passes. Every driver refuses to guess auth from credential
files or host config files, reclassify `TIMEOUT`, or echo child stderr, peer text,
argv, environment values or host paths into `Refused.message`. Rust and Native Shell
use `HostAuthStatus::{Unobserved, Ready, Unavailable}`, and Rust exposes
`AgentsHub::host_auth_status_for`. Host-specific installed observations and limits live
in the dated changelog log rather than being generalized here. The Windows
live-descendant `Drop` test was not run on macOS; cross-platform decision logic and the
Unix reap-aware regressions passed.

## Desktop workbench

[`apps/workbench`](../apps/workbench/README.md) is the Native Shell 0.10 desktop
acceptance app `dev.42ch.agents-hub.workbench` (manifest name `agents-hub-workbench`).
It discovers runtimes, inspects unified profile bindings, probes runtimes, and runs
Agentic, PureReasoning and StructuredShot sessions with streaming frames, refusal views
and reclaim proofs. Its manifest enables `agents-hub-nshm` with `all-drivers` and the
dev-only `agents-hub-dev` crate (`publish = false`) used to supply development Mock and
fixture behavior through the kernel's public extension points.

In **Real (default)** mode the workbench uses the host catalog destination and forwards
the selected catalog `model` to `StructuredShot` sessions only when the matched
`ProfileBindingView.supportsModelSelection` is `true`. StructuredShot sessions pass an
explicit `timeoutMs` (`30_000`) when opened; there is no request-level deadline field.
Inspection uses `hub.inspectProfile(runtime, profile)` as the single source for
capabilities, support levels, model-selection capability and `hostAuth`. The app grants
only `${dataDir}` filesystem writes plus the optional development environment variables
`AGENTS_HUB_LOOPBACK_BASE_URL`, `AGENTS_HUB_LOOPBACK_MODEL`, and the dev-only
`AGENTS_HUB_LOOPBACK_PROGRAM`.

The workbench's zero-cost **Loopback / Mock** mode is a development-only mechanism. It
uses the non-published `crates/agents-hub-dev` crate and the standalone `127.0.0.1`-only
helper `apps/workbench/scripts/loopback-server.ts`, which is not linked into any
published crate. Production drivers contain no loopback URL inference, isolated `HOME`
rewriting, synthetic `models.yml`, or `debug_assertions` behavior; local inference
servers are ordinary host-configured destinations reached through the caller
environment.

Key paths:

- `apps/workbench/nsh.json` — Native Shell app manifest with `all-drivers` and optional
  development environment grants.
- `apps/workbench/App.tsx` — app entry that mounts the workbench UI.
- `apps/workbench/src/workbench.tsx` — workbench component and session flows.
- `apps/workbench/scripts/loopback-server.ts` — standalone development loopback helper.

Run `nsh check`, `nsh test --release` or `nsh dev` from `apps/workbench`.

## Workspace crate map

| Crate | Publishable | Role |
|---|---|---|
| `crates/agents-hub` | yes | Kernel contracts, manifest, pure-Rust discovery, trust verification, supervision, reclaim proofs, drivers and examples. |
| `crates/agents-hub-nshm` | yes | Opaque Native Shell 0.10 boundary over `agents-hub`. |
| `crates/agents-hub-dev` | no (`publish = false`) | Development-only `DevAgentsHub` / `DevSession`, Mock and fixture behavior and optional loopback wrapping; linked only as a dev dependency. |
| `crates/agents-hub-fixtures` | no (`publish = false`) | Deterministic fixture binaries and fixture-driven driver tests for the built-in drivers. |
| `crates/agents-hub-conformance` | no (`publish = false`) | Black-box conformance suite and real-binary matrix runner. |
| `crates/agents-hub-loopback` | no (`publish = false`) | Test-only deterministic OpenAI/Anthropic loopback fixture crate. |

Published packages contain no test-only Cargo feature, fixture binary,
development-driver seam or mock artifact; development-only mechanisms live in the
non-published crates above and reach the kernel only through public extension points
(`Driver`, `with_drivers` /
`register_driver`, manifest types and `VerifiedRuntime::verify`).

## Examples and fixtures

- `crates/agents-hub/examples/discover_and_run.rs` — minimal Rust discover, profile,
  support metadata, probe, session open and reclaim proof example; run with
  `cargo run -p agents-hub --example discover_and_run --features all-drivers`.
- [`examples/mind-viewer-pure-reasoning`](../examples/mind-viewer-pure-reasoning/README.md)
  — Native Shell PureReasoning prototype.
- [`examples/mstar-factory-desktop`](../examples/mstar-factory-desktop/README.md)
  — Native Shell probe, session and reclaim prototype.
- `fixtures/agents-hub-consumer` — Native Shell boundary consumer tests.
- [`apps/workbench`](../apps/workbench/README.md) — Native Shell 0.10 desktop acceptance
  workbench.

## Known limitations and roadmap

- **Standalone testing crate planned for `0.2.0`:** a published
  `agents-hub-nshm-testing` crate for pure-TypeScript Native Shell apps without a Rust
  entry point is planned for `0.2.0`. It is not part of `0.1.0` and is not published in
  this release.
- **Optional Nix container tooling:** the committed `flake.lock` and `nix develop`
  validation are deferred to post-0.1.0 as described above; they do not affect crate
  publishing.
- **Dated verification:** installed-host evidence and per-host limits from the `0.1.0`
  verification are recorded in [CHANGELOG.md](../CHANGELOG.md); this page does not
  generalize those host-specific observations.
- **Windows and TUI:** Windows is unsupported and there is no PTY/TUI transport.
