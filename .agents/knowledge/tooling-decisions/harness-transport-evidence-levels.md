---
module: agents-hub discovery and driver validation
date: 2026-12-16
problem_type: tooling_decision
category: tooling-decisions
severity: medium
applies_when:
  - claiming a CLI harness has a usable headless protocol
  - planning probes for local agent CLIs
  - reporting cold-start or adapter-cost baselines
tags:
  - harnesses
  - transports
  - verification
  - probes
  - cold-start
---

# Separate declared, documented, and live-verified harness transports

## Context

Candidate agent CLIs arrive with uneven evidence: some have a local source adapter, some appear only in a registry or documentation, some have only a TUI command, and a few are shell builtins or unrelated binaries that share a name. Treating all of them as equivalent overstates support and hides which transports still need live handshakes or adapter work. Cold-start and adapter-cost numbers also drift when measured through different wrapper paths or without controlling teardown behavior.

## Guidance

- Classify each candidate's transport with a small explicit vocabulary: native SDK, ACP, CLI-specific headless RPC, detection-only, or missing. Record the source evidence and mark registry-only or documentation-only claims as unverified.
- Normalize aliases case-insensitively after trimming, let canonical ids win, and reject duplicate commands or aliases colliding with another canonical id. Exclude shell builtins and unrelated same-name binaries with recorded evidence rather than silently dropping them.
- Upgrade a transport to live-verified only after an observed handshake or protocol exchange under bounded deadlines, with the executable path and version recorded locally. Do not count a declared roster as proof that every candidate has a stable headless transport.
- Time each handshake stage separately (lookup, spawn, first byte, initialize, session creation, shutdown) before changing any timeout. Raising a bound to hide slow startup converts a measured failure into an unverified claim; report the failing stage and count instead.
- Compare wrapper paths against direct handshakes to expose teardown grace periods and protocol overhead. Exclude build time from cold-start samples, use warm-up plus measured runs, and report incomplete rows as incomplete rather than inventing a percentile.
- For adapter-cost baselines, count files, lines, touchpoints, and test cases from actual diffs/commits, and state that human effort is not estimated. Keep raw measurement logs, command outputs, and host-specific failure details in local harness evidence.

## Why This Matters

Declared support and observed support drive different decisions: extraction planning can reserve work for unverified transports, while a capability claim or compatibility promise must rest on observed behavior. Honest evidence labels prevent a shared interface from being built around protocols nobody has exercised, and stage-level timing prevents timeout tuning from masking the real startup cost.

## When to Apply

- Updating the candidate manifest, alias table, or transport classification.
- Reporting discovery, handshake, cold-start, or adapter-cost results.
- Reviewing a claim that a CLI "works" through the kernel.

## Examples

### Before

```text
Registry lists 20 ACP CLIs and 3 native SDK adapters exist in source.
Conclusion: 23 harnesses are supported.
```

### After

```text
Declared: 23 transports across the inventory.
Live-verified for InitializeResponse on the inspected host: 4 binaries.
Unverified: registry/doc-only and source-only rows; no model prompt was sent.
Known host limitation: one wrapper path timed out intermittently at the probe bound;
successful samples and the exact failing stage are recorded locally.
```
