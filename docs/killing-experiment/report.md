# Killing Experiment Report — Two Drivers and Two Consumers

- Plan: `001-killing-experiment`
- Iteration: `001-kernel-validation`
- Date: 2026-12-16
- Evidence base: KE branch HEAD `325c005` (Tasks 1–5), Step 0 outputs in [`docs/step0/`](../step0/), and the task reports under `.mstar/sdd/001-killing-experiment/`.
- Verification mode: scoped checks and local deterministic fixtures; no live provider, credential, or real model turn was used.
- License state: `LICENSE` remains MIT. The proposed alignment record is [`2026-12-16-license-alignment.md`](../../.agents/adr/proposed/architecture/2026-12-16-license-alignment.md) and still requires owner confirmation before `002-full-extraction`.

## 1. Recommendation

**Recommendation: `go` to `002-full-extraction`, conditional on the owner confirming the license-alignment ADR and closing the caveats in §6.**

All three Kill/Pivot criteria met their stated thresholds in the scoped measurements:

| Criterion | Threshold | Measurement | Verdict |
|---|---|---|---|
| (a) NSHM stream/cancel latency | p95 ≤ 20 ms/frame | stream p95 `0.104959 ms`; cancel p95 `0.011 ms` (scripted fixture across the real NSHM boundary) | **PASS** with caveats |
| (b) Shared driver logic ratio | ≥ 30 % | `85.86%` = shared `929` / total `1082` lines | **PASS** |
| (c) Local CLIs with stable headless protocol | ≥ 6 of 30+ | 38 candidates; 22 declared headless (3 `native_sdk` + 19 `acp`); 4 locally live-verified (`codex`, `kimi`, `opencode`, `agy`) | **PASS (declared 22/38) · FAIL-live (4 < 6) · owner decision** |
| Consumer glue LOC (AC-5) | ≤ 500 per prototype | mind-viewer `30/500`; mstar-factory `29/500` | **PASS** |
| Driver-logic testability | all shared/role code in role dirs | `FN_CHECK PASS` | **PASS** |

The `go` is not unconditional:

1. **License ADR owner confirmation is required first.** The ADR is `proposed`, not `implemented`; `LICENSE` is unchanged and `README.md` still states MIT. `002-full-extraction` must not copy Apache-2.0 code until the owner confirms the proposal.
2. **The real-driver NSHM process-boundary latency is unverified.** The latency verdict was measured on the in-process scripted fixture across the real `nsh-core` 0.9 and NSHM boundary. Real process drivers (`acp`/`codex`) expose callback-policy execution as `UNSUPPORTED` because `nsh-core` 0.9 has no public engine-thread scheduler for non-Send callbacks; that limitation is a `002-full-extraction` input.
3. **Only 4 of 22 declared headless protocols were locally live-verified.** The other 15 ACP entries are registry/doc/source-only, and the 13 detection-only / 3 missing entries have no verified headless protocol. The 9 locally present canonical commands include 8 declared-headless commands, but only 4 completed a live handshake (`codex` initialize, `kimi`/`opencode`/`agy` initialize handshakes).
4. **Discovery latency is not stable below 150 ms.** Step 0 measured both passing runs (`p95 115.817 ms`, `95.627 ms`) and failing post-commit/refreshed runs (`p95 219.109 ms`, `153.636 ms`); treat `<150 ms` as unproven and re-measure in `002`.
5. **Residual issues remain open:** `I-000001` (Step 0 discovery benchmark `select_shell` single-branch nit) and `I-000002` (opaque handle token entropy shortcut: 88 bits vs spec 128-bit target). Neither blocks the prototype verdict, both must be tracked into `002-full-extraction`.

## 2. Setup

### 2.1 Workspace and drivers

The workspace contains four crates for this kernel experiment:

