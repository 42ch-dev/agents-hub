# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.7.3] - 2027-01-02

### agents-hub-nshm

- **drivers,nshm:** Drain pi RPC stderr on transport close and fix session/test races ([#162](https://github.com/42ch-dev/agents-hub/pull/162))

## [0.7.2] - 2027-01-02

### agents-hub

- **drivers:** Harden Codex, DSH and OMP lifecycle and eliminate redundant parse/spawn work ([#159](https://github.com/42ch-dev/agents-hub/pull/159))
- **core:** Harden discovery, supervise, hub lifecycle and scan_path perf ([#156](https://github.com/42ch-dev/agents-hub/pull/156))
- **drivers:** Harden ACP, Claude and Pi RPC cancel, close and reclaim paths ([#158](https://github.com/42ch-dev/agents-hub/pull/158))

### agents-hub-nshm

- **cli,nshm,workbench:** Isolate serve turn slots, optimize redact/workbench and strip release ([#157](https://github.com/42ch-dev/agents-hub/pull/157))

## [0.7.1] - 2027-01-02

### Dependencies

- **deps:** Bump claude-codes from 2.1.358 to 2.1.359 ([#132](https://github.com/42ch-dev/agents-hub/pull/132))

### Documentation

- **readme:** Streamline human README and add For Agents docs index ([#146](https://github.com/42ch-dev/agents-hub/pull/146))

### Workbench and examples

- **workbench,dev,conformance:** Remediate audit T4 workbench, dev and conformance findings ([#149](https://github.com/42ch-dev/agents-hub/pull/149))

### agents-hub

- **core:** Harden contracts, hub lifecycle and shared sanitizer ([#148](https://github.com/42ch-dev/agents-hub/pull/148))
- **cli:** Harden redact/serve bounds and protocol-safe redaction ([#150](https://github.com/42ch-dev/agents-hub/pull/150))
- **supervise:** Harden reclaim coordination, trust and discovery ([#147](https://github.com/42ch-dev/agents-hub/pull/147))
- **drivers:** Unify reclaim coordination and harden ACP and native driver contracts ([#152](https://github.com/42ch-dev/agents-hub/pull/152))
- Remove hardcoded POSIX path assumptions for Windows CI ([#154](https://github.com/42ch-dev/agents-hub/pull/154))

### agents-hub-nshm

- **nshm:** Converge sanitizer, pin pump_frames and dedup discovery ([#151](https://github.com/42ch-dev/agents-hub/pull/151))

## [0.7.0] - 2026-12-31

### agents-hub

- Add built-in harness logos and presentation metadata layer ([#130](https://github.com/42ch-dev/agents-hub/pull/130))

## [0.6.2] - 2026-12-30

_No user-visible changes._

## [0.6.1] - 2026-12-30

### agents-hub

- Embed agents-hub CLI binary into agents-hub crate under default cli feature ([#126](https://github.com/42ch-dev/agents-hub/pull/126))

## [0.6.0] - 2026-12-30

### agents-hub

- Core kernel diagnostics, optional tracing, live usage frame, persist_session honesty, and reclaim hardening ([#121](https://github.com/42ch-dev/agents-hub/pull/121))
- NSHM close reclaim, AbortSignal, live usage, diagnostics, joined discovery and agent metadata ([#123](https://github.com/42ch-dev/agents-hub/pull/123))
- Standalone agents-hub CLI (doctor, run, serve), stdio clients, refreshed docs and CI ([#122](https://github.com/42ch-dev/agents-hub/pull/122))

## [0.5.5] - 2026-12-29

### Dependencies

- **deps:** Bump codex-codes from 0.169.45 to 0.169.46 ([#118](https://github.com/42ch-dev/agents-hub/pull/118))

### Documentation

- Auto-discovering quickstarts, refreshed live harness verification, and crate README polish ([#119](https://github.com/42ch-dev/agents-hub/pull/119))

## [0.5.4] - 2026-12-29

### agents-hub

- Address all 12 pre-launch audit findings ([#116](https://github.com/42ch-dev/agents-hub/pull/116))

## [0.5.3] - 2026-12-28

### Documentation

- Streaming quickstart, claude SDK support wording, troubleshooting and OSS community facade ([#113](https://github.com/42ch-dev/agents-hub/pull/113))

### agents-hub

- **agents-hub:** Cold-start ACP fix, async TurnStream, lookup/effort/trust ergonomics and conformance cleanup ([#111](https://github.com/42ch-dev/agents-hub/pull/111))

### agents-hub-nshm

- **nshm:** Project findRuntime, reasoningEffort and trustReason across NSHM boundary ([#112](https://github.com/42ch-dev/agents-hub/pull/112))

## [0.5.2] - 2026-12-28

### Dependencies

- **deps:** Upgrade NSH to 0.11.1 ([#108](https://github.com/42ch-dev/agents-hub/pull/108))

### Documentation

- **readme:** Simplify above-the-fold features and add concept diagram ([#109](https://github.com/42ch-dev/agents-hub/pull/109))

## [0.5.1] - 2026-12-27

### Documentation

- Add light/dark SVG hero banners, dynamic badges, and developer-first README/docs polish ([#104](https://github.com/42ch-dev/agents-hub/pull/104))

### Workbench and examples

- **conformance:** Close CI blind spots, cover v0.4-v0.5 contracts and verify live omp bindings ([#102](https://github.com/42ch-dev/agents-hub/pull/102))
- **workbench,docs:** Adopt capability flags, upgrade examples and slim public docs ([#103](https://github.com/42ch-dev/agents-hub/pull/103))

### agents-hub

- **agents-hub:** Repair HITL, refusal, async TurnStream and cancel-safe drivers ([#100](https://github.com/42ch-dev/agents-hub/pull/100))

### agents-hub-nshm

- **agents-hub-nshm:** Align capability parity, approval bridge and dev approval passthrough ([#101](https://github.com/42ch-dev/agents-hub/pull/101))
- **nshm:** Restore RefusalProbe v0.5.0 shape ([#106](https://github.com/42ch-dev/agents-hub/pull/106))

## [0.5.0] - 2026-12-27

### Breaking

- **`agents-hub` ([#93](https://github.com/42ch-dev/agents-hub/pull/93),
  [#94](https://github.com/42ch-dev/agents-hub/pull/94))**: removes dead
  `Cleanup::Skipped` and `AbortObservation::Observed` variants;
  `McpTransport::Http` / `McpTransport::Sse` add `header_env_keys: Vec<String>`;
  `#[non_exhaustive]` expansions across `PermissionMode::Interactive`,
  `TurnRequest::Multimodal`, `TurnFrame::Plan`, `ToolCallUpdate` (`status`,
  `is_error`, `exit_code`, `diff`),
  `Refusal::{RateLimited, QuotaExceeded, ModelNotFound, ContextOverflow}`,
  and `SessionOptions` (`approval_handler`, `sandbox_policy`, `instructions`,
  `max_turns`, `env`); `Usage` is a closed struct that adds
  `cache_read_tokens`, `cache_write_tokens`, `reasoning_tokens`, `cost_usd`,
  `context_window_used`, and `context_window_size` and drops `Eq` (construct
  via `Usage::new`); Codex under
  `PermissionMode::DenyAll` now pins `AskForApproval::Never` and a read-only
  sandbox when `SandboxPolicy::HostDefault` is unset; Windows now enforces NTFS
  DACL executable trust, `PATHEXT` discovery, `.cmd`/`.bat` metacharacter
  validation, and Win32 Job Object PID-list reclaim instead of fail-closed
  `UNTRUSTED_FILE`.
- **`agents-hub-nshm` ([#95](https://github.com/42ch-dev/agents-hub/pull/95),
  [#96](https://github.com/42ch-dev/agents-hub/pull/96))**: `nsh-core`
  dependency floor remains `0.11.0` (single Mach-O compatible with `0.4.0`
  hosts); `Cleanup` no longer emits `"skipped"` and `AbortObservation` no
  longer emits `"observed"` (the TypeScript unions retain both literals);
  `FrameView` `tool_call_update` adds optional
  `status`/`isError`/`exitCode`/`diff`, `McpServerView` `http`/`sse` add
  optional `headerEnvKeys`, `UsageView` adds 6
  cache/reasoning/cost/context-window fields, `DiscoveryView` adds
  `probeFailedReasons` and `untrustedReasons`, `RefusalCode` adds
  `RATE_LIMITED`/`QUOTA_EXCEEDED`/`MODEL_NOT_FOUND`/`CONTEXT_OVERFLOW`,
  `PermissionMode` adds `"interactive"` (`session.turn` / `hub.runOnce` take
  optional fail-closed `onApproval`), `ContractView` adds
  `sandboxPolicy`/`instructions`/`maxTurns`/`env`, `TurnRequestView` adds
  `attachments`, `Session` adds `resumeToken()` and `steer(prompt)`; silent
  8192-frame / 256 KiB tool-input truncation traps replaced by an explicit
  64 MiB per-turn memory guard returning `PROTOCOL_ERROR`; `nsh-api/`
  compatibility record refreshed for `0.5.0`.

### Workbench and examples

- **workbench:** V0.5.0 HITL/multimodal workbench, docs truthfulness sync and hygiene ([#96](https://github.com/42ch-dev/agents-hub/pull/96))

### agents-hub

- **core:** V0.5.0 core governance — resume, HITL, sandbox, multimodal, steer and lossless frames ([#93](https://github.com/42ch-dev/agents-hub/pull/93))
- **windows:** Full Windows runtime support — NTFS DACL trust, PATHEXT/.cmd discovery, Job Object reclaim observation ([#94](https://github.com/42ch-dev/agents-hub/pull/94))

### agents-hub-nshm

- **nshm:** V0.5.0 NSHM boundary — HITL onApproval, multimodal, lossless streaming and actionable diagnostics ([#95](https://github.com/42ch-dev/agents-hub/pull/95))

## [0.4.0] - 2026-12-26

### Breaking

- **`agents-hub-nshm` dependency floor bumped `nsh-core` 0.10.1 -> 0.11.0
  ([#82](https://github.com/42ch-dev/agents-hub/pull/82)).**
  `agents-hub-nshm` now requires `nsh-core` 0.11.0 or later; the previous
  dependency floor was 0.10.1.
- **Dead `manifest` probe surface and unreachable ACP catalog helpers removed;
  `Refused` and `Cleanup` shape updates
  ([#84](https://github.com/42ch-dev/agents-hub/pull/84)).**
  `agents-hub` removes the dead `manifest::Entry.probe`, `manifest::Probe`,
  and `manifest::ProbeShell` (`Entry` keeps `deny_unknown_fields`), and the
  unreachable `AcpDriver::supports_catalog` and `AcpDriver::list_models`.
  `Refused` adds `prompt_dispatched: bool`; use `Refused::new` or
  `Refused::with_prompt_dispatched` instead of struct literals.
  `Cleanup::NotNeeded` is added for never-spawned sessions.
- **`agents-hub-nshm` DX and type-surface upgrade
  ([#86](https://github.com/42ch-dev/agents-hub/pull/86),
  [#88](https://github.com/42ch-dev/agents-hub/pull/88)).**
  `McpServerView` is replaced by a tagged union (`stdio`/`http`/`sse` with
  required transport fields) and `McpTransportView` is removed. Eleven open
  string fields are narrowed to closed `PropEnum` literal unions
  (`AdaptationStatus`, `AdaptationReason`, `DriverId`, `StopReason`,
  `CatalogSource`, `ReclaimReason`, `LeaderExit`, `TreeExit`,
  `AbortObservation`, `Cleanup` with `"not_needed"`, `ReclaimClass`).
  `ProfileBindingView` adds `supportsReasoningEffort` and
  `supportsServiceTier`; `RefusalView` adds `promptDispatched: boolean`;
  `FrameView` adds `{ kind: "plan"; seq: number; text: string }` (exhaustive
  `switch` must add `"plan"`; payload fidelity preserved); and
  `AcpAgentSpecView.argv` is now optional. Disposed `AgentsHub`/`Session`
  handles reject/throw a parseable `HANDLE_CLOSED` instead of `TypeError`.
  Rust host signature updates: `AgentsHub::discover(instance, options)`,
  `McpServerView::{stdio, http, sse}`,
  `ExtraRuntime.catalog_source: Option<CatalogSource>`,
  `ModelCatalogView::new(..., CatalogSource, ...)`,
  `ProbeView.driver: DriverId`, and `StopView.reason: StopReason`. Additive
  `ModelInfo.provider` / `ModelView.provider?: string | null` noted.

### Dependencies

- **deps:** Upgrade NSH to 0.11.0 ([#82](https://github.com/42ch-dev/agents-hub/pull/82))
- **deps:** Bump claude-codes from 2.1.357 to 2.1.358 ([#85](https://github.com/42ch-dev/agents-hub/pull/85))

### Workbench and examples

- **workbench:** Repair Workbench UX and align docs with v0.4 contracts ([#87](https://github.com/42ch-dev/agents-hub/pull/87))

### agents-hub

- **kernel:** Core fixes, safety hardening and v0.4.0 Rust core contracts ([#84](https://github.com/42ch-dev/agents-hub/pull/84))
- **kernel:** Restore Windows build, accept "/" in set_model, and restore NSHM payload fidelity ([#88](https://github.com/42ch-dev/agents-hub/pull/88))

### agents-hub-nshm

- **nshm:** NSHM P0 fixes, v0.4.0 contract exposure, breaking DX upgrade and example refresh ([#86](https://github.com/42ch-dev/agents-hub/pull/86))

### Documentation

- Align supported-harnesses and fold prerelease changelog notes ([#90](https://github.com/42ch-dev/agents-hub/pull/90))

## [0.4.0-rc.1] - 2026-12-25

### Breaking

- **`agents-hub-nshm` dependency floor bumped `nsh-core` 0.10.1 -> 0.11.0
  ([#82](https://github.com/42ch-dev/agents-hub/pull/82)).**
  `agents-hub-nshm` now requires `nsh-core` 0.11.0 or later; the previous
  dependency floor was 0.10.1.
- **Dead `manifest` probe surface and unreachable ACP catalog helpers removed;
  `Refused` and `Cleanup` shape updates
  ([#84](https://github.com/42ch-dev/agents-hub/pull/84)).**
  `agents-hub` removes the dead `manifest::Entry.probe`, `manifest::Probe`,
  and `manifest::ProbeShell` (`Entry` keeps `deny_unknown_fields`), and the
  unreachable `AcpDriver::supports_catalog` and `AcpDriver::list_models`.
  `Refused` adds `prompt_dispatched: bool`; use `Refused::new` or
  `Refused::with_prompt_dispatched` instead of struct literals.
  `Cleanup::NotNeeded` is added for never-spawned sessions.
- **`agents-hub-nshm` DX and type-surface upgrade
  ([#86](https://github.com/42ch-dev/agents-hub/pull/86),
  [#88](https://github.com/42ch-dev/agents-hub/pull/88)).**
  `McpServerView` is replaced by a tagged union (`stdio`/`http`/`sse` with
  required transport fields) and `McpTransportView` is removed. Eleven open
  string fields are narrowed to closed `PropEnum` literal unions
  (`AdaptationStatus`, `AdaptationReason`, `DriverId`, `StopReason`,
  `CatalogSource`, `ReclaimReason`, `LeaderExit`, `TreeExit`,
  `AbortObservation`, `Cleanup` with `"not_needed"`, `ReclaimClass`).
  `ProfileBindingView` adds `supportsReasoningEffort` and
  `supportsServiceTier`; `RefusalView` adds `promptDispatched: boolean`;
  `FrameView` adds `{ kind: "plan"; seq: number; text: string }` (exhaustive
  `switch` must add `"plan"`; payload fidelity preserved); and
  `AcpAgentSpecView.argv` is now optional. Disposed `AgentsHub`/`Session`
  handles reject/throw a parseable `HANDLE_CLOSED` instead of `TypeError`.
  Rust host signature updates: `AgentsHub::discover(instance, options)`,
  `McpServerView::{stdio, http, sse}`,
  `ExtraRuntime.catalog_source: Option<CatalogSource>`,
  `ModelCatalogView::new(..., CatalogSource, ...)`,
  `ProbeView.driver: DriverId`, and `StopView.reason: StopReason`. Additive
  `ModelInfo.provider` / `ModelView.provider?: string | null` noted.

### Dependencies

- **deps:** Upgrade NSH to 0.11.0 ([#82](https://github.com/42ch-dev/agents-hub/pull/82))
- **deps:** Bump claude-codes from 2.1.357 to 2.1.358 ([#85](https://github.com/42ch-dev/agents-hub/pull/85))

### Workbench and examples

- **workbench:** Repair Workbench UX and align docs with v0.4 contracts ([#87](https://github.com/42ch-dev/agents-hub/pull/87))

### agents-hub

- **kernel:** Core fixes, safety hardening and v0.4.0 Rust core contracts ([#84](https://github.com/42ch-dev/agents-hub/pull/84))
- **kernel:** Restore Windows build, accept "/" in set_model, and restore NSHM payload fidelity ([#88](https://github.com/42ch-dev/agents-hub/pull/88))

### agents-hub-nshm

- **nshm:** NSHM P0 fixes, v0.4.0 contract exposure, breaking DX upgrade and example refresh ([#86](https://github.com/42ch-dev/agents-hub/pull/86))

## [0.3.0] - 2026-12-24

### Breaking

- **`SessionOptions::default_cwd()` removed
  ([#76](https://github.com/42ch-dev/agents-hub/pull/76)).**
  The `agents_hub::SessionOptions::default_cwd()` helper introduced in 0.2.0 is
  removed in this minor release; use `SessionOptions::default()` instead.
  `agents-hub-nshm` has no breaking changes.

### Workbench and examples

- **workbench:** Decouple model overrides and sync model discovery docs ([#77](https://github.com/42ch-dev/agents-hub/pull/77))
- **workbench:** Catalog badge, override helper, docs and release tooling ([#79](https://github.com/42ch-dev/agents-hub/pull/79))

### agents-hub

- **catalog:** Layered model discovery contract, CLI runner and sanitizers ([#76](https://github.com/42ch-dev/agents-hub/pull/76))
- **catalog:** Wire driver catalogs, metadata fidelity and ACP session models ([#78](https://github.com/42ch-dev/agents-hub/pull/78))
- **catalog:** Pre-release CLI runner, parser, driver and fixture fixes ([#80](https://github.com/42ch-dev/agents-hub/pull/80))

## [0.2.1] - 2026-12-24

### Workbench and examples

- **workbench:** Sync binding/probe/model bugs, align copy and test hygiene ([#71](https://github.com/42ch-dev/agents-hub/pull/71))

### agents-hub

- Harden release automation, CI caches, docs drift, and prune brittle tests ([#72](https://github.com/42ch-dev/agents-hub/pull/72))
- Harden core lifecycle, reclaim, and pure-reasoning instructions ([#73](https://github.com/42ch-dev/agents-hub/pull/73))

## [0.2.0] - 2026-12-23

Minor release shipping Wave 2 (PRs [#67](https://github.com/42ch-dev/agents-hub/pull/67)
and [#69](https://github.com/42ch-dev/agents-hub/pull/69)): ordered multi-binding
manifest v2 support, driver and ACP v1 parity, adopter inspection and
single-call ergonomics, Workbench and example updates, CI caching
improvements, and one breaking constructor signature change
(`ProfileBindingAdaptation::new`, 10 -> 11 parameters).

### Breaking

- **`ProfileBindingAdaptation::new` parameter list expanded from 10 to 11
  ([#69](https://github.com/42ch-dev/agents-hub/pull/69)).**
  `agents_hub::ProfileBindingAdaptation::new` now inserts
  `supports_model_provider: bool` immediately after
  `supports_model_selection: bool`. Direct callers must pass the new argument.
  `ProfileBindingAdaptation`, `ProfileBindingView`, `SessionOptions`, and
  `ContractView` remain `#[non_exhaustive]`, and
  `Driver::supports_model_provider` provides a default implementation returning
  `false` so existing custom drivers continue to compile without change.

### agents-hub

#### Added

- **Ordered multi-binding manifest v2 and binding-scoped auth isolation
  ([#67](https://github.com/42ch-dev/agents-hub/pull/67)).**
  Validates profile uniqueness per binding instead of across an entire host,
  adds a dual binding for `dsh` (`native_sdk` default plus `acp` with
  `["--profile", "acp"]` fallback), and introduces `SessionOptions.binding` /
  `with_binding`, `VerifiedRuntime::bindings_for_profile`,
  `VerifiedRuntime::binding_matching` across all 7 drivers, binding-scoped
  profile resolution in `AgentsHub`, and
  `AgentsHub::host_auth_status_for_binding`.
- **Adopter UX and inspection APIs
  ([#69](https://github.com/42ch-dev/agents-hub/pull/69)).**
  Exposes `supports_model_provider` on `Driver` and `ProfileBindingAdaptation`,
  adds `AgentsHub::inspect_profile`, `AgentsHub::inspect_profile_binding`, and
  `AgentsHub::run_once`, and adds `SessionOptions::default_cwd` to inherit
  `AgentsHub::cwd` when opening a session.

#### Changed

- **Driver and ACP v1 parity
  ([#67](https://github.com/42ch-dev/agents-hub/pull/67)).**
  Adds `dsh` resume; ACP v1 config-option model selection and resume; Claude
  `permission_policy` and `structured_shot` support; `pi-rpc` model/provider
  selection, resume, tool frames, and usage reporting; Codex non-shell tool
  frames; and `omp-rpc` streaming deltas and usage reporting.
  `omp-structured-shot` remains **Experimental**.

#### Fixed

- **Claude authentication and event deduplication
  ([#67](https://github.com/42ch-dev/agents-hub/pull/67)).**
  Maps Claude authentication failures to sanitized `HOST_AUTH_UNAVAILABLE` and
  deduplicates `StreamEvent` output.
- **Honest probe narrowing
  ([#67](https://github.com/42ch-dev/agents-hub/pull/67)).**
  Narrows unconfirmed capability observations during probing instead of
  overstating driver support.

#### Dependencies

- **SDK floor pins and `Cargo.lock` updates
  ([#67](https://github.com/42ch-dev/agents-hub/pull/67)).**
  In `crates/agents-hub/Cargo.toml`, floor pins update
  `agent-client-protocol` from `5.9.0` to `5.10.0` (zero `unstable` features),
  `claude-codes` from `2.1.353` to `2.1.357`, and `deepseek-harness-sdk` from
  `0.2.5` to `0.2.6`; `codex-codes` remains pinned at `0.169`. In `Cargo.lock`
  relative to `v0.1.1`, `claude-codes` moves from `2.1.355` to `2.1.357` and
  `codex-codes` moves from `0.169.44` to `0.169.45` (`agent-client-protocol`
  `5.10.0` and `deepseek-harness-sdk` `0.2.6` were already locked at those
  versions in `v0.1.1`).

### agents-hub-nshm

- **Binding selection on contracts
  ([#67](https://github.com/42ch-dev/agents-hub/pull/67)).**
  Adds optional `binding` (`binding?: string | null` in JS) and `with_binding`
  to `ContractView`.
- **Provider capability, inspection delegation, and `runOnce`
  ([#69](https://github.com/42ch-dev/agents-hub/pull/69)).**
  Adds `supports_model_provider` (`supportsModelProvider` in JS) to
  `ProfileBindingView`, delegates `inspect_profile` (`inspectProfile`) to core
  `agents_hub::AgentsHub::inspect_profile` (with `inspect_profile_binding`
  remaining a Rust core helper), and adds `run_once` (`runOnce`) returning
  `#[non_exhaustive]` `RunOnceResultView` (`outcome` and `proof`).

### Workbench, examples, and development tooling

- **Local-only `agents-hub-dev` (`publish = false`)
  ([#69](https://github.com/42ch-dev/agents-hub/pull/69)).**
  Updates fixtures and seam tests for multi-binding, usage reporting,
  `hostAuth`, `PermissionMode::Default`, and `run_once` coverage.
- **Workbench UI updates
  ([#69](https://github.com/42ch-dev/agents-hub/pull/69)).**
  Updates `apps/workbench` with `hostAuth` badges, `PermissionMode::Default`
  (`denyAll` default), agentic model selection, a multi-binding selector, and a
  compact usage chip.
- **Example MCP wiring
  ([#69](https://github.com/42ch-dev/agents-hub/pull/69)).**
  Wires `EXAMPLE_MCP_SERVERS` into `examples/mstar-factory-desktop` with no
  secrets.

### CI, release, and documentation

- **Off-PR checks and test fixes
  ([#67](https://github.com/42ch-dev/agents-hub/pull/67)).**
  Switches `.github/workflows/nix.yml` metadata verification to the
  Determinate-Nix-compatible `--no-update-lock-file --no-write-lock-file` form
  with `git diff --exit-code flake.lock`, fixes four Windows `--lib` tests
  (`cfg(unix)` shebang test, `current_exe` in the Claude test, and minimal
  Windows environment plus `WriteAllText` in process supervision), and hardens
  `V5` checks in `tooling/ci/version-literals.mjs`.
- **Changelog generation upgrades
  ([#69](https://github.com/42ch-dev/agents-hub/pull/69)).**
  Updates `cliff.toml` and `tooling/release/render-changelog.mjs` for
  higher-signal release notes with `/pull/` links and clean grouping/spacing.
  Note: multi-scope commits mixing product and `ci` scopes still match the `ci`
  skip rule in `cliff.toml` and require a follow-up fix.
- **CI caching optimizations
  ([#69](https://github.com/42ch-dev/agents-hub/pull/69)).**
  Updates `.github/workflows/ci.yml` with prefix `restore-keys` for Native
  Shell builds, per-consumer target/`~/.cache/nsh` caching across lock-only
  changes, and `debug0` headless `nsh test` runs for `apps/workbench`.
- **Documentation synchronization
  ([#67](https://github.com/42ch-dev/agents-hub/pull/67),
  [#69](https://github.com/42ch-dev/agents-hub/pull/69)).**
  Synchronizes `README.md`, `README.zh-CN.md`, `docs/`, and tracked
  architecture and Workbench specifications.

## [0.1.1] - 2026-12-23

Patch release covering driver auth and session fixes, Windows compilation and
Job Object supervision, lockfile SDK updates, release/CI hardening, and
reserved-range SemVer test-literal enforcement. Windows runtime sessions remain
unsupported because non-Unix executable ACL trust and discovery fail closed
(`UNTRUSTED_FILE`).

### agents-hub

#### Added

- **Windows Job Object supervision ([#62](https://github.com/42ch-dev/agents-hub/pull/62)).**
  Adds the Windows-only `win32job` (`2.1`) dependency and an owned kill-on-close
  Win32 Job Object wrapper retained by `SpawnedTree`, `ProcessTree`, and
  `TreeGuard` across Windows spawn paths (including SDK `spawn_command`).
  Closing or dropping the job terminates descendants created after job
  assignment even after the leader is reaped, while preserving
  `TreeExit::Unverified` when survival cannot be observed.

#### Changed

- **Dependency updates in `Cargo.lock` ([#60](https://github.com/42ch-dev/agents-hub/pull/60), [#61](https://github.com/42ch-dev/agents-hub/pull/61)).**
  Upgrades `agent-client-protocol` from `5.9.0` to `5.10.0` and `claude-codes`
  from `2.1.354` to `2.1.355`.
- **Honest `dsh` probe auth status ([#62](https://github.com/42ch-dev/agents-hub/pull/62)).**
  `dsh` `probe()` now reports `HostAuthStatus::Unobserved` rather than
  `HostAuthStatus::Ready`, avoiding unverified auth claims before an
  auth-dependent turn runs.
- **`ReclaimProof::class()` cleanup alignment ([#62](https://github.com/42ch-dev/agents-hub/pull/62)).**
  A `Shutdown` proof with `TreeExit::Gone` or `TreeExit::ZombiesOnly` classifies
  as `ReclaimClass::Reclaimed` only when cleanup is `Cleanup::Done`; failed or
  skipped cleanup classifies as `ReclaimClass::Unverified`.
- **Fail-closed non-Unix executable trust ([#62](https://github.com/42ch-dev/agents-hub/pull/62)).**
  Non-Unix targets reject executable verification with `UNTRUSTED_FILE` until
  native owner and ACL trust verification is implemented.

#### Fixed

- **`dsh` session ID uniqueness ([#62](https://github.com/42ch-dev/agents-hub/pull/62)).**
  Mints a fresh RFC 4122 UUIDv4 session ID per probe and session open instead of
  reusing a fixed constant, preventing session-ID collisions across turns.
- **Codex structured auth classification ([#62](https://github.com/42ch-dev/agents-hub/pull/62)).**
  Reads structured `account/read` state during probe and session startup without
  retaining identity fields, and maps structured HTTP `401`/`403` turn errors
  and notifications to sanitized `HOST_AUTH_UNAVAILABLE` with a constant
  message.
- **Claude max-turns outcome ([#62](https://github.com/42ch-dev/agents-hub/pull/62)).**
  Maps `ResultSubtype::ErrorMaxTurns` to `StopReason::MaxTurns` while preserving
  reported `usage`, instead of failing with `PROTOCOL_ERROR`.
- **Windows compilation blockers ([#62](https://github.com/42ch-dev/agents-hub/pull/62)).**
  `cfg`-gates Unix-only metadata, `euid`, directory-mode APIs, and Unix-only
  tests so `agents-hub` compiles on Windows targets.

### Conformance, Workbench, and examples

- **Conformance isolation and driver coverage ([#62](https://github.com/42ch-dev/agents-hub/pull/62)).**
  Passes OMP fixture scenario and prompt-count paths per session instead of
  mutating process `TMPDIR`, serializes in-process real-binary conformance
  tests, exercises `SessionOptions.timeout` for ACP, Codex, and Claude, wires
  feature-gated fixture coverage for `claude`, `pi-rpc`, and
  `omp-structured-shot`, and forwards `structured_shot` argv in conformance
  fixture handling.
- **Discovery and example updates ([#62](https://github.com/42ch-dev/agents-hub/pull/62)).**
  Replaces the hardcoded PID `/bin/ps` discovery self-test with a spawned child
  observed before and after reap, updates `discover_and_run` to use
  `hub.discover_default()` and print `probe.host_auth`, and counts only genuine
  `PureReasoning` refusals in the `mstar-factory-desktop` foreman test.
- **Development wrapper and skipped-cleanup test alignment ([#62](https://github.com/42ch-dev/agents-hub/pull/62), [#63](https://github.com/42ch-dev/agents-hub/pull/63)).**
  Removes dead `DSH_ATTEMPT_*` environment handling from DSH fixtures and runs
  the development DSH loopback wrapper with a private `0700` `dsh-home`.
  Updates skipped-cleanup reclaim assertions across dev, consumer, and
  Workbench tests to expect `unverified`, and removes duplicate host-dependent
  assertions in `apps/workbench/workbench.test.tsx`.

### CI, release, and tooling

- **Release changelog preservation and dual `nsh` bumping ([#63](https://github.com/42ch-dev/agents-hub/pull/63)).**
  `tooling/release/render-changelog.mjs --preserve` keeps authored version
  sections verbatim while folding explicit `[Unreleased]` and `--core` notes
  (placeholder-only sections still regenerate). `tooling/release/bump-version.mjs`
  updates both `agents-hub-nshm` and `agents-hub-dev` versions across
  `nsh.json` and `nsh.lock` files without reformatting compact `nsh.json`
  arrays.
- **Blocking live SemVer check in release preflight ([#63](https://github.com/42ch-dev/agents-hub/pull/63)).**
  `.github/workflows/release.yml` pins Node `24.18.1` and runs
  `node tooling/semver/check.mjs --blocking` via `cargo-semver-checks`,
  checking `--all-features` and also `--default-features` when default features
  differ.
- **Off-PR platform workflows and committed `flake.lock` ([#63](https://github.com/42ch-dev/agents-hub/pull/63)).**
  Adds off-PR `windows.yml` and `nix.yml` workflows with a committed
  `flake.lock` for the fenix Rust `1.97.0` toolchain, and expands `macos.yml`
  to run the full `agents-hub` and `agents-hub-fixtures` suites without `--lib`.
- **CI cache and Workbench release-suite fixes ([#63](https://github.com/42ch-dev/agents-hub/pull/63)).**
  Removes prefix-stacking restore keys on the Native Shell Cargo cache, drops
  redundant stale-target prune steps, and runs `nsh test --release` for
  `apps/workbench` in CI while keeping `nsh check` on examples.
- **Reserved SemVer test-literal lint and `sdk-updates` gate ([#64](https://github.com/42ch-dev/agents-hub/pull/64)).**
  Adds static `V5` enforcement to `tooling/ci/version-literals.mjs` across
  `crates/**/*.rs` and `tooling/ci/*.mjs` (with zero file exemptions, ignoring
  only inline JSON-RPC `"2.0"` tokens), migrates realistic test version literals
  to `"0.0.0-fixture"` or the reserved synthetic range (`major >= 1000`,
  `0.minor >= 9000`, `0.0.patch >= 9000`), and gates
  `.github/workflows/sdk-updates.yml` PR readiness on
  `node tooling/ci/version-literals.mjs` and
  `node --test tooling/ci/sdk-updates.test.mjs`.

### Documentation

- **Platform, CI, and matrix alignment ([#63](https://github.com/42ch-dev/agents-hub/pull/63)).**
  Updates `README.md`, `README.zh-CN.md`, `docs/hosts-and-platforms.md`, specs,
  knowledge notes, `scripts/real-binary-matrix.{json,sh}`, and
  `scripts/step0-candidates.txt` to document Ubuntu-only PR CI, off-PR macOS,
  Windows, and Nix workflows, Windows compile/supervision coverage versus
  fail-closed ACL trust (`UNTRUSTED_FILE`), the committed `flake.lock`, and
  accurate Codex `Default` permission behavior.

## [0.1.0] - 2026-12-22

Release notes prepared 2026-12-22 for the `0.1.0` release. Notes are organized by
published crate (`agents-hub`, `agents-hub-nshm`); Workbench, example and
development-only changes are kept separate from library consumer changes. The dated
verification log and known issues follow the crate notes.

Permanent priority: minimize third-party library adopter friction; never burden
integrators for internal ceremony or speculative defensive rules. This is why
production driver children inherit the caller environment unchanged, discovery scans
the caller `PATH` in pure Rust (login-shell probing is explicit opt-in), and
`agents-hub` defaults to `all-drivers`.

### Breaking since 0.1.0-alpha.0

- **Manifest schema v2 and required `transport`.** Manifest schema is version 2
  (`Manifest.version == 2`, serialized as `"version": 2`); version 1 is rejected. Each
  host `Entry` declares `bindings: Vec<ProfileBinding>`, and every
  `ProfileBinding { id, profiles, transport }` carries a required `transport` (`acp`,
  `native_sdk { sdk }`, `rpc { protocol }`, or `headless { protocol }`, each with
  optional `args`). Binding ids are unique per host; profile lists are non-empty with
  no duplicate profile within or across a host's bindings; an optional
  `catalog { binding, source }` must name a host binding. The former per-entry
  `transport` field is gone. Profile admission resolves the verified binding owning the
  requested profile, then the driver matching that binding's transport by identity
  (`same_transport`, ignoring launch `args`), not by driver identity.
- **`hub.ack` removal.** `AgentsHub.ack(seq)` and the write-only `acked` state are
  removed from the Native Shell boundary; frames require no acknowledgement and
  consumers must remove `ack()` calls. Frames are delivered in order with a monotonic
  per-turn `seq` under bounded per-turn frame and byte budgets.
- **`PermissionMode::Default`.** The closed `PermissionMode` enum adds `Default`
  (Native Shell `"default"`), accepted by every driver and never promising to widen
  permissions. ACP fails closed by selecting a reject option, or cancelling when no
  reject option is offered; Codex declines or denies approval requests under Default
  just like DenyAll; drivers without permission routing (claude, dsh, omp-rpc,
  omp-structured-shot, pi-rpc) preserve host or SDK default behavior.
  `DenyAll` remains the default. `AllowAll` on an `agentic` session requires the
  driver's `permission_policy` capability (`acp`, `codex`) and otherwise refuses
  `UNSUPPORTED` before spawn. On non-agentic profiles `AllowAll`, `resume` and MCP
  servers return `INVALID_INPUT`; `DenyAll` and `Default` are accepted.
- **`HostAuthStatus` and unified `inspectProfile`.** Host authentication has a
  dedicated `HostAuthStatus::{Unobserved, Ready, Unavailable}` (Native Shell
  `"unobserved" | "ready" | "unavailable"`) on `ProfileBindingView.hostAuth` and
  `ProbeView.hostAuth`; `CapabilitySupport::ProtocolUnsupported` never means a host
  is not logged in. Rust `ProbeReport.host_auth` and
  `ProfileBindingAdaptation.host_auth` use the same `HostAuthStatus`, and public
  `AgentsHub::host_auth_status_for(runtime, profile)` returns the recorded state.
  Native Shell consolidates fragmented capability, support, model-selection and
  host-auth queries into `hub.inspectProfile(runtime, profile) -> ProfileBindingView`;
  the removed methods are `hub.supportedProfiles`, `capabilitiesFor`,
  `capabilitySupportFor`, `pureReasoningSupportFor` and
  `structuredShotSupportFor`. Only a selected profile with no binding row throws
  `UNSUPPORTED`; a missing or non-admitting driver returns an unadapted
  `ProfileBindingView` with `driver: null` and all-unobserved support.
- **Pure-Rust `PATH` discovery with login-shell opt-in.** Default discovery no longer
  spawns isolated login shells. `Discovery::run`, `hub.discover(&env)` and
  `hub.discover_default()` scan the merged caller `PATH` (or explicit
  `ProbeEnv.env["PATH"]`) in pure Rust and apply cross-platform `PathEnrichment`
  (including Linux `/usr/local/bin` and `/usr/local/sbin`). The only login-shell path is
  the explicit opt-in `Discovery::run_with_login_shell(&manifest, &env, hub.registry())`,
  which probes `zsh`, `bash` and `fish` with `/bin/sh` fallback in an isolated
  temporary `HOME`, quotes paths, and uses the correct fish `set -gx PATH` syntax.
  `ProbeEnv::current()` and `hub.discover_default()` replace hand-built UID/environment
  boilerplate.
- **New default and `all-drivers` features.** `agents-hub` default features change from
  `[]` to `["all-drivers"]`; use `default-features = false` for the slim kernel-only
  build. `omp-structured-shot` is a new driver feature (also included in `all-drivers`).
  `agents-hub-nshm` adds the matching `all-drivers` and forwarded
  `omp-structured-shot` features while keeping `default = []`; its test-only `fixture`
  feature and `nshm-latency-fixture` binary are removed. A missing-driver `UNSUPPORTED`
  refusal names the Cargo feature that supplies the driver. `omp-structured-shot` is
  labeled **Experimental** everywhere tiers are discussed; its code-level
  `output_schema` support level remains `Supported`.
- **`StructuredShot`, single deadline and single failure channel.** `StructuredShot`
  replaces the `OneShot` naming: `SessionProfile::StructuredShot`,
  `TurnRequest::StructuredShot(StructuredShotTask)` and
  `StructuredShotTask { prompt, output_schema }` built with
  `StructuredShotTask::new(prompt, output_schema)`, `with_prompt` and
  `with_output_schema`. `StructuredShotTask.deadline` and Native Shell
  `TurnRequestView.deadlineMs` are removed. `SessionOptions.timeout` (Native Shell
  `timeoutMs`) is the sole overall turn deadline, enforced once by shared admission and
  the session timeout wrapper across hub, Native Shell and direct `Driver::open` calls;
  zero or unrepresentable timeouts return `INVALID_INPUT`, any positive `Duration` is
  accepted with no fixed upper cap, and drivers keep only protocol-step budgets.
  `StopReason::Refused` is removed: failed turns use one channel (`Err(Refused)` in
  Rust, rejected Promise with structured `code` and `message` in Native Shell) and
  `TurnOutcome` / `TurnOutcomeView` carry `stop` plus optional `usage`.
- **ACP `env_keys` removal and registration/`with_launch` signatures.** Custom ACP
  registration no longer accepts `env_keys` and cannot inject environment keys.
  `AcpAgentSpec { id, program, argv, client_info }` is built with
  `AcpAgentSpec::new(id, program)`, `with_argv` and `with_client_info`, and registered
  with `AgentsHub::register_acp_agent(spec, &ProbeEnv)` (Native Shell
  `hub.registerAcpAgent(AcpAgentSpecView)`). `VerifiedRuntime::verify(entry_id, bindings,
  catalog, path)` and `VerifiedRuntime::with_launch(client_info: Option<ClientInfo>)`
  are the final launch-construction signatures. Custom ACP and every other driver
  child inherit the caller process environment; no environment allowlist is applied.
  MCP stdio `McpTransport::Stdio.env_keys` / `McpServerView.envKeys` remains a separate
  caller-named contract: validated variable names only, supplied only to that MCP
  child at spawn, never values.
- **Mutable `FrameSink`.** `FrameSink::push` now takes `&mut self`
  (`fn push(&mut self, frame: TurnFrame) -> Result<(), Refused>`) and `Session::turn`
  takes `sink: &mut dyn FrameSink` (`Session::turn(&self, request, sink: &mut dyn
  FrameSink) -> Result<TurnOutcome, Refused>`). `FrameSink` remains `Send` but no
  longer requires `Sync`, and closures only need
  `FnMut(TurnFrame) -> Result<(), Refused> + Send`. Implementations are provided for
  `()`, `Vec<TurnFrame>`, `FnMut` closures, `Mutex<Vec<TurnFrame>>` and
  `Arc<Mutex<Vec<TurnFrame>>>`, so callers can pass a `Vec<TurnFrame>` or closure
  directly or keep optional mutex wrappers.
- **Zero kernel secret handling and caller-environment inheritance.** This replaces the
  `0.1.0-alpha.0` behavior of `env_clear()` plus a non-secret allowlist. The kernel
  never reads, parses, maps, selects, injects, forwards, accepts through DTOs or Native
  Shell views, or logs provider API keys or credential environment values; there is no
  hardcoded provider-to-environment key mapping, provider-key alias or fallback, and no
  credential-file reading. Production driver children inherit the caller process
  environment unchanged by default, so the spawned harness and its tools see every
  variable the caller holds; callers own environment hygiene. In Native Shell apps this
  native driver-child inheritance is **not** filtered by the `nsh.json` JavaScript
  `process.env` allowlist, which governs JavaScript module environment access only.
  Recognized authentication failures produce sanitized `HOST_AUTH_UNAVAILABLE` with a
  constant actionable host-login or caller-environment hint and zero child output
  copied into `Refused.message`.
- **Removed public contracts and published test seams.** Removed symbols are absent from
  production code: `open_raw`, `SessionBounds`, `AgenticSession`, `Sdk::OmpRpc`,
  `StopReason::Refused`, `STRUCTURED_SHOT_MODEL_DRIVERS`, `rpcWrites`, write-only
  `acked`, the `agents-hub-nshm` `fixture` feature and `nshm-latency-fixture` binary.
  `Driver::open` is the only public validated open entry; custom drivers use
  `open_bounded(driver, options, raw)`. Evolving public enums and growable public-field
  structs are `#[non_exhaustive]`, with `::new()`/`with_*()` builders or plain public
  fields keeping inputs constructible: `Destination`, `ModelSelection`,
  `StructuredShotTask`, `AcpAgentSpec`, `ClientInfo`, `McpServer`, `ProbeEnv`,
  `SessionOptions`, `Entry`, `ProfileBinding`, `CatalogBinding` and `ProbeReport`.

### agents-hub

#### Added

- **`omp-structured-shot` driver (Experimental).** Adds the `omp --mode json` headless
  `StructuredShot` driver with an explicit outer `details.status` yield contract,
  verbatim `details.data` passthrough for terminal success, refusal of malformed,
  aborted, error, missing-status, wrong-type, null-data and missing-data envelopes, and
  per-turn isolated state. `codex` also serves `structured_shot`; both report
  `output_schema` as `supported` at the code level while `omp-structured-shot` remains
  **Experimental** as a tier label.
- **Model selection and read-only catalogs.** `SessionOptions.model:
  Option<ModelSelection>` (`ModelSelection::new(model_id).with_provider(...)`) is
  admitted on `agentic` and `structured_shot` sessions and rejected with `INVALID_INPUT`
  on `pure_reasoning`. It requires `supports_model_selection()` (`claude`, `codex`,
  `dsh`, `omp-structured-shot`); an exact catalog provider override additionally
  requires `supports_model_provider()` (`codex`, `dsh`, `omp-structured-shot`). A
  `Some` provider must be an exact catalog provider id with no synthetic alias.
  Host-level `list_models` resolves the verified catalog binding and recipe
  independently of the active profile, with sanitized values and
  `ModelCatalog { providers, source, customizable, readonly_reason }`.
- **Host-owned authentication evidence.** Rust `ProbeReport.host_auth` and
  `ProfileBindingAdaptation.host_auth`, and the Native Shell projection, use
  `HostAuthStatus::{Unobserved, Ready, Unavailable}`; public
  `AgentsHub::host_auth_status_for(runtime, profile)` returns the recorded state.
  A probe records the `host_auth` status carried by its report: built-in `dsh` and
  `omp-rpc` probes report `Ready`; `acp`, `codex`, `claude`, `pi-rpc` and
  `omp-structured-shot` probes report `Unobserved`. A successful auth-dependent
  `EndTurn` or attestation records `Ready`; successful `open_session` records no auth
  state. `Unobserved` never overwrites recorded `Ready` or `Unavailable`.
  Classification has two tiers: strictly
  structured-code-only `acp`/`codex` map only ACP `-32000 AuthRequired` and Codex
  structured `codexErrorInfo: unauthorized` from a terminal turn error, non-retrying
  error notification or JSON-RPC error `data`; sanitized error-frame / drained-stderr
  `pi-rpc`/`dsh`/`omp-rpc`/`omp-structured-shot` map explicit auth-rejection RPC error
  frames (`pi-rpc`, `dsh`, `omp-rpc`) and bounded drained-stderr auth-failure
  diagnostics (`dsh`, `omp-rpc`, `omp-structured-shot`) to sanitized
  `HOST_AUTH_UNAVAILABLE`. `claude` has no auth-specific classifier yet. Installed
  `omp` ACP can remain `PROTOCOL_ERROR` and installed `codex` can remain `TIMEOUT`;
  these are host limitations, not passes. No driver inspects credential or host
  config files to guess auth, reclassifies `TIMEOUT`, or echoes child stderr, peer
  text, argv, environment values or host paths into `Refused.message`.
- **Pure-Rust discovery and executable trust.** `ProbeEnv::current()`,
  `hub.discover_default()`, `Discovery::run`, opt-in
  `Discovery::run_with_login_shell`, `Discovery::builtin_manifest()` and `Discovered`
  (`Verified(RuntimeHandle)`, `NotInstalled`, `ProbeFailed`, `UntrustedFile`) cover
  discovery without a default shell. Executable verification checks canonical identity,
  owner permissions and bounded shebang chains (four files, 4096-byte lines), trims
  `\r` from CRLF shebangs, rejects world-writable `0o002` files without mistaking a
  Linux user-private-group `0o020` file for world-writable, and accepts explicit
  trust-chain-verified absolute paths for `valid_program`, `AcpAgentSpec` and
  `McpTransport::Stdio`. Opaque runtime tokens are minted by the kernel registry;
  unissued tokens return `UNKNOWN_RUNTIME`.
- **Custom ACP agents and MCP servers.** `AcpAgentSpec`, `ClientInfo`,
  `register_acp_agent(spec, &ProbeEnv)` and Native Shell `registerAcpAgent` register a
  custom ACP agent without editing the built-in manifest; the child inherits the caller
  environment. `McpServer::new(name, transport)` / `with_name` / `with_transport`,
  `McpTransport::{Stdio { command, args, env_keys }, Http { url }, Sse { url }}` and
  `validate_mcp_server` expose stdio, HTTP and SSE MCP servers. Stdio `env_keys` accepts
  caller-chosen names including credential-shaped names while rejecting reserved
  loader, fixture and base host names; values are supplied only to that MCP child at
  spawn and never appear in specs, Native Shell views, refusals, argv or logs.
- **Reclaim safety net and reap-aware Drop.** `ProcessTree` and `TreeGuard` implement
  synchronous `Drop`, sending `killpg(pgid, SIGKILL)` (or the platform equivalent) for
  an unreclaimed tree on early `?` return, cancellation, panic or disposal. On Unix,
  `TreeGuard::drop` probes the leader with
  `waitid(P_PID, pid, NOHANG | NOWAIT | EXITED)`: a live or zombie leader keeps the
  group identity valid and is killed; `ECHILD` after SDK reaping suppresses signaling;
  `EINTR` is retried; other observation errors preserve the kill safety net. Non-Unix
  targets perform the available tree-kill cleanup even after leader reap. Async
  `close().await -> ReclaimProof` remains the primary contract; `Drop` reports nothing
  and never replaces the proof.
- **PureReasoning ergonomics and fail-closed seal.** `Destination::new(...)` and
  `Destination::from_model_info(provider, &ModelInfo)` construct consent destinations;
  `PureReasoning::new(destination, prompt, output_schema)` accepts a plain-text prompt
  (empty or whitespace-only returns `INVALID_INPUT`). `omp-rpc` provides a prompt-free
  auth/catalog probe so `probe_for(PureReasoning)` does not unconditionally fail with
  `CONSENT_MISSING`. The 8-step prelude seal and `@` escaping remain enforced with zero
  prompt writes and zero frames on mismatch.
- **Sealed launch arguments.** Each driver owns its sealed launch options and composes
  `sealed_args ++ binding_extra_args`. Binding extras that redefine a sealed option in
  `--flag value` or `--flag=value` form are rejected with `INVALID_INPUT`; drivers
  without passthrough refuse extras with `UNSUPPORTED`.
- **Independent crate metadata.** `agents-hub` declares measured MSRV `1.89` (1.88
  fails in `uuid` 1.29.3, whose declared minimum is 1.89) while `agents-hub-nshm` keeps
  `1.97` for `nsh-core` 0.10.1. Both published manifests declare docs.rs `all-features`
  and `rustdoc-args = ["--cfg", "docsrs"]`, with `doc(cfg)` enabled at crate roots. The
  `agents-hub` package contains 53 files with no fixture, latency, mock, test-seam or
  development-driver artifacts, and its `NOTICE` is byte-identical to the NSHM `NOTICE`.

#### Changed

- `SessionOptions` has public fields `profile`, `permission_mode`, `cwd`, `timeout`,
  `model`, `resume` and `mcp_servers`, with `SessionOptions::new(cwd)` and
  `with_profile`, `with_permission_mode`, `with_cwd`, `with_timeout`, `with_model`,
  `with_resume` and `with_mcp_servers`. Passing an empty `cwd` to
  `hub.open_session` uses `hub.cwd()`; missing or non-directory paths return
  `INVALID_INPUT`.
- Driver capability declarations use per-capability `CapabilitySupport` levels
  (`supported`, `not_implemented`, `protocol_unsupported`, `unobserved`) and separate
  `PureReasoningSupport { zero_tool_seal, destination_attestation }` and
  `StructuredShotSupport { output_schema }`. `Driver::supported_profiles()` admits
  profiles from the driver's declaration in `SessionProfile::ALL` order. Handshake
  observations narrow unconfirmed levels to `unobserved`; ACP narrows only `resume`
  from `loadSession`.
- `CapabilitySupport::ProtocolUnsupported` never means host authentication is
  unavailable. Rust `ProbeReport.host_auth` and `ProfileBindingAdaptation.host_auth`,
  and the Native Shell projection, use `HostAuthStatus::{Unobserved, Ready,
  Unavailable}`; Rust exposes `AgentsHub::host_auth_status_for`.
- Production drivers contain no loopback base-URL inference, isolated-`HOME` rewriting,
  synthetic `models.yml` generation, test-only catalog sources or `debug_assertions`
  behavior. Mock, loopback and fixture behavior live only in the non-published
  `agents-hub-dev` crate (`publish = false`) through public extension points; published
  packages ship no test-only Cargo feature, fixture binary, development driver, mock
  artifact or test seam.
- `safe_catalog_base_url` preserves valid gateway paths and queries rather than
  silently dropping them; `Destination::from_model_info` is available for catalog
  entries. `PureReasoning` prelude checks, `@` escaping, opaque `RuntimeHandle`, zero
  PTY, closed `PermissionMode` and single failure channel remain preserved invariants.
- Sealed driver args, Session timeout admission and `Driver::open` validation are shared
  across built-in drivers and custom drivers via `open_bounded`; `open_raw` is absent.

#### Fixed

- Codex model catalogs discover real host provider IDs through `modelProvider/list`
  plus paginated `model/list`, with a `-32601` fallback to `config/read` using
  `config.model_provider` or `openai`; no synthetic `codex` provider is emitted.
- Honest host-auth classification: strictly structured-code-only `acp`/`codex` map
  only ACP `-32000 AuthRequired` and Codex structured `codexErrorInfo: unauthorized`
  from a terminal turn error, non-retrying error notification or JSON-RPC error `data`.
  Sanitized error-frame / drained-stderr `pi-rpc`/`dsh`/`omp-rpc`/
  `omp-structured-shot` map explicit auth-rejection RPC error frames (`pi-rpc`, `dsh`,
  `omp-rpc`) and bounded drained-stderr auth-failure diagnostics (`dsh`, `omp-rpc`,
  `omp-structured-shot`) to sanitized `HOST_AUTH_UNAVAILABLE`. `claude` has no
  auth-specific classifier yet. Installed `omp` ACP can remain `PROTOCOL_ERROR` and
  installed `codex` can remain `TIMEOUT`; these are host limitations, not passes. No
  driver guesses auth from credential or host config files, reclassifies `TIMEOUT`, or
  echoes child stderr, peer text, argv, environment values or host paths into
  `Refused.message`.
- DSH turn completion is correlated by the `message_id` inbox receipt rather than a
  50 ms quiet-window heuristic; delayed, mismatched and pre-receipt events cannot
  complete a turn. `omp-structured-shot` uses the explicit outer yield status and
  verbatim successful data; malformed or aborted envelopes refuse.
- ACP and other drivers no longer receive provider-key environment mappings or aliases;
  production spawns do not call `env_clear()` or apply an environment allowlist.
  Caller-environment inheritance tests pass across ACP, DSH, `omp-rpc`,
  `omp-structured-shot`, `pi-rpc`, Claude, Codex and catalog children.
- Shared admission rejects zero or unrepresentable timeouts and misplaced options with
  `INVALID_INPUT`, rejects unsupported modes or profiles before spawn, and accepts
  positive timeouts above the former one-hour cap. Direct-open tests cover these cases
  and timeout enforcement.
- Payloads and tool names pass through faithfully in Rust frames: model text,
  structured-shot data, tool names and tool input/output remain intact; Rust
  `TurnFrame` is `#[non_exhaustive]`.
- `TreeGuard::drop` no longer leaves unreclaimed Unix process groups alive; reap-aware
  Unix regressions cover unreclaimed group kill, reaped-leader suppression and
  zombie-leader group kill, alongside early-return, cancel, panic and 100-cycle reclaim
  checks. Non-Unix Drop retains cleanup after leader reap (see coverage limits for the
  unrun Windows live-descendant regression).

### agents-hub-nshm

#### Added

- **Unified profile inspection and dedicated host-auth status.**
  `hub.inspectProfile(runtime, profile)` returns one `ProfileBindingView` with
  `binding`, `profile`, `status`, `reason`, optional `driver`, `capabilities`,
  `supportsModelSelection`, `support`, `pureReasoningSupport`,
  `structuredShotSupport` and `hostAuth`. `ProbeView` carries `runtime`, `driver`,
  `profile`, `negotiated`, `support`, `supportedProfiles`,
  `pureReasoningSupport`, `structuredShotSupport`, `hostAuth` and `handshakeMs`;
  `DiscoveryView.adaptations` provides host-level rows. `HostAuthStatus` exposes
  `"unobserved"`, `"ready"` and `"unavailable"` separately from
  `CapabilitySupport` levels.
- **Tolerant refusal parsing and stable vocabularies.** `AgentsHub.parseRefusal(error)`
  decodes a thrown value as `{ code, message } | null` at runtime without throwing:
  plain JavaScript `Error`, `TypeError`, `null`, non-objects, objects missing string
  `code`/`message`, and unknown codes return `null`. `AgentsHub.refusalCodes()`,
  `AgentsHub.capabilityNames()` and `AgentsHub.parseRuntime(token)` expose stable
  vocabularies and the opaque runtime token shape check.
- **Convenience call shapes.** `session.turn(request, onFrame?)` makes `onFrame`
  optional; omitted `request.profile` inherits the session's bound profile; a
  conflicting profile throws `INVALID_INPUT`. `ContractView` accepts optional
  `permissionMode` (`"denyAll"`, `"allowAll"`, `"default"`), `cwd` (omitted uses hub
  cwd), `timeoutMs` (sole turn deadline), `model` (`{ modelId, provider? }`), `resume`
  and `mcpServers`; `OpenOptions.cwd` is optional. `TurnOutcomeView` exposes
  `{ stop: { reason }, usage? }`. TypeScript profile unions such as
  `SessionProfileView` are restored.
- **Payload-faithful event views.** `FrameView` remains a tagged union over `text`,
  `thought`, `tool_call`, `tool_call_update` and `status` with a monotonic per-turn
  `seq` and bounded per-turn frame/byte budgets. Only opaque kernel metadata is
  validated; model text, reasoning, structured-shot data, tool names and tool
  input/output pass through faithfully. The former single-frame structured-shot cap is
  removed, and status text uses the fixed vocabulary `starting`, `running`,
  `cancelling`, `completed`, `failed`.
- **Feature and packaging additions.** `agents-hub-nshm` adds `all-drivers` and
  forwarded `omp-structured-shot` while keeping `default = []`; `omp-structured-shot`
  is **Experimental**. The crate exposes only `AgentsHub` and `Session` classes,
  declares docs.rs `all-features` and `doc(cfg)`, and its 11-file package contains only
  metadata, license, notice, README and `src/{events,lib,session,views}.rs`. The crate
  requires `nsh-core` 0.10.1 and MSRV `1.97`.
- **Rust-host dev seam constructors.** `AgentsHub.with_extra_drivers` and
  `with_extra_runtimes` remain public Rust-only constructors for host-supplied drivers
  and verified runtimes; development Mock/fixture behavior lives in the non-published
  `agents-hub-dev` crate, not in published artifacts.

#### Changed

- `AgentsHub` / `Session` surface now uses the single-inspection, callback-optional and
  no-acknowledgement contract: `hub.ack`, `hub.supportedProfiles`, `capabilitiesFor`,
  `capabilitySupportFor`, `pureReasoningSupportFor`, `structuredShotSupportFor`,
  `rpcWrites`, the write-only `acked` map, the `fixture` feature and
  `nshm-latency-fixture` are removed. `session.turn` streams frames to the optional
  `onFrame` callback without requiring acknowledgement; `session.close()` returns the
  driver's `ReclaimProofView` and remains the primary proof.
- `ContractView.timeoutMs` is the sole deadline; `TurnRequestView.deadlineMs` is
  removed. `structured_shot` requires `outputSchema` and uses the session timeout;
  `pure_reasoning` requires `consent`; `agentic` rejects `consent` and `outputSchema`
  with `INVALID_INPUT`. `mcpServers` and `resume` are agentic-only; stdio
  `McpServerView.envKeys` carries caller-chosen variable names only, with reserved
  names rejected and values supplied only to that MCP child at spawn.
- `AcpAgentSpecView { id, program, argv, clientInfo? }` and
  `hub.registerAcpAgent(spec)` carry no environment keys; a bare `program` resolves on
  the caller `PATH` or an explicit trusted absolute path passes trust-chain
  verification. Custom ACP children inherit the caller environment like every other
  driver child.
- Native Shell views omit host details such as commands, paths, process ids,
  environment values and credentials; runtime tokens are opaque `rt_`-prefixed
  32-hex handles. `CapabilitySupport` wire values remain `"supported"`,
  `"not_implemented"`, `"protocol_unsupported"` and `"unobserved"`.

#### Fixed

- The event mapper no longer silently replaces `Text`, `Thought` or `StructuredShot`
  frames with `status: "failed"` for paths, valid JSON escapes such as `\\`, the text
  `api_key`, `pid:` keys or payloads over 64 KB; it validates tool names by character
  set and passes them through verbatim instead of collapsing to `"tool"`, and it no
  longer strips `path`, `cwd` or `command` fields from tool input payloads.
- `parseRefusal` returns `null` for non-refusal unknowns instead of throwing
  `TypeError`; refusal errors keep stable `code` and sanitized `message` with no peer
  error text echo.
- Host authentication uses the dedicated `HostAuthStatus::{Unobserved, Ready,
  Unavailable}`; `CapabilitySupport::ProtocolUnsupported` never stands in for an
  unavailable login. The boundary preserves the kernel's two-tier classifier:
  structured-code-only `acp`/`codex`, and sanitized error-frame / drained-stderr
  `pi-rpc`/`dsh`/`omp-rpc`/`omp-structured-shot`; `claude` has no auth-specific
  classifier yet. `inspectProfile` returns an unadapted row for a missing or
  non-admitting driver while throwing `UNSUPPORTED` only when the selected profile has
  no binding row.
- Session disposal and early-return paths retain the kernel's synchronous `Drop`
  safety net for unreclaimed process trees while still requiring callers to await
  `close()` and inspect the `ReclaimProofView`.

### Workbench and examples

These workspace apps, examples and development-only crates are not separate published
library crates; they are listed apart from the published crate notes.

- The desktop Workbench (`apps/workbench`, Native Shell 0.10 app
  `dev.42ch.agents-hub.workbench`) uses unified `hub.inspectProfile(runtime, profile)`,
  capability-driven model selection and the removed
  `ack`/`deadlineMs` contracts; it opens `StructuredShot` sessions with explicit
  `timeoutMs: 30_000` so structured tasks do not become unbounded when `deadlineMs` is
  removed.
- Workbench **Real (default)** mode uses the host catalog destination and forwards the
  selected model to `StructuredShot` sessions only when
  `ProfileBindingView.supportsModelSelection` is `true`. Its **Loopback / Mock** mode
  is development-only and uses the non-published `crates/agents-hub-dev` crate plus the
  standalone `127.0.0.1`-only helper `apps/workbench/scripts/loopback-server.ts`;
  production drivers contain no loopback URL inference, isolated-`HOME` rewriting,
  synthetic `models.yml` or debug-only behavior.
- Examples and consumers (`crates/agents-hub/examples/discover_and_run.rs`,
  `examples/mind-viewer-pure-reasoning`, `examples/mstar-factory-desktop`,
  `fixtures/agents-hub-consumer`) migrate to v2 profile-scoped bindings, unified
  inspection, `PermissionMode`, `StructuredShot`, and the non-published development
  seam. `discover_and_run` discovers with a constructed `ProbeEnv`, selects a supported
  profile, probes, opens one session and closes it with a reclaim proof; it does not
  send a turn or touch credentials. The Rust quickstart extends that flow with
  `ProbeEnv::current()`, `hub.discover_default()`, a `Vec<TurnFrame>` sink and one turn.
- Workbench and consumer verification for commit
  `11962fa4b2f05a938174fabf7988bfd82f06783d`: `nsh check` produced no type errors and
  `nsh test --release` passed 72/72 tests; fixture, conformance,
  loopback and latency harnesses stay in non-published crates and are not published in
  `agents-hub` or `agents-hub-nshm`.

### Documentation

- Public documentation aligns with the final contract: zero kernel secret handling,
  caller-process environment inheritance with caller-owned hygiene, Native Shell
  `nsh.json` allowlist non-filtering, host-owned authentication and sanitized
  `HOST_AUTH_UNAVAILABLE`, the truthful two-tier classification contract, dev-only loopback,
  unified Supported/Experimental/Detection-only tiers with `omp-structured-shot`
  Experimental, pure-Rust `PATH` discovery with login-shell opt-in, the single deadline,
  payload fidelity, the public adopter-friction API contracts, optional Nix limits and
  the `0.2.0` `agents-hub-nshm-testing` plan.
- Removed obsolete published fixture/test-seam documentation and custom-ACP `env_keys`
  residue from READMEs and quickstarts; added the permanent adopter-friction priority
  and simplified Rust/Native Shell quickstarts (`ProbeEnv::current()`,
  `discover_default()`, closure/`Vec` frame sinks, tolerant `parseRefusal`, unified
  `inspectProfile`).

### Verification log and known issues — 2026-12-22

Recorded 2026-12-22 from the final installed-host evidence and targeted host-auth
retest. Host-specific results and limits appear only in this dated log and are not
generalized into the contract pages above or in `docs/`.

#### Provenance and method

- Installed-host verification build/ref: `2678d97f33f493e014661a9aeb56a380194ff664`.
- Targeted host-auth retest build/ref: `5a5526ae2dfa9e3ffe53cad2a448cd3ade018809`.
- Final verification commit: `11962fa4b2f05a938174fabf7988bfd82f06783d` (merged at
  `decd1d4c708f70f249896bdac0b488d5bed1ca8e`). It adds the reap-aware
  `TreeGuard::drop` fix, exact-line documentation synchronization and test-only clippy
  cleanup after the retest; installed-host protocol, auth-classification and public API
  code did not change.
- Platform: local macOS workstation, `Darwin 25.6.0 arm64`. One host scenario ran at a
  time. Scratch Rust binaries outside the repository linked to the target `agents-hub`
  crate and called public discovery, probe and session APIs; no repository product file
  was modified.
- Original live turn: agentic session with a 180-second session timeout and a fixed
  prompt requesting a turn of at least 35 seconds, followed by `session.close()` for a
  `ReclaimProof`. Auth-source disclosure used short agentic turns in scrubbed
  environments to distinguish stored-login/config authentication from caller-environment
  authentication. Missing-auth probes used a scrubbed environment and a fresh empty
  `0700` temporary home directory removed after each run.
- Targeted retest: `omp`, `codex` and `pi` missing-auth probes with 80–90 second bounds
  using the same public-API pattern.
- Secret/privacy checks: the original 26 JSONL records were scanned against 15
  caller-environment secret values and the private home path; the retest's 6 JSONL
  records plus report were scanned against 17 caller-environment secret values and the
  private home path. Both scans reported zero secret-value matches and zero
  private-home-path occurrences.

#### Installed-host scenarios

| Scenario | Outcome | Observed result |
|---|---|---|
| `omp` agentic turn over 30s | passed | `EndTurn`, 45,558 ms, 43 frames; clean reclaim: `Reclaimed`, `Shutdown`, leader `Exited`, tree `Gone`, cleanup `Done` without escalation. Auth source: stored login/config; scrubbed-environment short turn also succeeded. |
| `codex` agentic turn over 30s | passed | `EndTurn`, 163,880 ms, 31 frames; clean reclaim: `Reclaimed`, `Shutdown`, leader `NotObserved`, tree `ZombiesOnly`, cleanup `Done` without escalation. Auth source: stored login; `codex login status` reported logged in under caller and scrubbed environments. |
| `dsh` agentic turn over 30s | blocked | Probe succeeded with `HostAuthStatus::Ready`; open succeeded; turn refused `PROTOCOL_ERROR: DSH protocol request failed` in 2,349 ms with zero frames. Minimal-prompt retry produced the same refusal. Clean reclaim: `Reclaimed`, `Shutdown`, leader `Exited`, tree `Gone`, cleanup `Done`. Auth source indeterminate. A separate run against commit `485e23daa24e27d982ef8a9027d6ff5e5c0b99e8` reproduced the same DSH refusal, establishing a pre-existing host/driver limitation. |
| `opencode` agentic turn over 30s | passed | `EndTurn`, 48,072 ms, 49 frames; clean reclaim: `Reclaimed`, `Shutdown`, leader `Exited`, tree `Gone`, cleanup `Done`. Auth source: caller environment for the configured ambient-home model; an isolated empty home with scrubbed environment completed a short turn through a host-owned/default path. |
| `kimi` agentic turn over 30s | passed | `EndTurn`, 69,729 ms, 207 frames; clean reclaim: `Reclaimed`, `Shutdown`, leader `Exited`, tree `Gone`, cleanup `Done`. Auth source: stored login/config; scrubbed-environment short turn succeeded, while isolated empty home open refused. |
| `pi` agentic turn over 30s | passed | `EndTurn`, 35,634 ms, 31 frames; clean reclaim: `Reclaimed`, `Shutdown`, leader `Exited`, tree `Gone`, cleanup `Done`. Auth source: caller-environment provider credential; scrubbed ambient environment and isolated empty home both returned `HOST_AUTH_UNAVAILABLE` in 13–14 ms. |
| Auth-source and missing-auth disclosure | passed | Per-host auth source was recorded. Missing-auth `pi` returned deterministic `HOST_AUTH_UNAVAILABLE` with an actionable message mentioning `pi /login`, host configuration or caller environment, zero frames, clean reclaim and zero secret values. ACP hosts under missing-auth isolation returned sanitized `PROTOCOL_ERROR: ACP peer returned an error`; `codex` returned `TIMEOUT`. |
| Absent `claude` and accurate `pi` evidence | passed | `claude` absence was explicit: `command -v claude` empty and discovery verdict `not_installed`. `pi 1.10.0` was installed, discovered, probed, completed an agentic turn over 30 seconds with caller-environment auth, and returned deterministic `HOST_AUTH_UNAVAILABLE` under missing auth. |

Installed-host aggregate: 8 scenarios, 8 determinate outcomes — 7 passed, 1 honestly
blocked (`dsh`), 0 failed, 0 not-run. `omp`, `codex`, `opencode`, `kimi` and `pi`
completed turns over 30 seconds with clean reclaim; `claude` was absent and explicitly
recorded.

#### Targeted host-auth retest

| Scenario | Outcome | Observed result |
|---|---|---|
| `omp` missing-auth retest | passed with disclosed evidence gap | Scrubbed ambient home succeeded; isolated empty home refused in 2 ms with sanitized `PROTOCOL_ERROR: ACP peer returned an error`, zero frames, clean reclaim. No structured ACP auth code was emitted, so `HOST_AUTH_UNAVAILABLE` was not guessed. |
| `codex` missing-auth retest | passed with disclosed evidence gap | Scrubbed ambient home timed out at 90,030 ms; isolated empty home timed out at 80,005 ms. Both returned `TIMEOUT: deadline elapsed`, zero frames, clean reclaim with `NotObserved` / `ZombiesOnly`. No structured `unauthorized` event was emitted, so the timeout was not reclassified as authentication failure. |
| `pi` missing-auth retest | passed | Scrubbed ambient home and isolated empty home both returned deterministic `HOST_AUTH_UNAVAILABLE` in 13–14 ms with the same actionable sanitized message, zero frames and clean reclaim. |
| Retest sanitization | passed | Exact retest head recorded; 6 evidence JSONL files plus the report scanned against 17 caller secret values and the private home path with zero matches. |

Retest aggregate: 4 scenarios, 4 passed, 0 failed, 0 not-run, 0 blocked.
The `omp` and `codex` rows pass the retest criterion by recording exact evidence gaps;
they do not claim deterministic `HOST_AUTH_UNAVAILABLE`.

#### Two-tier `HOST_AUTH_UNAVAILABLE` classification

- Strictly structured-code-only drivers: ACP maps only JSON-RPC `-32000 AuthRequired`;
  Codex maps only structured `codexErrorInfo: unauthorized` from a terminal turn error,
  non-retrying error notification or JSON-RPC error `data`. Neither reclassifies
  arbitrary peer text or `TIMEOUT`.
- Sanitized error-frame / drained-stderr drivers: explicit auth-rejection RPC error
  frames (`pi-rpc`, `dsh`, `omp-rpc`) and bounded drained-stderr auth-failure
  diagnostics (`dsh`, `omp-rpc`, `omp-structured-shot`) map to sanitized
  `HOST_AUTH_UNAVAILABLE` with a constant per-host message and zero child output copied
  into `Refused.message`.
- `claude` has no auth-specific classifier yet; authentication failure can surface as
  `PROTOCOL_ERROR` or `TIMEOUT`.
- Never infer authentication failure from credential files, host-config inspection,
  generic peer text, process-exit text or `TIMEOUT`; never echo child stderr, peer text,
  argv, environment values or host paths into `Refused.message`.
- A probe records the `host_auth` status carried by its report: built-in `dsh` and
  `omp-rpc` probes report `HostAuthStatus::Ready`; `acp`, `codex`, `claude`,
  `pi-rpc` and `omp-structured-shot` probes report `HostAuthStatus::Unobserved`. A
  successful auth-dependent `EndTurn` or attestation records
  `HostAuthStatus::Ready`; successful `open_session` records no auth state.
  `HostAuthStatus::Unobserved` never overwrites recorded `HostAuthStatus::Ready` or
  `HostAuthStatus::Unavailable`.

#### Observed live limits and known issues from this log

- Installed `pi` returns deterministic `HOST_AUTH_UNAVAILABLE` in 13–14 ms under
  missing auth with an actionable sanitized message, zero frames and clean reclaim.
  Its successful original turn used caller-environment provider credentials, not a
  stored login; scrubbed ambient environment and isolated empty home both refused.
- Installed `omp` ACP under missing-auth isolation returns generic
  `PROTOCOL_ERROR: ACP peer returned an error` in about 2 ms with no structured auth
  code, zero frames and clean reclaim; it must not be reported as
  `HOST_AUTH_UNAVAILABLE`.
- Installed `codex` under missing-auth isolation stalls until `TIMEOUT: deadline
  elapsed` at 80–90 seconds (90,030 ms scrubbed ambient home, 80,005 ms isolated empty
  home) with no structured `unauthorized` event, zero frames and clean reclaim
  (`NotObserved` / `ZombiesOnly`); the original `codex` turn completed in 163,880 ms.
  Timeouts must not be reclassified as authentication failure.
- `dsh` remained blocked at the agentic-turn step in the initial installed-host run
  despite a successful probe (`HostAuthStatus::Ready`) and open, with
  `PROTOCOL_ERROR: DSH protocol request failed` after 2,349 ms and clean reclaim; the
  same refusal reproduced on commit `485e23daa24e27d982ef8a9027d6ff5e5c0b99e8`. Its
  auth source was indeterminate in that run. Environment-key-only providers such as
  `pi` and `dsh deepseek-official` work when the caller environment supplies auth;
  recognized authentication failures return sanitized `HOST_AUTH_UNAVAILABLE` with an
  actionable hint.
- `claude` was absent on the verification workstation (`command -v claude` empty;
  discovery verdict `not_installed`) and is explicitly recorded as absent rather than
  passed or failed.
- Native Shell inheritance is not filtered by the `nsh.json` JavaScript `process.env`
  allowlist; native driver children inherit the caller process environment unchanged,
  and callers own environment hygiene. The kernel handles zero provider secrets.
- Dated installed-host evidence covers macOS `arm64` only; it does not establish Linux
  or Windows behavior.
- No live `omp` `pure_reasoning` / `structured_shot`, `codex` `structured_shot`,
  loopback, fixture or conformance suite was run in these installed-host runs. `dsh`
  stayed blocked; no live structured ACP or Codex authentication error was observed,
  and the exact gaps are recorded rather than guessed.
- Hosts may have written their own session/cache artifacts during serialized runs; no
  host configuration was edited and no product files were modified. Scratch evidence
  files lived outside the repository and were newly produced for the stated builds.

#### Workspace verification

- Workspace verification for commit `11962fa4b2f05a938174fabf7988bfd82f06783d`
  reports 733 workspace tests passed, 0 failed and 4 expected ignored (live local
  handshake probes); 11/11 per-feature clippy configurations for each published crate
  (`agents-hub` and `agents-hub-nshm`); warning-free rustdoc; and measured MSRVs `1.89`
  for `agents-hub` and `1.97` for `agents-hub-nshm`.
- The Windows live-descendant `Drop` test was not run on macOS (and could not be
  compiled or executed there); cross-platform decision logic and the Unix reap-aware
  `TreeGuard::drop` regressions passed. This remains an explicit accepted residual.

#### Deferred optional Nix container-mode tooling

`flake.nix` pins a fenix Rust 1.97.0 toolchain source, but there is no committed
`flake.lock` and `nix develop` is unvalidated. This is a post-0.1.0 deferred residual for
optional container-mode tooling only; it is not a crate-publish dependency and must not
be described as a locked or validated Nix shell. The `container` mode of the real-binary
matrix relies on that optional tooling and remains deferred.

#### Standalone testing crate planned for 0.2.0

A published `agents-hub-nshm-testing` crate for pure-TypeScript Native Shell apps
without a Rust entry point is planned for `0.2.0`. It is not part of `0.1.0` and is not
published in this release.

## [0.1.0-alpha.0] - 2026-12-17

### Added

- **core:** Add kernel handles and execution contracts

- **core:** Add declarative manifest overrides

- **core:** Add process supervision and reclaim proof

- **nshm:** Add opaque agents-hub native boundary

- **core:** Add layered discovery runtime

- **acp:** Add official ACP driver with fixture peer

- **native:** Add feature-gated Codex app-server driver

- **nshm:** Add opaque streaming and cancel boundary

- **native:** Add supervised omp rpc PureReasoning driver

- **native:** Add feature-gated claude-codes driver

- **native:** Add supervised dsh driver with carrier admission

- **nshm:** Register feature-gated native drivers

- **conformance:** Add black-box 8-check suite

- **nshm:** Expose safe structured turn events

- **core:** Admit audited ACP entries mastracode, command-code, prime-agent

- **conformance:** Add tiered real-binary report API

- **conformance:** Add reproducible real-binary matrix

- **native:** Add audited Pi/PiG RPC driver and admission

- **loopback:** Add protocol faults and injection tests

- **native:** Add typed DSH loopback configuration seam

- **conformance:** Add real Tier-2 loopback coverage and matrix discovery

- **nshm:** Expose opaque adaptation status metadata

- **core:** Add ModelCatalog contracts and Driver::list_models default

- **native:** Add codex and omp-rpc model catalog adapters

- **native:** Add dsh model catalog adapter

- **nshm:** Add hub.listModels opaque model catalog view

- **apps:** Promote workbench prototype to apps/workbench

- **workbench:** Surface adaptation tags and separate agentic pill

- **workbench:** Add runtime model catalog picker

- **release:** Add git-cliff and crates.io trusted publishing pipeline

### Changed

- **step0:** Add standalone file trust verifier

- **native:** Keep hundred-cycle fixture test fast

- **native:** Shorten reclaim polling budget

- **nshm:** Assert opaque views structurally

- **drivers:** Split shared/pure/agentic modules and add LOC report

- **examples:** Add consumer contract prototypes

- **core:** Restore probe failure after BEGIN coverage

- **nshm:** Exercise close-waiting cancel race

- **acp:** Add local ACP handshake probes for five harnesses

- **core:** Align headless manifest anchors and consistency checks

- **acp:** Prove capability declarations stay narrowed

- **acp:** Handle detection-only discovery verdicts

- **native:** Move provider logic into shared modules

- **nshm:** Complete structured event module and declarations

- **nshm:** Format structured event files

- **nshm:** Add real process latency harness

- **nshm:** Connect consumer prototypes to real drivers

- **nshm:** Finalize installed omp fail-closed test

- **core:** Use native fast-path process-group reclaim

- **acp:** Instrument handshake stages and isolate cold probes

- **core:** Record 100-cycle reclaim proof and close disclosure finding

- **core:** Assert honest null-transport classification

- **conformance:** Remove trailing blank line

- **herdr:** Add bounded real-binary probes for admitted entries

- **loopback:** Add minimal SSE fixture and CLI probe

- **loopback:** Cover real codex and ACP turns

- **loopback:** Cover real omp loopback matrix and retire D16

- **loopback:** Add mind-viewer nsh launcher and harden omp matrix

- **loopback:** Fix plan QC isolation, sandbox and cleanup findings

- **loopback:** Fail ACP turn stops after clean close proof

- **loopback:** Type ACP open refusal classification

- **loopback:** Fix DSH real-binary test review threads

- **workspace:** Merge core/ACP/native into agents-hub and extract fixtures crate

- **nshm:** Cover manifest NativeSdk dispatch and relax launch args

- **acp:** Assert list_models stays honestly unsupported

### Documentation

- Add MIT license and bilingual README

- **step0:** Add four-source evidence matrix and CLI inventory

- **step0:** Add multi-shell discovery benchmark

- **step0:** Add cold-start and add-a-harness baseline

- **adr:** Propose Apache-2.0 license alignment for extracted code

- **step0:** Add fusion discovery baseline summary

- Add Killing Experiment report and README workspace pointer

- Refresh shared driver ratio after QC fixes

- Restore raw LOC output block in KE report

- Promote license alignment ADR

- Archive process docs and distill kernel corpus

- Enforce absolute-path-only output in discovery snippet

- Propagate discovery failure status when command is missing or non-absolute

- **specs:** Correct conformance test locations and matrix symlink path

- **harness:** Update harness agent guidance for mstar 6.0.0-rc.2 ([#17](https://github.com/42ch-dev/agents-hub/issues/17))

- **knowledge:** Capture transport identity and adaptation status pattern

- **knowledge:** Capture runtime catalog sanitization and HOME isolation pattern

- **knowledge:** Align URL sanitization rule with adapter credential heuristics

- **workbench:** Add runtime catalog ADR and workbench specs

### Fixed

- **step0:** Record unstable latency verdict

- **step0:** Close Track A QC findings F-001..F-007

- **kernel:** Close Track B QC findings

- **step0:** Close PR #1 bot findings BUG-01..03 and DOCS-01..03

- **core:** Keep leader unreaped during reclaim

- **core:** Seal session and verified runtime construction

- **core:** Restore verified runtime ingress and session bounds

- **core:** Revalidate runtime trust predicate and gate unix test

- **native:** Settle fixture cancellation and reclaim

- **native:** Include responsive fixture turn scheduling

- **core:** Construct VerifiedRuntime via verify in discovery

- **nshm:** Handle detection-only discovery and install fixture driver

- **nshm:** Resolve aliases and measure scripted cancellation

- Close kernel experiment QC findings

- **native:** Widen post-close turn join budget

- Address PR #3 round-1 bot review findings

- Address PR #3 round-2 bot review findings

- Keep PR #3 consumer refusal tests host-independent

- **core:** Bound NSHM cancel and reclaim before native drop

- **core:** Widen opaque handles to 128-bit tokens

- **core:** Harden discovery verdicts and trust boundaries

- **step0:** Close discovery variance diagnosis and select_shell cleanup

- **core:** Preserve cancellation and reclaim settlement

- **nshm:** Reconcile cancellation results exactly once

- **nshm:** Retain unread cancel results on close

- **scripts:** Require SIGINT exit 130 in watchdog self-test

- **acp:** Pin protocol SDK to 5.9.0

- **acp:** Bound and classify opencode handshake timeouts

- **acp:** Close probe trust and lifecycle gaps

- **acp:** Include complete QC fix round

- **acp:** Close remaining probe lifecycle gaps

- **acp:** Keep probe deadlines out of session close

- **acp:** Scope probe handshake latency and fixture env

- **acp:** Harden timeout cleanup and restore omp ACP manifest

- **native:** Bound codex handshake requests

- **native:** Close native driver QC round 1 findings

- **native:** Close QC round 2 findings and activate omp-rpc manifest

- **dsh:** Require current-turn evidence before idle completion

- **native:** Validate reclaim proofs on attestation failures

- **native:** Revalidate cached close proofs correctly

- **nshm:** Fail closed on real-driver JS policy callbacks

- **nshm:** Sanitize tool call identifiers

- **nshm:** Settle real process latency cancellation

- **omp:** Write consent-bound model catalog

- **nshm:** Close event discovery and latency QC findings

- **conformance:** Exercise real driver protocols in checks

- **nshm:** Close QC round two event and cancel findings

- **conformance:** Require returned driver refusal in DSH receipts

- **nshm:** Inspect adjacent URL occurrences independently

- **nshm:** Scan URL query credentials without token truncation

- **nshm:** Address inspector review round 1

- **nshm:** Bound per-turn event budget and accept zombie reclaim

- **omp:** Preserve early-exit refusal and clean reclaim proof

- **core:** Close reclaim QC findings and record last-frame ordering

- **tests:** Address PR 10 inspector round-1 findings

- **herdr:** Close plan QC lifecycle, validation and evidence findings

- **native:** Preserve late abort correlation across cancels

- **conformance:** Close PR #11 round-1 findings

- **acp:** Surface unclean reclaim as reclaim refusal

- **acp:** Preserve descendants alive in cleanup errors

- **native:** Secure DSH profile creation and narrow unsupported test classification

- **acp:** Type cleanup failures as ReclaimUnverified

- Adapt to NSH v0.10.0 ([#13](https://github.com/42ch-dev/agents-hub/issues/13))

- **conformance:** Allow matrix build without tracked lockfile

- **conformance:** Enforce Tier-2 cancel bound and private-root isolation

- **conformance:** Retain private config handles across Tier-2 phases

- **conformance:** Mark open timeout reclaim evidence unverified

- **conformance:** Preserve reclaim order, tighten auth evidence, keep toolchain PATH

- **conformance:** Isolate PATH, preserve reclaim on observation errors, ground abort

- **core:** Reclaim probe tree on observation failure and wait bounded in fixture

- **core:** Normalize sleep comm basename in supervise fixture

- **core:** Canonicalize Nix PATH trust and require ps observation

- **loopback:** Enable acp feature for real ACP tests

- **loopback:** Collapse nested if into let-chain in acp_real

- **ci:** Close QC wave-1 findings for crate CI

- **nshm:** Match driver transports by identity and wire pi-rpc

- **nshm:** Prefer verified alias verdict and document classification lists

- **ci:** Add consumer fixture tsconfig and install zsh in tests lane

- **fixtures:** Enable ES2024 lib and align optional latency report types

- **ci:** Unblock PR 19 conformance, nshm fixture and supervisor diagnostics

- Address PR 19 CI round 4 feedback

- Treat Linux proc stat ESRCH as exited and align cache path test

- **ci:** Initialize nsh target before installing nshm test helper

- **native:** Harden catalog values and Codex pagination

- **native:** Reject credential-shaped catalog values

- **ci:** Place nshm helper beside every runner and stabilize discovery test

- **ci:** Cache nshm target at fixtures/agents-hub-consumer/target and exclude latency fixture from real runtimes

- **ci:** Mask unterminated quoted credentials before later keys

- **workbench:** Close Track C QC findings

- **workbench:** Compact adaptation legend and tooltip declutter

- **workbench:** Bind probe results to initiating selection

- **workbench:** Keep session open on close refusal and harden logs

- **fixtures:** Align discovery keys and clean-exit probe classification

- **ci:** Mask full Authorization values and fetch missing docs-only head

- **release:** Verify published crate source provenance

- **release:** Avoid changelog existsSync race

- **release:** Partition concurrency group and guard version probes

- **release:** Gate shared concurrency group on merged release PRs

### Internal

- Initialize Morning Star harness files

- **fixture:** Pin agents-hub consumer nshm dependency

- License agents-hub under Apache-2.0

- **iteration:** Close 002-full-extraction — specs/ADR promotion

- **knowledge:** Capture fast-path reclaim and latency measurement lessons

- **iteration:** Close 003-real-tests-herdr-coverage — specs promotion and knowledge synthesis

- Add cached GitHub Actions workflow and adapted CI tooling

- **workspace:** Format sources and fix clippy warnings
