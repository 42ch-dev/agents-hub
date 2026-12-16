# Fusion Discovery Baseline (Step 0) — Consolidated Summary

- Plan: `001-step0-fusion-baseline` Task 5 (satisfies AC-5; summarizes Tasks 1–4)
- Date: 2026-12-16
- Base commit: `bea4ae1` (`001-step0-fusion-baseline`, integrated Task 1–4 head)
- Verification mode: `scoped-check`
- Purpose: one-page index of verified Step 0 outputs and the inputs/open risks that gate `002-full-extraction`.

## Source documents

| Task | Deliverable | Role |
|---|---|---|
| 1 | [`evidence-matrix.md`](evidence-matrix.md) | Four-source evidence matrix (licenses, LOC, reusable assets, gaps) |
| 1 | [`candidate-inventory.md`](candidate-inventory.md) | 38-candidate CLI inventory with transport and alias normalization |
| 2 | [`discovery-benchmark.md`](discovery-benchmark.md) | Multi-shell single-batch discovery benchmark and verdicts |
| 2 | [`scripts/step0-batch-discovery-bench.sh`](../../scripts/step0-batch-discovery-bench.sh), [`step0-candidates.txt`](../../scripts/step0-candidates.txt), [`step0-verify.rs`](../../scripts/step0-verify.rs) | Reproducible harness, frozen candidate list, Rust file trust check |
| 3 | [`cold-start-baseline.md`](cold-start-baseline.md) | Cold-start latency and add-a-harness cost baseline |
| 3 | [`scripts/step0-cold-start.sh`](../../scripts/step0-cold-start.sh), [`step0-cold-start.main.rs`](../../scripts/step0-cold-start.main.rs) | Reproducible cold-start measurement |
| 4 | [`2026-12-16-license-alignment.md`](../../.agents/adr/proposed/architecture/2026-12-16-license-alignment.md) | Proposed license-alignment ADR (status: proposed) |

## 1. Four-source matrix

`agents-hub` is MIT; `nexus`, `mindcore`, and `herdr-app` are Apache-2.0; `mstar-factory` is MIT. Local source reads were read-only; `herdr-app` evidence is commit-pinned GitHub URLs/API metadata.

| Source | License | LOC baseline (2026-12-16) | Reusable assets | Main gaps / do-not-copy limits |
|---|---|---|---|---|
| `nexus` (`fcb2b625`) | Apache-2.0 | 34,866 (agent-host + acp-host `src`; 40,917 incl. tests) | Fixed 27-command roster + non-shell PATH enrichment + ACP registry cache; executable-bit gate; ACP process-group cleanup; official `agent-client-protocol` + native SDK adapters | ACP permission handler always Deny; no NSHM binding; PATH scan is per-command `which`, not one multi-shell batch; ownership/group-writable bits unchecked; fixed command list; no Windows tree parity |
| `mindcore` (`9235853a`) | Apache-2.0 | 841 (`mind-viewer/src/reasoning/*.ts`; 1,434 incl. tests) | Zero-tool/zero-context prelude, destination/model pinning, `omp --mode rpc` JSON-line framing and bounded waits | Locked to one harness (`omp`), app-owned TypeScript; no registry/alias discovery, ACP/native SDK, or capability matrix; process-tree proof delegated to NSH host |
| `mstar-factory` (`452c11da`) | MIT | 15,956 (runtime-probe 3,819 + hub dsh prod TS 9,801 + 11 desktop glue 2,336) | PATH ownership/executable/shebang checks, bounded `environment_check`, process-group reclaim proof, JSON-RPC 2.0 framing, profile/guard boundaries | Locked to `node` + `dsh`; `trusted_shell` rejects non-system shells; no generic manifest/alias registry or ACP/native SDK; Node hub still active; not Apache-2.0 |
| `herdr-app` (`3b155aa7`, `master`) | Apache-2.0 | 897 relevant modules (`programs.rs` 517, `remote_shell.rs` 212, `spawn.rs` 38, `programs.json` 130) | Declarative program/alias registry with per-field overrides; one-shell batch probe with `unalias --` + `/bin/sh` fallback; `setsid()`/`CREATE_NO_WINDOW` spawn hygiene | TUI/PTY/OSC-focused, do not copy terminal scraping; fixed sentinel (not random nonce); no per-candidate absolute path or Rust trust check; 30 s timeout misses `<150 ms`; no headless protocol driver or reclaim proof |

