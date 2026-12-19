# ADR: Capability support levels and honest support contract

Status: implemented — capability support is a four-level `CapabilitySupport` set on every driver, probe and adaptation, while `Capabilities` bools stay the conservative projection and `Ready` describes adaptation only
Date: 2026-12-19

## Problem

`Capabilities` exposed seven booleans, so a `false` declared by a built-in driver collapsed two different facts into one value: a capability the runtime protocol can carry but the driver does not implement yet, and a capability the runtime protocol cannot prove or carry at all. Consumers, docs and the Workbench matrix could not tell planned work from a hard protocol limit, and probe narrowing had no shared representation beyond intersecting bools.

`AdaptationStatus::Ready` was also easy to read as "all capabilities are supported" even though it only means a trusted installed runtime plus a registered driver for its transport. A ready runtime can have several unsupported capabilities, and the documentation did not state that boundary.

The 2026-12-18 ADR (`2026-12-18-closed-permission-mode-and-symmetric-sessions.md`) deferred resume and set `resume: false` everywhere. The s02 work in this iteration wires resume and MCP injection where protocols and drivers prove them, so the model needs an honest vocabulary that distinguishes planned, protocol-limited, supported and not-yet-confirmed capabilities before those rows are closed.

## Decision

**Four-level vocabulary.** `crates/agents-hub/src/capability.rs` defines a closed enum:

```rust
pub enum CapabilitySupport { Supported, NotImplemented, ProtocolUnsupported, Unobserved }
```

It serializes as `supported`, `not_implemented`, `protocol_unsupported` and `unobserved`, and `as_str()` returns the same literals. `CapabilitySupport::ALL` lists the variants in declaration order. Meanings:

- `Supported` — the driver implements the behavior over its runtime protocol today.
- `NotImplemented` — the runtime protocol offers a surface, but this driver does not implement it yet (planned; s02 closes the resume/MCP rows it proves).
- `ProtocolUnsupported` — the runtime protocol cannot prove or carry the capability (a hard limit, not a bug).
- `Unobserved` — declared by the driver but not confirmed on this host (re-probe / version check). It is not a failure: hard probe failures and untrusted files stay `AdaptationStatus::ProbeFailed` / probe `Refused`.

**Seven-level set and conservative projection.** `CapabilitySupportSet` has the seven public fields `streaming`, `cancel`, `zero_tool_seal`, `destination_attestation`, `permission_policy`, `mcp_injection` and `resume` in exactly `Capabilities::NAMES` order. `all(level)` fills every field, `from_capabilities` maps `true` to `Supported` and `false` to `NotImplemented`, `to_capabilities` maps `Supported` to `true` and anything else to `false`, `support_for(name)` resolves unknown names to `None`, `narrowed(observed)` applies the one shared probe rule (`Supported` not observed becomes `Unobserved`, non-`Supported` unchanged), and `with(name, level)` records an explicit runtime refusal.

**Source-compatibility scope and boolean contract.** `Capabilities` keeps its seven boolean fields, and every driver's `declared()` / `declared_capabilities()` literals stay unchanged. The invariant is that `Capabilities` bools are never true unless the level is `Supported`: `to_capabilities` is the only projection, and a bool is the conservative view for existing callers. `Driver::support(&self) -> CapabilitySupportSet` is a provided method defaulting to `CapabilitySupportSet::from_capabilities(self.declared())`, so third-party drivers that implement the existing trait methods keep compiling without overriding it; built-in drivers override it with a private `support_levels()`. This compatibility covers the boolean API and driver trait defaults only: `ProbeReport.support` and `Adaptation.support` are additive required public fields, so existing struct-literal constructors and exhaustive patterns must be updated (see Probe, adaptation and hub wiring).

**Driver matrix (s01).** `S` = `Supported`, `N` = `NotImplemented`, `P` = `ProtocolUnsupported`. Columns follow `Capabilities::NAMES` order.

| driver | streaming | cancel | zero_tool_seal | destination_attestation | permission_policy | mcp_injection | resume | equals `declared()` projection |
|---|---|---|---|---|---|---|---|---|
| `acp` | S | S | P | P | S | N | N | yes |
| `claude` | S | S | P | P | N | N | N | yes |
| `codex` | S | S | P | P | S | N | N | yes |
| `dsh` | S | S | P | P | N | P | N | yes |
| `omp-rpc` | S | S | S | S | N | N | N | yes |
| `pi-rpc` | S | S | P | P | P | P | P | yes |

