# Four-Source Evidence Matrix (Step 0)

- Plan: `001-step0-fusion-baseline` Task 1
- Date: 2026-12-16
- Base commit: `392682b02276144e7019f585be0dc016c2a3b0ec`
- Verification mode: `scoped-check`
- Target repo license: `agents-hub` is MIT (`/Users/bibi/workspace/organizations/42ch/agents-hub/LICENSE`).

## Source snapshots and license/LOC baseline

All local source reads were read-only. `herdr-app` was inspected through a temporary shallow clone and GitHub API metadata; no sibling repository was modified.

| Source | Snapshot | License | LOC baseline (measured on 2026-12-16) |
|---|---|---|---|
| `nexus` (`/Users/bibi/workspace/organizations/42ch/nexus`) | HEAD `fcb2b625e836c8128aef38017b227c34abd74687` (`main`) | Apache-2.0 (`/Users/bibi/workspace/organizations/42ch/nexus/LICENSE`) | 34,866 LOC = `nexus-agent-host/src` 25,011 + `nexus-acp-host/src` 9,855 `.rs` lines. All `.rs` under those crates including tests: 40,917. |
| `mindcore` (`/Users/bibi/workspace/organizations/42ch/mindcore`) | HEAD `9235853afb74e4786e1707e1d3a71775c70e0f88` (`main`) | Apache-2.0 (`/Users/bibi/workspace/organizations/42ch/mindcore/LICENSE`) | 841 LOC = `apps/mind-viewer/src/reasoning/*.ts` excluding `*.test.ts`. Including tests: 1,434. |
| `mstar-factory` (`/Users/bibi/workspace/ai/mstar-factory`) | HEAD `452c11da394640eb24de3fb7bbaa1117d1a7350e` (`main`) | MIT (`/Users/bibi/workspace/ai/mstar-factory/LICENSE`) | Measured production-relevant baseline 15,956 LOC: `runtime-probe/src/lib.rs` 3,819; `packages/hub/src/dsh` production `.ts` excluding `*.test.ts` 9,801; 11 desktop harness-glue `.ts` files 2,336. All files under `hub/src/dsh` (`.ts`/`.mjs`, including tests): 26,327. The Lead design reference cited 15,182 on the same date; the difference is captured by the explicit file scope below. |
| `herdr-app` (`https://github.com/herdrdev/herdr-app`) | `master` at `3b155aa71d8945d8fc3c5fbeb2be9ac711ce7885` (2026-12-12T01:47:11+03:00) | Apache-2.0 (`Cargo.toml` license field and `LICENSE`; GitHub API reports `apache-2.0`) | Relevant discovery/spawn modules: 897 lines = `src/programs.rs` 517 + `src/remote_shell.rs` 212 + `src/spawn.rs` 38 + `defaults/programs.json` 130. Whole `src/**/*.rs`: 47,478 lines including inline tests. |

### LOC commands used

```sh
# nexus: source-only baseline
find /Users/bibi/workspace/organizations/42ch/nexus/crates/nexus-agent-host/src \
  /Users/bibi/workspace/organizations/42ch/nexus/crates/nexus-acp-host/src \
  -type f -name '*.rs' -print0 | xargs -0 cat | wc -l
# observed: 34866

# mindcore: omp reasoning adapter production baseline
find /Users/bibi/workspace/organizations/42ch/mindcore/apps/mind-viewer/src/reasoning \
  -type f -name '*.ts' ! -name '*.test.ts' -print0 | xargs -0 cat | wc -l
# observed: 841

# mstar-factory: runtime-probe, hub dsh production TS, desktop harness glue
wc -l < /Users/bibi/workspace/ai/mstar-factory/apps/desktop/ext/runtime-probe/src/lib.rs
# observed: 3819
find /Users/bibi/workspace/ai/mstar-factory/packages/hub/src/dsh \
  -type f -name '*.ts' ! -name '*.test.ts' -print0 | xargs -0 cat | wc -l
# observed: 9801
for f in \
  /Users/bibi/workspace/ai/mstar-factory/apps/desktop/src/{host-proof.ts,host-proof-adapter.ts,dsh-brain.ts,dsh-check.ts,dsh-check-controller.ts,dsh-engine.ts,node-check.ts,node-check-controller.ts,account-check.ts,account-check-controller.ts,foreman-profile.ts}; do cat "$f"; done | wc -l
# observed: 2336

# herdr-app: relevant modules in the temporary clone
wc -l src/programs.rs src/remote_shell.rs src/spawn.rs defaults/programs.json
# observed: 517 + 212 + 38 + 130 = 897
```

## Four-source reusable-assets matrix

