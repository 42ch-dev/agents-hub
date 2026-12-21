# ADR: Multi-profile host bindings, read-only catalog separation and v2 NSHM contracts

Status: implemented — one host manifest entry declares ordered profile bindings and an optional read-only host catalog binding, profile routing resolves verified bindings and registered drivers, and adaptation/NSHM expose per-binding rows and honest catalog availability

Date: 2026-12-20

Supersedes: the flat single-`transport` manifest and flat adaptation-shape portions of
`2026-12-17-runtime-catalog-and-honest-adaptation.md` (its transport-identity rule,
`ModelCatalog` contract, adaptation status literals and catalog honesty remain in force),
and the deferred multi-transport / flat profile-field portions of
`2026-12-19-profile-scoped-capabilities.md` (its five-capability core, `CapabilitySupport`
vocabulary, profile-scoped `PureReasoningSupport` and admission-by-`supported_profiles`
rule remain in force)

## Problem

The v1 manifest bound each host to exactly one `Transport`, so one verified executable
could not serve more than one execution profile or transport recipe. The `omp` binary
exposes both an ACP agentic surface (`omp --mode acp`) and an RPC PureReasoning surface
(`omp --mode rpc`), and a host-level read-only model catalog needs its own binding and
recipe without becoming the active execution profile. Declaring two manifest entries for
one command would duplicate discovery, trust verification and runtime handles, and would
reintroduce ambiguity about which entry owns a spelling.

The flat capability and adaptation shapes also hid which binding and profile had a
registered driver. A multi-binding host with only one registered driver could not report
honest per-binding metadata: a flat `Adaptation.support` or `pure_reasoning_support` would
either describe the wrong binding or misstate the unregistered route. The NSHM surface
mirrored that flatness with `AdaptationView.support`/`pureReasoningSupport` and
`ProbeView` without the probed profile, and the read-only catalog was selected through
entry-id special cases in `AcpDriver::list_models`.

The 2026-12-17 record also stated that the `omp` RPC catalog spawn injects no `--config`.
Stage 0 probing of the installed `omp` release established that the driver does inject an offline
`--config` overlay (without writing the user's `models.yml` or sending a prompt), that
`omp --mode acp` has no stable ACP model listing and persists session/log artifacts under
`<HOME>/.omp` even with `--no-session`, and that an `omp-rpc` pre-ready exit with no
default model was misclassified as a generic protocol failure.

## Decision

**Manifest v2 with host bindings and a catalog binding.** `Manifest { version: 2, entries }`
is the only accepted schema. Each `Entry` declares `id`, optional display fields,
ordered `bindings: Vec<ProfileBinding>` (`{ id, profiles, transport }`) and optional
`catalog: Option<CatalogBinding>` (`{ binding, source }`). Validation rejects empty
bindings, empty or duplicate binding ids, empty profiles, duplicate profiles within or
across a host's bindings, and a catalog binding that names a binding not declared by the
same host. `Entry::over` layers set fields and inherits absent ones, preserving the
existing override model. Discovery verifies one executable per host through the shared
trust chain, resolves the catalog binding's transport from the host bindings, and issues
one opaque runtime handle; `VerifiedRuntime` carries the verified bindings and catalog
binding and resolves `binding_for_profile` and `catalog_binding`.

**Profile routing by binding and driver, catalog routing by host binding only.**
`AgentsHub` drops the runtime side map and exposes `runtime_handle`, `capabilities_for`,
`capability_support_for`, `supported_profiles`, `pure_reasoning_support_for`,
`one_shot_support_for`, `probe_for`, `list_models` and `open_session`. Every profile-scoped
operation and session resolves the verified binding owning the requested profile, then the
registered driver matching that binding's transport by `same_transport` (variant plus
`sdk`/`protocol`, ignoring launch `args`), then requires
`driver.supported_profiles().contains(&profile)`; a missing binding, missing driver or
driver refusal returns `UNSUPPORTED` before spawning. `supported_profiles` reports only
verified binding profiles admitted by registered drivers in `SessionProfile::ALL` order.
`list_models(runtime)` ignores the active execution profile and resolves only the verified
host catalog binding; a missing catalog binding, missing driver for its transport, or
`!driver.supports_catalog(source)` returns `UNSUPPORTED` without spawning. No entry-id or
`DriverId` dispatch remains in hub routing or catalog selection.

