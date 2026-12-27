# agents-hub desktop acceptance workbench

This Native Shell 0.11 desktop app exercises the `agents-hub` opaque runtime boundary.
It discovers runtimes, inspects profile bindings, probes runtimes, and runs Agentic,
PureReasoning, and Structured Schema Shot sessions with streaming frames, structured
refusals, and reclaim proofs.

## Run

```sh
cd apps/workbench
nsh check
nsh test            # CI runs this debug suite
nsh test --release  # optional local release run
nsh dev
```

CI runs the debug `nsh test` suite; locally you can run `nsh test --release` to use
the release profile. `nsh dev` launches the native desktop host with hot reload on
macOS and Linux.

## Design and theme

The repository-root `DESIGN.md` (Light) and `DESIGN.dark.md` (Dark) files define the
shared token contract. `nsh.json` mirrors both palettes under `theme.cssVars`.
Components read tokens through `token()` in `src/theme/tokens.ts` instead of raw hex
literals in `src/components/**` or `src/theme/**`. The header buttons
`id:theme-light` and `id:theme-dark` call `setColorScheme()` so every panel repaints.

`design/prototype-r3.html` and its derived `design/design-fixture.json` are the design
source. From the repository root, run
`node apps/workbench/scripts/derive-design-fixture.mjs --check` to check for drift.

## Loopback helper and zero-cost mode

`scripts/loopback-server.ts` is a standalone `127.0.0.1`-only SSE helper. It speaks
the deterministic OpenAI and Anthropic frames used by `crates/agents-hub-loopback` and
is not linked into any crate.

```sh
cd apps/workbench
bun scripts/loopback-server.ts
# LOOPBACK_READY http://127.0.0.1:43117/v1 model=synthetic-model
```

To run a local turn against the helper:

1. Start the helper and open the workbench.
2. Choose **Loopback / Mock (zero-cost)** and select the `omp-loopback` development
   runtime. The workbench registers this runtime when `AGENTS_HUB_LOOPBACK_PROGRAM`
   is set.
3. Choose `pure_reasoning` and keep the pre-filled consent values
   (`provider=loopback`, `modelId=synthetic-model`, `api=openai-completions`,
   `baseUrl=http://127.0.0.1:43117/v1`).

The catalog may list other models, but the loopback prefill stays active unless you
choose another entry. This flow makes no external network calls and uses no
credentials.

The app grants only `${dataDir}` filesystem writes and three optional environment
variables. `AGENTS_HUB_LOOPBACK_BASE_URL` and `AGENTS_HUB_LOOPBACK_MODEL` prefill the
loopback destination. `AGENTS_HUB_LOOPBACK_PROGRAM` points to the loopback wrapper
executable so `DevAgentsHub` can register `omp-loopback` through the extra-runtime
path.

## Manifest and backend selection

`nsh.json` enables `all-drivers` on `agents-hub-nshm` and declares
`locales: ["en", "zh-CN"]`. It also depends on the non-published `agents-hub-dev`
crate (`publish = false`), which bundles `DevAgentsHub`, `DevSession`, and the
scripted development fixtures into every Workbench build.

At runtime, the store opens sessions through the published `agents-hub-nshm`
`AgentsHub.open(...)` boundary by default. It selects `DevAgentsHub.open(...)` only
when `appInfo().development` is `true` or `host.params.devBackend` is `true`.

`omp-structured-shot` drives the headless `omp` StructuredShot profile. It reports
`outputSchema` as `Supported` and model selection as supported, backed by
deterministic fixture tests and single-host `omp 19.8.14` live evidence (no
Experimental label remains). Codex `listModels` reads real
provider IDs through `modelProvider/list` and paginated `model/list`, with a `-32601`
fallback to `config/read`. The workbench forwards the selected catalog provider and
model without inventing a synthetic `codex` provider.