| Source | Discovery | Probe | Process supervision | Protocol framing | Gaps / do-not-copy limits |
|---|---|---|---|---|---|
| `nexus` | Fixed 27-command roster in `/Users/bibi/workspace/organizations/42ch/nexus/crates/nexus-agent-host/src/discovery/path_scan.rs` (lines 61-89); non-shell PATH enrichment for Homebrew, `~/.local/bin`, Cargo, nvm, Volta, fnm, pnpm, Yarn, asdf/mise, Kimi in `discovery/path_enrichment.rs`; ACP registry cache in `crates/nexus-acp-host/src/registry.rs`; deterministic config > PATH > registry dedupe in `discovery/catalog.rs`. | `providers/executable.rs` canonicalizes and checks the executable bit; `path_scan.rs` resolves each command through `which` and emits the full unavailable roster; ACP/native readiness and capability descriptors in `providers/` and `capability/`. | `crates/nexus-acp-host/src/transport.rs` creates a Unix process group (`process_group(0)`), observes exit without reaping, uses guarded `killpg`, and runs TERM/KILL/reap cleanup; native providers use `claude-codes`/`codex-codes` crate-owned child teardown and a retained DSH cleanup owner. | Official `agent-client-protocol ~5.7.0` through `nexus-acp-host/src/client.rs`; native SDK adapters `claude-codes`, `codex-codes`, `deepseek-harness-sdk` in `providers/native_cli/{claude,codex,dsh}.rs`; event mapping in `map_claude.rs`, `map_codex.rs`, `map_dsh.rs`. | ACP permission handler always returns Deny and ignores `PromptPermissionScope` (`providers/acp.rs` lines 137-145; `policy/mod.rs`); no NSHM binding; PATH scan is per-command `which`, not a multi-shell batch probe; executable gate checks only the executable bit, not ownership/group-writable bits; fixed list rather than a user-overridable manifest; Windows process-tree parity is not established by this source. |
| `mindcore` | None; `omp` is hardcoded in `apps/mind-viewer/src/reasoning/process.ts` and `analysis/destination.ts`. | Pre-prompt prelude in `reasoning/prelude.ts` requires pinned destination, empty `systemPrompt`, empty tools, empty history, and one available model; `reasoning/overlay.ts` pins one model and forbids fallback; `analysis/destination.ts` performs a read-only destination read. | `reasoning/process.ts` spawns `omp --mode rpc` with `stdin: "pipe"` and line framing; `close()` ends stdin and calls `child.kill()` (comment records NSH `ChildProcess.kill` ending the process group with SIGTERM then SIGKILL after 250 ms); bounded command/turn waits, no independent reclaim proof. | `reasoning/frames.ts` reassembles JSON-line protocol v2 `rpc_chunk` frames with bounded line/reassembled/pending limits; `process.ts` negotiates protocol v2 and keeps one in-flight prompt; `reasoning/frame.ts` rejects literal `@`/command-looking frames and proves round-trip JSON. | Locked to one harness (`omp`); app-owned TypeScript rather than a reusable crate; no registry/alias discovery, ACP support, native SDK drivers, or capability matrix; zero-tool/zero-context guarantees depend on omp flags and overlay; process-tree proof is delegated to the NSH host; no cross-platform supervision proof in source. |
| `mstar-factory` | `apps/desktop/ext/runtime-probe/src/lib.rs` loads the OS account's default shell (`zsh`/`bash` only), runs login+interactive startup in a neutral directory, and emits a PATH frame; `packages/hub/src/dsh/managed-home.ts` and `guard.ts` constrain the DSH home/environment. | `runtime-probe` performs one live `environment_check` with an attempt correlation token, 10 s deadline, 64 KiB cap, cancel path, PATH directory ownership/write checks, canonical executable checks, shebang interpreter checks, and bounded node version read; issues opaque `RuntimeIdentity` reused by `dsh_check`/`account_check`; hub `sdk-runner.ts` and `runner.ts` gate prompt handoff on carrier/home admission. | `runtime-probe` starts a process group (`process_group(0)`), terminates TERM then KILL, polls group state, and reaps the leader; `packages/hub/src/dsh/process.ts` supervises detached POSIX trees (or Windows taskkill), bounds stdio, and records `ReclaimProof`/tree state; `runner.ts` rejects surviving descendants. | `packages/hub/src/dsh/sdk-runner.ts` drives JSON-RPC 2.0 line frames over stdio (`session/prompt`, shutdown, event fold) against recorded wire evidence; `runner.ts` drives a headless one-shot; `contract.ts`/snapshots bind the profile closure; `framing.ts` defines prompt markers. | Locked to `node` + `dsh` and two fixed executable names; `trusted_shell` rejects shells other than system `zsh`/`bash` (`runtime-probe/src/lib.rs` lines 559-590); no generic manifest/alias registry or ACP/native-SDK drivers; the Node Hub is still the active dsh runner while NSH migration is pending (README lines 11-12); reusable process code is app/crate-specific rather than a standalone kernel; license is MIT, not Apache-2.0. |
| `herdr-app` | `defaults/programs.json` (`https://github.com/herdrdev/herdr-app/blob/3b155aa71d8945d8fc3c5fbeb2be9ac711ce7885/defaults/programs.json`) has 124 program entries, including 25 agent-related entries and 19 entries with `run`; `match`/`also` supplies aliases (`cursor`: `agent`,`cursor-agent`; `kimi`: `kimi-code`,`kimicodecli`; `antigravity`: `agy`; `copilot`: `github-copilot`; `grok`: `grok-build`; `qoder`: `qodercli`; `omp`: `oh-my-pi`); `src/programs.rs` merges per-field user overrides via `Entry::over`. | `src/programs.rs` (`installed`, `installed_here`, `installed_result`, `installed_line`) runs one shell (`-lic` on macOS/WSL, `-ic` elsewhere; fish-specific loop; `/bin/sh` fallback for non-posix shells) for all commands, runs `unalias --` before `command -v`, accepts a fixed `herdr-check-complete` sentinel and `herdr-has:` lines, and has a PowerShell `Get-Command` path; 30 s limit. | `src/spawn.rs` (`https://github.com/herdrdev/herdr-app/blob/3b155aa71d8945d8fc3c5fbeb2be9ac711ce7885/src/spawn.rs`) uses Unix `setsid()` for `detached_command` to avoid `/dev/tty` hangs and Windows `CREATE_NO_WINDOW` for console children; `src/remote_shell.rs` carries the same process-group/setsid test hygiene and shell launch wrapper. | No headless agent protocol framing; `src/remote_shell.rs` only frames shell discovery output with `herdr-check-complete`/`herdr-has:`; the program registry is launch metadata for PTY/TUI sessions. | Registry is TUI/PTY/OSC-focused; do not copy PTY/OSC terminal scraping into headless execution. Fixed sentinel is not a random nonce; probe prints no per-candidate absolute path and has no Rust-side canonical/ownership trust check; no per-candidate error isolation or alias-false-positive proof; 30 s timeout does not meet the `<150 ms` target; no ACP/SDK/RPC headless integration or independent process-tree reclaim proof. |