Honesty notes: `zero_tool_seal` and `destination_attestation` are `ProtocolUnsupported` for every driver except `omp-rpc`, because none of those protocols can prove an empty tool surface or attest provider/model/API/base URL today; `omp-rpc` supports both through its PureReasoning seal and attestation. `resume` and `mcp_injection` are `NotImplemented` where a peer protocol advertises a surface the driver does not route yet (`acp` `loadSession` and `mcpCapabilities`; `claude` `--resume`/`--mcp-config`; `codex` `thread/resume` and per-thread `config`; `dsh` `session/resume`). `dsh` MCP injection is `ProtocolUnsupported` because `deepseek-harness-sdk` exposes no MCP surface. `omp-rpc` permission policy, MCP injection and resume are `NotImplemented` by its sealed PureReasoning driver profile (`--no-session --no-tools`), never stated as an omp CLI limit; the omp CLI itself has `--resume`/`--session-id`. Claude and DSH permission policy is `NotImplemented` because both CLIs expose permission settings the drivers do not route. `pi-rpc` is `ProtocolUnsupported` for every row except streaming/cancel because its observed protocol is `get_state`/`prompt`/`abort` only.

**Probe, adaptation and hub wiring.** `ProbeReport` gains the required `support: CapabilitySupportSet` field and keeps `negotiated: Capabilities = support.to_capabilities()`. Existing `ProbeReport` struct literals must add `support` from the driver's levels (narrowed with handshake evidence when available) and set `negotiated = support.to_capabilities()`; exhaustive patterns must bind the new field. A probe computes `support = driver.support().narrowed(&observed)` from handshake evidence; `omp-rpc` probe refuses `CONSENT_MISSING` before any report, so its levels are read through `support()` or `capability_support`. `Adaptation` gains the required `support: CapabilitySupportSet` field; existing `Adaptation` struct literals must add `support` from the registered driver's levels, or all-`Unobserved` when no driver is registered, and exhaustive patterns must bind it. `classify` fills `support` from the registered driver or all-`Unobserved` when no driver is registered. `AgentsHub::capability_support(&self, runtime: &RuntimeHandle) -> Result<CapabilitySupportSet, Refused>` sits beside `capabilities` with the same error codes (`UNKNOWN_RUNTIME`, `UNSUPPORTED`).

**NSHM symmetry.** `crates/agents-hub-nshm` mirrors the enum as `PropEnum` `CapabilitySupport` (`"supported" | "not_implemented" | "protocol_unsupported" | "unobserved"`) and the set as exact DTO `CapabilitySupportView` with the seven camelCase fields typed `CapabilitySupport`. `ProbeView.support` and `AdaptationView.support` carry it, `AgentsHub::capabilitySupport(runtime): CapabilitySupportView` is synchronous and mirrors `capabilities`, and `CapabilityView` bools are unchanged. The parity test anchors `CapabilitySupport`, `CapabilitySupportView`, `CapabilitySupportSet`, both `support` fields and `capability_support` ↔ `capabilitySupport`.

**`Ready` and `Unobserved` semantics.** `AdaptationStatus::Ready` means a trusted installed runtime plus a registered driver for its transport. It says nothing about capability levels and never implies all capabilities are `Supported`. `Unobserved` means declared by the driver but not confirmed on this host; it is distinct from a hard probe failure or an untrusted file, which stay `AdaptationStatus::ProbeFailed` (reason `discovery_probe_failed` or `untrusted_file`) or probe `Refused`.

**Docs and matrix.** `docs/supported-harnesses.md` keeps the drift-checked `yes`/`no` matrix cells as the conservative projection of the declared bools, and adds a separate **Driver capability support levels** table with the per-capability levels (`supported`, `not_implemented`, `protocol_unsupported`) per driver. Docs-drift continues to compare the yes/no cells against the declared bools; the column meaning states each level, probe narrowing, the `Ready` boundary and the `Unobserved` definition.

