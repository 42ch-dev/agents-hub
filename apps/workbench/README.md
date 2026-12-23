# agents-hub desktop acceptance workbench

This Native Shell 0.10 desktop app exercises the `agents-hub` opaque runtime boundary.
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

`omp-structured-shot` drives the headless `omp` StructuredShot profile. It is an
**Experimental** driver and reports `outputSchema` as `Supported` and model selection
as supported, backed by deterministic fixture tests. Codex `listModels` reads real
provider IDs through `modelProvider/list` and paginated `model/list`, with a `-32601`
fallback to `config/read`. The workbench forwards the selected catalog provider and
model without inventing a synthetic `codex` provider.

In **Real (default)** mode, opening an `agentic` or `structured_shot` session forwards
the selected catalog `model` when `ProfileBindingView.supportsModelSelection` is `true`
and you selected a model ID. For `agentic` sessions, the catalog `provider` is included
only when `ProfileBindingView.supportsModelProvider` is `true`; otherwise only
`modelId` is sent. Until you explicitly choose a catalog model, the model stays unset
so the runtime default applies, and `loadCatalog()` does not silently pick catalog
entry #0. StructuredShot sessions pass `timeoutMs: 30_000`, and turns have no separate
request-level deadline field.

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
- When `catalogRefusal.code` is `"UNSUPPORTED"`, the Provider and Model card is
  disabled and shows an `Unsupported` tag.

### Runtime inspector and probe

The Inspector reads `hub.inspectProfile(runtime, profile)` and
`AdaptationView.profileBindings` for the selected binding and profile. It renders
per-profile capability rows from `capabilities` and `support` plus the profile-scoped
`pureReasoningSupport` or `structuredShotSupport` metadata. You can still inspect an
`unadapted` binding on a multi-binding host through the binding selector without
losing `supportedProfiles`.

- Agentic shows `streaming`, `cancel`, `permissionPolicy`, `mcpInjection`, and `resume`.
- Pure Reasoning shows `streaming`, `zeroToolSeal`, and `destinationAttestation`.
- Structured Schema Shot shows `streaming`, `cancel`, and `outputSchema`.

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
execution profile. When `AdaptationView.catalogAvailable` is `false`, loading skips
spawning and reports `UNSUPPORTED`. When a catalog source is known, `id:catalog-source`
displays it.

The `id:catalog-picker` master-detail picker has a provider rail on the left and model
rows (`id:catalog-model-<provider>-<modelId>`) on the right. `id:catalog-search`
searches provider and model IDs across all providers without discarding your committed
selection. `id:catalog-target-summary` always shows the selected target, and
`id:catalog-destination-info` shows the read-only destination fields.

The four `consent-*` inputs appear only in Customize mode for a customizable,
catalog-available host. Read-only catalogs show `catalog-readonly` instead.

### Permission modes and session console

For `agentic` sessions, `none`, `denyAll`, `allowAll`, and `default` map to
`ContractView.permissionMode`. Choosing `none` omits the field so the kernel applies
its default `DenyAll` policy; the other choices send `"denyAll"`, `"allowAll"`, or
`"default"`. `default` is accepted by every driver, never widens permissions, and
falls back to the driver family's default behavior (for example, ACP prefers
`reject_once`, while drivers without permission routing keep the host or SDK default).
Read the [permission mode rules](../../docs/concepts-and-security.md#permission-modes)
for driver behavior.

`allowAll` is enabled only when the Console profile is `agentic` and
`consoleCapabilities.permissionPolicy` from `hub.inspectProfile` is `true`. Switching
the Console profile through `store.setProfile(next)` reloads `consoleCapabilities`
and resets `allowAll` to `denyAll` if the new profile lacks `permissionPolicy`.

When a runtime exposes more than one binding for the active profile, the Console shows
a binding selector (`id:binding-selector`) and the Inspector and Console both follow
`store.selectedBinding()`. The Inspector renders each binding's `hostAuth` state
(`ready`, `unavailable`, or `unobserved`); after a Probe, `ProbeResult` reports the
probed `hostAuth` and the matching binding row reflects it.

The Interactive Session Console provides a profile selector, Open and Close Session
buttons, prompt input, Send, Cancel, a frame feed, and refusal cards. The feed inside
`id:event-feed-scroll` preserves frame order and retains up to `MAX_FRAMES = 500`
frames. The console displays the `TurnOutcomeView` stop reason, the full
`ReclaimProofView` on close, and localized `RefusalView` cards. The open-session badge
shows the opened profile and effective permission mode. When a turn outcome includes
`usage`, `id:outcome-usage` shows the localized input and output token summary.
`structured_shot` turns send `outputSchema` and use the session `timeoutMs: 30_000`
deadline.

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
- `none`, `denyAll`, `allowAll`, and `default` permission demos, `permissionPolicy`
  gating, multi-binding selection, `hostAuth` badges, outcome `usage`, and reclaim
  proofs.
- structured streaming frames, the 500-frame window, and `PRELUDE_STATE_MISSING` refusals.
- catalog selection, global search, Customize inputs, read-only and unsupported states, and 381-model fixtures.
- support-level category mapping, inspector badges and rows, and probe result parity.
- stale discovery, open, close, catalog, and cancel race conditions.
