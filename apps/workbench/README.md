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

`nsh.json` enables `agents-hub-nshm` features `acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `pi-rpc` and `fixture`, with the minimal capabilities above, and declares `locales: ["en", "zh-CN"]`.

## Localization

`locales/en.yml` and `locales/zh-CN.yml` (`_version: 1`) provide the English and Simplified Chinese dictionaries; `nsh check` generates typed `t()` keys in `.nsh/types/nsh/translations.d.ts`. The header exposes `id:language-en` and `id:language-zh-CN` toggles that call `setLocale` reactively while keeping every `testID` and protocol literal (`agentic`, `pure_reasoning`, `one_shot`, `none`, `allowAll`, `denyAll`, `UNSUPPORTED`, `ReclaimProofView`, `TurnOutcomeView`, `ProbeView`, etc.) untranslated. `RefusalCode`, `readonly_reason` and `AdaptationReason` values map to localized human copy; English copy stays byte-identical to the previous interface.

## What the UI covers

- **Discovery panel**: auto-discovers on launch; Refresh re-runs discovery; renders all four buckets (`runtimes`, `notInstalled`, `untrusted`, `probeFailed`) with canonical entry names, opaque handle prefixes (`rt_xxxxxxxx…`), and per-entry adaptation tags (full reason copy in the tag's `!` tooltip and the selected inspector panel). Rows are deduplicated and aggregated by canonical entry identity: `runtimes` are deduplicated by `entry` with handles and aliases merged, and every non-verified bucket suppresses entries already verified in `runtimes` and collapses alias spellings (`kimi`, `kimi-code`, `kimicodecli`; `omp` + `oh-my-pi`; `claude` + `claude-code`) to one row with aliases rendered from `DiscoveryView.spellings` as an additive sub-line (`aliases: …`). Bucket counts and the discovery summary reflect canonical rows, non-verified buckets never show a green `Ready` tag, and the same result holds for raw duplicated and already-deduplicated `DiscoveryView` payloads.
- **Adaptation status and disabled matrix**: each discovery item and the selected runtime inspector show an adaptation tag from `DiscoveryView.adaptations` (`Ready`, `Unadapted`, `Probe failed`) with user-facing reason copy in the tag's tooltip/selected inspector panel and a compact single-row `id:adaptation-legend` of the three tags with `!` hint tooltips. Every bucket row is selectable into an inspection state that carries only the entry/spelling and adaptation facts, clears any prior runtime handle, capabilities, probe result, catalog target, frames, outcome, reclaim proof and refusals, and never autofills a loopback destination. `Ready` disables nothing. For `notInstalled`, `untrusted` and `probeFailed` inspection selections the complete Interactive Session Console card (profile selector, Open/Close Session, prompt input, Send, Cancel), the Permission mode selector, and the Provider & Model availability-gated controls are disabled; Permission mode is also disabled whenever the profile is not `agentic`. `Unadapted` disables Probe. `Probe failed` keeps Probe enabled as `Retry Probe` only for `discovery_probe_failed`; an `untrusted_file` probe failure keeps Probe disabled and never offers `Retry Probe`. A `catalogRefusal.code === "UNSUPPORTED"` disables the entire Provider & Model card (Refresh, Customize, the four destination inputs and search) and shows an `Unsupported` status tag; unavailable inspection selections show `Unavailable`. A `Ready` selection shows `Ready`.
- **Runtime inspector and probe**: capability status pills (`pureReasoning`, `agentic`, `streaming`, `cancel`, `zeroToolSeal`, `destinationAttestation`, `permissionPolicy`, `mcpInjection`, `resume`), plus Probe showing a live `ProbeView` or a structured `RefusalView` card (code and message). `agentic` derives from `streaming && cancel` and is forced off for `omp`; `permissionPolicy` is reported independently and gates the `allowAll` permission mode. The inspector's empty-capability message distinguishes a selected runtime (`Select a runtime to inspect capabilities.`) from inspection/no-runtime state (`Inspection only: no runtime handle; Probe, Open Session and the catalog follow the adaptation status.`). The default-collapsed `nsh/base` `Collapsible` (`id:capability-table-toggle` / `id:capability-table`) expands a five-column explanation table (`Capability`, `Current state`, `What ✓ enables`, `What ✗ restricts`, `Kind`) covering all nine capabilities with current `✓`/`✗` state, localized on/off copy, and `core`/`derived` kind.
- **Execution mode**: **Real (default)** uses real discovered runtimes; **Loopback / Mock (zero-cost)** allows only the built-in `fixture-scripted` runtime and local `omp` with `pure_reasoning` and a `127.0.0.1`/`localhost` loopback destination. Switching to zero-cost clears a non-local real runtime selection; selecting `omp` forces `pure_reasoning` and disables `agentic` and `one_shot`; switching from `one_shot` to loopback resets the profile to a legal choice (`pure_reasoning` for `omp`, otherwise `agentic`). Real runtimes other than local `omp` `pure_reasoning` cannot open a session or send a turn in zero-cost mode (guarded in state transitions and at Open Session/Send, with explicit copy); fixture-scripted `agentic` permission-mode demos, `fixture-scripted` `pure_reasoning`, and local `omp` + loopback helper still work, while `fixture-scripted` `one_shot` is disabled with the zero-cost guard copy. Discovery, selection, catalog, turn and probe completions use tokens/session-identity checks so stale completions cannot overwrite newer discovery, selection, open sessions, cancel outcomes or error state; selection/mode changes are ignored while opening/closing a session, `sendPrompt` is refused while closing, and `resetTarget` clears frames/outcome/reclaim/refusals.
- **Provider & Model**: populated from `hub.listModels(runtime)` with a Refresh button. The picker is two-level: a bounded `id:catalog-provider-scroll` lists providers with their model counts (`id:catalog-provider-<id>`), and selecting a provider renders only that provider's models in the bounded 320-point `id:catalog-scroll` (`id:catalog-model-<provider>-<modelId>`); choosing a provider then a model selects the destination in two clicks even for the 381-model catalog. `id:catalog-search` searches provider ids and model ids across all providers, showing matching providers with their matching models and a provider label; clearing it restores the two-level view. A persistent `id:catalog-target-summary` always shows `Selected: <provider> / <modelId> · <source>`. Provider, Model ID, API and Base URL are summarized in a compact read-only `id:catalog-destination-info` line; absent/null API and Base URL values render as `Not provided / runtime-managed` (a concrete loopback URL appears only for the loopback preset or fixture catalog). The four `consent-*` inputs render only when the catalog reports `customizable: true`, Customize is on and the selected runtime is session-capable; otherwise they are absent, the non-customizable catalog keeps `id:catalog-readonly`, and other cases keep the whole card disabled with the status tag. The selected catalog entry or loopback preset is kept separately from Customize draft overrides; the four inputs show the effective selection while Customize is on and valid. Turning Customize off, changing the model/entry, selecting a runtime, switching modes, a stale catalog completion, or a rejected Refresh discards the draft and restores the catalog entry or loopback preset. The selected model row renders a `✓` marker (`id:catalog-model-selected-<provider>-<modelId>`) plus selected style; duplicate provider/model ids and duplicate frame/string entries use collision-free `<Each>` keys. `validateDestination` rejects non-loopback destinations in loopback mode for non-fixture runtimes and non-http(s)/invalid URLs elsewhere; invalid Customize drafts show `id:customize-error` and block Open Session/Send with `INVALID_INPUT`.
- **Permission mode demo**: `none`, `allowAll` and `denyAll` map to the closed `ContractView.permissionMode` input for `agentic` sessions (`none` omits the field and the kernel applies `DenyAll`). `allowAll` accepts every permission request the driver routes and is enabled only when `hub.capabilities(runtime).permissionPolicy` is `true` and the profile is `agentic`; unmanaged drivers keep `denyAll` agentic turns. The UI labels this in the `!` hint and disabled-control tooltips and shows the selected adaptation copy in the Runtime Inspector.
- **Interactive session console**: profile selector (`agentic` / `pure_reasoning` / `one_shot`), Open/Close Session, prompt input, Send, Cancel during an active turn, a live frame feed inside a bounded `id:event-feed-scroll` `Scroll` (frame order preserved, capped at `MAX_FRAMES = 500` retained frames, `seq`/`kind`/detail with `hub.ack(frame.seq)` and `!disposed` guards per frame), `TurnOutcomeView` stop reason, full `ReclaimProofView` on close, and formatted localized `RefusalView` cards. The open-session badge shows the opened profile and effective permission mode (`allowAll` or `denyAll` for `agentic`), and `one_shot` turns send `outputSchema` and `deadlineMs` in the turn request.

## Fixture plans in `nsh dev` vs `nsh test`

`agents-hub-nshm`'s fixture driver consumes a script plan installed by the headless test harness. `nsh test` sets it with:

```ts
await app.fake("agents-hub", "script", ["permission"]);
```

`nsh dev` does not install headless fakes, so a `fixture-scripted` turn in `nsh dev` returns an `INTERNAL` refusal card unless a plan is installed. The tests in `workbench.test.tsx` exercise the complete fixture paths (`permission` with `allowAll`/`denyAll`, `structured-events`, `attest state`, `catalog customizable`, `catalog unsupported`) through the UI. For interactive zero-cost turns in `nsh dev`, use the loopback helper with real `omp` and `pure_reasoning`.

## Tests

`workbench.test.tsx` runs under `nsh test --release` and covers:

- all four discovery buckets, opaque handle prefixes, compact single-row three-tag legend with grouped tooltip copy, selected-panel copy, disabled-action/hint tooltips, loopback helper inline-only behavior, capability pills (`agentic ✓` with `permissionPolicy ✗`, and `agentic ✗` for `omp`), three profile selectors, and fixture `ProbeView`;
- canonical sidebar helpers and UI for raw and deduplicated `DiscoveryView` payloads (alias aggregation, verified-entry suppression, no `Ready` in non-verified buckets, canonical counts, alias sub-lines);
- whole-card disables for inspection selection, `UNSUPPORTED` catalog status tag and disabled card, untrusted Probe never shown as `Retry Probe`, and destination URL validation;
- `fixture-scripted` permission mode demo for `allowAll` (`end_turn`) and `denyAll` (`cancelled`) with the full `ReclaimProofView`, plus `allowAll` gating by the runtime `permissionPolicy` capability;
- structured streaming frames in a bounded `Scroll` with preserved order, `TurnOutcomeView`, a `PRELUDE_STATE_MISSING` refusal card, the `omp` probe `CONSENT_MISSING` refusal card when `omp` is discovered, and the 500-frame retained window;
- model catalog load and Refresh, read-only default vs. `catalog customizable` gating with draft revert paths, two-level provider/model picker with counts, global search across providers/models, bounded provider and model scrolls, persistent `Selected:` summary, read-only destination info line, Customize-only inputs, selected `✓`/style reactivity on model click and Customize overrides, duplicate provider/model and destination fixtures, a 381-model multi-provider catalog fixture, and clicking a second discovered model;
- `readonlyReason` copy, `catalog unsupported` full-card disables with unchanged pills, loopback defaults and fixture-scripted `pure_reasoning` flow, catalog destination mapping and null display, zero-cost blocking, alias spelling mapping and bucket-row inspection states;
- capability explanation `Collapsible` collapsed by default, expansion, nine rows with state/on/off copy, and `capabilityTableRows` metadata;
- deferred-promise race/state tests for stale discovery, discovery during opening, `sendPrompt` during closing, stale `loadCatalog` against a newer selection or open session, stale `cancelTurn` rejection, selection/mode guards during open/close transitions, `resetTarget` state clearing, `one_shot` loopback profile reset, `notInstalled` loopback no-autofill, and Customize URL validation;
- locale switching `en -> zh-CN -> en` with localized headings, `readonly_reason`, `AdaptationReason` and `RefusalCode` copy while testIDs and protocol literals stay unchanged.