In **Real (default)** mode, opening an `agentic` or `structured_shot` session forwards
the effective `model` (`contract.model = { provider?, modelId }`, from catalog
selection or manual override via `effectiveConsent()`) when the matched binding's
`ProfileBindingView.supportsModelSelection` is `true` and `effectiveConsent().modelId`
is non-blank. `provider` is included only when `ProfileBindingView.supportsModelProvider`
is `true`, any loaded catalog has at least one surviving `kind: "real"` provider
row (so a loaded `host_managed`-only catalog omits it), and the trimmed effective
provider is non-blank and not the `"host_managed"` sentinel. Workbench forwarding is
independent of `customizable`, `catalogAvailable`/`catalogTier`, and `catalogRefusal`,
and does not require catalog membership: a read-only `catalog` or `default_only`
catalog with real providers can supply `provider`, and with no loaded catalog (absent,
`session_advertised`/`unavailable`, or refused) Workbench forwards typed provider ids
(including unknown ids or `harnessId` when typed) for kernel/driver adjudication.
Kernel admission requires `supports_model_provider` and a `safe_catalog_name`-valid
provider id rather than catalog membership; pass a real provider id when you have one
and never pass the `"host_managed"` sentinel. If any of the provider conditions
fails (`supportsModelProvider` is `false`, a loaded catalog has no surviving
`kind: "real"` provider row, or the trimmed provider is blank or `"host_managed"`),
only `modelId` is sent. Manual `modelId` overrides are decoupled from catalog customization
and do not depend on `ModelCatalogView.customizable` or `catalogAvailable`. Until you
select or type a model ID, the model stays unset so the runtime default applies, and
`loadCatalog()` does not silently pick catalog entry #0. StructuredShot sessions pass
`timeoutMs: 30_000`, and turns have no separate request-level deadline field.

## How the UI works

### Profile filter and sidebar

The `id:profile-selector` control filters the sidebar by `All`, `Agentic`,
`Structured Schema Shot`, or `Pure Reasoning` through buttons named
`id:profile-filter-<filter>`. In `All`, `runtimeProfileGroups` lists each discovered
runtime once under its first declared profile. A specific profile tab shows only
runtimes whose `AdaptationView.supportedProfiles` includes that profile. Selecting a
filter calls `store.setProfileFilter(next)` without changing the Console session
profile or the model catalog.

### Discovery and adaptation states

Discovery runs on launch, and Refresh runs it again. `Runtimes` starts expanded with
canonical entry names, `rt_` handle prefixes, and adaptation tags. `Not installed`
starts collapsed under `id:bucket-notInstalled-toggle`. The sidebar merges `untrusted`
and `probeFailed` rows into one conditional `Needs attention` group
(`id:bucket-attention`) that appears only when matching rows exist. Each attention row
shows a localized cause and next action, and Retry re-runs discovery.

`DiscoveryView.adaptations` supplies the `Ready`, `Unadapted`, and `Probe failed` tags
and the three-item legend `id:adaptation-legend`. Selecting an unverified row clears
any prior runtime handle, session results, catalog target, and loopback autofill.

- `Ready` keeps all controls available, but individual capabilities still follow
  their reported support levels.
- `Unadapted` disables Probe.
- `Probe failed` offers `Retry Probe` for `discovery_probe_failed` and keeps Probe
  disabled for `untrusted_file`.
- `notInstalled` and `Needs attention` selections disable the Interactive Session
  Console card and the Permission mode selector.
- The Permission mode selector is also disabled outside the `agentic` profile.
- When `catalogAvailable` is `false` with `catalogTier === "default_only"`, the card
  still loads its catalog and keeps Refresh, search, and the provider/model picker
  enabled (Customize toggle still requires `customizable === true`), and
  `consent-provider` follows `destinationFieldEditable("provider")` (see below).
  Only `session_advertised` or `unavailable` (`catalogAvailable: false` outside
  `default_only`) or a real `listModels` refusal with code `UNSUPPORTED`
  (`catalogRefusal.code` `"UNSUPPORTED"`) disable the catalog browsing controls in
  the Provider and Model card (Refresh, Customize toggle, search, and
  provider/model picker). Skipped `session_advertised` and `unavailable` tiers do
  not set `catalogRefusal`: they show `Session-advertised` or `Unavailable` in the
  amber tier tone, whereas only a real `listModels` refusal shows the red
  `Unsupported` or `Refused` badge. Because no catalog is loaded in those states,
  `consent-provider` stays editable whenever
  `destinationFieldEditable("provider")` is true (`supportsModelProvider` true),
  while `effectiveProviderOverride` still omits `provider` from `contract.model`
  when the typed value is blank or `"host_managed"`. Supported manual
  `consent-modelId` input remains editable per binding
  (`destinationFieldEditable("modelId")`) in Real mode.

### Runtime inspector and probe

The Inspector resolves a binding row via `bindingForProfile` for the Inspector
profile: an explicitly selected binding is used only when it is among the
profile's binding candidates (a non-null selected binding not among them resolves
to no row), and the default candidate (the first `ready` candidate or the first
candidate overall) applies only when no binding is selected. When a row resolves,
it calls `hub.inspectProfileBinding(runtime, binding, profile)` with that row's
binding; it falls back to `hub.inspectProfile(runtime, profile)` only when no row
resolves (the profile has no binding candidates, or a non-null selected binding
is not among them). It also reads
`AdaptationView.profileBindings` for the selected binding and profile. It renders
per-profile capability rows from `capabilities` and `support` plus the profile-scoped
`pureReasoningSupport` or `structuredShotSupport` metadata. You can still inspect an
`unadapted` binding on a multi-binding host through the binding selector without
losing `supportedProfiles`.

