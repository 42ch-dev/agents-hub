# agents-hub

**English** | [中文](README.zh-CN.md)

Aggregated SDK for agents harness runtimes.

## Status

Early-stage. The kernel prototype is complete; no release has been published
yet. `agents-hub` is licensed under Apache-2.0. Current kernel contracts and
invariants are described in the
[kernel spec](.agents/specs/architecture/agents-hub-kernel.md), and the license
decision is recorded in the
[license alignment ADR](.agents/adr/implemented/architecture/2026-12-16-license-alignment.md).

## Workspace

- `crates/agents-hub-core` — core contracts, manifest/discovery runtime and supervision
- `crates/agents-hub-nshm` — opaque Native Shell module boundary for streaming, cancel and reclaim
- `crates/agents-hub-acp` — official ACP driver (feature-gated)
- `crates/agents-hub-native` — feature-gated native SDK (`claude-codes`, `codex-codes`, `deepseek-harness-sdk`) and `omp --mode rpc` drivers
- `crates/agents-hub-conformance` — black-box conformance suite with eight checks

Consumer examples and fixtures:

- `examples/mind-viewer-pure-reasoning` — PureReasoning turn prototype
- `examples/mstar-factory-desktop` — probe, AgenticSession and reclaim prototype
- `fixtures/agents-hub-consumer` — NSHM boundary and latency tests

Run from the repository root:

```sh
cargo check --workspace
bash scripts/killing-experiment-loc-report.sh
```

Run a prototype or fixture from its directory with `nsh check` and
`nsh test --release`.

## Repository layout

- `.mstarc` — Morning Star harness layout declaration
- `.agents/` — harness rules (`AGENTS.md`), ADR corpus, specs, knowledge, and skills
- `NOTICE` — project attribution and extraction records
- `LICENSE` — Apache-2.0

## License

[Apache-2.0](LICENSE) © 2026 42ch.dev
