# ADR: Custom ACP agent subprocess registration with one shared trust walk

Status: implemented — custom ACP agents register per hub through `AgentsHub::register_acp_agent` and NSHM `registerAcpAgent`, with names-only env allowlists, optional `clientInfo`, and one shared shebang trust walk

Date: 2026-12-18

## Problem

`agents-hub` could only launch ACP agents from the static built-in manifest (`crates/agents-hub/harnesses.json`). A consumer with a custom ACP-capable executable had no supported way to register it, and `manifest::resolve` / `Entry::over` were override semantics that would silently replace a built-in id and inherit its aliases rather than add a new runtime.

Trust checking was also split between two routes. Discovery walked a reported file's shebang interpreter chain through `discovery::probe::trusted_file`, while direct `VerifiedRuntime::verify` and `RuntimeRegistry::revalidate` only checked `is_trusted` on the executable itself. Any direct registration path would therefore accept an executable whose shebang interpreter was group-writable or foreign-owned, disagreeing with discovery.

The ACP `spawn_acp` environment allowlist was a hardcoded constant that included fixture variables (`FIXTURE_PLAN`, `FIXTURE_PID_FILE`), children had no way to receive an optional ACP `initialize.client_info`, and NSHM exposed no registration surface or opaque views for one.

## Decision

**Core registration API.** `crates/agents-hub/src/acp_agent.rs` defines `ClientInfo { name, version }` and `AcpAgentSpec { id, program, argv, client_info: Option<ClientInfo>, env_keys: Vec<String> }`; `lib.rs` re-exports both. `AgentsHub` stores a per-hub registered-id map and adds `pub async fn register_acp_agent(&self, spec: AcpAgentSpec, env: &ProbeEnv) -> Result<RuntimeHandle, Refused>`. Registration never goes through `manifest::resolve` or `Entry::over`, contributes no manifest entry or `AdaptationView` row, and is idempotent: the same id with an identical spec returns the existing handle; the same id with a different spec returns `INVALID_INPUT`.

**Validation order and refusals.** Steps run in pinned order: (1) id shape (non-empty, at most 64 bytes, `[a-z0-9][a-z0-9-_]*`), duplicate detection, and rejection of built-in manifest ids and built-in command or alias spellings return `INVALID_INPUT`; (2) a non-bare `program` (empty, path-shaped, `.` or `..`, over 256 bytes) returns `INVALID_INPUT`; (3) empty, overlong or control-character `client_info` fields and invalid, duplicate, base-allowlist, `FIXTURE_*`, `LD_*` or `DYLD_*` `env_keys` return `INVALID_INPUT`; (4) single-entry `Discovery::run` on the caller's login-`PATH` `ProbeEnv` resolves `program` without spawning it and returns `NOT_INSTALLED` or `PROBE_FAILED`; (5) `VerifiedRuntime::verify` returns `UNTRUSTED_FILE`; (6) `with_launch`, `issue` and `register_runtime` mint and bind the opaque `RuntimeHandle`. Refusal messages carry the entry id and the rule only, never a host path, program name or argument.

**Names-only environment and client identity.** `env_keys` carries environment variable names only; `spawn_acp` forwards the base 11-name allowlist plus each `env_keys` name whose value is present in the host process, read inside Rust with `std::env::vars_os()`. Environment values cross NSHM in neither direction. `VerifiedRuntime` gains `client_info` and `env_keys`, initialized empty by `verify` and set after verification through `with_launch(client_info, env_keys)`; `spawn_acp` returns `client_info` to both `InitializeRequest` sites, which set `client_info` via `Implementation::new(name, version)` when present and leave it omitted otherwise. `FIXTURE_PLAN` and `FIXTURE_PID_FILE` leave the production allowlist; fixture tests opt in through `env_keys` on a test-owned verified runtime rather than through the custom registration API.

**Unified trust check.** The shebang walk moves into `crates/agents-hub/src/handles.rs` as one shared helper, `trusted_file_chain`, walked up to four files including the requested program with the existing rules (regular, executable, not group/world-writable, owner root or effective uid, absolute interpreter). `VerifiedRuntime::verify` and `RuntimeRegistry::revalidate` use the shared walk, and `discovery::probe::trusted_file` delegates to it, so discovery and direct registration agree. The helper returns the canonical path and `FileId` of the requested executable, not its terminal interpreter.

