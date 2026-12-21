# mind-viewer PureReasoning prototype

Minimal Native Shell consumer of the `agents-hub` NSHM contract. `App.tsx` only mounts the app; the consumer-owned flow is `src/pure-reasoning.tsx`.

## Run

```sh
cd examples/mind-viewer-pure-reasoning
nsh check
nsh test --release
```

The app pins `agents-hub-nshm` by path with `all-drivers` and uses the non-published `agents-hub-dev` module for scripted test runtimes. Its only filesystem grant is its own data directory; NSHM owns session state and driver launches.

## Contract

`openPureReasoning(hub, runtime, cwd?)` accepts the `AgentsHub` that discovered the opaque runtime handle, opens a `pure_reasoning` session on it with an optional `cwd` contract override, and returns `{ hub, session }`. `turnPureReasoning()` submits consent, a JSON-object prompt and an output schema while collecting structured frames. The app never reconstructs session state, tools or history.

The tests cover:

- discovered ACP and native runtimes refusing PureReasoning with `UNSUPPORTED`, with observed entries logged;
- the scripted engine-thread fixture's eight prelude refusals and matching turn (kept as engine-thread-only coverage; not real omp acceptance);
- the installed `omp --mode rpc` loopback matrix through real discovery, sealed launch, the consent-bound `models.yml` catalog, RPC protocol-2 negotiation and prelude attestation. With `AGENTS_HUB_LOOPBACK_BASE_URL`, `AGENTS_HUB_LOOPBACK_MODEL`, and the dev-only `AGENTS_HUB_LOOPBACK_PROGRAM` set (the `loopbackConsent()` hook plus wrapper executable path) **and** the loopback test runtime wrapper installed as `omp` in the private `HOME/bin`, one positive sealed turn emits the loopback text frame, and all eight refusal states refuse with zero frames while reclaiming cleanly on close. The seven wrapper-driven refusal states require that wrapper because production sealed launch otherwise accepts the prelude; the loopback Rust crate's `real-binaries` launcher test (`real_mind_viewer_nsh_loopback_matrix_uses_private_home`) starts the loopback server, prepares a private 0700 HOME/XDG/TMPDIR with the compiled test-only wrapper and build-cache hints, sets the three dev loopback variables, runs `nsh test --release`, and asserts all positive/refusal markers and loopback captures. Without the hook the test logs `OMP_LOOPBACK SKIPPED_NO_LOOPBACK_HOOK`; missing `omp` logs `OMP_LOOPBACK SKIPPED_NO_RUNTIME classification=NOT_INSTALLED`.
- the installed `omp` early-exit launch path: a consent API rejected by omp's models schema makes the runtime exit before the RPC `ready` frame. The test asserts the original `PROTOCOL_ERROR` refusal with zero frames and verified clean reclaim (`Cleanup::Done` + `TreeExit::Gone`/`TreeExit::ZombiesOnly`, either clean tree-exit state) on turn and close, logging `OMP_EARLY_EXIT`. Missing `omp` logs `SKIPPED_NO_RUNTIME`.

Running `nsh test --release` directly against host `omp` with the hook variables but without the wrapper/private-HOME launcher will not reproduce the seven wrapper-injected refusal states; use the launcher test or provision the equivalent wrapper and set `AGENTS_HUB_LOOPBACK_PROGRAM` to its executable path. No live provider, credential or external network call is made: the loopback server binds `127.0.0.1` only, the test wrapper confines omp to localhost via macOS `sandbox-exec`, and the launcher runs cargo offline with cached toolchain hints. See `crates/agents-hub-loopback/tests/omp_real.rs` for the exact eight states, the wrapper-drift injection, and the two RPC-response fault injections. This covers the real omp positive turn and refusal matrix in the launcher and loopback crate tests. The early-exit test above preserves the original launch refusal and records a clean reclaim proof rather than `RECLAIM_UNVERIFIED`.
