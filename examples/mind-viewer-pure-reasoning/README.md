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
- the scripted engine-thread fixture's eight prelude refusals and matching turn (kept as engine-thread-only coverage; not real omp acceptance);
- the installed `omp --mode rpc` loopback matrix through real discovery, sealed launch, the consent-bound `models.yml` catalog, RPC protocol-2 negotiation and prelude attestation. With `AGENTS_HUB_LOOPBACK_BASE_URL` and `AGENTS_HUB_LOOPBACK_MODEL` set (the `loopbackConsent()` hook), one positive sealed turn writes exactly one prompt and emits the loopback text frame, and all eight refusal states refuse with zero prompt writes and zero frames while reclaiming cleanly on close. Without the hook the test logs `OMP_LOOPBACK SKIPPED_NO_LOOPBACK_HOOK`; missing `omp` logs `SKIPPED_NO_RUNTIME`. The loopback Rust crate's real-binary test starts the loopback server and launches `nsh test --release` with the hook.
- the installed `omp` early-exit launch path: a consent API rejected by omp's models schema makes the runtime exit before the RPC `ready` frame. The test asserts the original `PROTOCOL_ERROR` refusal with zero prompt/RPC writes and verified clean reclaim (`Cleanup::Done` + `TreeExit::ZombiesOnly`) on turn and close, logging `OMP_EARLY_EXIT`. Missing `omp` logs `SKIPPED_NO_RUNTIME`.

No live provider, credential or external network call is made. The loopback server binds `127.0.0.1` only; refusal-state runtime drift is injected by the test wrapper around the installed real omp binary (see `crates/agents-hub-loopback/tests/omp_real.rs` for the exact eight states and the two RPC-response fault injections). This retires the 002 D16 waiver for real omp positive turn and refusal matrix coverage. Early-exit reclaim I-000010 remains closed by the verified early-exit test above; it preserves the original launch refusal and records a clean reclaim proof rather than `RECLAIM_UNVERIFIED`.
