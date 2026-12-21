# ADR: Custom ACP agent subprocess registration with one shared trust walk

Status: implemented — custom ACP agents register per hub through `AgentsHub::register_acp_agent` and NSHM `registerAcpAgent`, with optional `clientInfo`, caller-environment inheritance and one shared shebang trust walk

Date: 2026-12-18


## Problem

`agents-hub` could only launch ACP agents from the static built-in manifest (`crates/agents-hub/harnesses.json`). A consumer with a custom ACP-capable executable had no supported way to register it, and `manifest::resolve` / `Entry::over` were override semantics that would silently replace a built-in id and inherit its aliases rather than add a new runtime.

Trust checking was also split between two routes. Discovery walked a reported file's shebang interpreter chain through `discovery::probe::trusted_file`, while direct `VerifiedRuntime::verify` and `RuntimeRegistry::revalidate` only checked `is_trusted` on the executable itself. Any direct registration path would therefore accept an executable whose shebang interpreter was group-writable or foreign-owned, disagreeing with discovery.

The ACP `spawn_acp` environment allowlist was a hardcoded constant that included fixture variables (`FIXTURE_PLAN`, `FIXTURE_PID_FILE`), children had no way to receive an optional ACP `initialize.client_info`, and NSHM exposed no registration surface or opaque views for one. A custom ACP `env_keys` list was later added to forward test names, then removed by the root-cause ADR once production children inherited the caller environment unchanged.

## Decision

**Core registration API.** `crates/agents-hub/src/acp_agent.rs` defines `ClientInfo { name, version }` and `AcpAgentSpec { id, program, argv, client_info: Option<ClientInfo> }`; `lib.rs` re-exports both. `AgentsHub` stores a per-hub registered-id map and adds `pub async fn register_acp_agent(&self, spec: AcpAgentSpec, env: &ProbeEnv) -> Result<RuntimeHandle, Refused>`. Registration never goes through `manifest::resolve` or `Entry::over`, contributes no manifest entry or `AdaptationView` row, and is idempotent: the same id with an identical spec returns the existing handle; the same id with a different spec returns `INVALID_INPUT`.

**Validation order and refusals.** Steps run in pinned order: (1) id shape (non-empty, at most 64 bytes, `[a-z0-9][a-z0-9-_]*`), duplicate detection, and rejection of built-in manifest ids and built-in command or alias spellings return `INVALID_INPUT`; (2) a `program` that is not a bare name or a trust-verified absolute path (empty, path-shaped, `.` or `..`, over 256 bytes) returns `INVALID_INPUT`, while an absolute path failing the trust chain returns `UNTRUSTED_FILE`; (3) empty, overlong or control-character `client_info` fields and NUL `argv` entries return `INVALID_INPUT`; (4) single-entry `Discovery::run` on the caller `PATH` `ProbeEnv` resolves a bare `program` without spawning it and returns `NOT_INSTALLED` or `PROBE_FAILED`; (5) `VerifiedRuntime::verify` returns `UNTRUSTED_FILE`; (6) `with_launch`, `issue` and registration complete. Registered specs carry no `env_keys` field.

**Environment inheritance and client identity.** A custom ACP agent child is a production driver child and inherits the caller process environment unchanged; there is no ACP env allowlist, no `FIXTURE_*` entry, no `AGENTS_HUB_TEST_FORWARD` entry and no `env_keys` field on `AcpAgentSpec` or `VerifiedRuntime`. Callers own process-environment hygiene because a child sees every variable the caller holds; the READMEs and kernel spec disclose this. `VerifiedRuntime` gains `client_info`, initialized empty by `verify` and set after verification through `with_launch(client_info)`. `spawn_acp` returns `client_info` to both `InitializeRequest` sites, which set `client_info` via `Implementation::new(name, version)` when present and leave it omitted otherwise.

**Unified trust check.** The shebang walk moves into `crates/agents-hub/src/handles.rs` as one shared helper, `trusted_file_chain`, walked up to four files including the requested program with the existing rules (regular, executable, not world-writable, owner root or effective uid, absolute interpreter). `VerifiedRuntime::verify` and `RuntimeRegistry::revalidate` use the shared walk, and `discovery::probe::trusted_file` delegates to it, so discovery and direct registration agree. The helper returns the canonical path and `FileId` of the requested executable, not its terminal interpreter.