**Profile-scoped OneShot support metadata.** `OneShotSupport { output_schema, deadline }`
mirrors `PureReasoningSupport` with `all(level)` and `is_supported()`.
`Driver::one_shot_support()` defaults to all `ProtocolUnsupported`; `codex` overrides both
levels to `Supported`. `Driver::probe` now takes the requested profile and every
`ProbeReport` records `profile` plus `one_shot_support` alongside `supported_profiles` and
`pure_reasoning_support`. The old boolean `supports_one_shot()` is removed; the default
`Driver::supported_profiles()` derives `OneShot` from declared capability coverage and
`one_shot_support().is_supported()`. `Driver::supports_catalog(source)` declares accepted
catalog recipes (`acp`: `kimi_provider_list` and `opencode_models`; `codex`:
`codex_model_list`; `dsh`: `dsh_driver_profile` only with loopback config; `omp-rpc`:
`omp_rpc_available_models`). `AcpDriver::list_models` selects by `CatalogSource` instead
of entry id.

**Adaptation v2 with per-binding rows and catalog availability.** `Adaptation` carries
`entry`, aggregated `status`/`reason`, host `supported_profiles`,
`profile_bindings: Vec<ProfileBindingAdaptation>` (`binding`, `profile`, `status`,
`reason`, optional `driver`, `support`, `pure_reasoning_support`, `one_shot_support`),
`catalog_available` and `catalog_source`. Rows are emitted for every
`(binding, profile)` pair in manifest order; row precedence is
`ProbeFailed > UntrustedFile > DriverNotRegistered > NotInstalled > Ready`. Host status
reports discovery failure first, otherwise `Ready` when any row is `Ready`. For a
multi-binding host with only one registered binding driver, unregistered rows report
`unadapted` / `driver_not_registered` with all-`Unobserved` support and profile-scoped
levels, registered rows remain `Ready` when verified with driver metadata, host
`supported_profiles` contains only registered+admitted profiles, and host `status` is
`Ready` because at least one binding row is `Ready`. `catalog_available` is true only when
discovery is `Verified`, the catalog binding resolves to a registered driver, and
`driver.supports_catalog(source)` holds; `catalog_source` is `Some(source)` exactly then.

**Sealed launch arguments belong to the driver.** Binding `args` are extra data
composed after driver-owned sealed args; sealed options cannot be redefined. The
proposed `2026-12-21-release-010-root-cause-kernel.md` ADR owns this policy and
removes sealed flags from manifest bindings.

**Built-in manifest declarations and omp handling.** `omp` declares one `acp` binding for
`agentic` with `args: ["--mode", "acp"]` and one `pure_reasoning` binding over `omp-rpc`,
with host catalog `omp_rpc_available_models` on the `pure_reasoning` binding. `codex`
binds `agentic` to `[agentic, one_shot]` with catalog `codex_model_list`; `kimi` and
`opencode` declare `kimi_provider_list`/`opencode_models` on their `acp` binding; `dsh`
declares `dsh_driver_profile`. All 26 hosts and 27 bindings remain declared. `omp` caveats
are documented in the supported-harnesses page: `omp --mode acp` completes initialize but
has no stable ACP model catalog, writes session JSONL/log artifacts under `<HOME>/.omp`
even with `--no-session`, and silently ignores `-p`/`-c`/`-r`/`--model`; host catalog reads
use the `omp-rpc` `get_available_models` recipe under ambient `HOME`. PureReasoning stays
sealed (`--no-session --no-tools`, prelude seal and zero prompt writes unchanged).
`OmpRpcDriver::read_catalog` maps a pre-ready exit whose bounded stderr tail contains
`No default model selected` to sanitized `Refused(ProbeFailed)` with a fixed message and
stderr byte count, never paths or secrets; other failures remain `PROTOCOL_ERROR`.

**Corrected offline overlay fact.** The `omp-rpc` catalog spawn passes an offline
`--config` overlay (in addition to its `--offline` and sealed mode flags), which corrects
the 2026-12-17 ADR sentence claiming no `--config` injection. It still writes no
`models.yml` or user configuration and sends no prompt. ACP v1 `available_commands_update`
and `session_info_update` notifications deserialize as typed `SessionUpdate` variants, so
omp's post-`session/new` notifications do not fail routing.

**NSHM v2 DTOs and methods.** `agents-hub-nshm` adds `OneShotSupportView { outputSchema,
deadline }` and `ProfileBindingView`, replaces `AdaptationView` with `{ entry, status,
reason, supportedProfiles, profileBindings, catalogAvailable, catalogSource }`, adds
`ProbeView.profile` and `ProbeView.oneShotSupport`, and exposes `capabilitiesFor`,
`capabilitySupportFor`,
`pureReasoningSupportFor`, `oneShotSupportFor`, `probeFor`, `supportedProfiles`,
`listModels` and `openSession` with the same refusals and opacity. The flat
`capabilities`, `capabilitySupport`, `pureReasoningSupport` and `probe` methods and the
flat `AdaptationView.support`/`pureReasoningSupport` fields are removed with no shim
before the initial release. Docs, quickstarts, crate READMEs, the kernel spec and
`tooling/ci/docs-drift.mjs` with its tests are updated together, including v2 manifest
binding/catalog validation, OneShot/`supports_catalog` handling and v2 `open_session`
admission parsing.

