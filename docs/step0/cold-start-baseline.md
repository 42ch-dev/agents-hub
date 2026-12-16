# Cold-Start and Add-a-Harness Cost Baseline (Step 0)

- Plan: `001-step0-fusion-baseline` Task 3 (satisfies AC-3)
- Date: 2026-12-16
- Base commit: `da29c3be7e1ae4d7daf0896633088e281e94c3f3`
- Verification mode: `scoped-check` (recorded shell/Rust command outputs; no live prompt, no model credential)
- Deliverables: `scripts/step0-cold-start.sh`, `scripts/step0-cold-start.main.rs`

## 1. Environment

| Item | Observed value |
|---|---|
| Host | Darwin 25.6.0 arm64 (macOS 26.6.2, build 25G83) |
| Toolchain | `rustc 1.100.0 (0ef1bc386 2026-11-09)`, `cargo 1.102.0 (6ac1245fa 2026-12-14)` |
| `nexus` checkout | `/Users/bibi/workspace/organizations/42ch/nexus` at `fcb2b625e836c8128aef38017b227c34abd74687` (clean) |
| `mindcore` checkout | `/Users/bibi/workspace/organizations/42ch/mindcore` at `9235853afb74e4786e1707e1d3a71775c70e0f88` (clean) |
| `mstar-factory` checkout | `~/workspace/ai/mstar-factory` at `452c11da394640eb24de3fb7bbaa1117d1a7350e` (clean) |
| Local ACP binaries (Task 1 `acp` candidates present on PATH) | `kimi` 2.7.2 (`/Users/bibi/.kimi-code/bin/kimi`), `opencode` v2.3.2 (`/opt/homebrew/bin/opencode`), `agy` 1.5.31 (`/Users/bibi/.local/bin/agy`) |
| Local Codex | `codex-cli 0.177.4` (`/opt/homebrew/bin/codex`) |

`omp` is also locally present and classified `acp` in Task 1; its ACP launch route is `omp acp` (matching `nexus/path_scan.rs` row `("omp", "omp", &["acp"])`, confirmed locally by `omp acp --help` on `omp/19.7.0`: "Run omp as an ACP (Agent Client Protocol) server over stdio"; `omp --help` also lists `--mode acp`, but `omp acp` is the route Nexus launches). Its live ACP handshake remains unverified. The pinned Step 0 protocol in `kernel-contracts.md` §12 names `kimi`, `opencode`, and `agy` as the local ACP binaries; this baseline measures those three.

## 2. Cold-start measurement protocol

Reproduce:

```sh
NEXUS_CHECKOUT=../nexus bash scripts/step0-cold-start.sh
```

In this worktree the sibling `../nexus` does not exist, so the recorded command used the absolute checkout:

```sh
NEXUS_CHECKOUT=/Users/bibi/workspace/organizations/42ch/nexus \
  bash scripts/step0-cold-start.sh
```

What `scripts/step0-cold-start.sh` does:

1. Reads `NEXUS_CHECKOUT` (default `$ROOT/../nexus`) and verifies `crates/nexus-agent-host` exists.
2. Creates a temporary binary crate under `${TMPDIR:-/tmp}/step0-cold-start.XXXXXX` (outside this repository; no `Cargo.toml` is added here), copying `scripts/step0-cold-start.main.rs` as its `src/main.rs`.
3. The temporary crate depends on `nexus-agent-host` and `nexus-acp-host` by absolute path, `codex-codes` 0.169 (`default-features = false, features = ["async-client"]`), `agent-client-protocol` 5.7, `tokio`, and `tokio-util` (`compat`).
4. Builds with `CARGO_TARGET_DIR=$WORK/target` (build time is excluded from all measurements) and runs 20 runs per row, of which the first 5 are warm-up and the remaining 15 are summarized. Median is the middle of 15 sorted samples; p95 is nearest-rank `ceil(0.95 * 15) = 15` (the maximum of the 15 samples). Each run has a 20 s hard timeout in the harness; the `nexus-acp` row additionally uses `ProbeRequest.timeout_ms = 15_000` and `TimeoutConfig::default()`.
5. Works in the temporary crate directory as cwd; no prompt is sent and no model credential is read.