- Agentic shows `streaming`, `cancel`, `permissionPolicy`, `mcpInjection`, and `resume`.
- Pure Reasoning shows `streaming`, `zeroToolSeal`, and `destinationAttestation`.
- Structured Schema Shot shows `streaming`, `cancel`, and `outputSchema`.

Inside `selected-adaptation-box` the Inspector also renders the selected entry's
catalog tier (`id:inspector-catalog-tier`, plus the localized `catalogReason` line
when present), the catalog default model (`id:inspector-default-model`, formatted as
`provider/model`, model alone, or the not-provided label when no catalog is loaded),
and session-advertised models (`id:inspector-session-models`, shown when either
`store.sessionCurrentModel()` or `store.sessionAdvertisedModels()` is non-empty).
After `openSession` succeeds, the store loads `session.advertisedModels()` and
`session.currentModel()` best-effort (refusals are ignored and stale/disposed session
results are dropped via `sessionModelsToken` and session identity checks). Both
signals are preserved across `closeSession` (whether close succeeds or refuses) and
are cleared only by `resetTarget` (host, runtime, or mode switch, including discovery
Refresh). The Inspector renders them as summary text, and Provider & Models lists
them interactively under `id:session-advertised-models` with clickable rows named
`id:session-advertised-model-<modelId>`: clicking always fills the `modelId` override.
Unless `sending()` is true, an open session whose active binding has
`supportsSetModel === true` also calls `session.setModel(...)`: `{ provider, modelId }`
when `supportsModelProvider` is true and the effective provider (model `provider`
first, then `effectiveConsent().provider`, trimmed) is non-blank and not
`"host_managed"`, otherwise `{ modelId }`. Provider-less switches are attempted live
for capability-flag bindings that accept them (`codex`, ACP); when a
`supportsModelProvider` driver refuses a provider-less `setModel` with an
`INVALID_INPUT` refusal about a required provider (for example `pi-rpc`), the click
keeps only the override and no `turnRefusal` is shown. Other `setModel` refusals are
surfaced as `turnRefusal`. This is driven by the projected capability flags rather
than driver names, so `codex` sessions with `supportsSetModel === true`
switch models too. For `supportsSetModel !== true` bindings on an open session the
advertised model buttons are disabled and only pre-session clicks fill the override.
A successful `setModel` updates the observed current model and clears `turnRefusal`.
The eight Track 2 flags (`supportsMultimodal`, `supportsSteering`,
`supportsSandboxPolicy`, `supportsInstructions`, `supportsMaxTurns`,
`supportsSessionEnv`, `supportsSetModel`, `supportsInteractiveApproval`) also render
as Supported/Unsupported rows in `id:inspector-binding-support-flags` under
`id:inspector-flag-multimodal`, `id:inspector-flag-steering`,
`id:inspector-flag-sandbox-policy`, `id:inspector-flag-instructions`,
`id:inspector-flag-max-turns`, `id:inspector-flag-session-env`,
`id:inspector-flag-set-model`, and `id:inspector-flag-interactive-approval`, and
`store.consoleBinding()` resolves the active Console binding from discovery for
Console and ModeCard gating.

Deadline enforcement belongs to the session `timeoutMs` setting and is not a
capability row. Each row shows a localized category tag and keeps technical capability
IDs in its tooltip. `unobserved` means the driver declares the capability, but the
current runtime has not confirmed it. Probe calls `hub.probeFor(runtime, profile)` and
renders a `ProbeView` or `RefusalView` card with its own profile-scoped task rows. The
collapsed `id:capability-table-toggle` expands a four-column explanation table built
by `capabilityTableRows(profile)`.

### Execution modes

**Real (default)** uses discovered runtimes. **Loopback / Mock (zero-cost)** allows the
built-in `fixture-scripted` runtime and any discovered runtime whose
`supportedProfiles` includes `pure_reasoning`. For non-fixture runtimes in loopback
mode, `LOOPBACK_PROFILE_PREFERENCE` selects and locks `pure_reasoning` with a
`127.0.0.1` or `localhost` destination. Runtimes that are neither scripted nor
`pure_reasoning`-capable cannot open a session or send a turn in zero-cost mode.

### Provider and model catalog

