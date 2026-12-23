---
module: agents-hub
date: 2026-12-17
last_updated: 2026-12-23
problem_type: architecture_pattern
category: architecture-patterns
severity: high
applies_when:
  - writing conformance checks or fixtures across multiple subprocess drivers
  - verifying native SDK, ACP, RPC, or headless structured-output drivers against fixture and installed runtimes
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

- Run each conformance check against the suite's selected fixture and driver. If a check requires a capability the selected driver does not expose, report `Skip` with a stable reason; never substitute another driver's fixture and label the result as the selected driver's pass. The `check_timeout` check exercises the shared `SessionOptions.timeout` bound across `Acp`, `Codex`, and `Claude` instead of skipping them for an obsolete per-call timeout setting.
- Gate feature-dependent tests on the same feature that selects the implementation path (`#[cfg(feature = "…")]`), so default and `--all-features` builds assert the same runtime rule instead of pinning one build's status.
- Assert observable product facts. Do not keep a test-only mirror array or an always-true `not null` check; assert the returned reclaim proof (`class`, `cleanup`, accepted `treeExit` states), refusal code, frame sequence, or prompt-write counter directly.
- Label fixture-wire and scripted assertions explicitly as scripted-only. For installed runtimes without model credentials, verify deterministic fail-closed observations (discovery, sealed launch, model catalog/prelude refusal with zero prompt writes, zero frames) and disclose any unobserved positive turn as a gap.
- Accept `TreeExit::Gone` and `TreeExit::ZombiesOnly` as valid clean reclaim observations when the class is `Reclaimed`; both are deliberate outputs of the supervisor's group scan.
- Bound NSHM turn delivery with an explicit per-turn frame and byte budget (for example 8,192 frames and 64 MiB) and return a stable refusal on overflow. Queue-full or synchronous burst handling must not be reported as `TIMEOUT`; a healthy burst below the budget must deliver in sequence, and the budget must have its own regression test.
- Measure real-process latency through a separate supervised OS fixture process with one monotonic clock and explicit guardrails. If a guardrail fails, record the measured value as an open issue; never convert a failed guardrail into a pass by changing to scripted evidence.
- Keep `Supervisor` reclaim off `/bin/ps` polling: use native group observation/reap (`waitid`/`waitpid(WNOHANG)`, pgid probes, macOS `proc_listpids`, Linux `/proc` parsed as bytes after the final `)` so non-UTF-8 `comm` in unrelated processes does not abort scans), with a small bounded backoff/idle poll (for example 1 ms) inside the existing grace. Preserve four-fact `ReclaimProof`: an owned leader may report `Exited`/`Gone`; an unowned `TreeGuard`/no-handle path must report `NotObserved` on both fast and signal paths. `EPERM` on an already-exited group is non-fatal only when independent empty enumeration and exited-leader evidence prove absence; denied OS observation stays `Unverified`. Stage child readiness before reclaim cycles so 100-cycle tests actually exercise signal escalation.
- Verify headless structured-output drivers against their own boundary: each turn owns a private `0700` guard holding only the `0600` schema file, `0600` config overlay and temporary working directory, launches over the ambient host `HOME` inherited from the caller, and writes no synthetic `models.yml`; NDJSON parsing stays bounded by line and transcript bytes and maps oversized, malformed or non-UTF-8 records to protocol refusal, only the explicit outer `details.status: "success"` with terminal `details.data` (after a non-error `tool_execution_end` before `agent_end`) is authoritative and becomes one final frame with data returned verbatim, stderr is drained and sanitized, refusals stay opaque (no raw host records, stderr, paths, argv, environment, PIDs or session headers), and success, refusal, cancellation and timeout paths all prove explicit `ReclaimProof` before returning.
- Keep cancellation notification scoped to its turn, never the session: a stale cancellation notification must not let the next prompt write abandon its deadline. Prove cancel-then-reuse with a child that never reads stdin (for example a blocked large prompt write), advance through the reused turn's deadline, and assert `TIMEOUT` with zero frames and clean reclaim.
- For the NSHM latency harness, emit one `LATENCY_LAST_FRAME_BOUNDARY` and one `LATENCY_LAST_FRAME_JS_ACK` row per measured turn and record whether the final Rust `Callback::post` enqueue occurs before or after the driver future completes (still keeping every frame in the original stream percentile population). The latency fixture binary lives only in the non-published `agents-hub-dev` crate (`publish = false`); `nsh` does not build it automatically for `nsh test`, so when a consumer suite needs it, build and install `nshm-latency-fixture` from `agents-hub-dev` beside the consumer runner directory and every discovered `nsh-app-*` runner, then record the exact placement and command sequence with the evidence.
- Diagnose cold handshakes by measuring `first_byte`/`initialize`/`session_new`/`total` stages in an ephemeral private `HOME` without credentials. A host `HOME` plugin/environment state can make `session/new` look stalled while a clean private HOME succeeds; record the exact auth outcome rather than hiding it behind larger timeouts or fallbacks. `HostAuthStatus` evidence is `unobserved`, `ready` or `unavailable`; a recognized auth refusal preserves `HOST_AUTH_UNAVAILABLE` with `host_auth=unavailable`. Strictly structured-code-only drivers (`acp`, `codex`) and sanitized error-frame / drained-stderr drivers (`pi-rpc`, `dsh`, `omp-rpc`, `omp-structured-shot`) must be tested against their own evidence paths, while `claude` has no auth-specific classifier yet. Never guess auth from credential or host config files, reclassify `TIMEOUT`, or copy child output into a refusal. Probe tests may skip a round only on an explicit initial `NotInstalled`; detected tools that later fail discovery must fail the test with their classification.
- Keep loopback mock servers, latency fixtures and real-binary E2E crates test/fixture/conformance-only in non-published (`publish = false`) crates under `crates/` (or test-only modules), never in core/native/ACP/NSHM production graphs. Run conformance tests in ephemeral private HOME/XDG/TMPDIR with isolated test env and a loopback-only sandbox; this is test-harness isolation, not production driver spawn inheritance (production drivers inherit the caller environment unchanged). Make all process-tree paths (including timeout/error cleanup) call explicit reclaim and verify `ReclaimProof` before propagating failure, and clear prior-phase reclaim proof before a cancel phase so a failed/timeout close cannot inherit an earlier clean proof.
- For Tier-2 conformance and matrix reporting, enforce the real per-call cancel bound (for example <=20 ms) on the measured driver call itself: an over-limit row still closes/reclaims with proof but must fail, not pass; a separate p95 fixture cannot substitute. Count only real turns that meet all gates; record `vendor_auth_locked` only from explicit no-credential auth-refusal evidence plus clean reclaim, keep ordinary probe failures unverified/original-code, and never count host-absent rows.
- Treat conformance private-HOME setup as a security boundary: do not let an inherited environment marker skip private setup; create exclusive temporary roots in the parent, reject external/existing config targets, use `create_new` + retained file handles/dev-ino checks so replaced symlinks are rejected without truncating external targets. Matrix version pins must match observed host CLI versions, private discovery should reach host binaries through safe per-tool symlinks without copying host configs, and installed-but-discovery-missing rows must fail nonzero rather than silently skip. Report host coverage shortfalls transparently (including contractually permitted documented shortfall) instead of claiming a target.
- When admitting a `herdr`/ACP CLI to a headless transport, bind the exact version and primary protocol evidence first; implement only the audited transport family (native SDK, RPC, ACP or declarative JSON-line), keep TUI-only or unverified peers out of the manifest as detection-only candidates rather than adding transport-less entries (manifest schema version 2 requires a non-null `transport` in every `binding`; for example `pig` pending tag-specific parity and Ollama as a model server stay outside the manifest and matrix), and never add PTY/TUI/OSC scraping. Shared drivers must enforce bounded handshakes, typed refusal/settlement ordering, abort correlation, caller-owned names-only MCP stdio `env_keys` (read from the hub process at spawn, never provider-inferred or logged), and structured reclaim codes (`DescendantsAlive` for surviving trees, `ReclaimUnverified` otherwise). Production driver children inherit the caller environment unchanged; no production env allowlist exists.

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
// The timeout check runs the selected fixture and driver with SessionOptions.timeout;
// unsupported capabilities skip honestly, and fixtures are never substituted.
let session = open_selected_fixture(suite, "timeout", deadline).await?;
```
