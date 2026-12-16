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
- the installed `omp --mode rpc` driver through real discovery and NSHM session launch, without a provider call. The sealed synthetic model is intentionally unavailable: the test observes the real launch/refusal and retained reclaim failure rather than treating a scripted fixture as real-runtime success. Missing `omp` logs `SKIPPED_NO_RUNTIME`.

No live provider, credential or model call is made. A real omp positive turn requires a locally available consent-bound model and is not claimed by the synthetic refusal path.