Provider and Models loads `hub.listModels(runtime)` independently of the active
execution profile. It calls `listModels` when `catalogAvailable` is `true` or
`catalogTier === "default_only"` (so `dsh` `default_only` loads and renders its
default destination with amber `Default model only` status and no `UNSUPPORTED`
banner/refusal, and keeps Refresh/picker enabled unless `listModels` refuses).
When `AdaptationView.catalogAvailable` is `false` on other tiers (`session_advertised`
and `unavailable`), `loadCatalog()` skips calling `listModels` (no catalog spawn),
leaves `catalogRefusal` null, and clears `catalog()`. A loaded `default_only` catalog
uses `catalogStatus()` tier warning tone (`Default model only`,
amber) and renders `catalog-tier` plus `catalog-reason` when `catalogReason` is
non-null. `ModelCatalogView` carries `providers`, `source`, `customizable`,
`readonlyReason`, `harnessId`, `defaultProvider`, `defaultModel`, and `droppedCount`.
When a catalog source is known (`ModelCatalogView.source` or
`AdaptationView.catalogSource`) and the catalog is not disabled by `UNSUPPORTED`,
`id:catalog-source` displays `catalog.sourceCustomizable`
(`Host catalog · source: <source>`) for `catalog.customizable === true` and
`catalog.source` (`Host read-only catalog · source: <source>`) for
non-customizable, unknown, or loading sources.

`id:catalog-tier` shows the localized `catalogTier` label (`catalog.tier.*`:
`catalog`, `default_only`, `session_advertised`, or `unavailable`), and
`id:catalog-reason` shows the localized `catalogReason` label (`catalog.reason.*`:
`no_recipe`, `driver_not_registered`, `source_unsupported`, `runtime_unverified`, or
`protocol_has_no_listing`) or the fallback `Unsupported` hint when `UNSUPPORTED` with
no reason. `id:catalog-status` follows this precedence from highest to lowest:

1. No selected runtime: `Unavailable` (`catalog.statusUnavailable`) in warning (amber) tone.
2. `catalogLoading() === true`: `Loading…` (`catalog.statusLoading`) in neutral tone.
3. A real `listModels` refusal (`catalogRefusal()` non-null): `Unsupported` for code
   `UNSUPPORTED` (with the `id:catalog-unsupported` notice) or `Refused`
   (`catalog.statusRefused`, with `id:catalog-refusal`) for other refusal codes, both
   in error (red) tone.
4. No refusal and tier `default_only`, `session_advertised`, or `unavailable`: the
   corresponding `catalog.tier.*` label (`Default model only`, `Session-advertised`,
   or `Unavailable`) in warning (amber) tone.
5. Otherwise: `Ready` (`catalog.statusReady`) in good (green) tone.

The `id:catalog-picker` master-detail picker has a provider rail on the left and model
rows (`id:catalog-model-<provider>-<modelId>`) on the right. `id:catalog-search`
searches provider and model IDs across all providers without discarding your committed
selection. Provider rows show `displayName (id)` (or `id`), the model count, a localized
provider-kind label (`catalog.providerKind.real` = `Real provider` or
`catalog.providerKind.host_managed` = `Host-managed`), and a default-provider note
when `isDefault` is true. `host_managed` rows come from the kernel's fixed
`ProviderView.id = "host_managed"` and are never relabelled or synthesised from
`harnessId`. Model rows show `displayName (modelId)` (or `modelId`) plus metadata lines
for `isDefault` (`catalog.defaultModel`), `contextWindow` when non-null, and
`capabilities` when non-empty. Below the picker, `id:catalog-default-destination` shows
`defaultProvider` and `defaultModel` (or the not-provided label when absent), and
`id:catalog-dropped-count` shows a sanitized omission notice when `droppedCount > 0`
(a count only; dropped values never cross NSHM).

`id:catalog-target-summary` always shows the selected target (`provider / modelId ·
source`), and `id:catalog-destination-info` shows the destination fields. `targetSource()`
chooses the source label in order: `catalog.sourceCustomize` (`Customize override`)
when `customize()` and a non-null `override()` are set, `catalog.sourceManual`
(`Manual input`) whenever `override()` is non-null with `customize()` off (so a
manual override on a loaded catalog never renders `· Catalog` or
`· Catalog (read-only)`), `catalog.sourceLoopback` in loopback mode, `catalog.sourceManual`
whenever `store.catalog()` is `null`, `catalog.sourceReadonly` (`Catalog (read-only)`)
for a non-customizable catalog, and `catalog.sourceCatalog` (`Catalog`) for a
customizable catalog otherwise.

Manual destination inputs are governed per field by
`store.destinationFieldEditable(field)`, not by `catalog()?.customizable` alone:

- For `agentic` and `structured_shot`, `consent-modelId` is editable when a verified runtime is selected, no session is open/opening/closing, `mode()` is `"real"`, and the active binding row's `supportsModelSelection` is `true`. It works with no catalog, a read-only catalog, or an `UNSUPPORTED` catalog refusal.
- For `agentic` and `structured_shot`, `consent-provider` is editable with the same runtime conditions plus `supportsModelProvider === true` on the binding row and, when a catalog is loaded, at least one surviving `kind === "real"` provider row. This is independent of `customizable`, `catalogAvailable`/`catalogTier`, and `catalogRefusal`, so read-only `codex`, `dsh` `default_only`, and absent, `session_advertised`/`unavailable`, or refused catalogs qualify; a loaded `host_managed`-only catalog does not. `effectiveProviderOverride` trims the typed value and forwards any non-blank value other than `"host_managed"` — including unknown provider ids and `harnessId` — without checking catalog membership, leaving kernel (`safe_catalog_name`, `supports_model_provider`) and driver adjudication to decide it. A blank value, `"host_managed"`, or a non-permitted binding/catalog sends `{ modelId }` without `provider` (the runtime default provider applies). Prefer a real provider id when you have one, and never pass the `"host_managed"` sentinel.
- In Real mode `pure_reasoning`, `consent-provider` and `consent-modelId` become editable when `catalog()?.customizable === true && customize()` is true (regardless of `supportsModelSelection`/`supportsModelProvider`), and `sendPrompt()` passes the effective values in `request.consent`. Loopback `pure_reasoning` stays locked.
- `consent-api` and `consent-baseUrl` still follow `inputsEditable()`, which is `catalog()?.customizable === true && customize()`.

`Catalog.tsx` renders the input rows whenever `hasEditableDestination()` or
`inputsEditable()` is true, and renders/disables each input by its own
`destinationFieldEditable` value (`editDestination` also ignores edits for fields
that are not editable). `id:catalog-customize` and `store.toggleCustomize()` still
require `catalog()?.customizable === true`. `toggleCustomize()` turning Customize
off drops only `api`/`baseUrl` drafts and preserves manual `modelId`/`provider`
overrides (turning it on leaves `override()` intact). `id:catalog-card` gets
`styles.cardDisabled` only when `catalogDisabled()` is true and
`store.hasEditableDestination()` is false, so editable manual inputs never sit
inside a dimmed card. A loaded catalog with `customizable: false` shows
`catalogReadonlyCopy(readonlyReason)` under `id:catalog-readonly` when
`readonlyReason` is non-null (mapped kernel reasons are localized and unmapped
`readonlyReason` strings pass through as returned). While
`store.hasEditableDestination()` is true, a read-only hint also renders (with
`id:catalog-readonly-override-hint` when `readonlyReason` is non-null): it uses
`catalog.readonlyOverrideHint` when `destinationFieldEditable("provider")` is
true, or the Model-ID-only variant `catalog.readonlyOverrideHintModelOnly` when
provider override is not editable (for example `supportsModelProvider` is `false`
or the loaded catalog is `host_managed`-only). The hint is hidden when
`hasEditableDestination()` is false — including while a session is open — and
reappears when destination fields become editable again. Destination drafts still
pass `validateDestination` and `customizeError()` before session open or prompt
send.

### Session model override note

In the Interactive Session Console, `id:model-override-note` renders the return of
`modelOverrideNote()` on `agentic` or `structured_shot` in Real mode when a
session-capable runtime is selected and the console is enabled. It no longer hides
when `store.catalog()` is `null`, the catalog is loading, or `catalogRefusal` is set:
it returns `console.modelOverrideUnsupported` when the active binding has
`supportsModelSelection === false`, `console.modelOverrideNone` when the effective
`modelId` is blank, and otherwise `console.modelOverride` showing `provider/modelId`
(provider included only when `effectiveProviderOverride` returns a non-null
value, matching `openSession()` forwarding, and omitted otherwise) or `modelId`.

### Permission modes and session console