## Provenance notes

- Lead design input: `/Users/bibi/workspace/organizations/42ch/agents-hub/.mstar/projects/_default/references/agents-hub-harness-kernel-lead-design.md`.
- `herdr-app` metadata: `https://api.github.com/repos/herdrdev/herdr-app` (checked 2026-12-16; default branch `master`, license `apache-2.0`, head `3b155aa71d8945d8fc3c5fbeb2be9ac711ce7885`).
- `herdr-app` commit-pinned source URLs used above:
  - `https://github.com/herdrdev/herdr-app/blob/3b155aa71d8945d8fc3c5fbeb2be9ac711ce7885/defaults/programs.json`
  - `https://github.com/herdrdev/herdr-app/blob/3b155aa71d8945d8fc3c5fbeb2be9ac711ce7885/src/programs.rs`
  - `https://github.com/herdrdev/herdr-app/blob/3b155aa71d8945d8fc3c5fbeb2be9ac711ce7885/src/remote_shell.rs`
  - `https://github.com/herdrdev/herdr-app/blob/3b155aa71d8945d8fc3c5fbeb2be9ac711ce7885/src/spawn.rs`
- `nexus` ACP registry endpoint is `https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json` (fetched read-only on 2026-12-16; also referenced by `crates/nexus-acp-host/src/registry.rs`).
- `omp` ACP documentation URL cited by `path_scan.rs`: `https://omp.sh/docs/acp`; `hermes` ACP URL: `https://hermes-agent.nousresearch.com/docs/user-guide/features/acp`.
- All local paths above were checked to exist during the Task 1 scoped verification. `herdr-app` has no local checkout in this workspace; its evidence is the commit-pinned GitHub URLs and API metadata, which were fetched successfully.

## Synthesis for agents-hub

- Reuse `herdr-app`'s declarative override/alias model and batch-shell shape, but add a random nonce, absolute path capture, per-candidate failure isolation, and Rust-side trust checks.
- Reuse `runtime-probe`'s PATH ownership/executable/interpreter verification and bounded process-group reclaim; generalize it beyond `node`/`dsh` and beyond zsh/bash-only shell selection.
- Reuse `nexus-acp-host`'s official ACP transport and `nexus-agent-host`'s native SDK adapters only after replacing the hardcoded deny-all permission policy with an injectable policy callback and isolating it behind the NSHM boundary.
- Reuse `mindcore`'s omp RPC framing/zero-tool prelude as a driver pattern, not as shared kernel code; retain explicit refusal semantics for destination/model drift.
- License alignment remains required before extracting Apache-2.0 code from `nexus`, `mindcore`, or `herdr-app` into MIT `agents-hub`; `mstar-factory` is MIT.
