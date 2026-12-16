# agents-hub

**English** | [中文](README.zh-CN.md)

Aggregated SDK for agents harness runtimes.

## Status

Early-stage. The Killing Experiment prototype is complete on branch
`001-killing-experiment`; no release has been published yet. See the
[Killing Experiment report](docs/killing-experiment/report.md) for measured
results and the `go` recommendation for `002-full-extraction`, and the
[proposed license-alignment ADR](.agents/adr/proposed/architecture/2026-12-16-license-alignment.md)
for the pending owner decision. `LICENSE` remains MIT until that decision.

## Workspace

- `crates/agents-hub-core` — core contracts, manifest/discovery runtime and supervision
- `crates/agents-hub-nshm` — opaque Native Shell module boundary for streaming, cancel and reclaim
- `crates/agents-hub-acp` — official ACP driver (feature-gated)
- `crates/agents-hub-native` — native SDK (`codex-codes`) driver (feature-gated)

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
`nsh test --release`; full commands are in the
[Killing Experiment report](docs/killing-experiment/report.md).

## Repository layout

- `.mstarc` — Morning Star harness layout declaration
- `.agents/` — harness rules (`AGENTS.md`), ADR corpus, and skills
- `docs/` — Step 0 baselines and the Killing Experiment report
- `LICENSE` — MIT

## License

[MIT](LICENSE) © 2026 42ch.dev