**NSHM surface.** `crates/agents-hub-nshm/src/views.rs` adds exact `ClientInfoView { name, version }` and `AcpAgentSpecView { id, program, argv, client_info: Option<ClientInfoView> }`; `AgentsHub::registerAcpAgent(spec: AcpAgentSpecView): Promise<RuntimeView>` converts to the core spec, calls `register_acp_agent` with the NSHM `ProbeEnv`, maps refusals unchanged through `refusal_to_js_error`, and returns only the opaque `{ handle, entry }` view, where `entry` is the built-in manifest or custom registration identifier. No host path, program name, argument, environment value, PID, credential or raw frame appears in the serialized view, error or declaration. The Rust-to-NSHM parity test anchors `register_acp_agent`, `AcpAgentSpec` and `ClientInfo`.

**Fixture proof.** The deterministic ACP fixture binary records one `client_info=<name>@<version>` line in its pid file on `initialize` when the client supplies `client_info`, so wire delivery is provable without a live agent or credentials. The fixture-driven round-trip test registers the fixture through `AgentsHub::register_acp_agent`, probes, opens a session, runs a turn, cancels and reclaims with a zero-orphan `ReclaimProof`; a companion test proves `client_info` delivery through the fixture pid file, and the `AGENTS_HUB_TEST_ACP_FIXTURE`-gated NSHM test covers registration through probe, open and reclaim across the opaque boundary. Fixture tests set `FIXTURE_PLAN`/`FIXTURE_PID_FILE` in the test process environment so they reach the fixture child by normal inheritance; production registration carries no fixture names.

## Alternatives considered

**Reuse `manifest::resolve` and `Entry::over` for custom registration.** That path already merges entries and validates ids and aliases. It loses because override semantics silently replace a built-in id's `command` and `transport` and inherit its aliases, whereas custom registration must reject built-in ids and spellings and remain per-hub; a separate registered-id map keeps the manifest static and honest.

**Keep a custom ACP `env_keys` allowlist.** It was the original mechanism for forwarding fixture or caller-named variables, but once the production child inherits the caller environment unchanged, a name-and-forward list adds nothing and reintroduces kernel selection of environment names. Removed by the root-cause ADR; callers control the environment they launch `agents-hub` with.

**Accept environment values or full environment maps across the boundary.** Passing `env: Record<string, string>` from JS would make environment values a consumer-visible disclosure surface and let JS influence loader or identity variables. Names-only `env_keys` on custom ACP is gone; the MCP stdio contract remains names-only and reads values inside Rust.

**Resolve absolute program paths in JS or pass them across NSHM.** Letting callers supply a path would bypass bare-name validation or trust decisions. A bare `program` is resolved on the caller `PATH` inside Rust, and an explicit absolute path is accepted only after the same trust-chain verification; both keep host layout off the NSHM boundary.

**Keep separate trust walks in discovery and verification.** Duplicating the shebang walk in registration would avoid touching `handles.rs`. It loses because the two routes would drift again and a custom program could pass verification with an untrusted interpreter; one helper used by `verify`, `revalidate` and discovery keeps the rule single-sourced.

**Expose registration as an `OpenOptions` field.** Folding custom agents into `OpenOptions` would reuse the existing open call. It loses because registration is asynchronous, per-agent, and fails or succeeds individually with its own refusal codes, while `open` is all-or-nothing; a method on `AgentsHub` matches the lifecycle.

## Consequences

- **Registered runtimes have no adaptation row.** Because custom agents are not manifest entries, `DiscoveryView.adaptations` and `discover()` do not include them; they are usable through their opaque handle for `inspectProfile`, `probeFor`, `listModels` and `openSession`.
- **Production fixture allowlist is gone.** Custom ACP children inherit the caller process environment whole; fixture-driven tests rely on that inheritance for `FIXTURE_*` variables, and registration rejects no names because it carries no `env_keys` list. Callers own environment hygiene per the kernel disclosure.
- **Parity maintenance obligation.** `AcpAgentSpec`, `ClientInfo` and `AgentsHub::register_acp_agent` are anchored in the Rust-to-NSHM parity test; renaming a field, view or method requires updating the anchored tables and declarations in the same change.
- **No Workbench or consumer fixture change.** The NSHM method and views are additive except for the removed `env_keys` field; generated `.d.ts` follows the opaque view.
- **Single trust rule.** Changing the executable or shebang trust rules now updates one helper in `handles.rs`, and discovery, `verify` and `revalidate` all change together; the kernel spec's Discovery safety invariant and the core trust tests guard the behavior.