- `crates/agents-hub-core`: frozen foundation contracts (`Driver`, `Session`, `ReclaimProof`, opaque handles, manifest/discovery, supervision) plus the Layer 1/2 discovery runtime and Layer 0 `harnesses.json` with the 38 Step 0 candidates.
- `crates/agents-hub-acp`: official `agent-client-protocol` 5.9 ACP driver (`default-features = false`), with its code split into `src/shared/`, `src/pure/`, `src/agentic/`, and a feature-gated `acp-peer-fixture` binary written with the official SDK agent side.
- `crates/agents-hub-native`: native SDK driver on `codex-codes` 0.169 behind the `codex` feature, with the same shared/pure/agentic split, and a feature-gated `codex-app-server-fixture` binary speaking the codex app-server protocol.
- `crates/agents-hub-nshm`: opaque NSHM boundary with independent `acp`, `codex` and `fixture` features; exposes `AgentsHub` and `Session` over Rust/TSX without paths, commands or credentials, and supports an in-process scripted session through the `fixture` feature.

Both real drivers honestly declare `zero_tool_seal = false` and `destination_attestation = false`; both refuse `pure_reasoning` sessions with `UNSUPPORTED`. The PureReasoning pass path and refusal matrix are proven by the scripted fixture across the real `nsh-core` 0.9 boundary. The native driver declares `mcp_injection = false` on both drivers' capability views.

### 2.2 Fixtures and measurements

- **ACP process fixture** (`acp-peer-fixture`) and **codex fake** (`codex-app-server-fixture`): started through discovery, verification and supervision; plans (`echo`, `permission`, `hang`, `hang-ignore-cancel`, `child`, `ignore-term`) exercise streaming, permission routing, cancel/reclaim ladders, survivor evidence and 100 cancel/reclaim cycles with zero live process-group members.
- **In-process scripted session**: installed through the module backend hook under the `fixture` feature; emits 1000 frames (100 warm-up) across the real `nsh-core` 0.9 boundary, and runs 200 hanging turns with `cancel()` to measure latency on one Rust clock (`AgentsHub.ack(seq)`).
- **Consumer prototype fixture** (`fixtures/agents-hub-consumer`): `agents-hub.test.tsx` covers opaque discovery, PureReasoning refusal on real drivers, scripted attestation refusal/prompt count, scripted permission callback and refusal of real JS callbacks; `latency.test.tsx` emits the `LATENCY` lines quoted in §3(a).
- **Consumer examples**: `examples/mind-viewer-pure-reasoning` (PureReasoning contract over `open`, `discover`, `openSession`, `turn`) and `examples/mstar-factory-desktop` (probe + AgenticSession + injectable permission policy + `ReclaimProofView` close, plus an app-owned MCP placeholder refused `UNSUPPORTED`).

## 3. Kill/Pivot measurements

### (a) NSHM stream and cancel latency over `nsh-core` 0.9

**Threshold:** every measured round's stream p95 and cancel p95 ≤ 20 ms/frame. **Verdict: PASS** on the scripted fixture across the real NSHM boundary. The plan called for five stream rounds; the recorded run used one stream round and five cancel rounds, so this is single-round stream evidence, not a five-round stream result.

Command (from `fixtures/agents-hub-consumer`):

```sh
timeout 120 nsh test --release latency.test.tsx
```

Raw output from the recorded Task 4 follow-up run:

```text
LATENCY {"done":true,"stream":{"samples":900,"p50":0.029625,"p95":0.104959,"p99":0.300291,"max":1.426667},"verdict":"PASS"}
✓ latency.test.tsx › streams and acknowledges 1000 frames across the NSHM boundary (4.6s)
LATENCY {"done":true,"cancel":{"samples":200,"p50":0.0052499999999999995,"p95":0.011,"p99":0.016249999999999997,"max":0.021458},"verdict":"PASS"}
✓ latency.test.tsx › cancel settles 200 hanging scripted turns (1.3s)
✓ 2 tests: 2 passed, 0 failed (6.7s)
```

Summarized samples (milliseconds; stream = one 1000-frame turn with 100 warm-up frames removed, leaving 900 acknowledgement samples; cancel = 5 rounds × 40 = 200 samples):

| Path | samples | p50 | p95 | p99 | max | Threshold |
|---|---:|---:|---:|---:|---:|---|
| stream (frame emission → JS ack) | 900 | 0.029625 | 0.104959 | 0.300291 | 1.426667 | PASS (p95 ≤ 20 ms) |
| cancel (request → settled `Cancelled`) | 200 | 0.00525 | 0.011 | 0.01625 | 0.021458 | PASS (p95 ≤ 20 ms) |

