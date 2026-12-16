# mind-viewer PureReasoning prototype

Minimal Native Shell consumer of the `agents-hub` NSHM contract. `App.tsx` only mounts the app; the consumer-owned flow is `src/pure-reasoning.tsx`.

## Run

```sh
cd examples/mind-viewer-pure-reasoning
nsh check
nsh test --release
```

The app pins `agents-hub-nshm` by path with the `acp`, `codex` and `fixture` features.

## Contract

`openPureReasoning()` opens `AgentsHub`, discovers opaque runtime handles and opens a `pure_reasoning` session. `turnPureReasoning()` submits consent, a JSON-object prompt and an output schema while collecting frames. The kernel performs `attest()` and the prelude before any prompt reaches a driver; the app does not reconstruct session state, tools or history.

The tests cover:

- discovered ACP and native runtimes refusing PureReasoning with `UNSUPPORTED`, with the observed entries logged;
- all eight scripted attestation refusals preserving zero prompt count and emitting no frames;
- matching scripted attestation emitting the prompt once and ending `end_turn`.

The PureReasoning pass path uses the in-process scripted session. Neither real driver proves the zero-tool seal or destination attestation. No live provider, credential or model call is made.