**NSHM surface.** `crates/agents-hub-nshm/src/views.rs` adds exact `ClientInfoView { name, version }` and `AcpAgentSpecView { id, program, argv, client_info: Option<ClientInfoView>, env_keys: Vec<String> }`; `AgentsHub::registerAcpAgent(spec: AcpAgentSpecView): Promise<RuntimeView>` converts to the core spec, calls `register_acp_agent` with the NSHM `ProbeEnv`, maps refusals unchanged through `refusal_to_js_error`, and returns only the opaque `{ handle, entry }` view, where `entry` is the built-in manifest or custom registration identifier. No host path, program name, argument, environment value, PID, credential or raw frame appears in the serialized view, error or declaration. The Rust-to-NSHM parity test anchors `register_acp_agent`, `AcpAgentSpec` and `ClientInfo` against the generated declarations.

**Fixture proof.** The deterministic ACP fixture binary records one `client_info=<name>@<version>` line in its pid file on `initialize` when the client supplies `client_info`, so wire delivery is provable without a live agent or credentials. The fixture-driven round-trip test registers the fixture through `AgentsHub::register_acp_agent`, probes, opens a session, runs a turn, cancels and reclaims with a zero-orphan `ReclaimProof`; a companion test proves `client_info` delivery through the fixture pid file, and the `AGENTS_HUB_TEST_ACP_FIXTURE`-gated NSHM test covers registration through probe, open and reclaim across the opaque boundary.

## Alternatives considered

**Reuse `manifest::resolve` and `Entry::over` for custom registration.** That path already merges entries and validates ids and aliases. It loses because override semantics silently replace a built-in id's `command` and `transport` and inherit its aliases, whereas custom registration must reject built-in ids and spellings and remain per-hub; a separate registered-id map keeps the manifest static and honest.

**Accept environment values or full environment maps across the boundary.** Passing `env: Record<string, string>` from JS would be simpler for callers. It loses because every environment value would become a consumer-visible disclosure surface and let JS influence loader or identity variables. Names-only `env_keys` with a Rust-side allowlist and deny list keeps values inside the host process; fixture keys stay test-only through `with_launch`.

**Resolve absolute program paths in JS or pass them across NSHM.** Letting callers supply a path would bypass bare-name validation and leak host layout. A bare `program` resolved on the login `PATH` inside Rust keeps paths off the boundary and lets `Discovery::run` and `VerifiedRuntime::verify` own trust decisions.

**Keep separate trust walks in discovery and verification.** Duplicating the shebang walk in registration would avoid touching `handles.rs`. It loses because the two routes would drift again and a custom program could pass verification with an untrusted interpreter; one helper used by `verify`, `revalidate` and discovery keeps the rule single-sourced.

**Expose registration as an `OpenOptions` field.** Folding custom agents into `OpenOptions` would reuse the existing open call. It loses because registration is asynchronous, per-agent, and fails or succeeds individually with its own refusal codes, while `open` is all-or-nothing; a method on `AgentsHub` matches the lifecycle.

## Consequences

- **Registered runtimes have no adaptation row.** Because custom agents are not manifest entries, `DiscoveryView.adaptations` and `discover()` do not include them; they are usable through their opaque handle for `capabilities`, `probe`, `listModels` and `openSession`.
- **Test opt-in replaces the production fixture allowlist.** Fixture-driven tests in `crates/agents-hub-fixtures` re-verify or `with_launch` their fixture runtime with `FIXTURE_PLAN`/`FIXTURE_PID_FILE` names; production ACP children receive only the base allowlist plus registration `env_keys`, and custom registration rejects `FIXTURE_*` names.
- **Parity maintenance obligation.** `AcpAgentSpec`, `ClientInfo` and `AgentsHub::register_acp_agent` are anchored in the Rust-to-NSHM parity test; renaming a field, view or method requires updating the anchored tables and declarations in the same change.
- **No Workbench or consumer fixture change.** The NSHM method and views are additive; `apps/workbench` and `fixtures/agents-hub-consumer` stay green because the generated `.d.ts` only grows.
- **Single trust rule.** Changing the executable or shebang trust rules now updates one helper in `handles.rs`, and discovery, `verify` and `revalidate` all change together; the kernel spec's Discovery safety invariant and the core trust tests guard the behavior.
