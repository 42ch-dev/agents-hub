---
module: agents-hub-nshm
date: 2026-12-17
last_updated: 2026-12-23
problem_type: architecture_pattern
category: architecture-patterns
severity: high
applies_when:
  - matching a manifest transport to a driver implementation in the NSHM backend
  - adding a headless driver or changing launch arguments in harnesses.json
  - exposing opaque discovery or adaptation status to UI consumers
tags:
  - nshm
  - transport
  - driver-identity
  - adaptation
  - opaque-dto
---

# Match driver identity without launch arguments and classify adaptation honestly

## Context

Manifest entries describe launch configuration (for example ACP arguments such as `acp` or `--mode acp --no-session`), while drivers return their own `Transport` value. Treating the full `Transport` value—including `args`—as driver identity causes every entry whose launch arguments differ from the driver's default transport to fail lookup with `UNSUPPORTED`. Discovery buckets alone also cannot tell a UI whether an entry is runnable with reduced capabilities, genuinely unadapted, or probe-failed.

## Guidance

- Compare driver identity by transport variant plus its identity field: `Acp` by variant only, `NativeSdk` by `sdk`, `Rpc` by `protocol`, and `Headless` by `protocol`. Ignore `args`; they are launch configuration, not identity. Keep this rule in the core `AgentsHub` facade (`crates/agents-hub/src/hub.rs`, `same_transport`); the NSHM wrapper delegates to it.
- Keep the manifest as the source of launch arguments and do not rewrite drivers or manifest entries to make equality pass.
- Keep the schema-version-2 manifest strictly headless-only: each `Entry` carries one or more profile-scoped `bindings` (`id`, non-empty unique `profiles`, and a required non-null `transport: Transport`), plus an optional host-level `catalog` binding naming one of them; reject missing or null `bindings` and `transport`, and remove dead transport-less entries instead of classifying them as detection-only or model servers.
- When exposing adaptation state over an opaque module boundary, derive one small record per manifest entry and per `(binding, profile)` row (`entry`, `status`, `reason`, `profileBindings`, `supportedProfiles`, `catalogAvailable`, `catalogSource`) from discovery verdicts plus registrable driver availability, using the fixed vocabularies `ready` / `unadapted` / `probe_failed` and `none` / `not_installed` / `driver_not_registered` / `untrusted_file` / `discovery_probe_failed` with first-match precedence:
  - `ProbeFailed` → `probe_failed` / `discovery_probe_failed`; `UntrustedFile` → `probe_failed` / `untrusted_file` (keep the four discovery buckets `runtimes`, `notInstalled`, `untrusted`, `probeFailed`; untrusted stays in `untrusted`);
  - driver lookup miss or driver profile refusal → `unadapted` / `driver_not_registered`;
  - not installed → `unadapted` / `not_installed`;
  - otherwise → `ready` / `none`.
- Host status aggregates discovery failure first, then `ready` when any row is `ready`, else `unadapted` with the first matching reason. `ready` never implies every declared capability is supported; per-binding `hostAuth` / `supportsModelSelection` carry their own evidence. Never forward raw failure payloads, paths, credentials, process IDs, or launch commands into DTOs.
- Derive counts and test cases from the manifest rather than literal numbers, and include a feature-gated test that resolves real manifest entries through the core `AgentsHub` facade so removing a driver registration fails a test.

## Why This Matters

Launch arguments change for product reasons while driver identity stays stable; tying lookup to full equality silently breaks whole families of runtimes during a manifest edit. Honest adaptation metadata lets a UI disable only what is truly unavailable and avoid confusing a platform callback limitation with an unadapted CLI.

## When to Apply

- Adding or changing a driver transport, manifest entry, or core driver registry.
- Building NSHM discovery, capability, or adaptation views consumed by a workbench or other app.
- Reviewing a test suite that asserts transport lookup or manifest coverage.

## Examples

### Before

```rust
drivers
    .iter()
    .find(|(candidate, _)| candidate == transport)
    .map(|(_, driver)| driver.clone())
    .ok_or(Refusal::Unsupported.into())
```

### After

```rust
drivers
    .iter()
    .find(|(candidate, _)| same_transport(candidate, transport))
    .map(|(_, driver)| driver.clone())
    .ok_or(Refusal::Unsupported.into())

fn same_transport(a: &Transport, b: &Transport) -> bool {
    match (a, b) {
        (Transport::Acp { .. }, Transport::Acp { .. }) => true,
        (Transport::NativeSdk { sdk: x, .. }, Transport::NativeSdk { sdk: y, .. }) => x == y,
        (Transport::Rpc { protocol: x, .. }, Transport::Rpc { protocol: y, .. }) => x == y,
        (Transport::Headless { protocol: x, .. }, Transport::Headless { protocol: y, .. }) => {
            x == y
        }
        _ => false,
    }
}
```