For `agentic` sessions, `none`, `denyAll`, `default`, `allowAll`, and `interactive` map to
`ContractView.permissionMode`. The selector default stays `denyAll`; choosing `none`
omits the field so the kernel applies its default `DenyAll` policy, and the other
choices send `"denyAll"`, `"default"`, `"allowAll"`, or `"interactive"`. `default` is
accepted by every driver, never widens permissions, and falls back to the driver
family's default behavior (for example, ACP prefers `reject_once`, while drivers
without permission routing keep the host or SDK default). `interactive` routes
permission requests to the Workbench approval prompt through the session's
`onApproval` callback; `id:policy-interactive` is disabled unless the active
Console binding has `supportsInteractiveApproval === true`, and
`loadConsoleCapabilities` resets a stale `interactive` choice to `denyAll` when the
inspected binding lacks `supportsInteractiveApproval`. Read the
[permission mode rules](../../docs/concepts-and-security.md#permission-modes) for
driver behavior.

`allowAll` is enabled only when the Console profile is `agentic` and
`consoleCapabilities.permissionPolicy` from `hub.inspectProfile` is `true`. Switching
the Console profile through `store.setProfile(next)` reloads `consoleCapabilities`
and resets `allowAll` to `denyAll` if the new profile lacks `permissionPolicy`.

When a runtime exposes more than one binding for the active profile, the Console shows
a binding selector (`id:binding-selector`) and the Inspector and Console both follow
`store.selectedBinding()` and resolve that binding through
`hub.inspectProfileBinding(runtime, binding, profile)`. The Inspector refreshes
capabilities, support levels, `hostAuth` and the per-binding model/reasoning/tier
support flags (`id:inspector-flag-model-selection`,
`id:inspector-flag-model-provider`, `id:inspector-flag-reasoning-effort`,
`id:inspector-flag-service-tier`, and `id:inspector-active-host-auth`) on binding
switch, and Console reloads `consoleCapabilities` from the same active binding. The
Inspector also renders each binding's `hostAuth` state (`ready`, `unavailable`, or
`unobserved`); after a Probe, `ProbeResult` reports the probed `hostAuth` and the
matching binding row reflects it.

The Interactive Session Console provides a profile selector, Open and Close Session
buttons, prompt input, Send, Cancel, a frame feed, and refusal cards. Close Session
remains clickable while `sending()` is true so a stuck turn can be closed. The feed
inside `id:event-feed-scroll` preserves frame order and retains up to `MAX_FRAMES = 500`
frames; `plan` frames render a `Plan` kind label and their multiline plan text via
`frameDetail`. The console displays the `TurnOutcomeView` stop reason, the full
`ReclaimProofView` on close (fixture `RECLAIM_PROOF.cleanup` is `"done"`), and
localized `RefusalView` cards that each show the refusal's `promptDispatched`
boolean under `<testID>-prompt-dispatched`. Kernel refusals enriched by `toRefusal`
via `AgentsHub.refusalTrustReason` / `refusalRecoveryClass` / `refusalRetryable` also
render localized `TrustFailureReason` copy under `<testID>-trust-reason` (only for
`UNTRUSTED_FILE` refusals carrying a recognized `trustReason`) and localized
`RecoveryClass` guidance under `<testID>-recovery`. The
open-session badge shows the opened profile and effective permission mode, and
multi-binding sessions also show `id:session-open-binding` from
`SessionInfo.binding`. When a turn outcome includes `usage`, `id:outcome-usage` shows
the localized input and output token summary. `structured_shot` shows
`id:output-schema-input` (`store.outputSchema()`, default `{"type":"object"}`) and
sends its parsed JSON as `TurnRequestView.outputSchema` with session `timeoutMs: 30_000`;
invalid JSON is refused client-side with `INVALID_INPUT` and `promptDispatched: false`
before `session.turn` is called. `pure_reasoning` and `structured_shot` also show
`id:instructions-input` (`store.instructions()`); non-blank trimmed text is sent as
`TurnRequestView.instructions` and blank text omits it. This task-level input stays
editable while console transitions are idle and is not gated by
`supportsInstructions`, which covers only agentic `SessionOptions.instructions`. The `tool_call_update` frame
row renders its output in `id:frame-detail` alongside structured `status`, `isError`,
`exitCode`, and `diff` rows (`id:tool-update-status`, `id:tool-update-is-error`,
`id:tool-update-exit-code`, `id:tool-update-diff`) whenever those fields are non-null.
When `TurnOutcomeView.usage` reports them, `id:outcome-usage-details` also renders
`cacheReadTokens`, `cacheWriteTokens`, `reasoningTokens`, `costUsd`,
`contextWindowUsed`, and `contextWindowSize` (`id:usage-cache-read`,
`id:usage-cache-write`, `id:usage-reasoning`, `id:usage-cost`, `id:usage-context-used`,
`id:usage-context-size`).

### Interactive approvals, attachments, resume and steering

