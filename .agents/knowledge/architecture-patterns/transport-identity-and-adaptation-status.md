---
module: agents-hub-nshm
date: 2026-12-17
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

Manifest entries describe launch configuration (for example ACP arguments such as `acp` or `--mode acp --no-session`), while drivers return their own `Transport` value. Treating the full `Transport` value—including `args`—as driver identity causes every entry whose launch arguments differ from the driver's default transport to fail lookup with `UNSUPPORTED`. Discovery buckets alone also cannot tell a UI whether an entry is runnable with reduced capabilities, genuinely unadapted, detection-only, a model server, or probe-failed.

## Guidance

- Compare driver identity by transport variant plus its identity field: `Acp` by variant only, `NativeSdk` by `sdk`, and `Rpc` by `protocol`. Ignore `args`; they are launch parameters, not identity.
- Keep the manifest as the source of launch arguments and do not rewrite drivers or manifest entries to make equality pass.
- When exposing adaptation state over an opaque module boundary, derive one small record per manifest entry (`entry`, `status`, `reason`) from discovery verdicts plus registrable driver availability, using fixed string vocabularies and first-match precedence:
  - probe failure/untrusted file → `probe_failed` (keep the existing five discovery buckets unchanged, including `untrusted`);
  - transport-less model server → `model_server`; transport-less detection-only → `detection_only`; other transport-less → `unadapted`. The manifest has no kind field yet, so `model_server` and `detection_only` are recognized by the hardcoded entry-id lists `MODEL_SERVER_ENTRIES` and `DETECTION_ONLY_ENTRIES` in `crates/agents-hub-nshm/src/lib.rs`: adding a transport-less model-server or detection-only entry to `harnesses.json` also requires adding its id to the matching list. Replace the lists with a manifest kind field when a third transport-less class appears;
  - transport present but driver missing/unregistered → `unadapted`;
  - not installed → `unadapted`;
  - verified with full projected capabilities → `ready`; verified with platform-limited callbacks → `partial` with a stable reason such as `js_permission_callbacks_unsupported`.
- Keep `partial` runnable for no-policy sessions and visually distinct from non-executable states. Never forward raw failure payloads, paths, credentials, process IDs, or launch commands into DTOs.
- Derive counts and test cases from the manifest rather than literal numbers, and include a feature-gated test that resolves real manifest entries through the actual backend so removing a driver registration fails a test.

## Why This Matters

Launch arguments change for product reasons while driver identity stays stable; tying lookup to full equality silently breaks whole families of runtimes during a manifest edit. Honest adaptation metadata lets a UI disable only what is truly unavailable and avoid confusing a platform callback limitation with an unadapted CLI.

## When to Apply

- Adding or changing a driver transport, manifest entry, or backend driver registry.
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
        _ => false,
    }
}
```
