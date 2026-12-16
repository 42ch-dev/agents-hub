---
module: agents-hub
date: 2026-12-17
problem_type: architecture_pattern
category: architecture-patterns
severity: high
applies_when:
  - writing conformance checks or fixtures across multiple subprocess drivers
  - verifying native SDK, ACP, or RPC drivers against fixture and installed runtimes
  - changing NSHM frame delivery, latency harnesses, or consumer prototype assertions
tags:
  - drivers
  - nshm
  - conformance
  - fixtures
  - verification
---

# Verify drivers against their own protocol and label real-runtime evidence

## Context

`agents-hub` exposes one `Driver`/`Session` contract across ACP, native SDK (`claude-codes`, `codex-codes`, `deepseek-harness-sdk`) and `omp --mode rpc` providers, and forwards turn events through `agents-hub-nshm`. Fixture processes make wire behavior deterministic, while installed runtimes provide the only evidence for real discovery, launch, prelude, and reclaim behavior. A conformance report or consumer test that blurs those sources can pass while exercising the wrong driver, wrong fixture, or no real runtime at all.

## Guidance

- Run each conformance check against the suite's selected fixture and driver. If a check requires a capability the selected driver does not expose (for example configurable per-request timeouts), report `Skip` with a stable reason; never substitute another driver's fixture and label the result as the selected driver's pass.
- Gate feature-dependent tests on the same feature that selects the implementation path (`#[cfg(feature = "…")]`), so default and `--all-features` builds assert the same runtime rule instead of pinning one build's status.
- Assert observable product facts. Do not keep a test-only mirror array or an always-true `not null` check; assert the returned reclaim proof (`class`, `cleanup`, accepted `treeExit` states), refusal code, frame sequence, or prompt-write counter directly.
- Label fixture-wire and scripted assertions explicitly as scripted-only. For installed runtimes without loopback model credentials, verify deterministic fail-closed observations (discovery, sealed launch, model catalog/prelude refusal with zero prompt writes, zero frames) and disclose any unobserved positive turn as a gap.
- Accept `TreeExit::Gone` and `TreeExit::ZombiesOnly` as valid clean reclaim observations when the class is `Reclaimed`; both are deliberate outputs of the supervisor's group scan.
- Bound NSHM turn delivery with an explicit per-turn frame and byte budget (for example 8,192 frames and 64 MiB) and return a stable refusal on overflow. Queue-full or synchronous burst handling must not be reported as `TIMEOUT`; a healthy burst below the budget must deliver in sequence, and the budget must have its own regression test.
- Measure real-process latency through a separate supervised OS fixture process with one monotonic clock and explicit guardrails. If a guardrail fails, record the measured value as an open issue; never convert a failed guardrail into a pass by changing to scripted evidence.

## Why This Matters

Substituting a fixture or swallowing an assertion creates false coverage that survives review and hides driver regressions. Explicit budgets preserve memory safety without breaking legitimate streaming bursts. Honest labeling of scripted versus installed-runtime evidence keeps capability claims and residual issues auditable.

## When to Apply

- Adding or changing a conformance check, fixture scenario, or driver timeout configuration.
- Tightening consumer prototype tests around NSHM events, close/reclaim proofs, or installed-runtime observations.
- Changing frame queueing, sanitization bounds, or NSHM latency harness behavior.

## Examples

### Before

```rust
// Timeout check falls back to another driver's fixture for ACP/Codex.
let target = match suite.config.fixture {
    FixtureKind::Dsh => dsh_target(suite),
    _ => omp_rpc_target(suite),
};
```

### After

```rust
// Only drivers with configurable timeouts run the check; others skip honestly.
match suite.config.fixture {
    FixtureKind::Dsh => dsh_target(suite),
    FixtureKind::OmpRpc => omp_rpc_target(suite),
    FixtureKind::Acp | FixtureKind::Codex | FixtureKind::Claude => {
        Err("driver has no configurable timeout")
    }
}
```