**s02 extension.** The 2026-12-18 ADR's resume deferral is extended by s02 in this iteration: s02 adds `SessionOptions.resume` and `mcp_servers` with validated `McpServer` specs, refuses `resume`/MCP admission with `UNSUPPORTED` unless the driver's level is `Supported`, and closes the `resume` and `mcp_injection` rows it proves with fixture or real-binary evidence. A level becomes `Supported` only with the evidence recorded in the s02 audit table; unproven rows stay `NotImplemented` or move to `ProtocolUnsupported` with recorded evidence, and the driver matrix, docs cells, kernel spec and this record move together.

## Alternatives considered

**Keep booleans only and explain gaps in prose.** This avoids a new type and NSHM surface. It loses because every `false` stays ambiguous between planned work and a protocol limit, consumer UIs cannot render the distinction, and prose drifts from code with no test anchor.

**Add more boolean fields or expand `Capabilities::NAMES`.** Dedicated flags such as `protocol_unsupported_resume` would encode the distinction in booleans. It loses because `Capabilities::NAMES` is a pinned seven-name contract across Rust, NSHM and docs-drift, and the distinction is per existing capability; a four-level enum attached to the same seven names adds no second field list.

**Replace `Capabilities` bools with levels everywhere.** A single level representation would remove the projection. It loses because `Capabilities` is public contract used by admission, conformance, tests and the docs-drift matrix; replacing it breaks callers for no gain. The bools remain the conservative projection (`Supported` only) and levels add explanation.

**Make `Driver::support` a required trait method.** Requiring every driver to implement levels would force all third-party driver trait implementations to change at once. It loses because a provided default projecting `declared()` keeps those implementations compiling while built-in drivers override it with their pinned levels.

**Report unconfirmed levels as `ProbeFailed` or probe refusal.** Folding `Unobserved` into failures would make re-probe and version-check gaps look like broken executables. It loses because `Unobserved` is a state to retry, while hard probe failures and untrusted files are real failures that must keep `ProbeFailed` / `Refused` and their documentation.

**Add a `partial` adaptation status keyed on support levels.** Encoding support in `AdaptationStatus` would reuse the status tag. It loses because the 2026-12-18 ADR removed `partial` and separated install/driver registration (`Ready`) from per-capability support; a ready runtime can legitimately have several `no (...)` cells.

## Consequences

- **Consumers gain an explanation path.** Rust `capability_support` and NSHM `capabilitySupport` report levels, `capabilities` / `CapabilityView` boolean fields stay compatible, and `Unobserved` tells a consumer to re-probe or check the runtime version rather than treat the host as failed. The additive required `support` fields on `ProbeReport` and `Adaptation` (and their views) require `support`-field migration in external struct literals and exhaustive patterns.
- **Conservative bools stay enforced.** `Capabilities` bools can never be true unless the level is `Supported`; tests pin the conservative projection and the per-driver matrix, and the docs-drift matrix token must match the declared bools.
- **Parity maintenance obligation.** `CapabilitySupport`, `CapabilitySupportView`, `CapabilitySupportSet`, `ProbeView.support`, `AdaptationView.support` and `AgentsHub::capability_support` ↔ `capabilitySupport` are anchored in the parity test and declarations; any renamed field, variant or method requires updating parity tables, declarations and tests in the same change.
- **Docs matrix drift risk.** The drift-checked matrix cells stay `yes`/`no` (the declared-bool projection) and the separate support-level table carries the levels; updating a driver's level requires updating the bool matrix when the projection changes, the support-level table, column meaning when semantics change, and the built-in matrix test together.
- **s02 must close rows with evidence.** Resume and MCP injection rows remain `NotImplemented`/`ProtocolUnsupported` until s02 proves a wire path and records evidence; a level change updates the driver, ADR, docs matrix, kernel spec and tests together.
- **`Ready` is not a capability promise.** Documentation, kernel spec and consumer copy must treat `Ready` as trusted runtime plus registered driver only; capability decisions read support levels.
- **`Unobserved` is narrow in s01.** It appears at runtime only through `Adaptation.support` when no driver is registered and in tests; s02 adds runtime-dependent cases such as an unadvertised ACP load-session or MCP transport.
