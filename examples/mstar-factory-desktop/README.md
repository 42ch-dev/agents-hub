# mstar-factory desktop prototype

Minimal Native Shell consumer of the probe, agentic session and reclaim contracts. `App.tsx` only mounts the app; the consumer-owned flow is `src/foreman-turn.tsx`.

## Run

```sh
cd examples/mstar-factory-desktop
nsh check
nsh test --release
```

The app pins `agents-hub-nshm` by path with `all-drivers` and uses the non-published `agents-hub-dev` module for scripted test runtimes.

## Contract

`openForemanHub()` discovers opaque runtime handles. `runForemanTurn()` probes the runtime, opens an `agentic` session, runs one turn, closes the session and returns the kernel's `ReclaimProofView`. A closed `PermissionMode` is optional: scripted sessions exercise `allowAll` and `denyAll`; omitting it uses the kernel `DenyAll` default, and `allowAll` on a driver with `permissionPolicy: false` refuses `UNSUPPORTED` before spawning.

`injectMcp()` checks the runtime capability and refuses `UNSUPPORTED`. The current NSHM `ContractView` has no MCP request field, so no unsupported request is smuggled into `openSession`.

The tests cover:

- scripted allowAll/denyAll permission decisions, turn errors and all reclaim proof fields;
- discovered real runtimes reporting MCP injection false, refusing `allowAll` where `permissionPolicy` is false, and refusing unsupported contracts;
- an installed Codex runtime completing its real probe, opening and closing an `allowAll` agentic session without sending a model prompt, with a real `ReclaimProof` and zero survivors;
- `SKIPPED_NO_RUNTIME` when no installed Codex runtime is discovered.

No live provider, credential or model call is made. The real Codex test stops after probe/session close; the scripted fixture supplies the turn-completion path.