## Alternatives considered

**Keep one manifest entry per profile/transport.** Two `omp` entries would duplicate
discovery probes and trust verification of one executable, keep two runtime handles for
one host, and make command/alias attribution ambiguous. Rejected because a host is one
executable and one trust decision; bindings preserve that identity.

**Keep the flat capability/adaptation shapes and add a profile side table.** A flat
`Adaptation.support` cannot describe two bindings with different drivers or partial
driver registration without lying; a side table would create a second source of truth next
to the flat fields and NSHM views. Rejected because per-binding rows and host-level union
are the honest minimum, and `ProfileBindingView` exposes the same structure over NSHM.

**Search ACP for a model-listing contract or enable unstable config options.** Stable ACP
v1 has no `list_models` method and no session model state; `session/options` is behind an
unstable feature, `session/new` returns only `mode`/`thinking` config options, and opening
a session to read options would spawn an agent and risk session artifacts. Rejected in
favor of a separate host read-only catalog binding using `omp-rpc` `get_available_models`
for `omp`; stable ACP catalogs stay declarative recipes (`kimi_provider_list`,
`opencode_models`).

**Select catalogs by entry id or `DriverId` in the hub.** Hardcoding `kimi`/`opencode`
entry ids left custom ACP agents unable to declare a catalog and made the hub depend on
manifest spellings. Rejected because `CatalogSource` plus
`Driver::supports_catalog(source)` keeps dispatch declarative and lets the host catalog
binding be independent of execution profile.

**Write `models.yml` or synthesize user configuration for `omp-rpc` catalog reads.**
Writing user config would mutate state and make tests nondeterministic; prompt-based
catalog discovery violates the no-prompt/no-billing rule. Rejected in favor of the
driver's offline `--config` overlay with ambient `HOME` availability and a sanitized
pre-ready diagnostic.

**Keep v1 manifest compatibility shims or old flat hub methods.** Pre-0.1.0 has no
external stability commitment, and parallel flat/bindings APIs would preserve the
ambiguity this decision removes. Rejected: v2 is a clean cutover, and docs/drift tests
pin the new contract.

## Consequences

- **Breaking pre-release schema and API cutover.** Manifests must use `version: 2` with
  `bindings`; v1 entries, `supports_one_shot`, flat hub query methods and flat adaptation
  fields are gone. Consumers such as the Workbench and fixtures migrate to `_for` /
  camelCase profile-scoped methods, `supported_profiles` as host-level metadata, and
  `profileBindings`/`catalogAvailable`/`catalogSource`. Parity and boundary tests pin
  every Rust/NSHM pair with zero gaps.
- **One handle serves multiple profiles.** `omp` discovers once, verifies one executable
  and serves ACP `agentic` and `omp-rpc` `pure_reasoning` from one runtime handle, with a
  host catalog binding on the RPC binding. Launch flags always come from the matching
  binding transport.
- **Partial drivers are reported honestly.** A host with only one registered binding
  driver keeps usable rows `ready`, reports unregistered rows
  `unadapted`/`driver_not_registered` with all-`unobserved` metadata, excludes those
  profiles from host `supported_profiles`, and reports host `status` `ready` when any row
  is ready. Host catalog availability independently checks the catalog driver and
  `supports_catalog`.
- **omp operational caveats are documented, not hidden.** `omp --mode acp` sessions leave
  JSONL/log artifacts under `<HOME>/.omp` even with `--no-session` and ignore `-p`/`-c`/
  `-r`/`--model`; ACP has no model catalog. `omp-rpc` catalog reads need ambient model
  availability, pass an offline `--config` overlay, and classify a missing-default-model
  pre-ready exit as sanitized `PROBE_FAILED`. PureReasoning seal and zero-prompt-write
  refusals are unchanged.
- **Documentation and drift guard are part of the contract.** `docs/supported-harnesses.md`
  now renders the v2 host/binding/catalog table, capability/PureReasoning/OneShot tables
  and catalog recipes; `tooling/ci/docs-drift.mjs` validates v2 manifest routes, driver
  `one_shot_support`/`supports_catalog` overrides, the OneShot table and v2 `open_session`
  admission, with mutation tests failing closed on drift. The kernel spec and this record
  carry the contract and change obligations.
