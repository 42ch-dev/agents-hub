# ADR: Unified AgentsHub facade, Rust-to-NSHM parity test and headless-only manifest

Status: implemented — the core `AgentsHub` facade owns driver dispatch and adaptation classification, the NSHM module is a thin opaque wrapper checked by an automated parity test, and the manifest requires a headless transport

Date: 2026-12-18

## Problem

`crates/agents-hub-nshm/src/lib.rs` privately owned the `Backend` registry, `same_transport` matching, `classify` and `collapse_verdicts`, and the hardcoded `MODEL_SERVER_ENTRIES` / `DETECTION_ONLY_ENTRIES` lists. The publishable core crate exposed contracts, handles and feature-gated drivers but no `AgentsHub` facade, so any Rust consumer or NSHM change had to duplicate or reach into NSHM-specific dispatch logic. Classification and transport matching could drift from the core contracts, and no automated check compared the Rust public surface with the generated NSHM declarations.

The manifest also accepted `Entry.transport: Option<Transport>` with serde `default`/`skip`, leaving 12 dead `transport: null` entries (`vela`, `opencode-cli`, `traecli`, `deepseek`, `aider`, `reasonix`, `mimo`, `atomcode`, `pig`, `crush`, `ollama`, `dsh-tui`) in `harnesses.json`. Discovery carried a `Discovered::Detected` verdict and a detection-only path, the NSHM `DiscoveryView` exposed a `detected` bucket, and adaptation classification emitted `detection_only` and `model_server` statuses with a `no_headless_transport` copy branch. The Workbench therefore rendered five buckets and a six-tag legend whose extra tags could never become runnable, hiding the honest runnable/unadapted distinction.

## Decision

**Core facade.** `crates/agents-hub/src/hub.rs` exports `AgentsHub` (`Clone`, `Send + Sync`) with `new`, `with_drivers`, `with_cwd`, `register_driver`, `cwd`, `registry`, `driver`, `register_runtime`, `runtime_handle`, `runtime_transport`, `manifest`, `discover`, `capabilities`, `probe`, `list_models` and `open_session`, plus the free function `same_transport`. `AgentsHub::new()` registers only the feature-gated built-in drivers and compiles with default features; `with_drivers` registers none. `crates/agents-hub/src/adaptation.rs` exports closed `AdaptationStatus { Ready, Partial, Unadapted, ProbeFailed }` and `AdaptationReason { None, NotInstalled, DriverNotRegistered, UntrustedFile, DiscoveryProbeFailed, JsPermissionCallbacksUnsupported }` enums (each with `ALL` and `as_str()`), the `Adaptation { entry, status, reason }` record, `collapse_verdicts`, and `classify(entry_id, &Transport, &Discovered, &AgentsHub, correction)`. `crates/agents-hub/src/lib.rs` re-exports both modules; feature gates are unchanged.

**Transport identity.** The core `same_transport` compares a transport's variant plus `sdk` for `NativeSdk` or `protocol` for `Rpc`, ignoring launch `args`; the first registered matching driver wins and a miss returns `Refusal::Unsupported`. The core `Transport` enum is unchanged.

**Adaptation precedence.** Classification is a fixed first-match sequence of six rows:

1. `Discovered::ProbeFailed(_)` → `probe_failed` / `discovery_probe_failed`.
2. `Discovered::UntrustedFile(_)` → `probe_failed` / `untrusted_file`.
3. `hub.driver(transport)` misses → `unadapted` / `driver_not_registered`.
4. `Discovered::NotInstalled` → `unadapted` / `not_installed`.
5. Corrected `driver.declared().permission_policy` is true → `ready` / `none`.
6. Otherwise → `partial` / `js_permission_callbacks_unsupported`.

The removed statuses `detection_only` and `model_server`, and the removed reasons `no_headless_transport` and `model_server`, no longer exist. The `correction` callback is the P1-to-P2 transition hook while JS permission callbacks still restrict projected capabilities.

**Thin NSHM wrapper.** `crates/agents-hub-nshm/src/lib.rs` keeps `#[native_module]` registration, re-exports, the thin `AgentsHub` class delegation, `scripted_transport`, `nshm_capabilities`, `current_uid` and fixture glue. The pure move splits NSHM DTOs, sanitizers, refusal parsing and catalog filters into `src/views.rs`, and `Session`, scripted turn state, frame budget and sink into `src/session.rs`. The private `Backend`, `same_transport`, `BACKEND`, `backend()`, `MODEL_SERVER_ENTRIES`, `DETECTION_ONLY_ENTRIES`, `classify` and `collapse_verdicts` were deleted. Existing public re-export paths stay intact, and a source-scan unit test rejects the deleted private definitions returning to `lib.rs`.

