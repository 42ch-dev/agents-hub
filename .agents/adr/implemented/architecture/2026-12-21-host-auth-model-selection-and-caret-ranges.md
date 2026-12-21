# ADR: Host-auth env forwarding, cross-mode model selection, dynamic defaults and SemVer caret ranges

Status: implemented — real host-authenticated driver runs forward at most one matching provider API key, model selection spans Agentic and StructuredShot across four drivers, DSH resolves defaults dynamically, omp drivers handle host-auth cleanly, ACP budgets match slow cold starts, and SDK dependencies use SemVer caret ranges

Date: 2026-12-21

Supersedes: the `model` is agentic-only / `codex`-only portion of `2026-12-18-closed-permission-mode-and-symmetric-sessions.md` and `2026-12-19-profile-scoped-capabilities.md`; the zero-provider-key-forwarding assumption for real host-authenticated child processes in `dsh`, `omp-rpc`, and `omp-structured-shot`; and exact `=` SDK pins in `crates/agents-hub/Cargo.toml` and `crates/agents-hub-fixtures/Cargo.toml`.

## Problem

Preparing `agents-hub` for `0.1.0` surfaced six gaps between isolated fixture
assumptions and real host-authenticated runtime execution:

1. **Host-auth environment gaps.** `ENV_ALLOWLIST` excluded `OMP_PROFILE` and
   `PI_CONFIG_DIR`, and drivers could not pass a single matching provider API key
   to host-authenticated child processes when the harness needed that key in its
   own process environment. Broadly forwarding the parent environment would break
   the credential zero-touch boundary.
2. **`omp-rpc` mode confusion.** Loopback tests synthesize `models.yml` and
   fixture metadata, whereas real host-auth runs must preserve the 8-step prelude
   seal while observing real host model metadata and keeping catalog reads bounded
   under a timeout with drained stderr.
3. **`omp-structured-shot` real-turn gaps.** Real `omp --mode json` runs need
   `--model` selection, a no-fallback config overlay, multi-`agent_end` retry
   recovery, `result.details` envelope unwrapping, and sanitized stderr rather
   than discarding stderr silently.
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

**1. Provider-scoped environment forwarding.** Add `OMP_PROFILE` and
`PI_CONFIG_DIR` to `ENV_ALLOWLIST` (32 non-secret entries). Outside
`ENV_ALLOWLIST`, add `provider_api_key_env_name` and
`append_provider_api_key_env` in `crates/agents-hub/src/supervise/env.rs`. Only
validated ASCII `[a-zA-Z0-9_-]+` slugs are accepted (`deepseek-official` maps to
`DEEPSEEK_API_KEY`; other slugs replace `-` with `_`, uppercase ASCII, and append
`_API_KEY`; `minimax-code-cn` falls back to `MINIMAX_API_KEY` only when
`MINIMAX_CODE_CN_API_KEY` is unset or empty and not already present). Forward only
the single matching non-empty key to real host-authenticated child processes in
`dsh` (`ModelConfig::Official`), `omp-rpc` host-auth, and `omp-structured-shot`
when the provider is known — never in loopback mode, never in isolated tests, and
never exposed in NSHM views, logs, argv, or refusals.

**2. `omp-rpc` host-auth and loopback coexistence.** Keep the 8-step prelude seal
intact for both modes. Host-auth uses real host model metadata and forwards only
the matching provider API key when known; synthetic `models.yml` generation is
restricted to loopback and isolated test paths. `get_available_models` enforces
the catalog timeout and drains stderr into a bounded buffer.

**3. `omp-structured-shot` host-auth and envelope hardening.** Enable `--model`
selection (`supports_model_selection() == true`), apply a no-fallback config
overlay, support multi-`agent_end` retry recovery, and sanitize stderr on
failures. The proposed `2026-12-21-release-010-root-cause-kernel.md` ADR
supersedes envelope guessing: discriminate on outer `result.details.status`,
return terminal `data` verbatim only for `success`, and refuse malformed,
aborted, section, missing-data or error yields. `omp-structured-shot` is
**Experimental**; `output_schema` remains `Supported`.

**4. Dynamic `dsh` defaults and `claude` model selection.** Resolve `dsh`'s
default model dynamically via `dsh --profile sdk --dump-config` with no hardcoded
model identifier; map resolution failures to sanitized `PROBE_FAILED`. Forward the
single matching provider API key only under `ModelConfig::Official`. Enable
`supports_model_selection()` on both `dsh` and `claude`.

**5. Cross-mode model selection.** Admit `SessionOptions.model` and NSHM
`ContractView.model` on both `Agentic` and `StructuredShot` sessions; reject
`model` with `INVALID_INPUT` only on `PureReasoning` (and fixture `latency`
sessions in NSHM). `supports_model_selection()` returns `true` for `codex`,
`omp-structured-shot`, `dsh`, and `claude`, and `false` for `acp`, `omp-rpc`, and
`pi-rpc` (`opencode`/`kimi` ACP `configOptions` selection is deferred).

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

**Forward the entire host environment on authenticated runs.** Passing all host
variables avoids slug mapping, but leaks unrelated secrets, tokens, and loader
overrides into driver subprocesses. Rejected in favor of forwarding at most the
single provider-matched `<PROVIDER>_API_KEY`.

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

**Enable ACP `configOptions` model selection now.** Doing so for `opencode` and
`kimi` would expand scope onto unstable/session-bound ACP configuration flows.
Deferred beyond `0.1.0`; `acp` keeps `supports_model_selection() == false`.

## Consequences

- **Bounded host-auth support.** Real host-authenticated runs can use `dsh`
  (`Official`), `omp-rpc` host-auth, and `omp-structured-shot` without relaxing
  `ENV_ALLOWLIST` or leaking unrelated keys. Loopback and isolated tests stay
  completely credential-free.
- **Honest cross-mode capability reporting.** `SessionOptions.model` /
  `ContractView.model` works uniformly on `Agentic` and `StructuredShot` for
  `codex`, `omp-structured-shot`, `dsh`, and `claude`, while `PureReasoning`
  continues rejecting overrides before spawn.
- **No drifting hardcoded model default.** `dsh` follows the operator's active
  SDK profile and fails closed with sanitized `PROBE_FAILED` when config dumping
  fails.
- **Cleaner library packaging.** Downstream Rust consumers resolve compatible SDK
  updates within SemVer caret ranges, guarded by CI rather than exact library
  pins.
- **Live verification outcomes.** Real-machine live verification passed for `omp`
  (`list_models`, host-auth `pure_reasoning`, bare unwrapped `structured_shot`,
  and `agentic` ACP within the `30s` session budget) and `dsh` (`agentic`
  `Official` via `--dump-config`), with clean `ReclaimProof`s. The older live
  bare unwrapped `structured_shot` evidence predates and does not verify the new
  explicit outer-status yield contract; that contract is fixture-proven and
  remains Experimental pending the separately authorized live run. `codex`
  `list_models` passed (turns stalled past `60s` on this host after
  `thread/start` and `turn/start` succeeded); `opencode` `list_models` passed
  (`opencode acp` requires provider auth env vars not forwarded by `AcpDriver`
  for `0.1.0`); `kimi` `list_models` passed (upstream `kimi 2.7.2` ACP returned
  `end_turn` with zero message chunks); `claude` and `pi` are absent on this host
  (fixture-verified only).
