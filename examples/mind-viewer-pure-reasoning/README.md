# mind-viewer PureReasoning prototype

This Native Shell example shows a minimal consumer of the `agents-hub` PureReasoning
contract. `App.tsx` mounts a small interactive screen that runs the consent flow
against the local `fixture-scripted` runtime or an `omp-loopback` loopback server,
and `src/pure-reasoning.tsx` implements the consumer flow helpers.

## Run

```sh
cd examples/mind-viewer-pure-reasoning
nsh check
nsh test
```

CI (`.github/workflows/ci.yml`) runs `nsh check` and `nsh test` for this example.
Run `nsh test` locally to execute the test suite (or `nsh test --release` for a
release-mode run). Use `nsh run` to open the interactive screen: **Run fixture
turn** opens a `pure_reasoning` session on `fixture-scripted`, probes its binding,
sends one prompt with the selected consent (`scriptedConsent` matches, while
`syntheticConsent` exercises a `DESTINATION_CHANGED` refusal), and closes with
the kernel reclaim proof. **Run loopback turn** uses `loopbackConsent()` against
the `omp-loopback` runtime when the loopback launcher environment is present.

The `nsh.json` manifest declares `agents-hub-nshm` by local path with `all-drivers`
and uses the non-published `agents-hub-dev` module for scripted test runtimes. Its
only filesystem grant is `${dataDir}`. NSHM owns session state and driver launches.

## Contract

`openPureReasoning(hub, runtime, cwd?)` opens a `pure_reasoning` session on a runtime
handle that `hub` discovered. It accepts an optional `cwd` override and returns
`{ hub, session }`.

`turnPureReasoning(session, prompt, onFrame, consent?)` submits a `pure_reasoning`
turn with your consent destination, prompt, and a fixed `{ type: "object" }` output
schema while streaming frames to `onFrame`. It uses `syntheticConsent` when you omit
`consent`. The prompt accepts any non-blank plain text, not only a JSON-object prompt.
The kernel rejects an empty or whitespace-only prompt with `INVALID_INPUT`. The app
never reconstructs session state, tools, or history.

`pureRefusal(error)` parses a thrown value with `AgentsHub.parseRefusal(error)` and
rethrows errors that are not kernel refusals.

## Tests

`pure-reasoning.test.tsx` runs with `nsh test` (or `nsh test --release`) and covers:

- discovered runtimes without a PureReasoning binding refusing `pure_reasoning` with `UNSUPPORTED`.
- the scripted fixture's eight prelude refusals and one matching sealed turn. This is engine-thread fixture coverage, not acceptance of a real `omp` binary.
- an installed `omp --mode rpc` positive loopback turn and the eight refusal states.
- an installed `omp` early-exit path when its models schema rejects the consent API. The runtime exits before the RPC `ready` frame, and the test asserts `PROTOCOL_ERROR` with zero frames plus a clean reclaim proof, logging `OMP_EARLY_EXIT`. When `omp` is absent, it logs `SKIPPED_NO_RUNTIME`.

### Running the loopback matrix

To exercise the real `omp` positive and refusal matrix together, run the launcher
test in `crates/agents-hub-loopback/tests/omp_real.rs`. The test binary is
`omp_real` with Cargo feature `real-binaries`:

```sh
cargo test -p agents-hub-loopback --features real-binaries --test omp_real \
  real_mind_viewer_nsh_loopback_matrix_uses_private_home
```

The launcher test `real_mind_viewer_nsh_loopback_matrix_uses_private_home` is gated to
macOS because it confines `omp` network access with `/usr/bin/sandbox-exec`. It builds
a private `0700` `HOME` and matching XDG and temporary directories, installs a
test-only wrapper executable named `omp` in that private `HOME/bin`, sets
`AGENTS_HUB_LOOPBACK_BASE_URL`, `AGENTS_HUB_LOOPBACK_MODEL`, and
`AGENTS_HUB_LOOPBACK_PROGRAM`, and runs `nsh test --release` inside that environment.
It asserts the positive text frame and all eight zero-frame refusal states, and it
runs Cargo offline.

Without the wrapper or private-`HOME` launcher, running `nsh test --release` directly
cannot reproduce the seven wrapper-driven refusal states. Production sealed launch
accepts those preludes, so the wrapper is what injects the mismatch. Without the
loopback hook, the test logs `OMP_LOOPBACK SKIPPED_NO_LOOPBACK_HOOK`. When `omp` is
missing, it logs `OMP_LOOPBACK SKIPPED_NO_RUNTIME classification=NOT_INSTALLED`.

The loopback server binds `127.0.0.1` only, and the launcher runs Cargo offline. No
live provider, credential, or external network call is made. See
`crates/agents-hub-loopback/tests/omp_real.rs` for the eight case names, the
wrapper-drift injection, and the two RPC-response fault injections.