Rows (per `kernel-contracts.md` §12):

| Row | Path | Stop point |
|---|---|---|
| `direct-acp` | spawn `<bin> acp`; official `agent-client-protocol` client over `ByteStreams`; send `InitializeRequest` | `InitializeResponse` |
| `direct-codex` | `codex_codes::AsyncClient::spawn(AppServerBuilder::command(codex))` then `initialize` | answered `initialize` |
| `nexus-acp` | `nexus_agent_host::providers::adapter_from_catalog_entry(ACP ProviderCatalogEntry, TimeoutConfig::default(), LocalSetBridge::new())` then `ProviderAdapter::probe(ProbeRequest)` | `ProviderHealth.available == true` |

Deviation from the plan's crate-pin wording: the plan says `agent-client-protocol` 5.9, but the local `nexus-acp-host` manifest pins `agent-client-protocol = "~5.7.0"`. Cargo refuses to select both 5.7.0 and 5.9.0 in one dependency graph (they are semver-compatible major-5 versions), so the temporary crate pins `agent-client-protocol = "5.7"` to match `nexus-acp-host`. The `Client.v1().connect_with(ByteStreams, ...)` API used by the direct row is identical in 5.7 and 5.9.

## 3. Cold-start results

Command output (second full run; `EXIT=1` because `nexus-acp`/`opencode` did not complete all 20 runs — details below):

```text
# cold-start baseline: runs=20 warmup=5 nexus=/Users/bibi/workspace/organizations/42ch/nexus
summary	direct-acp	kimi	total=20	warmup=5	measured=15	median_ms=452.764	p95_ms=584.490
summary	nexus-acp	kimi	total=20	warmup=5	measured=15	median_ms=908.311	p95_ms=1044.134
summary	direct-acp	opencode	total=20	warmup=5	measured=15	median_ms=257.702	p95_ms=362.004
FAILED	nexus-acp	opencode	/opt/homebrew/bin/opencode acp
  run	1	5198.274	ok
  run	2	5635.115	ok
  run	3	5743.745	ok
  fail	4	15001.482	ProviderHealth.available=false: initialize handshake timed out
summary	direct-acp	agy	total=20	warmup=5	measured=15	median_ms=82.188	p95_ms=91.376
summary	nexus-acp	agy	total=20	warmup=5	measured=15	median_ms=5469.108	p95_ms=6261.552
summary	direct-codex	codex	total=20	warmup=5	measured=15	median_ms=55.273	p95_ms=60.752
EXIT=1
```

Baseline table:

| Row | Binary | Runs (warm-up + measured) | Median (ms) | p95 (ms) | Status |
|---|---|---:|---:|---:|---|
| `direct-acp` | `kimi` | 20 (5 + 15) | 452.764 | 584.490 | complete |
| `direct-acp` | `opencode` | 20 (5 + 15) | 257.702 | 362.004 | complete |
| `direct-acp` | `agy` | 20 (5 + 15) | 82.188 | 91.376 | complete |
| `direct-codex` | `codex` | 20 (5 + 15) | 55.273 | 60.752 | complete |
| `nexus-acp` | `kimi` | 20 (5 + 15) | 908.311 | 1044.134 | complete |
| `nexus-acp` | `agy` | 20 (5 + 15) | 5469.108 | 6261.552 | complete |
| `nexus-acp` | `opencode` | 3 succeeded, run 4 failed (15 s probe timeout) | 5198.274..5743.745 (3 samples only) | not computed | incomplete |

