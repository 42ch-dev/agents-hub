# agents-hub desktop acceptance workbench

Interactive Native Shell 0.10 desktop workbench for the `agents-hub` opaque runtime boundary. It discovers runtimes, inspects negotiated capabilities, probes runtimes, and runs interactive Agentic, PureReasoning and OneShot sessions with live streaming frames, structured refusals, and full reclaim proofs.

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

- **Discovery panel**: auto-discovers on launch; Refresh re-runs discovery; renders all four buckets (`runtimes`, `notInstalled`, `untrusted`, `probeFailed`) with entry names, opaque handle prefixes (`rt_xxxxxxxx…`), and per-entry adaptation tags (full reason copy in the tag's `!` tooltip and the selected inspector panel). Bucket rows stay in their original spelling and order; `DiscoveryView.spellings` maps every command/alias spelling to its manifest entry (for example alias `claude-code` to `claude`), and the UI resolves that mapping before looking up `DiscoveryView.adaptations` (unknown spelling falls back to the exact entry).
- **Adaptation status**: each discovery item and the selected runtime inspector show an adaptation tag from `DiscoveryView.adaptations` (`Ready`, `Unadapted`, `Probe failed`) with the user-facing reason copy in the tag's tooltip/selected inspector panel and a compact single-row `id:adaptation-legend` of the three tags with `!` hint tooltips. Every bucket row is selectable into an inspection state that carries only the entry/spelling and adaptation facts, clears any prior runtime handle, capabilities, probe result and catalog target, and disables Probe, Open Session, Provider & Model Refresh and session controls according to `adaptationControls`. `Probe failed` keeps Probe enabled as a `Retry Probe` that refreshes discovery instead of fabricating a handle.
- **Runtime inspector and probe**: capability status pills (`pureReasoning`, `agentic`, `streaming`, `cancel`, `zeroToolSeal`, `destinationAttestation`, `permissionPolicy`, `mcpInjection`, `resume`), plus Probe showing a live `ProbeView` or a structured `RefusalView` card (code and message). `agentic` derives from `streaming && cancel`; `permissionPolicy` is reported independently and gates the `allowAll` permission mode.
- **Execution mode**: **Real (default)** uses real discovered runtimes; **Loopback / Mock (zero-cost)** allows only the built-in `fixture-scripted` runtime and local `omp` with `pure_reasoning` and a `127.0.0.1`/`localhost` loopback destination. Switching to zero-cost clears a non-local real runtime selection; selecting `omp` forces `pure_reasoning` and disables `agentic` and `one_shot`. Real runtimes other than local `omp` `pure_reasoning` cannot open a session or send a turn in zero-cost mode (guarded in state transitions and at Open Session/Send, with explicit copy); fixture-scripted `agentic` permission-mode demos, `fixture-scripted` `pure_reasoning`, and local `omp` + loopback helper still work, while `fixture-scripted` `one_shot` is disabled with the zero-cost guard copy. Real `agentic` and `one_shot` sessions require switching to **Real (default)**. The Execution Mode and Permission mode notes live in compact `!` hint tooltips and disabled-action tooltips; Loopback helper defaults render inline only in Loopback/Mock mode and appear in the Execution Mode tooltip in Real mode.
- **Provider & Model**: populated from `hub.listModels(runtime)` with a Refresh button. The selected catalog entry or loopback preset is kept separately from Customize draft overrides; the four inputs show the effective selection while Customize is on and valid. Turning Customize off, changing the model/entry, selecting a runtime, switching modes, or a rejected Refresh discards the draft and restores the catalog entry or loopback preset. Provider, Model ID, API and Base URL are read-only by default; absent/null API and Base URL values render as `Not provided / runtime-managed` (a concrete loopback URL appears only for the loopback preset or fixture catalog). Customize and the four inputs are enabled only when the catalog reports `customizable: true`; otherwise the panel shows `Read-only: <readonlyReason>`. A catalog refusal shows a structured card, or the explicit `UNSUPPORTED` copy for runtimes without a headless catalog (Customize stays disabled and capability pills are unchanged). Selecting a catalog entry only updates the destination passed as `TurnRequestView.consent` when a `pure_reasoning` turn is sent later; `openSession` receives a `ContractView` with `profile`, optional `permissionMode`, `cwd`, `timeoutMs` and `model`, so selecting a catalog does not configure a generic `agentic` session.
- **Permission mode demo**: `none`, `allowAll` and `denyAll` map to the closed `ContractView.permissionMode` input for `agentic` sessions (`none` omits the field and the kernel applies `DenyAll`). `allowAll` accepts every permission request the driver routes and is enabled only when `hub.capabilities(runtime).permissionPolicy` is `true`; unmanaged drivers keep `denyAll` agentic turns. The UI labels this in the `!` hint and disabled-control tooltips and shows the selected adaptation copy in the Runtime Inspector.
- **Interactive session console**: profile selector (`agentic` / `pure_reasoning` / `one_shot`), Open/Close Session, prompt input, Send, Cancel during an active turn, a live frame feed (`seq`, `kind` and detail, with `hub.ack(frame.seq)` per frame), `TurnOutcomeView` stop reason, full `ReclaimProofView` on close, and formatted `RefusalView` cards. The open-session badge shows the opened profile and effective permission mode (`allowAll` or `denyAll` for `agentic`), and `one_shot` turns send `outputSchema` and `deadlineMs` in the turn request.

## Fixture plans in `nsh dev` vs `nsh test`

`agents-hub-nshm`'s fixture driver consumes a script plan installed by the headless test harness. `nsh test` sets it with:

```ts
await app.fake("agents-hub", "script", ["permission"]);
```

`nsh dev` does not install headless fakes, so a `fixture-scripted` turn in `nsh dev` returns an `INTERNAL` refusal card unless a plan is installed. The smoke tests in `workbench.test.tsx` exercise the complete fixture paths (`permission` with `allowAll`/`denyAll`, `structured-events`, `attest state`) through the UI. For interactive zero-cost turns in `nsh dev`, use the loopback helper with real `omp` and `pure_reasoning`.

## Tests

`workbench.test.tsx` is a smoke test run by `nsh test --release`:

- all four discovery buckets, opaque handle prefixes, compact single-row three-tag legend with grouped tooltip copy, selected-panel copy, disabled-action/hint tooltips, loopback helper inline-only behavior, capability pills (`agentic ✓` with `permissionPolicy ✗`), three profile selectors, and fixture `ProbeView`;
- `fixture-scripted` permission mode demo for `allowAll` (`end_turn`) and `denyAll` (`cancelled`) with the full `ReclaimProofView`, plus `allowAll` gating by the runtime `permissionPolicy` capability;
- structured streaming frames, `TurnOutcomeView`, a `PRELUDE_STATE_MISSING` refusal card, and the `omp` probe `CONSENT_MISSING` refusal card when `omp` is discovered;
- model catalog load and Refresh, read-only default vs. `catalog customizable` gating with draft revert paths, `readonlyReason` copy, `catalog unsupported` copy with disabled Customize and unchanged pills, loopback defaults and fixture-scripted pure_reasoning flow, catalog destination mapping and null display, zero-cost blocking, alias spelling mapping and bucket-row inspection states.
