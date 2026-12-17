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
- Keep `Supervisor` reclaim off `/bin/ps` polling: use native group observation/reap (`waitid`/`waitpid(WNOHANG)`, pgid probes, macOS `proc_listpids`, Linux `/proc` parsed as bytes after the final `)` so non-UTF-8 `comm` in unrelated processes does not abort scans), with a small bounded backoff/idle poll (for example 1 ms) inside the existing grace. Preserve four-fact `ReclaimProof`: an owned leader may report `Exited`/`Gone`; an unowned `TreeGuard`/no-handle path must report `NotObserved` on both fast and signal paths. `EPERM` on an already-exited group is non-fatal only when independent empty enumeration and exited-leader evidence prove absence; denied OS observation stays `Unverified`. Stage child readiness before reclaim cycles so 100-cycle tests actually exercise signal escalation.
- For the NSHM latency harness, emit one `LATENCY_LAST_FRAME_BOUNDARY` and one `LATENCY_LAST_FRAME_JS_ACK` row per measured turn and record whether the final Rust `Callback::post` enqueue occurs before or after the driver future completes (still keeping every frame in the original stream percentile population). `nsh 0.9` does not build a `required-features` fixture binary for `nsh test`; build `nshm-latency-fixture` with Cargo and copy it to the ignored `.nsh/rust/target/debug/` host-build prerequisite before running `nsh test --release latency.test.tsx`, and record that command sequence with the evidence.
- Diagnose cold handshakes by measuring `first_byte`/`initialize`/`session_new`/`total` stages in an ephemeral private `HOME` without credentials. A host `HOME` plugin/environment state can make `session/new` look stalled while a clean private HOME succeeds; vendor-auth-locked peers (for example ACP `-32000 Authentication required`) must be recorded honestly as protocol/auth outcomes rather than hidden by larger timeouts or fallbacks. Probe tests may skip a round only on an explicit initial `NotInstalled`; detected tools that later fail discovery must fail the test with their classification.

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
