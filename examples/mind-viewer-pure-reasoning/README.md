# mind-viewer PureReasoning prototype

Minimal Native Shell consumer of the `agents-hub` NSHM contract. `App.tsx` only mounts the app; the consumer-owned flow is `src/pure-reasoning.tsx`.

## Run

```sh
cd examples/mind-viewer-pure-reasoning
nsh check
nsh test --release
```

The app pins `agents-hub-nshm` by path with the `acp`, `codex`, `fixture` and `omp-rpc` features. Its only filesystem grant is its own data directory; NSHM owns session state and driver launches.

## Contract

`openPureReasoning()` opens `AgentsHub`, accepts a discovered opaque runtime handle and opens a `pure_reasoning` session. `turnPureReasoning()` submits consent, a JSON-object prompt and an output schema while collecting structured frames. The app never reconstructs session state, tools or history.

The tests cover:

- discovered ACP and native runtimes refusing PureReasoning with `UNSUPPORTED`, with observed entries logged;
- the eight scripted prelude refusals preserving zero prompt count and emitting no frames;
- a matching scripted turn writing exactly one prompt;
- the installed `omp --mode rpc` driver through real discovery, sealed launch, the consent-bound `models.yml` catalog, RPC protocol-2 negotiation and prelude attestation, without writing a prompt. The test submits an unreadable consent base URL so the installed runtime reports state and the kernel refuses `PRELUDE_MODEL_UNREADABLE` with no frames and zero prompt writes, then records the reclaim proof on close. Missing `omp` logs `SKIPPED_NO_RUNTIME`.
- the installed `omp` early-exit launch path: a consent API rejected by omp's models schema makes the runtime exit before the RPC `ready` frame. The test asserts the original `PROTOCOL_ERROR` refusal with zero prompt/RPC writes and verified clean reclaim (`Cleanup::Done` + `TreeExit::Gone`/`TreeExit::ZombiesOnly`, either clean tree-exit state) on turn and close, logging `OMP_EARLY_EXIT`. Missing `omp` logs `SKIPPED_NO_RUNTIME`.

No live provider, credential or model call is made. With a readable synthetic destination the installed sealed runtime has an empty system prompt (`NULL_PROMPT=true` in the private `.env`) and the prelude accepts, so this test does not claim a positive real turn or a non-empty-system-prompt refusal. Early-exit reclaim I-000010 is closed by the verified early-exit test above; it preserves the original launch refusal and records a clean reclaim proof rather than `RECLAIM_UNVERIFIED`.
