# Kernel: agents-hub runtime contracts, transports and NSHM boundary

## Scope

Covers the current public contracts of the agents-hub kernel crates: opaque handles, verified runtime discovery, supervised driver and session lifecycle, capability negotiation, refusal semantics, the Native Shell module (NSHM) surface, and the driver role split. Per-driver wire-field mappings, fixture test plans, and raw measurement logs are outside this page; they live with the code or in local harness evidence.

## Current state

- **Workspace.** Four crates form the tracked kernel: `crates/agents-hub-core` (contracts, discovery, supervision, handles, refusals), `crates/agents-hub-acp` (ACP driver, feature-gated), `crates/agents-hub-native` (Codex app-server driver behind the `codex` feature), and `crates/agents-hub-nshm` (NSHM native module over `nsh-core`). Consumer fixtures and prototypes live under `fixtures/` and `examples/`.
- **Core contracts.** `agents-hub-core` defines the `Driver` and `Session` traits, `PureReasoning` and `AgenticSession` session shapes, `Attestation`, `SessionSeal`, `Destination`, `PermissionPolicy` with `DenyAll`, `McpServer`, `TurnRequest`/`TurnFrame`/`TurnOutcome`/`StopReason`, `Capabilities`, `Refusal`/`Refused`, and the opaque handle types (`RuntimeHandle`, `SessionHandle`, `TurnHandle`, `FileId`, `VerifiedRuntime`, `RuntimeRegistry`).
- **Discovery and supervision.** `crates/agents-hub-core/harnesses.json` is the Layer 0 candidate manifest. Discovery enriches `PATH`, runs one shell batch probe per required shell or fallback, and admits reported files through Rust-side trust checks before minting opaque runtime handles. `Supervisor` owns a spawned process tree/process group, exposes `ProcessTree` hand-over, and produces `ReclaimProof` observations for leader exit, tree exit, survivors, abort, cleanup, and kill escalation.
- **Drivers.** `agents-hub-acp` uses the official Agent Client Protocol SDK and splits its implementation into `src/shared/`, `src/pure/`, and `src/agentic/`; its `acp-peer-fixture` binary is behind the `fixture` feature. `agents-hub-native` uses the `codex-codes` app-server client with the same role split and a feature-gated `codex-app-server-fixture` binary. Driver library sources keep all functions inside those role directories.
- **Capabilities.** `Capabilities` carries `streaming`, `cancel`, `zero_tool_seal`, `destination_attestation`, `permission_policy`, `mcp_injection`, and `resume`. Negotiated capabilities are the intersection of declared and observed values; the ACP driver declares streaming, cancel, and permission policy, while the Codex driver additionally declares resume, and both declare false for seal, destination attestation, and MCP injection.
- **NSHM surface.** The `agents-hub` native module registers `AgentsHub` and `Session` classes plus a `fixture`-gated scripted session. Its opaque views are `DiscoveryView`, `ProbeView`, `ContractView`, `TurnRequestView`, `FrameView`, `StopView`, `TurnOutcomeView`, `ReclaimProofView`, `CapabilityView`, `RuntimeView`, `RefusalView`, and the stable `RefusalCode` enum. Frames are currently text-only (`FrameView { seq, delta }`) with a per-turn sequence and an `ack(seq)` consumer clock hook. Real-driver PureReasoning turns and JS permission callbacks return `UNSUPPORTED`; real-driver agentic sessions use the kernel `DenyAll` policy when no callback is supplied.

## Invariants

- **Opaque boundary.** Values crossing NSHM never carry host paths, command lines, process identifiers, environment values, credentials, or raw protocol frames. `RuntimeView` exposes only an opaque handle and manifest entry id, and `ReclaimProofView` exposes only classified observation facts.
- **Capability honesty.** A capability stays false unless both the driver declaration and the observed handshake support it. `Capabilities::NAMES` is the stable declaration order; no second hand-written field list may drift from it.
- **Seal and prelude refusal.** PureReasoning requires an empty system prompt, empty tool surface, empty history, one readable pinned model, and a sealed destination matching the consumer's consent. Any mismatch refuses before the prompt is written with a stable refusal code and zero prompt writes.
- **Supervision and reclaim.** Drivers spawn only through `Supervisor`; closing stdin alone is not reclaim proof. Cancel and close always run the reclaim ladder, and a refused reclaim retains its survivor or unverified evidence rather than discarding it.
- **Discovery safety.** Manifest parsing rejects duplicate ids or commands and aliases colliding with another canonical id. Trust checks canonicalize reported paths and reject non-regular, non-executable, group/world-writable, and foreign-owned files; probing resolves candidate paths and never executes them. Probe output is framed by random-nonce sentinels, and shell aliases cannot satisfy the absolute-path rule.
- **NSHM frame and callback separation.** Frames are delivered FIFO in driver emission order with a monotonically increasing per-turn `seq`; success or error resolves only after pending frames drain. `ack(seq)` is a separate consumer clock hook and never reorders delivery. `nsh-core` callback and answer values are engine-thread-only and non-`Send`; no `Rc` crosses a worker boundary and no unsafe thread-local bridge is used. A real driver's JS permission callback refuses `UNSUPPORTED` before spawning a process.
- **Finite bounds and stable refusals.** Handshakes and session operations carry finite deadlines, and protocol or transport failures map to stable `Refusal` codes; raw SDK messages and stderr stay local and never enter NSHM DTOs. Refusal code spellings are stable programmatic contracts.

## Where it lives

- `crates/agents-hub-core/src/contracts.rs`, `capability.rs`, `refusal.rs`, `handles.rs`, `manifest.rs`, `discovery/`, `supervise/`, and `crates/agents-hub-core/harnesses.json`
- `crates/agents-hub-acp/src/lib.rs`, `src/shared/`, `src/pure/`, `src/agentic/`, and `tests/acp_driver.rs`
- `crates/agents-hub-native/src/lib.rs`, `src/shared/`, `src/pure/`, `src/agentic/`, and `tests/native_driver.rs`
- `crates/agents-hub-nshm/src/lib.rs`, `src/callback.rs`, `tests/declarations.rs`, and `tests/nshm_boundary.rs`
- `fixtures/agents-hub-consumer/`, `examples/mind-viewer-pure-reasoning/`, and `examples/mstar-factory-desktop/`
- Decision records: `.agents/adr/implemented/architecture/`; reusable lessons: `.agents/knowledge/`; script pin locations: `Cargo.toml` and member `Cargo.toml` files

## Change obligations

- Any change to NSHM DTO fields, refusal codes, capability names, or turn/frame ordering updates this page and the generated declaration and boundary tests in the same change.
- Adding or changing a driver updates its feature wiring, honest capability declaration, shared/pure/agentic role placement, manifest entry, fixture coverage, and this page when a public contract changes.
- Dependency and toolchain pins stay in the declaring manifests; this page names the manifest source rather than restating exact versions.
- Changing supervision, discovery trust rules, or the callback boundary updates the matching invariant here and the corresponding tests; new operational lessons are recorded under `.agents/knowledge/`.