Full per-cell evidence and provenance: [`evidence-matrix.md`](evidence-matrix.md).

## 2. Candidate classification

Total: **38 candidates** (requirement: 30+). Transport counts (`native_sdk` 3: `claude`, `codex`, `dsh`; `acp` 19; `detection-only` 13; `missing` 3; `rpc` 0 primary — `omp` is `acp` with a secondary source-verified `--mode rpc` route). 9 canonical commands resolve on the local PATH (`codex`, `dsh`, `omp`, `opencode`, `kimi`, `cursor-agent`, `qodercli`, `agy`, `ollama`); aliases normalize (e.g. `agent`/`cursor`→`cursor-agent`, `oh-my-pi`→`omp`, `qwen-code`→`qwen`, `qoder`→`qodercli`). Local false positives `continue` (shell builtin) and `forge` (unrelated binary) are excluded. Every `registry-only`, `detection-only`, and `missing` label is explicitly unverified; no live model/provider call was made in Task 1.

Detail and per-row evidence: [`candidate-inventory.md`](candidate-inventory.md).

## 3. Discovery benchmark verdicts

Recorded runs used 30 batches (6 rounds × 5 shell/fallback paths: zsh, bash, fish, nu, tcsh) over the 38 candidates plus two fixtures (alias false-positive fixture, `/dev/tty` watchdog fixture).

| Run | Median (ms) | p95 (ms) | `<150 ms` verdict | Alias false positives | `/dev/tty` hangs |
|---|---:|---:|---|---:|---:|
| Passing measured run | 85.6955 | 115.817 | **PASS** | 0 (PASS) | 0 (PASS) |
| Final post-commit run | 70.7345 | 219.109 | **FAIL** (p95) | 0 (PASS) | 0 (PASS) |

Honest conclusion: `<150 ms` is **not stable across repeated runs** — the passing aggregate must not be treated as a guaranteed performance claim. `0 alias false positives` and `0 /dev/tty hangs` passed in both runs. All 30 batches exited cleanly in both. An earlier run using inline Python startup failed latency (`median 170.601 ms`, `p95 275.315 ms`); caching the supervisor script removed that startup overhead. Environment gaps: `fish` and `nu` are not installed and `tcsh` rejects the pinned POSIX probe syntax, so those rows use `/bin/sh` fallback and do not establish native-shell coverage. Rust verifier (`step0-verify.rs`) passed its trust-rule test and verified the 1 discovered fixture path (the refreshed run proves `paths=1`; the earlier `paths=2` included a leaked `ollama` path from `path_helper`).

Detail and raw excerpts: [`discovery-benchmark.md`](discovery-benchmark.md).

## 4. Cold-start and add-a-harness cost baselines

Cold-start rows (20 runs per row: 5 warm-up + 15 measured; stop at handshake, no prompt or credential):

| Row | Binary | Median (ms) | p95 (ms) | Status |
|---|---|---:|---:|---|
| `direct-acp` | `kimi` | 452.764 | 584.490 | complete |
| `direct-acp` | `opencode` | 257.702 | 362.004 | complete |
| `direct-acp` | `agy` | 82.188 | 91.376 | complete |
| `direct-codex` | `codex` | 55.273 | 60.752 | complete |
| `nexus-acp` | `kimi` | 908.311 | 1044.134 | complete |
| `nexus-acp` | `agy` | 5469.108 | 6261.552 | complete |
| `nexus-acp` | `opencode` | 3–5 successes then 15 s timeout | not computed | **incomplete** |

- Added overhead (`nexus-acp` minus `direct-acp`): `kimi` +455.547 ms median, `agy` +5386.920 ms (dominated by the default 5 s `ManagedAcpProcess::shutdown` grace), `opencode` not computable. This is protocol-path overhead, not pure wrapper cost.
- **Timeout gap:** `nexus-acp`/`opencode` failed twice independently at the 15 s probe timeout (`ProviderHealth.available=false: initialize handshake timed out`) after 3 and 5 successful runs; successful samples were ~5.2–5.7 s. No invented p95; needs follow-up before relying on `opencode` through `nexus-agent-host`.
- Live handshakes upgraded local `kimi`, `opencode`, `agy` from `registry-only (unverified live)` to live-handshake-verified for `InitializeResponse`; other ACP registry rows remain unverified.
- Protocol pin deviation: the plan named `agent-client-protocol` 5.9, but local `nexus-acp-host` pins `~5.7.0`; the temporary crate pins 5.7 to keep one dependency graph.

