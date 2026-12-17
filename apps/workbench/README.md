# agents-hub desktop acceptance workbench

Interactive Native Shell 0.10 desktop workbench for the `agents-hub` opaque runtime boundary. It discovers runtimes, inspects negotiated capabilities, probes runtimes, and runs interactive Agentic and PureReasoning sessions with live streaming frames, structured refusals, and full reclaim proofs.

## Run

```sh
cd apps/workbench
nsh check
nsh test --release
nsh dev
```

`nsh dev` launches the native macOS host with hot reload.

## Zero-cost loopback helper

`scripts/loopback-server.ts` is a standalone `127.0.0.1`-only SSE helper that speaks the deterministic OpenAI/Anthropic frames used by `crates/agents-hub-loopback`. It is not linked into any crate.

```sh
cd apps/workbench
bun scripts/loopback-server.ts
# LOOPBACK_READY http://127.0.0.1:43117/v1 model=synthetic-model
```

In the workbench, choose **Loopback / Mock (zero-cost)**, select the real `omp` runtime, choose `pure_reasoning`, and keep the pre-filled consent (`provider=loopback`, `modelId=synthetic-model`, `api=openai-completions`, `baseUrl=http://127.0.0.1:43117/v1`). The Provider & Model catalog may show the runtime's configured models, but loopback prefill stays active unless you explicitly choose another entry. No credentials or external network calls are used.

The app grants only `${dataDir}` filesystem writes and the optional `AGENTS_HUB_LOOPBACK_BASE_URL` and `AGENTS_HUB_LOOPBACK_MODEL` environment variables. When those variables are set, the workbench pre-fills the loopback base URL and model from them.

## Manifest

`nsh.json` enables `agents-hub-nshm` features `acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `pi-rpc` and `fixture`, with the minimal capabilities above.

## What the UI covers

- **Discovery panel**: auto-discovers on launch; Refresh re-runs discovery; renders all five buckets (`runtimes`, `detected`, `notInstalled`, `untrusted`, `probeFailed`) with entry names, opaque handle prefixes (`rt_xxxxxxxx…`), and per-entry adaptation tags with reason copy.
- **Adaptation status**: each discovery item and the selected runtime inspector show an adaptation tag from `DiscoveryView.adaptations` (`Ready`, `Partial`, `Unadapted`, `Detection-only`, `Model server`, `Probe failed`) with a user-facing reason copy and an `id:adaptation-legend` legend. `Partial` runtimes stay runnable for no-policy turns, while `Unadapted`/`Detection-only`/`Model server`/`Probe failed` disable Probe (except retry for failed probes), Open Session and the model catalog.
- **Runtime inspector and probe**: capability status pills (`pureReasoning`, `agentic`, `streaming`, `cancel`, `zeroToolSeal`, `destinationAttestation`, `permissionPolicy`, `mcpInjection`, `resume`), plus Probe showing a live `ProbeView` or a structured `RefusalView` card (code and message). `agentic` derives from `streaming && cancel`; `permissionPolicy` is reported independently.
- **Execution mode**: **Real (default)** uses real discovered runtimes; **Loopback / Mock (zero-cost)** uses the built-in `fixture-scripted` runtime and pre-fills loopback consent for real `omp` testing.
- **Provider & Model**: populated from `hub.listModels(runtime)` with a Refresh button. Provider, Model ID, API and Base URL are read-only by default and bound into `DestinationView` consent for `pure_reasoning` session opens. Customize and the four inputs are enabled only when the catalog reports `customizable: true`; otherwise the panel shows `Read-only: <readonlyReason>`. A catalog refusal shows a structured card, or the explicit `UNSUPPORTED` copy for runtimes without a headless catalog (Customize stays disabled and capability pills are unchanged). Selecting a catalog model updates the consent destination in both real and loopback flows.
- **Permission policy demo**: `none`, `allowOnce` and `denyAll` are passed as a JS policy callback for `agentic` sessions. `nsh-core` 0.10 refuses JS permission callbacks on real drivers with `UNSUPPORTED`; only `fixture-scripted` (Ready) routes the callback, so the policy selector permits only `none` for partial real drivers while no-policy agentic turns still run with DenyAll. The UI labels this explicitly.
- **Interactive session console**: profile selector (`agentic` / `pure_reasoning`), Open/Close Session, prompt input, Send, Cancel during an active turn, a live frame feed (`seq`, `kind` and detail, with `hub.ack(frame.seq)` per frame), `TurnOutcomeView` stop reason, full `ReclaimProofView` on close, and formatted `RefusalView` cards.

## Fixture plans in `nsh dev` vs `nsh test`

`agents-hub-nshm`'s fixture driver consumes a script plan installed by the headless test harness. `nsh test` sets it with:

```ts
await app.fake("agents-hub", "script", ["permission"]);
```

`nsh dev` does not install headless fakes, so a `fixture-scripted` turn in `nsh dev` returns an `INTERNAL` refusal card unless a plan is installed. The smoke tests in `workbench.test.tsx` exercise the complete fixture paths (`permission` with `allowOnce`/`denyAll`, `structured-events`, `attest state`) through the UI. For interactive zero-cost turns in `nsh dev`, use the loopback helper with real `omp` and `pure_reasoning`.

## Tests

`workbench.test.tsx` is a smoke test run by `nsh test --release`:

- all five discovery buckets, opaque handle prefixes, six adaptation tags/legend with disabled-copy mapping, capability pills (`agentic ✓` with `permissionPolicy ✗`), and fixture `ProbeView`;
- `fixture-scripted` permission callback demo for `allowOnce` (`end_turn`) and `denyAll` (`cancelled`) with the full `ReclaimProofView`;
- structured streaming frames, `TurnOutcomeView`, a `PRELUDE_STATE_MISSING` refusal card, and the `omp` probe `CONSENT_MISSING` refusal card when `omp` is discovered;
- model catalog load and Refresh, read-only default vs. `catalog customizable` gating, `readonlyReason` copy, `catalog unsupported` copy with disabled Customize and unchanged pills, loopback defaults and fixture-scripted pure_reasoning flow, and catalog destination mapping.
