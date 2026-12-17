# ADR: Runtime-owned model catalog and honest adaptation status behind the NSHM boundary

Status: implemented — transport identity, a runtime `ModelCatalog` contract and opaque adaptation status replace args-equality dispatch, hand-typed model fields and conflated Workbench capability pills

Date: 2026-12-17

## Problem

The NSHM backend selected a driver by comparing the full `Transport` value, including launch `args`. Every ACP manifest entry carries non-empty args while `AcpDriver` declares `args: []`, and `dsh` declares `args: ["--profile", "sdk"]` while the manifest entry carries `args: []`, so `Backend::driver` refused those entries with `UNSUPPORTED`. The native `PiRpcDriver` also existed without a manifest feature or registration path in `agents-hub-nshm`.

No public contract exposed the provider and models a runtime actually serves. Consumers such as the Workbench had to hand-type provider, model id, API and base URL, which cannot represent runtime-managed destinations (Codex and the DSH loopback profile) and invites fabricated or credential-bearing values. Reading catalogs by terminal scraping or by sending a prompt would violate the zero PTY/TUI/OSC rule and the zero-billing rule.

Consumers also could not tell why a discovered entry could not run. The Workbench derived its `agentic` pill from `streaming && cancel && permissionPolicy`, hiding that a verified real driver can run no-policy agentic turns with `DenyAll` while JS permission callbacks stay unsupported on `nsh-core` 0.10. A prototype under `examples/workbench` would leave two divergent Workbench surfaces if kept beside a product app.

## Decision

**Transport identity.** `agents-hub-nshm` resolves a driver from a transport's identity — the enum variant plus its `sdk` for `NativeSdk` or `protocol` for `Rpc` — and ignores launch `args`. `Backend::driver` uses that matcher and the first registered match wins; a miss stays `Refusal::Unsupported`. The core `Transport` type is unchanged. `agents-hub-nshm` exposes a `pi-rpc` feature and registers `PiRpcDriver::default()` behind it; with the feature off the `pi` entry classifies as `unadapted` / `driver_not_registered`.

**Runtime model catalog.** `agents-hub-core` defines `ModelCatalog { providers, source, customizable, readonly_reason }`, `ProviderInfo { id, models }`, `ModelInfo { model_id, api, base_url }`, the closed `CatalogSource` enum (`codex_model_list`, `omp_rpc_available_models`, `dsh_driver_profile`, `fixture`) and `readonly_reason` constants (`runtime_managed_destination`, `driver_pinned_destination`, `fixture_managed_destination`). The `readonly` and `customizable` constructors maintain `customizable == readonly_reason.is_none()`. `Driver::list_models` has a default body returning `UNSUPPORTED` so drivers without a headless catalog stay honest without new stubs.

Codex reads `model/list` after `initialize` with no `thread/start` and no prompt, reporting the default `codex` provider as read-only. `OmpRpcDriver` sends only `get_available_models` to a catalog-only supervised spawn with no prompt, no `--config`/`--model` injection and no `models.yml` write; its catalog is customizable. `DshDriver` reports only its own injected loopback profile as read-only and returns `UNSUPPORTED` for the official profile; the SDK has no listing call and the user profile may hold credentials. ACP, Claude, PiRpc and the loopback official profile return `UNSUPPORTED` without opening a session or spawning a process. The fixture scripted driver serves a read-only fixture catalog by default and supports `catalog customizable` and `catalog unsupported` plan words.

Production codex and omp catalog reads use the ambient user `HOME` with a fresh temporary working directory, never modifying configured files or reading values into the DTO beyond the catalog fields. Automated tests substitute an isolated per-child `HOME` through `with_catalog_home`. Unsafe provider, model, API and base-URL values, including credential-shaped segments and prefixes, are filtered before entries enter the catalog at the driver and again at the NSHM conversion.

The NSHM module exposes `hub.listModels(runtime): Promise<ModelCatalogView>` with `providers`, `source`, `customizable` and `readonlyReason`; `ProviderView { id, models }` and `ModelView { modelId, api, baseUrl }` follow the nsh-core camelCase rule (`Option<T>` fields declare as optional `T | null`). `source` and `readonlyReason` are snake_case literal strings following the `ProbeView.driver` convention. Refusals map to stable `UNKNOWN_RUNTIME` and `UNSUPPORTED` codes.