- **HITL approvals (`interactive`)**: `store` passes an `onApproval` callback to
  `Session.turn`. Each incoming `ApprovalRequestView` is stored in
  `store.pendingApproval` and rendered as `id:approval-prompt` with its `kind`,
  `title`, and optional `detail`. Every `ApprovalOptionView` renders a button
  `id:approval-option-<option.id>` that resolves the pending callback with that
  option's `ApprovalDecisionView` (`allow_once`, `allow_always`, `deny_once`,
  `deny_always`, or `cancel`). When `kind === "user_input"`, `id:approval-user-input`
  and `id:approval-user-input-submit` resolve `{ kind: "user_input", text }`.
  `store.resolveApproval` settles the callback at most once. Pending state is cleared
  (and any unresolved callback settled with `cancel` so no promise dangles) on
  decision, turn completion, turn refusal, Cancel (`cancelTurn`), Close Session
  (`closeSession`), or store disposal.
- **Multimodal attachments**: for the `agentic` profile the Console shows the
  attachment composer `id:attachment-kind` (`text`, `image_base64`, `image_path`,
  `file_ref` buttons), the matching draft inputs (`id:attachment-text`,
  `id:attachment-media-type` + `id:attachment-data`, `id:attachment-path`, and
  optional `id:attachment-mime-type`), and `id:attachment-add`. The kind buttons and
  `id:attachment-add` are disabled when `supportsMultimodal !== true` (with
  `id:multimodal-unsupported-note` shown). Added blocks render
  as removable rows with `id:attachment-remove-<index>` under `id:attachment-list`.
  `validateAttachment` (from `src/helpers/format.ts`, barrel-exported by
  `src/workbench.tsx`) is called by `addAttachment` and `sendPrompt` to reject blank
  text, path, mediaType, or base64 data (and non-base64 payloads) with an
  `INVALID_INPUT` refusal before sending. `sendPrompt` forwards non-empty `store.attachments` as
  `TurnRequestView.attachments` for `agentic` turns only; an empty list omits
  `attachments` so prompt-only request shapes stay unchanged, and non-agentic sends
  with attachments refuse client-side with `INVALID_INPUT` before `session.turn`.
- **Closed-loop resume and agentic contract controls**: after `openSession` and each
  completed turn the store reads `Session.resumeToken()`. A non-null token renders in
  `id:resume-token` with `id:resume-copy` (`Clipboard.writeText`) and one-click
  `id:resume-button` (Resume). Resume prefills `store.resumePrefill` (shown in
  `id:resume-prefill` with `id:resume-clear`), which the next `openSession` passes as
  `ContractView.resume` and consumes. Prefill clears on host/runtime change, mode
  change, profile change, or explicit Clear. For `agentic` sessions the Console also
  provides the `SandboxPolicy` selector (`id:sandbox-policy` buttons
  `id:sandbox-policy-host_default`, `id:sandbox-policy-read_only`,
  `id:sandbox-policy-workspace_write`, `id:sandbox-policy-full_access`, plus
  `id:sandbox-policy-clear` to omit), `id:instructions` (`ContractView.instructions`
  for agentic sessions), and numeric `id:max-turns` (`ContractView.maxTurns`, positive
  integer validated before open, omitted by default along with `sandboxPolicy`).
  The agentic controls follow the active binding's capability flags: the
  `sandbox-policy-*` buttons disable when `supportsSandboxPolicy !== true`, and
  `id:instructions` and `id:max-turns` disable (and become read-only) when
  `supportsInstructions` or `supportsMaxTurns` is not `true`. The task-level
  `id:instructions-input` for `pure_reasoning`/`structured_shot` is gated only by
  console transitions, not by `supportsInstructions`. Non-empty agentic attachments are refused with
  `INVALID_INPUT` (`console.multimodalUnsupported`) when the session binding's
  `supportsMultimodal !== true`.
- **Approval timeout**: under the agentic controls, numeric `id:approval-timeout-ms`
  (`store.approvalTimeoutMs`, omitted when blank, reset on target change) is validated
  as a positive integer before `openSession` and passed as
  `ContractView.approvalTimeoutMs` (`INVALID_INPUT` refusal with
  `console.invalidApprovalTimeout` otherwise). The input is disabled/read-only while
  session transitions are active or when `supportsInteractiveApproval !== true`.
- **Mid-turn steering**: `id:steer-input` and `id:steer-send` call
  `store.steer(text)` -> `Session.steer(text)` and are disabled when the active
  binding's `supportsSteering !== true` (with `id:steering-unsupported-note` shown).
  Blank text or steering while no turn
  is actively sending sets an `INVALID_INPUT` `turnRefusal` without calling the
  session; a driver refusal also surfaces in `turnRefusal`. Turn state (`sending()`,
  streamed frames, and outcome) is left intact.