**Rust-to-NSHM parity test.** `crates/agents-hub-nshm/tests/parity.rs` parses `SetDescription::of(&agents_hub_nshm::registry()).declarations` into an `NshmSurface` and scans the core `pub use` exports, `AgentsHub` methods and `Session` trait methods into the Rust surface. Explicit anchored `PAIRS`, `RUST_ONLY` and `NSHM_ONLY` tables carry documented reasons; a pure `diff` returns `MissingNshm`, `NshmFieldMismatch`, `UnclassifiedRustExport` or `UndocumentedNshmSurface`. `TypeId::of` and function-path anchors fail the build if a listed Rust item disappears, negative tests mutate a synthetic surface to prove each gap kind is detected, and the main test asserts zero gaps (`rust_nshm_parity_gaps == 0`). Adaptation and refusal literals are cross-checked against the core `ALL` lists.

**Required transport and headless manifest.** `manifest::Entry.transport` is a required `Transport` with no serde default or skip; missing or explicit `null` values fail `Manifest::parse` with `ManifestError::Parse`. `Entry::over` copies the override transport directly, so an override can replace a transport but never remove one. `crates/agents-hub/harnesses.json` shrinks from 38 to 26 headless entries in pinned order (21 `acp`, 3 `native_sdk`, 2 `rpc`), with the 12 dead entries removed. `Discovered::Detected` and the transport-less discovery branch are deleted; discovery verdicts are `Verified`, `NotInstalled`, `ProbeFailed` and `UntrustedFile`. `DiscoveryView` drops `detected`, leaving the four buckets `runtimes`, `notInstalled`, `untrusted` and `probeFailed`.

**Opaque boundary.** Consumer-supplied launch inputs such as `cwd` cross JS to Rust, while outputs, errors and declarations never carry host paths, command lines, process identifiers, environment values, credentials or raw protocol frames.

**Workbench and documentation.** `apps/workbench` keeps four discovery buckets and four status tags (`Ready`, `Partial`, `Unadapted`, `Probe failed`); the two removed status cases, the `no_headless_transport` copy branch, the `detected` bucket panel and status-line count are deleted, with copy, tooltips, tests, README, the kernel spec, the Workbench spec and the adaptation knowledge page updated together. Process evidence stays under gitignored `.mstar/`; no `docs/` report is added.

## Alternatives considered

**Keep the facade in NSHM.** Leaving `Backend`, `same_transport` and classification in `agents-hub-nshm` avoids moving code and keeps every NSHM concern in one crate. It loses because the publishable core kernel would still have no runtime facade, any Rust consumer would duplicate dispatch, and the core contracts and NSHM behavior could drift without a parity check.

**Generate a shared declaration manifest instead of parsing nsh-core declarations.** A checked-in or build-generated list of NSHM DTOs would make the parity comparison simpler to consume. It loses because the generated list would need its own generator and staleness check, whereas `SetDescription` already exposes the exact declarations the runtime publishes; parsing that output tests the real NSHM contract instead of a copy.

**Keep `transport: null` entries hidden from the UI.** Retaining the 12 entries behind a UI filter would preserve historical ids. It loses because the product promises pure headless runtimes; dead entries still flow through classification, require hardcoded id lists or kind fields, and keep untestable `detected`/`detection_only`/`model_server` vocabulary alive.

**Add a new `TransportKey` type to core.** A dedicated key enum would make driver identity explicit in core. It loses because identity is already the transport variant plus one variant-specific field (`sdk` or `protocol`), and a second enum would have to stay synchronized with `Transport` and its serde form.

## Consequences

- **Moved-code diff size.** Most of the facade and classification logic moved out of the large NSHM `lib.rs` into core modules, and NSHM DTO/session code moved into `views.rs` and `session.rs`. The change is intentionally close to a pure move to keep behavior reviewable; re-export paths and boundary tests guard against accidental API loss.
- **Manifest shrinks to headless-only entries.** Removing the 12 `transport: null` entries makes `Entry.transport` a required value everywhere, including overrides. Any future harness must carry a real headless transport and driver registration; placeholder or detection-only entries are no longer representable.
- **Workbench legend shrinks.** Four buckets and four adaptation tags replace five buckets and six tags. The removed `Detection-only`, `Model server` and no-headless-transport copy no longer appear in code, tooltips or docs, and the UI copy must track the core `AdaptationStatus::ALL` / `AdaptationReason::ALL` vocabulary.
- **Parity maintenance obligation.** Adding or renaming a core public export, NSHM interface/field/union or class method now requires updating the anchored `PAIRS`, `RUST_ONLY` or `NSHM_ONLY` tables and the declarations in the same change; otherwise `diff` reports a gap or a compile-time anchor fails.
- **P2 roadmap.** Plan `006-permission-sessions` removes the `partial` status, the `js_permission_callbacks_unsupported` reason and the `classify` correction parameter once JS permission callbacks are removed, leaving `ready`, `unadapted` and `probe_failed` with a five-row precedence table.
- **Verification split.** `apps/workbench` is not built by CI, so its `nsh check` and `nsh test --release` remain local required guards alongside the consumer fixture checks, corpus lints and workspace compile.
