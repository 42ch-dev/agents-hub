# mstar-factory desktop prototype

Minimal Native Shell consumer of the probe, AgenticSession and reclaim contracts. `App.tsx` only mounts the app; the consumer-owned flow is `src/foreman-turn.tsx`.

## Run

```sh
cd examples/mstar-factory-desktop
nsh check
nsh test --release
```

The app pins `agents-hub-nshm` by path with the `acp`, `codex`, `fixture` and `omp-rpc` features.

## Contract

`openForemanHub()` discovers opaque runtime handles. `runForemanTurn()` probes the runtime, opens an `agentic` session, runs one turn, closes the session and returns the kernel's `ReclaimProofView`. A permission callback is optional: scripted sessions exercise `allowOnce` and `denyAll`; real-driver callbacks fail closed with `UNSUPPORTED` because `nsh-core` 0.10 has no public engine-thread scheduler for non-Send callbacks. No-policy real sessions explicitly use the kernel `DenyAll` policy.

`injectMcp()` checks the runtime capability and refuses `UNSUPPORTED`. The current NSHM `ContractView` has no MCP request field, so no unsupported request is smuggled into `openSession`.

The tests cover:

- scripted allow/deny permission decisions, turn errors and all reclaim proof fields;
- discovered real runtimes reporting MCP injection false and refusing unsupported contracts;
- an installed Codex runtime completing its real probe, opening and closing an AgenticSession without sending a model prompt, with a real `ReclaimProof` and zero survivors;
- `SKIPPED_NO_RUNTIME` when no installed Codex runtime is discovered.

No live provider, credential or model call is made. The real Codex test stops after probe/session close; the scripted fixture supplies the turn-completion path.
