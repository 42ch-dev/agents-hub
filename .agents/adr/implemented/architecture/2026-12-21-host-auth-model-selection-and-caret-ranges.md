# ADR: Host-auth env forwarding, cross-mode model selection, dynamic defaults and SemVer caret ranges

Status: implemented — model selection spans Agentic and StructuredShot across four drivers with binding-view capability reporting, DSH resolves defaults dynamically, ACP budgets match slow cold starts, SDK dependencies use SemVer caret ranges, and host authentication relies on caller-environment inheritance rather than kernel key forwarding

Date: 2026-12-21

Supersedes: the `model` is agentic-only / `codex`-only portion of `2026-12-18-closed-permission-mode-and-symmetric-sessions.md` and `2026-12-19-profile-scoped-capabilities.md`; the zero-provider-key-forwarding assumption for real host-authenticated child processes in `dsh`, `omp-rpc`, and `omp-structured-shot`; and exact `=` SDK pins in `crates/agents-hub/Cargo.toml` and `crates/agents-hub-fixtures/Cargo.toml`.


## Problem

Preparing the first stable release surfaced six gaps between isolated fixture
assumptions and real host-authenticated runtime execution:

1. **Host-auth environment gaps.** `ENV_ALLOWLIST` excluded `OMP_PROFILE` and
   `PI_CONFIG_DIR`, and drivers could not pass a single matching provider API key
   to host-authenticated child processes when the harness needed that key in its
   own process environment. The first form of the fix forwarded one matched key
   after validation; the root-cause ADR later replaced that mechanism with
   unchanged caller-environment inheritance, because a host that authenticates
   from a variable the caller already exports must already work without a kernel
   mapping and the kernel must not read or select secrets.
2. **`omp-rpc` mode confusion.** Loopback tests synthesize `models.yml` and
   fixture metadata, whereas real host-auth runs must preserve the 8-step prelude
   seal while observing real host model metadata and keeping catalog reads bounded
   under a timeout with drained stderr. Production `omp-rpc` now has no loopback
   branch; loopback behavior lives in the non-published development crate.
3. **`omp-structured-shot` real-turn gaps.** Real `omp --mode json` runs need
   `--model` selection, a no-fallback config overlay, multi-`agent_end` retry
   recovery, explicit outer `result.details.status` handling, and sanitized stderr
   rather than discarding stderr silently, all over the ambient host `HOME`.
4. **Hardcoded `dsh` default and missing `claude`/`dsh` model selection.** A
   hardcoded `dsh` default model identifier drifts from the user's SDK profile,
   and restricting `SessionOptions.model` to `Agentic` and `codex` blocked valid
   model overrides on `StructuredShot` and on `omp-structured-shot`, `dsh`, and
   `claude`.
5. **Tight ACP cold-start budgets.** `SESSION_BUDGET` (`5s`) and
   `HANDSHAKE_BUDGET` (`30s`) were tight for slower cold-starting ACP agents.
6. **Exact `=` SDK pins in publishable crates.** Exact pins block downstream
   Cargo resolvers from picking compatible patch/minor releases and turn every
   upstream patch bump into a hard version conflict.

## Decision

**1. Caller-environment inheritance and host-owned auth evidence.** The kernel
handles zero credential values. Production driver children inherit the caller
process environment unchanged: no production spawn calls `env_clear()`, no
`ENV_ALLOWLIST` filters names, and no provider key env-name mapping, alias or
fallback exists. A harness authenticates from its own stored configuration or
from the caller environment, and the kernel observes only host-owned probe,
handshake or turn outcomes. Rust `ProbeReport.host_auth` and
`ProfileBindingAdaptation.host_auth`, and the NSHM projection, use
`HostAuthStatus::{Unobserved, Ready, Unavailable}`; Rust exposes
`AgentsHub::host_auth_status_for`. Authentication unavailability is never
`CapabilitySupport::ProtocolUnsupported`. A classified authentication failure
returns `HOST_AUTH_UNAVAILABLE` with a constant sanitized per-host message and
zero child output copied into `Refused.message`. Strictly structured-code-only
`acp`/`codex` and sanitized error-frame / drained-stderr `pi-rpc`/`dsh`/`omp-rpc`/
`omp-structured-shot` provide the recognized evidence; `claude` has no
auth-specific classifier yet. No driver guesses auth from credential or host
config files, reclassifies `TIMEOUT`, or echoes child stderr, peer text, argv,
environment values or host paths into `Refused.message`. Because a child sees
every variable the caller holds, callers own process-environment hygiene, and the
READMEs and kernel spec disclose that a Native Shell `nsh.json` JavaScript
`process.env` allowlist does not filter native child inheritance. This replaces
the provider-scoped forwarding originally recorded here.

