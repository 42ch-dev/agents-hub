# Tiered real-binary conformance: legacy checks, Tier-1 and Tier-2 reports

## Scope

Describes the current public conformance contracts of `agents-hub-conformance`: the unchanged legacy eight-check suite, the feature-gated real-binary runner with Tier-1 (real discovery/probe handshake/close/reclaim) and Tier-2 (loopback E2E turn/cancel/clean reclaim), structured redacted reports, classification rules and feature boundaries. Per-harness evidence, host inventory and shortfalls stay in local iteration evidence; this page records the tracked contract.

## Current state

- **Legacy contract preserved.** `run(ConformanceConfig) -> ConformanceReport`, `FixtureKind`, `CheckName::ALL` order, `CheckStatus::{Pass, Fail { code }, Skip { reason }}`, `CheckResult`, `ConformanceReport { results, reclaim }` and `ReclaimProofReport` remain the default black-box API. The default binary writes one JSON line to stdout and exits nonzero on any `Fail`; legacy `Skip` is never reinterpreted as pass. Probe evidence includes a redacted `host_auth` fact from the probe report.
- **Feature-gated real API.** `run_real(RealConformanceRequest) -> RealConformanceReport` is behind non-default `real-binaries`; `run_real_tier2` additionally requires `tier2` (which also enables `real-binaries`). `tier2` links the optional test/conformance-only `agents-hub-loopback` dependency; the `agents-hub` and `agents-hub-nshm` production graphs never depend on it. `RealConformanceRequest { entry, tier, timeout }` uses manifest entry identity, never host paths. `ConformanceTier` serializes as `tier1`/`tier2`.
- **Report schema.** `RealConformanceReport` carries the crate-declared `schema_version`, `entry`, `tier`, `status`, `checks[{name,status,code,evidence}]`, optional `reclaim` and `duration_ms`. `RealStatus` values are `pass`, `fail`, `skipped_missing_binary`, `vendor_auth_locked`, `unsupported`, `unverified`. Reports omit host paths, commands, PIDs, raw stderr and credentials.
- **Tier-1** requires real discovery, a real driver probe handshake and close/reclaim evidence. Probe evidence and pass rows report `host_auth` (`supported`/`protocol_unsupported`/`unobserved`); an explicit `HOST_AUTH_UNAVAILABLE` probe refusal or open handshake emits `host_auth=protocol_unsupported` evidence and classifies as `vendor_auth_locked`, so a tier-one handshake pass or a Pi row without credentials reports its auth status and refusal rather than a bare pass. Probe refusals otherwise keep the original refusal code; `vendor_auth_locked` is emitted only when explicit no-credential vendor-auth refusal evidence plus a clean reclaim observation exist. `ProbeFailed`/`CapabilityUnproven` without that evidence are `unverified`; `DescendantsAlive`/`ReclaimUnverified` and ordinary failures are never `vendor_auth_locked`. Open-handshake `Timeout` stays `Timeout`/`unverified` with no unproven `reclaim=clean` claim. Installed-but-discovery-missing rows fail rather than silently skipping.
- **Tier-2** requires a real loopback E2E turn, per-call cancel `<= 20 ms` on the driver call, `Cleanup::Done`, `TreeExit::Gone | ZombiesOnly`, zero survivors and clean reclaim proof. A row exceeding the cancel bound still closes/reclaims with proof but reports `fail`/`CANCEL_LATENCY`, never pass; a p95 measurement elsewhere never substitutes for the per-call bound. Cancel phase starts with no carried reclaim proof; a failed/timed-out cancel close cannot retain an earlier turn's clean proof.
- **Private environment safety.** Tier-2 child mode is an internal parent-controlled entry using a fresh exclusive temporary root; inherited environment markers cannot bypass private-HOME creation. First-phase config files are created with `create_new`; second-phase rewrites use the retained file handle plus device/inode checks and reject replaced symlinks without truncating external targets.
- **Failure semantics.** Explicitly requested failures, `unsupported` for an explicitly requested tier, and `unverified` exit nonzero. Optional absent binaries may be `skipped_missing_binary`; expected host-installed runtimes missing from isolated discovery fail the inventory gate. Fixture/golden replay is separate evidence and never increments real-binary counts.

## Invariants

- Legacy eight-check API, ordering, JSON shape and exit behavior remain stable; probe evidence adds a redacted `host_auth` fact, and new behavior lives only in the real runner. Real-probe auth refusals preserve `HOST_AUTH_UNAVAILABLE` and `host_auth=protocol_unsupported` evidence.
- Loopback remains test/conformance-only through the optional `tier2` dependency and is absent from `agents-hub` and `agents-hub-nshm` production builds.
- Evidence classes stay separate: real Tier-1/Tier-2, honest `vendor_auth_locked`/`unsupported`/unverified rows, and test/fixture evidence are never conflated.
- Reclaim honesty: only a verified clean reclaim proof may accompany a pass or unsupported classification; unclean timeout/close paths never claim clean reclaim.
- Private configuration writes target only fresh private temporary paths; no host config copy or credential read is permitted.

## Where it lives

- `crates/agents-hub-conformance/src/lib.rs`, `src/real.rs`, `src/driver.rs`, `src/checks.rs`, `src/bin/agents-hub-conformance/main.rs`
- `crates/agents-hub-conformance/tests/conformance.rs`
- Optional test/conformance-only loopback crate: `crates/agents-hub-loopback/` (never a production dependency of `agents-hub` or `agents-hub-nshm`)
- Raw matrix/evidence stays in local iteration evidence; reusable lessons: `.agents/knowledge/architecture-patterns/real-process-driver-verification.md`

## Change obligations

- Any change to real report fields, `host_auth` evidence, `RealStatus` values, classification rules, cancellation bound or feature wiring updates this page and the conformance tests in the same change.
- Changes to loopback dependency placement keep a proof that `agents-hub` and `agents-hub-nshm` production graphs remain loopback-free.
- Changes to timeout/reclaim/private-environment handling add a regression test covering the failure path, not only the happy path.