Boundary and scope notes:

- The stream measurement crosses the real boundary: driver session → `FrameSink` → `Callback::post` → QuickJS turn → JS `onFrame` → synchronous `AgentsHub.ack(seq)`; 1000 frames of 256-byte text at 2 ms interval, first 100 warm-up dropped.
- The cancel measurement is the Rust interval from `cancel()` request to settled `Cancelled`, 200 hanging turns over 5 rounds × 40 turns, 50 ms after start.
- **Limitation:** the measured session is the in-process scripted fixture, not a real process driver. Real-driver JS callback-policy execution is `UNSUPPORTED` because `nsh-core` 0.9 exposes no public engine-thread scheduler for non-Send callbacks; real drivers use `DenyAll` and refuse injected JS callbacks deterministically. Process-boundary latency with a real driver remains **unverified** and is a `002-full-extraction` input.
- **Text-only frame surface:** NSHM forwards only `Text` frames. `Thought`, `ToolCall`, `ToolCallUpdate` and `Status` frames are dropped so real agentic turns continue; their contents and sequencing are not exposed to JavaScript.

### (b) Shared driver logic ratio

**Threshold:** shared driver logic ≥ 30 % of driver logic across both crates. **Verdict: PASS — `85.86%`.**

Command (from the repository root):

```sh
bash scripts/killing-experiment-loc-report.sh
```

Raw output (exit `0`):

```text
APP_GLUE mind-viewer-pure-reasoning count=30 limit=500 PASS
APP_GLUE mstar-factory-desktop count=29 limit=500 PASS
DRIVER_LINES crate=crates/agents-hub-acp role=shared count=513
DRIVER_LINES crate=crates/agents-hub-acp role=pure count=9
DRIVER_LINES crate=crates/agents-hub-acp role=agentic count=38
DRIVER_LINES crate=crates/agents-hub-native role=shared count=416
DRIVER_LINES crate=crates/agents-hub-native role=pure count=7
DRIVER_LINES crate=crates/agents-hub-native role=agentic count=99
DRIVER_TOTALS shared=929 pure=16 agentic=137
SHARED_RATIO 85.86% (threshold 30%) PASS
FN_CHECK PASS
VERDICT PASS
```

Counting method: physical lines without blank lines and without `//` comment lines (`grep -cvE '^\s*(//|$)'`) over `src/shared/`, `src/pure/`, `src/agentic/` `.rs` files in both driver crates. Shared total `929` divided by total `929 + 16 + 137 = 1082` lines = `85.86%`; threshold `30%` → **PASS**. No `fn` exists outside those role directories in driver library sources (`FN_CHECK PASS`); fixture binaries under `src/bin/` are separate crates and excluded.

### (c) Local CLIs with stable headless protocols

**Threshold:** ≥ 6 of 30+ local CLIs with a stable headless protocol. **Verdict: PASS (declared 22/38) · FAIL-live (4 < 6) · owner decision.**

Source inventory: [`docs/step0/candidate-inventory.md`](../step0/candidate-inventory.md) and [`docs/step0/fusion-discovery-baseline.md`](../step0/fusion-discovery-baseline.md).

- **Candidates:** 38 canonical commands (>= 30).
- **Declared headless protocols:** 22 = 3 `native_sdk` (`claude`, `codex`, `dsh`) + 19 `acp`; the remaining 16 are 13 `detection-only` + 3 `missing` (`rpc` 0 primary; `omp` is classified `acp`, with a secondary source-verified `--mode rpc` route).
- **Locally present on PATH:** 9 canonical commands (`codex`, `dsh`, `omp`, `opencode`, `kimi`, `cursor-agent`, `qodercli`, `agy`, `ollama`); **8** of those are declared headless (`ollama` is `detection-only`).
- **Locally live-verified handshakes:** **4** — `codex` (`initialize` over `codex app-server --listen stdio://`, `codex-cli 0.177.4`; `thread/start` did not return before the bounded input closed and remains unverified), `kimi` (`InitializeResponse`, 2.7.2), `opencode` (`InitializeResponse`, v2.3.2), `agy` (`InitializeResponse`, 1.5.31). No model prompt or credential was sent.
- **Unverified:** the other 15 `acp` entries are registry/doc/source-only, and all 13 `detection-only` + 3 `missing` entries lack a verified headless protocol. `omp` ACP route is source-doc/local `--help` verified only.