Add-a-harness baseline: every consumer re-implements six touchpoints (manifest/catalog entry, launch, event mapping, permission callback, tests, configuration) with no shared adapter interface. Minimum complete adapter addition is **841–1108 new adapter LOC** (mindcore 10 files/+996 at add commit; nexus 8 files/+1214 including config/tests); a full hub consumer (`mstar-factory` dsh) is ~10.6k non-test LOC + ~16.0k test LOC across 66 files. Permission behavior is absent-with-capability-flags (nexus), launch flags + prelude refusal (mindcore), or profile-patch rule (mstar-factory); a shared kernel contract should make permission policy explicit.

Detail and raw excerpts: [`cold-start-baseline.md`](cold-start-baseline.md).

## 5. License alignment ADR pointer

Proposed record: [`2026-12-16-license-alignment.md`](../../.agents/adr/proposed/architecture/2026-12-16-license-alignment.md) (status: **proposed** — owner has not confirmed). Recommendation: **unify `agents-hub` to Apache-2.0** so extracted `nexus`/`mindcore` files keep their license and no extracted code is relicensed; extracted files follow four `NOTICE`/attribution rules; `herdr-app` is re-implemented from the rule unless the owner approves a copy. Alternatives considered: dual-license `MIT OR Apache-2.0` (rejected: cannot cover `herdr-app` contributors' code, brings `nexus` relicensing chain into every consumer) and keep MIT with per-file Apache-2.0 attribution (rejected: root `LICENSE` would describe only part of the tree). **Owner confirmation in a pull request is the trigger** that promotes the ADR to `implemented/` and names the three copyright/relicensing facts to confirm.

## 6. Inputs and open risks for `002-full-extraction`

Inputs:
- Four-source matrix, 38-candidate transport inventory, alias normalization, and local PATH presence ([`evidence-matrix.md`](evidence-matrix.md), [`candidate-inventory.md`](candidate-inventory.md));
- Reproducible discovery benchmark harness, candidate list, Rust trust verifier, and recorded verdicts ([`discovery-benchmark.md`](discovery-benchmark.md)); remember the p95 result is not stable;
- Cold-start latency table, the `nexus-acp`/`opencode` timeout/bridge gap, and add-a-harness LOC/step baseline ([`cold-start-baseline.md`](cold-start-baseline.md));
- Proposed license-alignment ADR and its acceptance criteria/decision (owner confirmation outstanding).

Open risks:
- **Latency instability:** p95 crossed 150 ms on a post-commit run; do not commit to `<150 ms` until the harness variance is understood.
- **Shell coverage gaps:** native `fish`/`nu`/`tcsh` behavior unmeasured (only `/bin/sh` fallback), so portability claims are limited.
- **Unverified transports:** 19 `acp` rows are mostly registry-only (only 3 local binaries handshake-verified); 13 `detection-only` and 3 `missing` rows have no headless protocol evidence. No live model turn was used.
- **`nexus-acp`/`opencode` reliability:** intermittent 15 s handshake timeout blocks a complete baseline and must be resolved before depending on that path.
- **License/relicensing confirmation:** `nexus` was GPL-3.0-only until 2026-06-23; the holder must confirm the Apache-2.0 relicensing, holder identity, and agent-authored commits before extracting any `nexus` code.
- **Absence of shared contract:** six touchpoints duplicated per consumer, permission policy conventions differ, and `nexus` ACP denies all permissions; design an explicit injectable policy before extraction.
- **Protocol version pin:** `agent-client-protocol` 5.7 (nexus-acp-host) vs plan's 5.9 needs reconciliation.
- **`herdr-app` scope:** only rule/detection evidence; do not copy TUI/PTY/OSC behavior, and any copy needs explicit owner approval.

**Trigger condition for `002-full-extraction`:** KE = go **and** owner-confirmed license alignment (ADR promoted to `implemented/` with a `Decision` section). Neither alone starts extraction.
