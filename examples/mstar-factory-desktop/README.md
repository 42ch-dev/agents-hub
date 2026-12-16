# mstar-factory desktop prototype

Minimal Native Shell consumer of the probe, AgenticSession and reclaim contracts. `App.tsx` only mounts the app; the consumer-owned flow is `src/foreman-turn.tsx`.

## Run

```sh
cd examples/mstar-factory-desktop
nsh check
nsh test --release
```

The app pins `agents-hub-nshm` by path with the `acp`, `codex` and `fixture` features.

## Contract

`openForemanHub()` discovers opaque runtime handles. `runForemanTurn()` probes the runtime, opens an `agentic` session with the caller's permission callback, runs one turn, closes the session and returns the kernel's `ReclaimProofView`. Both `allowOnce` and `denyAll` are injectable; no permission decision is hardcoded in the driver.

`injectMcp()` is the MCP injection placeholder. Both real drivers declare `mcp_injection=false`, so it refuses `UNSUPPORTED`. The current NSHM `ContractView` has no MCP request field, so no unsupported request is smuggled into `openSession`.

The tests cover:

- scripted `permission` plans allowing and denying the turn, including all reclaim proof fields and opacity;
- discovered real runtimes declaring MCP injection false and refusing PureReasoning and non-scripted JS policy callbacks with `UNSUPPORTED`;
- handshake-only probes of up to two discovered real runtimes, logging the observed result or refusal.

Discovery in the TS test process discovers installed host runtimes, not the Rust driver crates' process fixtures. The deterministic allow/deny and proof path therefore uses the in-process scripted fixture. No live provider, credential or model call is made.