Honest reading: the Step 0 inventory establishes a declared roster of 22 headless-capable candidates (meets the ≥ 6 of 30+ criterion on declarations), but only 4 local binaries have live protocol handshake evidence. Treat the other 18 declared-headless candidates as `002-full-extraction` validation work rather than as proven stable transports.

Supporting Step 0 evidence and caveats:

- Discovery benchmark (`bash scripts/step0-batch-discovery-bench.sh`): 38 candidates with 0 alias false positives and 0 `/dev/tty` hangs in all runs; `<150 ms` p95 passed in two runs (`p95 115.817 ms`, `95.627 ms`) and failed in two runs (`p95 219.109 ms`, `153.636 ms`). Fish, nu and tcsh are unavailable/incompatible locally and ran `/bin/sh` fallback rows; native-shell portability is unproven.
- Cold start: direct handshake medians are `codex 55.273 ms`, `agy 82.188 ms`, `opencode 257.702 ms`, `kimi 452.764 ms`; `nexus-acp` medians are `kimi 908.311 ms`, `agy 5469.108 ms` (dominated by the default 5 s shutdown grace) and `opencode` is incomplete after two independent 15 s probe timeouts. This is a `002` follow-up risk, not fabricated data.
- Add-a-harness cost: every consumer repeats six touchpoints; complete adapter addition costs 841–1108 new adapter LOC (`mindcore` 10 files/+996; `nexus` 8 files/+1214 including config/tests), and a full hub consumer (`mstar-factory`) is ~10.6k non-test + ~16.0k test LOC across 66 files. Baseline LOC: `nexus` 34,866; `mind-viewer` 841 (1,434 including tests); `mstar-factory` 15,956.

## 4. Consumer prototypes and glue LOC

| Prototype | App-owned glue LOC | Limit | Verdict | Scoped tests |
|---|---:|---:|---|---|
| `examples/mind-viewer-pure-reasoning` | `30/500` | 500 | PASS | `nsh test --release`: 3 passed, 0 failed |
| `examples/mstar-factory-desktop` | `29/500` | 500 | PASS | `nsh test --release`: 2 passed, 0 failed |

Glue count is physical lines of `src/*.tsx` excluding blank lines and `//` comments; `App.tsx`, tests, READMEs and kernel sources are excluded.

Observed behavior from Task 5b:

- **mind-viewer PureReasoning:** discovered real drivers `opencode` (ACP) and `codex` (native) both refuse `UNSUPPORTED`; the scripted matrix covers all eight prelude failures (`state`, `system_prompt`, `tools`, `history`, `model`, `list`, `destination`, `upstream`) with zero frames and `prompt_count == 0`; matching attestation writes the prompt exactly once and ends `end_turn`.
- **mstar-factory desktop:** scripted `allowOnce` ends `end_turn`, `denyAll` ends `cancelled`, both return full `ReclaimProofView` facts (`shutdown`, `gone` leader/tree, `survivors=0`, `abort=not_requested`, `cleanup=skipped`, class `reclaimed`); 9 discovered real runtimes refuse PureReasoning and JS policy callbacks `UNSUPPORTED`; codex/dsh capability reads report `mcpInjection=false`, `zeroToolSeal=false`, `destinationAttestation=false`; two real probes ran (codex handshake 7640.105792 ms with a model-list refresh timeout log; dsh `PROTOCOL_ERROR`), no prompt sent.
- **Boundary fixture (`fixtures/agents-hub-consumer`):** `agents-hub.test.tsx` 4 passed; `latency.test.tsx` 2 passed; generated declarations contain only opaque views/classes, and `crates/agents-hub-nshm/tests/declarations.rs` 2 passed.
- **Process supervision:** 100 cancel/reclaim cycles and fixture survivor/ignore-term/reclaim-ladder tests passed through discovery; no live process-group member remained; no orphan process was left by the final checks.