**2. `omp-rpc` host-auth and catalog behavior.** The 8-step prelude seal stays
intact for `PureReasoning`. Host-auth sessions launch over the ambient host
`HOME` and inherited caller environment; a prompt-free probe reaches an honest
auth verdict instead of an unconditional `CONSENT_MISSING`. The read-only model
catalog uses a private temporary working directory with an offline `--config`
overlay, bounded time, and drained stderr; production code writes no synthetic
`models.yml` and has no base-URL loopback branch.

**3. `omp-structured-shot` host-auth and envelope contract.** Enable `--model`
selection (`supports_model_selection() == true`), apply a no-fallback config
overlay, support multi-`agent_end` retry recovery, sanitize stderr on failures,
and launch over the ambient host `HOME`. Each turn's `TurnGuard` holds only the
private schema file, overlay and temporary working directory. Discrimination is
only on the outer `result.details.status`; only terminal `success` with
`details.data` completes a turn and returns that data verbatim, while missing
data, aborted, malformed, section yields, `isError: true` and exit `4` without a
yield map to sanitized protocol refusals. `omp-structured-shot` is
**Experimental**; `output_schema` stays `Supported` because the driver implements
it, and the label states the yield contract is fixture-proven pending the
separately authorized live run.

**4. Dynamic `dsh` defaults and `claude` model selection.** Resolve `dsh`'s
default model dynamically via `dsh --profile sdk --dump-config` with no hardcoded
model identifier; map resolution failures to sanitized `PROBE_FAILED`. Enable
`supports_model_selection()` on both `dsh` and `claude`. Provider overrides are
accepted only where `supports_model_provider()` is true (`codex`, `dsh`,
`omp-structured-shot`); `claude` rejects `provider: Some(_)` instead of silently
ignoring it.

**5. Cross-mode model selection.** Admit `SessionOptions.model` and NSHM
`ContractView.model` on both `Agentic` and `StructuredShot` sessions; reject
`model` with `INVALID_INPUT` only on `PureReasoning`. `supports_model_selection()`
returns `true` for `codex`, `omp-structured-shot`, `dsh`, `claude`, `acp`, and
`pi-rpc`, and `false` for `omp-rpc`. `acp` applies the session-advertised model
config option via `session/set_config_option` and refuses `UNSUPPORTED` when no
model option is advertised. The `Session::advertised_models()` and
`Session::current_model()` catalog/current-model advertisement contract is
defined by `.agents/adr/implemented/architecture/2026-12-24-layered-model-discovery-and-host-managed-providers.md`
(Decision section 6, "Session-advertised models"; the NSHM `Session` class
exposes camelCase `advertisedModels()` and `currentModel()`), and per-driver
catalog wiring remains deferred. `provider` is an optional exact catalog provider
id; `None` means the runtime default. Codex catalogs obtain real host provider IDs
from `modelProvider/list` plus paginated `model/list`, with a `-32601` fallback to
`config/read`; no synthetic `codex` provider is emitted. `ProfileBindingAdaptation`
and NSHM `ProfileBindingView` carry
`supports_model_selection`/`supportsModelSelection`, and the Workbench reads that
flag instead of a hardcoded driver set.