A first full run on the same host repeated the same shape but with higher load noise: `direct-acp kimi` median 500.019 / p95 699.775; `nexus-acp kimi` 1082.487 / 1529.463; `direct-acp opencode` 267.384 / 357.441; `nexus-acp opencode` failed at run 6 with `initialize handshake timed out` after 5 successful runs (4728.990..8546.678); `direct-acp agy` 87.252 / 98.615; `nexus-acp agy` 5251.012 / 6161.256; `direct-codex codex` 72.716 / 201.229. The second run is reported as the primary table because the machine was quieter; both runs failed `nexus-acp`/`opencode` the same way.

Added overhead (`nexus-acp` minus `direct-acp` for the same binary, second run):

| Binary | Median overhead (ms) | p95 overhead (ms) | Note |
|---|---:|---:|---|
| `kimi` | +455.547 | +459.644 | probe adds session creation + bridge + teardown |
| `agy` | +5386.920 | +6170.176 | dominated by `ManagedAcpProcess::shutdown` waiting the 5 s default shutdown grace before signaling (`nexus-acp-host/src/transport.rs:601`) |
| `opencode` | not computable | not computable | `nexus-acp` probe stalled at the 15 s outer timeout on repeated runs; successful runs are ~5.2–5.7 s, matching the same ~5 s grace plus connect |

Observations:

- Direct handshake-only cold start is 55–453 ms across `codex`, `agy`, `opencode`, and `kimi`; all three ACP binaries completed an `InitializeResponse` handshake with no prompt or model credential, upgrading their Task 1 `registry-only (unverified live)` label to live-handshake-verified for `InitializeResponse`.
- `nexus-acp` `kimi` is fully measured and adds ~0.46 s median over direct. `nexus-acp` `agy` is fully measured and adds ~5.39 s median, almost all of it the default 5 s `shutdown_ms` grace in `probe`'s immediate teardown (`AcpProvider::probe` calls `process.shutdown(self.timeouts.shutdown_duration())`).
- `nexus-acp` `opencode` is an observed intermittent failure of this local environment/combination, not an invented number: two independent runs stalled at the 15 s probe timeout after 3 and 5 successful runs (`ProviderHealth.available=false: initialize handshake timed out`, exact failing command `/opt/homebrew/bin/opencode acp`). Successful runs took 5.2–5.7 s, so a full 15-sample p95 is not reported. This needs follow-up before relying on `opencode` through `nexus-agent-host` in `002-full-extraction`.

Raw output excerpts (`raw` lines are the 15 measured runs; full logs are reproducible via the command above):

```text
raw	direct-acp	kimi	6	452.060
raw	direct-acp	kimi	7	469.755
...
raw	direct-acp	kimi	20	584.490
raw	nexus-acp	kimi	6	1044.134
raw	nexus-acp	kimi	7	898.778
...
raw	direct-acp	opencode	6	243.664
raw	direct-acp	opencode	7	257.702
...
raw	direct-acp	agy	6	82.708
raw	direct-acp	agy	7	81.142
...
raw	nexus-acp	agy	6	5958.258
raw	nexus-acp	agy	7	5352.474
...
raw	direct-codex	codex	6	54.408
raw	direct-codex	codex	7	55.125
...
raw	direct-codex	codex	20	58.119
```

## 4. Add-a-harness cost baseline

Question: how much work is it to add 1 new harness to an existing consumer? Measured on three real local adapters with actual `git log --diff-filter=A`, `git show --stat`, and `wc -l` evidence. "Steps" are the six adapter touchpoints named in the brief: manifest/catalog entry, launch, event mapping, permission callback, tests, configuration.

### 4.1 Files touched and LOC