- **Sanitized discovery failure reasons**: `DiscoveryView.probeFailedReasons` and
  `untrustedReasons` map onto sidebar `Needs attention` rows as localized category
  copy (`id:attention-reason-<entry>`) and appear in the Inspector's selected
  adaptation box as `id:inspector-discovery-failure-reason` with both the entry id
  and the localized `DiscoveryFailureReason` category. All new UI copy is localized
  in `en.yml` and `zh-CN.yml`; test IDs, `testID` literals, and protocol strings stay
  untranslated.

## Localization

`locales/en.yml` and `locales/zh-CN.yml` (`_version: 1`) provide the English and
Simplified Chinese dictionaries. `nsh check` generates typed `t()` keys in
`.nsh/types/nsh/translations.d.ts`. The header buttons `id:language-en` and
`id:language-zh-CN` call `setLocale`. Test IDs and protocol literals such as
`agentic`, `pure_reasoning`, `structured_shot`, `allowAll`, `denyAll`, `UNSUPPORTED`,
and `RefusalCode` values stay untranslated.

## Source layout

- `App.tsx`: mounts `src/workbench.tsx`.
- `src/workbench.tsx`: composes the workbench panels and session flows.
- `src/store/create-store.ts`: owns runtime selection, discovery, and session state.
- `src/helpers/capabilities.ts` and `src/helpers/format.ts`: map support levels and format values.
- `src/theme/tokens.ts` and `src/theme/styles.ts`: apply theme tokens.
- `src/components/`: implements the sidebar, catalog, inspector, console, and shared controls.
- `scripts/loopback-server.ts`: provides the standalone development loopback server.

## Dev fixture backend and plans

The `fixture-scripted` and `fixture-latency-process` runtimes live in the
non-published `agents-hub-dev` crate, which registers its test driver under
`"agents-hub"`. The headless test harness installs a script plan with:

```ts
await app.fake("agents-hub", "script", ["permission"]);
```

Without a script plan, a `fixture-scripted` turn returns an `UNSUPPORTED` refusal
card. The tests in `workbench.test.tsx` cover the `permission`, `structured-events`,
`attest state`, `catalog customizable`, and `catalog unsupported` plans through the
UI. The `fixture-latency-process` runtime is enabled only when its helper binary is
installed. For interactive zero-cost turns in `nsh dev`, use the loopback helper with
real `omp` and `pure_reasoning`.

## Tests

`workbench.test.tsx` runs under `nsh test` (CI runs debug; locally you can use
`nsh test --release`) and covers:

- theme switching, token colors, locale switching, and untranslated test IDs.
- profile filtering, grouping, collapsed buckets, and adaptation tags.
- sidebar states, Retry behavior, disabled controls, and destination validation.
- `none`, `denyAll`, `allowAll`, `default`, and `interactive` permission demos,
  `permissionPolicy` gating, multi-binding selection, `hostAuth` badges, outcome
  `usage`, and reclaim proofs.
- HITL option and `user_input` resolution, exactly-once settlement and pending
  cleanup on refusal/cancel/close/dispose; attachment add/validate/remove, agentic
  forwarding and non-agentic/empty omission; resume token prefill/clear, contract
  controls and `steer()` success/refusals; rich `UsageView` fields, structured
  `tool_call_update` and sanitized discovery failure reasons in both locales.
- structured streaming frames, the 500-frame window, and `PRELUDE_STATE_MISSING` refusals.
- catalog selection, global search, read-only and `UNSUPPORTED` states, and 381-model fixtures.
- decoupled `modelId` editing without a catalog, on non-`catalog`/`default_only` tiers, and on `UNSUPPORTED` refusals (while `api`/`baseUrl` stay gated by `customizable && customize()`), provider override/forwarding of typed ids including unknown ids and `harnessId` without catalog membership whenever `supportsModelProvider` is true and either no catalog is loaded or a loaded catalog has a `real` row — regardless of `customizable`, tier, or catalog refusal (including read-only `codex` `openai` forwarding, unknown ids with no catalog, and `dsh` `default_only` loading without an `UNSUPPORTED` banner) — while omitting the `"host_managed"` sentinel and blocking loaded `host_managed`-only catalogs, read-only override hints (both the provider + Model ID copy and the Model-ID-only variant, hidden when no destination field is editable or while a session is open and restored after close), customizable vs read-only `catalog-source` copy, manual `targetSource` copy without `· Catalog`, and `model-override-note` visibility on catalog refusal.
- localized `catalogTier`/`catalogReason` copy in `en` and `zh-CN`, `host_managed` vs `real` provider labels, default provider/model, model metadata (`displayName`, `isDefault`, `contextWindow`, `capabilities`), and `droppedCount` notices.
- support-level category mapping, inspector badges, rows, and catalog tier/default model/session advertised model display, and probe result parity.
- stale discovery, open, close, catalog, and cancel race conditions.