## 5. What ran vs what is unverified

**Ran (local deterministic evidence):**

- `cargo check --workspace`; discovery, contracts, manifest, reclaim tests; ACP driver (10 tests), native driver (8 tests), NSHM declarations (2 tests).
- `fixtures/agents-hub-consumer`: `nsh check`, `agents-hub.test.tsx` 4/4, `latency.test.tsx` 2/2 with `LATENCY` raw output.
- Both consumer prototypes: `nsh check` and `nsh test --release` passed with observed real-driver refusals/probes as recorded above.
- `bash scripts/killing-experiment-loc-report.sh` raw output and `git diff --check`.
- Step 0 inventory, discovery benchmark (30 batches across shells/fallback paths, 38 candidates), cold-start harness (20 runs per completed row), and add-a-harness historical LOC measurements from local checkouts.

**Unverified / not exercised:**

- No live model/provider endpoint, credential store, authenticated account, billing path, or real harness model turn was used anywhere.
- No real process-driver NSHM stream/cancel latency or JS callback-policy execution; real-driver policy callbacks are deterministically refused `UNSUPPORTED` due to `nsh-core` 0.9 non-Send callback scheduler limitation.
- Real `codex` `thread/start` compatibility and real `cert`/model-list behavior (the probe logged a model-manager refresh timeout); `dsh` probe returned `PROTOCOL_ERROR`; no `omp` ACP live handshake was completed.
- Windows and Linux runtime behavior (the recorded supervision/reclaim tests ran on this macOS arm64 host); native `fish`, `nu`, `tcsh` discovery paths (fallback rows only).
- `nexus-acp`/`opencode` cold-start p95 (incomplete after repeated 15 s handshake timeouts); `agent-client-protocol` 5.9 vs local `nexus-acp-host` 5.7 pin reconciliation.
- License approval: the ADR remains `proposed`; no owner confirmation exists and `LICENSE` was not changed.

## 6. Conditions and caveats for `002-full-extraction`

1. **Owner decision first:** confirm the license-alignment ADR (or choose an alternative) and promote it to `implemented` before extracting any Apache-2.0 code; until then `LICENSE` remains MIT.
2. Carry the `nsh-core` 0.9 non-Send callback limitation as an explicit kernel/NSHM design input; do not claim real-driver JS policy or process-boundary latency until solved and measured.
3. Re-run Step 0 discovery latency with variance isolation; do not commit to `<150 ms` p95.
4. Validate the remaining 18 declared headless protocols (or narrow the support roster) before treating them as stable; add live handshake probes for the 15 registry-only/doc-only ACP rows and decide whether `detection-only` rows need adapters.
5. Keep the proposed `omp --mode rpc` seal-capable adapter as a scoped `002` input; no real driver currently proves the PureReasoning zero-tool/destination seal.
6. Track and close `I-000001` and `I-000002`, resolve the ACP protocol pin mismatch, and treat `nexus-acp`/`opencode` timeouts as a reliability blocker for that adapter path.
7. Preserve the measured glue advantage (30/500 and 29/500) and shared driver ratio (85.86%) by keeping new driver logic in `src/{shared,pure,agentic}/` and re-running `scripts/killing-experiment-loc-report.sh` as extraction proceeds.

## 7. Reproduction commands

```sh
# Workspace and scoped Rust checks
cargo check --workspace
cargo test -p agents-hub-core --test discovery
cargo test -p agents-hub-core --test contracts --test manifest --test reclaim
cargo test -p agents-hub-acp --features fixture --test acp_driver
cargo test -p agents-hub-native --features fixture --test native_driver
cargo test -p agents-hub-nshm --features acp,codex,fixture --test declarations

# NSHM boundary and latency fixture
cd fixtures/agents-hub-consumer
nsh check
nsh test --release agents-hub.test.tsx
nsh test --release latency.test.tsx

# Consumer prototypes
cd ../../examples/mind-viewer-pure-reasoning
nsh check && nsh test --release
cd ../mstar-factory-desktop
nsh check && nsh test --release

# LOC / shared-ratio report
cd ../..
bash scripts/killing-experiment-loc-report.sh
```