| Consumer | Adapter commit / source | Files touched | LOC evidence |
|---|---|---:|---|
| `../nexus` (`nexus-agent-host` dsh native adapter) | Add commit `991a14c3ce1eba95989197dc95f737ecfd819596` (2026-08-17, `feat(agent-host): add DshNativeProvider + deepseek-harness-sdk pin with mapper tests (v1.168 P2 T1)`) | 8 files (`git show --stat`: 8 files changed, 1214 insertions(+), 4 deletions(-)) | `dsh.rs` +804, `map_dsh.rs` +304 (= 1108 adapter LOC at add commit), plus `capability/model.rs` +74 (descriptor + test), `Cargo.toml` +9, `Cargo.lock` +16, `crates/nexus-agent-host/Cargo.toml` +1, `native_cli/mod.rs` +2, plan doc +4/-4. Current working tree grew to `dsh.rs` 5614 + `map_dsh.rs` 693 = 6307 lines, plus `tests/dsh_real_runtime.rs` 1709 lines (added later in `bbaae32d422b673576d683859b474da6bd787743`). |
| `../mindcore` (`apps/mind-viewer/src/reasoning` omp host adapter) | Adapter add commit `9563711e2bff5121d7c9c3c3426bea2f86570e55` (2026-12-14, `feat(viewer): add the isolated omp host adapter and exact role frame`), plus `process.test.ts` added in `9cc07803b189951b7a7812a9e59df0d2bb82b68e` and later fixes through `8c85782f` | 10 files in add commit (`996 insertions(+), 28 deletions(-)`); current directory has 11 files | Current 11 files = 1434 lines: 5 source files (`frame.ts` 88, `frames.ts` 132, `overlay.ts` 41, `prelude.ts` 131, `process.ts` 449 = 841 LOC) + 6 test files (593 LOC, 34 `test(`/`it(` cases). |
| `~/workspace/ai/mstar-factory` (`packages/hub/src/dsh/` dsh hub) | Directory introduced across `1dd99689` (boundary contracts), `4d4f4b99` (isolation), `026c7faa` (`runner.ts` +155, test +233, 2 files +388), `1fdefc57` (`sdk-runner.ts` +564, test +1085) and later growth | 66 files current | 29783 lines total (`wc -l` over all files): 26556 lines in `.ts/.mjs/.js` (10580 non-test + 15976 across 23 `*.test.ts` files, 767 test cases) + 3227 lines of JSON/YAML snapshots/profiles/config. |

### 4.2 Steps required to add 1 harness

