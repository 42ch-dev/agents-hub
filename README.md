# agents-hub

**English** | [中文](README.zh-CN.md)

Aggregated SDK for agents harness runtimes.

## Status

Early-stage. The workspace is structured as two publishable crates (`agents-hub`
and `agents-hub-nshm`) with feature-gated drivers; no crate has been published
yet. `agents-hub` is licensed under Apache-2.0. Current kernel contracts and
invariants are described in the
[kernel spec](.agents/specs/architecture/agents-hub-kernel.md), and the license
decision is recorded in the
[license alignment ADR](.agents/adr/implemented/architecture/2026-12-16-license-alignment.md).

## Workspace

- `crates/agents-hub` — publishable kernel: core contracts, manifest/discovery runtime, supervision, and feature-gated ACP (`acp`) and native (`claude`, `codex`, `dsh`, `omp-rpc`, `pi-rpc`) drivers; `all-drivers` enables every driver
- `crates/agents-hub-nshm` — publishable opaque Native Shell module boundary for streaming, cancel and reclaim, forwarding driver features to `agents-hub`
- `crates/agents-hub-fixtures` — internal deterministic fixture binaries and fixture-driven driver tests
- `crates/agents-hub-conformance` — internal black-box conformance suite with eight checks
- `crates/agents-hub-loopback` — internal loopback real-binary test harness

Internal crates are marked `publish = false`.

Consumer examples and fixtures:

- `examples/mind-viewer-pure-reasoning` — PureReasoning turn prototype
- `examples/mstar-factory-desktop` — probe, AgenticSession and reclaim prototype
- `fixtures/agents-hub-consumer` — NSHM boundary and latency tests

Run from the repository root:

```sh
cargo check --locked --workspace
bash scripts/killing-experiment-loc-report.sh
```

Run a prototype or fixture from its directory with `nsh check` and
`nsh test --release`.

## Repository layout

- `.mstarc` — Morning Star harness layout declaration
- `.agents/` — harness rules (`AGENTS.md`), ADR corpus, specs, knowledge, and skills
- `NOTICE` — project attribution and extraction records; also packaged with each publishable crate
- `LICENSE` — Apache-2.0; also packaged with each publishable crate

## License

[Apache-2.0](LICENSE) © 2026 42ch.dev