**6. Longer ACP budgets and probe timeout reclaim proofs.** Raise ACP
`SESSION_BUDGET` to `30s` and `HANDSHAKE_BUDGET` to `45s`. In discovery probe
batches, capture and report the `ReclaimProof` class when a probe exceeds its
deadline.

**7. SemVer caret dependency ranges.** Replace exact `=` pins for external SDK
dependencies in `crates/agents-hub/Cargo.toml` and
`crates/agents-hub-fixtures/Cargo.toml` with SemVer caret ranges (exact range
values live in those declaring manifests, not in narrative docs). Enforce the
policy in CI through `tooling/semver/check.mjs` and `tooling/ci/sdk-updates.mjs`.

## Alternatives considered

**Keep forwarding at most one matched provider key (the original form of this decision).** It avoids broad environment inheritance, but it makes the kernel read and map credential names, silently forwards a stale key when the host's own login is missing, and fails hosts that authenticate from caller-exported variables. Superseded by unchanged caller-environment inheritance with explicit caller hygiene disclosure.

**Keep a non-secret allowlist and add names as hosts need them.** Every new host that authenticates from a caller variable then needs a kernel allowlist entry, which is a provider mapping again and breaks adopted hosts without a release.

**Keep `model` restricted to `Agentic` and `codex`.** Keeping the narrower rule
avoids touching NSHM and hub admission, but prevents callers from selecting models
on `StructuredShot` (`codex`, `omp-structured-shot`) and on `dsh`/`claude`.
Rejected because the underlying driver protocols already accept per-session or
per-turn model selection.

**Keep a hardcoded `dsh` default model identifier.** A literal default avoids a
subprocess call during resolution, but breaks whenever a user's SDK profile
selects a different default model or provider. Rejected in favor of
`dsh --profile sdk --dump-config` with sanitized `PROBE_FAILED` on error.

**Keep exact `=` SDK pins.** Exact pins maximize single-lockfile reproducibility,
but Cargo applications already pin resolved versions in `Cargo.lock`, while exact
pins in a published library crate force version conflicts on downstream consumers.
Rejected in favor of SemVer caret ranges with CI checks.

**Keep ACP `configOptions` model selection deferred.** Deferring the
session-advertised model config option would leave `acp` unable to carry a model
override for `opencode` and `kimi`. Rejected: `acp` applies the session-advertised
model config option via `session/set_config_option` and refuses `UNSUPPORTED`
when no model option is advertised; the `Session::advertised_models()` /
`current_model()` catalog/current-model advertisement remains deferred per
`.agents/adr/implemented/architecture/2026-12-24-layered-model-discovery-and-host-managed-providers.md`
(Decision section 6, "Session-advertised models").

## Consequences

- **Zero kernel credential handling.** Caller-environment inheritance replaces
  provider-scoped forwarding; the kernel never reads, maps, selects or logs a
  secret value, and a classified authentication failure is a sanitized
  `HOST_AUTH_UNAVAILABLE` refusal. Callers own process-environment hygiene, with
  the Native Shell disclosure stated in the READMEs and kernel spec.
- **Honest cross-mode capability reporting.** `SessionOptions.model` /
  `ContractView.model` works uniformly on `Agentic` and `StructuredShot` for
  `codex`, `omp-structured-shot`, `dsh`, and `claude`, while `PureReasoning`
  continues rejecting overrides before spawn. The binding view exposes
  `supportsModelSelection`; a driver that cannot carry a provider override
  refuses it instead of ignoring it.
- **No drifting hardcoded model default.** `dsh` follows the operator's active
  SDK profile and fails closed with sanitized `PROBE_FAILED` when config dumping
  fails.
- **Cleaner library packaging.** Downstream Rust consumers resolve compatible SDK
  updates within SemVer caret ranges, guarded by CI rather than exact library
  pins.
- **Bounded live evidence.** Fixture tests prove model selection, dynamic
  resolution, budgets and refusals deterministically. Installed-host behavior,
  including whether the caller environment or a stored login supplied auth, is
  recorded by the separately authorized live run; fixture evidence makes no live
  provider, network or credential claim.