**Opaque adaptation status.** `DiscoveryView` gains `adaptations: AdaptationView[]` with one row per manifest entry in manifest order; `AdaptationView` carries `entry`, `status` and `reason`. Status literals are `ready`, `partial`, `unadapted`, `detection_only`, `model_server`, `probe_failed`; reason literals are `none`, `not_installed`, `untrusted_file`, `discovery_probe_failed`, `no_headless_transport`, `model_server`, `driver_not_registered`, `js_permission_callbacks_unsupported`. Classification precedence is fixed in `agents-hub-nshm`: failed probes and untrusted files become `probe_failed` without forwarding payloads; transport-less manifest entries become `model_server` (`ollama`), `detection_only` (`crush`, `dsh-tui`) or `unadapted` / `no_headless_transport`; a transport whose driver is not registered is `unadapted` / `driver_not_registered`; an uninstalled entry is `unadapted` / `not_installed`; a verified entry whose driver admits JS permission callbacks under NSHM is `ready`, otherwise `partial` / `js_permission_callbacks_unsupported`. The five discovery buckets and the `RuntimeView` shape are unchanged.

**Product Workbench.** `apps/workbench` is the single Workbench app, with `examples/workbench` removed. It renders the six adaptation tags separately from capability pills, disables controls that a status cannot support with user-facing reason copy, derives `agentic` from `streaming && cancel` while showing `permissionPolicy` independently, fills Provider & Model from `hub.listModels` with read-only default fields and Customize enabled only when `customizable` is true, shows `readonlyReason` or the `UNSUPPORTED` copy, and keeps the zero-cost Loopback / Mock toggle and loopback helper flow.

## Alternatives considered

**Compare launch args when matching drivers.** Adding `args` to every driver's declared transport, or relaxing the comparison to prefix equality, would keep one lookup expression. It loses because launch flags are runtime configuration, not driver identity: Codex, Claude and ACP all would need sentinel args that mirror manifest spellings, and any manifest edit would silently unregister a driver.

**Add a new `TransportKey` type to core.** A dedicated key enum would make the comparison explicit in core. It loses because only NSHM performs the lookup, the identity is the variant plus one identity field per variant, and a second enum would have to be kept in sync with `Transport` and its serde form.

**Scrape terminal output or prompt a runtime to list models.** Reading TUI output or asking a model over a session could produce lists for more harnesses. It loses because it violates the zero PTY/TUI/OSC and zero-billing rules, depends on unstable human-readable output, and can mutate user state. `UNSUPPORTED` is the honest result when no headless contract exists.

**Hardcoded model lists or a discovery-time catalog.** A static table would make every runtime look populated. It loses because models are user-configured and drift; fabricated entries would flow into session consent as false destinations. Discovery also must stay probe-only and never open a catalog connection.

**Use ACP unstable provider methods or read `config_options` from `session/new`.** ACP exposes provider selection only behind unstable features or in a session response. It loses because enabling unstable features widens the schema surface and opening a session to read options spawns an agent and may prompt or bill; stable ACP 5.9 returns `UNSUPPORTED`.

**Keep `examples/workbench` beside `apps/workbench`.** Keeping the prototype path avoids touching references. It loses because two Workbench sources drift, the prototype carries the old app id and `${dataDir}`, and `apps/workbench` is the product acceptance surface.

**Write separate ADRs per track.** Transport matching, catalog contracts and Workbench promotion could each have a record. It loses because the three decisions share one consumer contract: the Workbench consumes adaptation status and `listModels`, and catalog reads reuse the corrected driver lookup. One record states the boundary and its alternatives together.

## Consequences

- **Manifest drivers resolve.** Every ACP manifest entry and `dsh` resolve to their registered drivers, and `pi-rpc` resolves to `PiRpcDriver` when the feature is enabled. First-match order remains the tie-breaker; a future driver sharing an identity must be registered before an existing one to win.
- **Honest catalog gaps.** Stable ACP, Claude, PiRpc and official DSH sessions show `UNSUPPORTED` for the catalog while remaining usable for sessions. Consumers must treat `UNSUPPORTED` as a normal catalog state and never block session controls on it.
- **Configured HOME visibility.** Production Codex and omp catalog reads inherit the user's `HOME` and temporary working directory; the omp CLI may create runtime state under `HOME` as normal CLI behavior while configured files stay unmodified. Tests must use `with_catalog_home`; any new catalog driver must add an isolation seam and a credential-shape filter test.
- **Opaque status vocabulary.** The status and reason literals are now programmatic contract strings. Adding a kind or a reason requires updating the NSHM classifier, the generated declarations/boundary tests, the Workbench copy map and the kernel spec. The `model_server` and `detection_only` lists live in `agents-hub-nshm` as a documented shortcut until the manifest grows a kind field.
- **Real drivers stay `Partial`.** Every verified real driver reports `partial` / `js_permission_callbacks_unsupported` on `nsh-core` 0.10 while remaining runnable for no-policy turns; only `fixture-scripted` reports `ready`. A consumer that requires `ready` for sessions would hide usable runtimes, so Workbench keeps `Partial` runnable and distinguishes it from `Unadapted`.
- **Single app surface.** `apps/workbench` owns the `dev.42ch.agents-hub.workbench` identity and its own `${dataDir}`. The old prototype path is gone; any external launch command must point at `apps/workbench`.