| Step | `../nexus` (`dsh-native`) | `../mindcore` (`omp` host) | `~/workspace/ai/mstar-factory` (`dsh` hub) |
|---|---|---|---|
| Manifest / catalog entry | `crates/nexus-agent-host/src/discovery/path_scan.rs:64` row `("dsh", "dsh-native", &[])`; provider registered in `providers/native_cli/mod.rs`; factory arm `"dsh-native"` in `providers/mod.rs` | `process.ts:382` `spawnSession` selects `omp --mode rpc` and builds the explicit flag list; `startOmpHost` at `process.ts:432` | `contract.ts` profile boundary contracts (`PROFILE_PATCHES`: headless/sdk/console) + `profiles/foreman-sdk.yml`, `profiles/foreman-headless.yml` |
| Launch | `dsh.rs:476` `execute` / `dsh.rs:170` `build_event_stream` starts `DeepSeekHarness` and runs `Session::run`; default command `dsh-jsonrpc-agent` | `process.ts:428` `process.spawn("omp", args, { stdin: "pipe", lines: true, cwd: runDir })`; `.env` with `NULL_PROMPT=true` in a per-run dir | `sdk-runner.ts:558` `openSdkSession` launches `[executable, "--profile", "sdk", "--patch", patch]` via `process.ts` `launchTree`, sends `initialize` at `sdk-runner.ts:604`; `runner.ts:163` supervised headless launch |
| Event mapping | `map_dsh.rs:28` `map_run_result` maps finish reasons to one `MessageDelta` + terminal `OpFinished`; `map_dsh.rs:64` `classify_run_error` maps SDK errors to refusal tokens | `frame.ts` (`buildFrame`, `encodeFrame`, `assertPromptMessage`), `frames.ts:41` `FrameAssembler`, `process.ts:81` `RpcInbox` and `process.ts:133` `Session` map `ready`/`response`/`prompt_result`/`message_end` | `framing.ts` + `sdk-runner.ts` `ResidentWire` JSON-RPC framing; `snapshot.ts`/`compare.ts` plus `snapshots/{sdk,headless,console}.json` contract snapshots |
| Permission callback | Not present in add commit (`dsh.rs`/`map_dsh.rs` contain no permission callback); non-prompt operations are refused as `capability_unsupported`; `capability/model.rs` adds `CapabilityDescriptor::dsh_limited()` with honest `streaming=false`, `cancellation=false` | Not present by design: `process.ts:395` spawns with `--no-tools --no-context-files --no-rules --no-skills --offline ... --system-prompt ""`; `prelude.ts:58` `checkPrelude` refuses unless `get_state` + `get_available_models` prove empty tools/history/system prompt and matching consent destination | No runtime permission callback in `runner.ts`/`sdk-runner.ts`/`process.ts`; `contract.ts:288` `permission-preset` rule enforces the `FACTORY_PERMISSION_PRESET` row in the launched profile patch |
| Tests | 17 `#[test]`/`#[tokio::test]` cases in the two new files at add commit (`dsh.rs` 10, `map_dsh.rs` 7); later `tests/dsh_real_runtime.rs` 1709 lines | 6 test files, 34 test cases, 593 lines (frame 7, frames 10, overlay 2, prelude 10, process-boundary 1, process 4) | 23 `*.test.ts` files, 767 test cases, 15976 lines (top-level 742 + profiles 25) |
| Configuration | Workspace `Cargo.toml` exact pin `deepseek-harness-sdk = "=0.1.0"` (9 lines incl. comment) + `crates/nexus-agent-host/Cargo.toml` dependency line; `capability/model.rs` descriptor + test (+74 lines); provider env map | `overlay.ts:13` `renderOverlay(consent)` writes `overlay.yml` and passes `--config`; `prelude.ts` `HostConsent` destination fields; `process.ts` thinking-level validation and fixed flag list | Four profile/overlay YAML files (`profiles/foreman-*.yml`, `factory-*` plugins), `package.json`/workspace files, snapshots (`sdk.json` 837, `headless.json` 711, `console.json` 32, closures), installer/guard/home/layout modules (`installer.ts` 1039, `managed-home.ts` 573, `guard.ts` 548, `layout.ts` 374, `phase0.ts` 1463, `pin.ts` 78) |

### 4.3 Add-a-harness conclusion

- Every consumer re-implements all six touchpoints; there is no shared adapter interface. A complete adapter addition costs **at least 841–1108 new adapter LOC** (mindcore source / nexus two adapter files at add commit; 10 files +996 in mindcore, 8 files +1214 in nexus including Cargo/config/descriptor/tests) and in a full hub consumer (mstar-factory) **~10.6k non-test LOC + ~16.0k test LOC across 66 files** including installer/snapshot/profile management.
- Permission behavior is not a callback in any of the three: it is either absent with capability flags narrowed honest (nexus), or enforced by launch flags + prelude refusal (mindcore), or enforced by a profile-patch rule (mstar-factory). Any shared kernel contract should make the permission policy explicit instead of repeating per-adapter conventions.
- Tests dominate: mindcore test LOC is 593/1434 (~41% of the directory); mstar test LOC is 15976/26556 (~60% of code lines); nexus added 17 focused tests at commit time and later needed a 1709-line real-runtime suite.

### 4.4 Reproduction commands for section 4

```sh
# nexus dsh adapter add commit
cd /Users/bibi/workspace/organizations/42ch/nexus
git log --diff-filter=A --format=%H -- \
  crates/nexus-agent-host/src/providers/native_cli/dsh.rs \
  crates/nexus-agent-host/src/providers/native_cli/map_dsh.rs
# -> 991a14c3ce1eba95989197dc95f737ecfd819596
git show --stat --format='%H%n%ad%n%s' 991a14c3ce1eba95989197dc95f737ecfd819596
# -> 8 files changed, 1214 insertions(+), 4 deletions(-)
git show --numstat --format='' 991a14c3ce1eba95989197dc95f737ecfd819596
# -> dsh.rs 804, map_dsh.rs 304, capability/model.rs 74, Cargo.toml 9, Cargo.lock 16,
#    crates/nexus-agent-host/Cargo.toml 1, native_cli/mod.rs 2, plan doc 4/4
wc -l crates/nexus-agent-host/src/providers/native_cli/dsh.rs \
      crates/nexus-agent-host/src/providers/native_cli/map_dsh.rs \
      crates/nexus-agent-host/tests/dsh_real_runtime.rs
# -> 5614, 693, 1709

# mindcore reasoning adapter
cd /Users/bibi/workspace/organizations/42ch/mindcore
wc -l apps/mind-viewer/src/reasoning/*.ts
# -> 11 files, 1434 total
git show --stat --format='%H%n%ad%n%s' 9563711e2bff5121d7c9c3c3426bea2f86570e55 -- apps/mind-viewer/src/reasoning/
# -> 10 files changed, 996 insertions(+), 28 deletions(-)
grep -c 'test(\|it(' apps/mind-viewer/src/reasoning/*.test.ts
# -> frame 7, frames 10, overlay 2, prelude 10, process-boundary 1, process 4 (total 34)

# mstar-factory dsh hub
cd ~/workspace/ai/mstar-factory
find packages/hub/src/dsh -type f | wc -l                       # 66
find packages/hub/src/dsh -type f -print0 | xargs -0 wc -l | tail -1   # 29783 total
find packages/hub/src/dsh -type f -name '*.test.ts' | wc -l     # 23
find packages/hub/src/dsh -type f \( -name '*.ts' -o -name '*.mjs' -o -name '*.js' \) ! -name '*.test.ts' | xargs wc -l | tail -1  # 10580
find packages/hub/src/dsh -type f -name '*.test.ts' -print0 | xargs -0 wc -l | tail -1  # 15976
git show --stat --format='%H%n%ad%n%s' 026c7fa115afcafbc0785bee496102f400ef203d -- packages/hub/src/dsh
# -> 2 files changed, 388 insertions(+) (runner.ts 155, runner.test.ts 233)
git log --diff-filter=A --format='%H %ad %s' -- packages/hub/src/dsh/sdk-runner.ts
# -> 1fdefc5778aee4428e8ba0a72960e11620cd9024 (sdk-runner.ts +564, sdk-runner.test.ts +1085 in that commit)
```

## 5. What could not be measured / limitations

- `nexus-acp`/`opencode` has no completed 15-sample median/p95 because the probe stalled at the 15 s timeout on two independent runs after 3 and 5 successful runs (`FAILED nexus-acp opencode /opt/homebrew/bin/opencode acp`, `ProviderHealth.available=false: initialize handshake timed out`). The successful partial samples and the exact failure are recorded; no replacement numbers were invented. `direct-acp`/`opencode` is complete.
- The plan's `agent-client-protocol` 5.9 pin could not be used alongside local `nexus-acp-host` (`~5.7.0`); the harness pins 5.7.0, matching `nexus-acp-host`.
- `nexus-acp` measurements include `nexus-agent-host`'s full probe path (adapter construction, bridge thread, `initialize`, `session/new`, and immediate teardown with default 5 s shutdown grace), while `direct-acp` stops at `InitializeResponse`; the overhead column is therefore protocol-path overhead, not pure wrapper overhead. The ~5 s rows for `agy`/`opencode` are explained by the teardown grace in `nexus-acp-host/src/transport.rs:601`.
- All runs are single-host macOS arm64 under shared machine load; both full-run logs are kept. No prompt, model turn, credential store, or live provider was used.
- Add-a-harness cost is measured as files/LOC/test counts/steps from local repositories; human effort/time is not estimated and sibling repositories were only read, never modified.
