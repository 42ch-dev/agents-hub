# Candidate CLI Inventory (Step 0)

- Plan: `001-step0-fusion-baseline` Task 1
- Date: 2026-12-16
- Base commit: `392682b02276144e7019f585be0dc016c2a3b0ec`
- Verification mode: `scoped-check`
- Inputs: four sources in `docs/step0/evidence-matrix.md`, local `PATH` scan on this macOS arm64 host, and ACP Registry metadata at `https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json` (fetched read-only 2026-12-16).

## Classification vocabulary

- `native_sdk`: a local source adapter drives the CLI through a native SDK/structured protocol (`claude-codes`, `codex-codes`, `deepseek-harness-sdk`).
- `acp`: source or ACP Registry metadata provides an Agent Client Protocol headless launch (stdio/ACP). Entries known only from registry metadata are **unverified** until a handshake is run.
- `rpc`: local source drives a CLI-specific headless JSON-line RPC (here `omp --mode rpc`).
- `detection-only`: source has a registration/detection entry (or only a TUI/PTY recipe), but no headless protocol is verified for this command. TUI/PTY recipes are explicitly excluded as transport evidence.
- `missing`: no executable/run command and no headless transport evidence was found (for example, a registry display entry without `run`).

Verification labels: `source-verified` means a local source file directly implements or documents the headless protocol; `registry-only (unverified)` means only ACP Registry metadata establishes ACP; `detection-only (unverified)` means no headless protocol was verified; `missing (unverified)` means no executable/transport evidence. `local` records whether the canonical command was found on `PATH` on 2026-12-16; local presence does not verify protocol behavior.

## Alias normalization and exclusions

- Canonical `cursor-agent` aliases: `agent`, `cursor`. Local `agent` and `cursor-agent` are symlinks to the same target (`/Users/bibi/.local/share/cursor-agent/versions/2026.11.22-e9042b2/cursor-agent`).
- Canonical `omp` alias: `oh-my-pi`.
- `dsh` is distinct from `dsh-tui` (Herdr's TUI entry); `deepseek` is a separate Nexus detection row, not an alias of `dsh`.
- `opencode` is distinct from `opencode-cli`/`byok-opencode` (Nexus assigns separate provider IDs `opencode` and `byok-opencode`).
- `qwen` normalizes `qwen-code`; `qodercli` normalizes `qoder`; `copilot` normalizes `github-copilot`; `grok` normalizes `grok-build`; `kimi` normalizes `kimi-code`/`kimicodecli`; `agy` normalizes `antigravity`; `codebuddy` normalizes `codebuddy-code`; `vibe-acp` normalizes `vibe`/`mistral-vibe`; `muse` normalizes `muse-code`; `prime-agent` normalizes `prime`.
- Local false positives excluded: `continue` (bash builtin) and `forge` (Foundry unrelated binary). They are not AI harness candidates.

## Candidate inventory (38 candidates)

Evidence shorthand:
- `nexus/path_scan.rs` = `/Users/bibi/workspace/organizations/42ch/nexus/crates/nexus-agent-host/src/discovery/path_scan.rs` (lines 61-89 list all 27 Nexus commands; the remaining non-ACP rows after `omp`/`hermes` are described at lines 50-59 as unverified detection-only rows, while native adapters for `claude`/`codex`/`dsh` live in separate provider sources).
- `nexus/claude.rs`, `nexus/codex.rs`, `nexus/dsh.rs` = `/Users/bibi/workspace/organizations/42ch/nexus/crates/nexus-agent-host/src/providers/native_cli/{claude,codex,dsh}.rs`.
- `mind/process.ts` = `/Users/bibi/workspace/organizations/42ch/mindcore/apps/mind-viewer/src/reasoning/process.ts` (lines 385-425 spawn `omp --mode rpc`).
- `mstar/sdk-runner.ts` = `/Users/bibi/workspace/ai/mstar-factory/packages/hub/src/dsh/sdk-runner.ts`; `mstar/runner.ts` = `/Users/bibi/workspace/ai/mstar-factory/packages/hub/src/dsh/runner.ts`.
- `herdr/programs.json` = `https://github.com/herdrdev/herdr-app/blob/3b155aa71d8945d8fc3c5fbeb2be9ac711ce7885/defaults/programs.json`.
- `ACP registry` = `https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json` (entry id/args cited in the evidence column).
- `omp ACP docs` = `https://omp.sh/docs/acp`; `hermes ACP docs` = `https://hermes-agent.nousresearch.com/docs/user-guide/features/acp`.

| id | command | aliases | transport | local PATH | verification | source evidence |
|---|---|---|---|---|---|---|
| `claude` | `claude` | `claude-code` | `native_sdk` | absent | source-verified | `nexus/claude.rs` uses `claude-codes` stream-json; `herdr/programs.json` `claude` alias `claude-code`. |
| `codex` | `codex` | `-` | `native_sdk` | found (`/opt/homebrew/bin/codex`, `codex-cli 0.177.4`) | source-verified | `nexus/codex.rs` uses `codex-codes` app-server JSON-RPC; ACP registry also has separate `codex-acp` wrapper. |
| `dsh` | `dsh` | `-` | `native_sdk` | found (`/Users/bibi/.local/state/fnm_multishells/33311_1797242160365/bin/dsh`, `0.3.0-rc.2`) | source-verified | `nexus/dsh.rs` uses `deepseek-harness-sdk`; `mstar/sdk-runner.ts` drives `dsh --profile sdk` JSON-RPC 2.0 over stdio. |
| `omp` | `omp` | `oh-my-pi` | `acp` | found (`/opt/homebrew/bin/omp`, `omp/19.7.0`) | ACP route source-doc and local CLI help verified (`omp acp`); rpc source-verified; live handshake unverified | `nexus/path_scan.rs` maps `omp` to `&["acp"]` with `omp ACP docs` (route `omp acp`); local `omp acp --help` confirms "Run omp as an ACP (Agent Client Protocol) server over stdio" (`omp --help` also lists `--mode acp`, not the Nexus launch route); `mind/process.ts` also implements `omp --mode rpc` protocol v2. |
| `hermes` | `hermes` | `-` | `acp` | absent | doc-verified in source; live handshake unverified | `nexus/path_scan.rs` maps `hermes` to `&["acp"]` with `hermes ACP docs`. |
| `vela` | `vela` | `-` | `detection-only` | absent | detection-only (unverified) | `nexus/path_scan.rs` row `vela` → provider `amr`, no ACP args and no protocol implementation. |
| `devin` | `devin` | `-` | `acp` | absent | registry-only (unverified) | ACP registry id `devin` binary args `["acp"]`; Nexus row is detection-only. |
| `opencode` | `opencode` | `opencode-v2` | `acp` | found (`/opt/homebrew/bin/opencode`, `v2.3.2`) | InitializeResponse handshake verified 2026-12-16 — see cold-start-baseline.md §3 | ACP registry `opencode`/`opencode-v2` binary `./opencode` args `["acp"]`; Nexus row is detection-only. |
| `opencode-cli` | `opencode-cli` | `byok-opencode` | `detection-only` | absent | detection-only (unverified) | `nexus/path_scan.rs` row `opencode-cli` → provider `byok-opencode`, no headless args. |
| `traecli` | `traecli` | `trae-cli` | `detection-only` | absent | detection-only (unverified) | `nexus/path_scan.rs` row `traecli` → provider `trae-cli`, no headless args. |
| `grok` | `grok` | `grok-build` | `acp` | absent | registry-only (unverified) | ACP registry id `grok-build` package `@xai-official/grok` args `agent stdio`; Herdr `grok` matches `grok-build`. |
| `kimi` | `kimi` | `kimi-code`,`kimicodecli` | `acp` | found (`/Users/bibi/.kimi-code/bin/kimi`, `2.7.2`) | InitializeResponse handshake verified 2026-12-16 — see cold-start-baseline.md §3 | ACP registry `kimi` binary args `["acp"]` and `kimi-code` package args `["acp"]`; Herdr match lists both aliases; Nexus row is detection-only. |
| `cursor-agent` | `cursor-agent` | `agent`,`cursor` | `acp` | found (`/Users/bibi/.local/bin/cursor-agent`, `2026.11.22-e9042b2`; `agent` same target) | registry-only (unverified live) | ACP registry id `cursor` binary `cursor-agent` args `["acp"]`; Herdr `cursor` run `agent` and match `agent`,`cursor-agent`; Nexus scans `cursor-agent`. |
| `qwen` | `qwen` | `qwen-code` | `acp` | absent | registry-only (unverified) | ACP registry id `qwen-code` package args `["--acp","--experimental-skills"]`; Nexus row `qwen` → provider `qwen-code`. |
| `qodercli` | `qodercli` | `qoder` | `acp` | found (`/Users/bibi/.local/bin/qodercli`, `1.1.103`) | registry-only (unverified live) | ACP registry id `qoder` package `@qoder-ai/qodercli` args `["--acp"]`; Herdr run `qodercli`; Nexus scans `qodercli` → provider `qoder`. |
| `copilot` | `copilot` | `github-copilot` | `acp` | absent | registry-only (unverified) | ACP registry id `github-copilot-cli` package `@github/copilot` args `["--acp"]`; Herdr run `copilot` match `github-copilot`; Nexus row detection-only. |
| `amp` | `amp` | `amp-acp` | `acp` | absent | registry-only (unverified) | ACP registry id `amp-acp` binary `./amp-acp`; Nexus row `amp` → provider `amp-acp`; no local handshake. |
| `kiro-cli` | `kiro-cli` | `kiro` | `acp` | absent | registry-only (unverified) | ACP registry id `kiro` binary `kiro-cli` args `["acp"]`; Herdr run `kiro-cli`; Nexus row detection-only. |
| `kilo` | `kilo` | `-` | `acp` | absent | registry-only (unverified) | ACP registry id `kilo` binary `./kilo` args `["acp"]`; Nexus row detection-only. |
| `vibe-acp` | `vibe-acp` | `vibe`,`mistral-vibe` | `acp` | absent | registry-only (unverified) | ACP registry id `mistral-vibe` binary `./vibe-acp`; Nexus row `vibe-acp` → provider `vibe` (detection row only). |
| `deepseek` | `deepseek` | `-` | `detection-only` | absent | detection-only (unverified) | `nexus/path_scan.rs` row `deepseek` → provider `deepseek`, no headless args; not the same command as `dsh`. |
| `aider` | `aider` | `-` | `detection-only` | absent | detection-only (unverified) | `nexus/path_scan.rs` row `aider`, no headless args. |
| `agy` | `agy` | `antigravity` | `acp` | found (`/Users/bibi/.local/bin/agy`, `1.5.31`) | InitializeResponse handshake verified 2026-12-16 — see cold-start-baseline.md §3 | ACP registry id `antigravity-acp` binary args `["acp","--process-per-session"]`; Herdr run `agy` match `agy`; Nexus row `agy` → provider `antigravity-acp`. |
| `reasonix` | `reasonix` | `-` | `detection-only` | absent | detection-only (unverified) | `nexus/path_scan.rs` row `reasonix`, no headless args. |
| `codebuddy` | `codebuddy` | `codebuddy-code` | `acp` | absent | registry-only (unverified) | ACP registry id `codebuddy-code` package `@tencent-ai/codebuddy-code` args `["--acp"]`; Nexus row `codebuddy` → provider `codebuddy-code`. |
| `mimo` | `mimo` | `-` | `detection-only` | absent | detection-only (unverified) | `nexus/path_scan.rs` row `mimo`, no headless args. |
| `atomcode` | `atomcode` | `-` | `detection-only` | absent | detection-only (unverified) | `nexus/path_scan.rs` row `atomcode`, no headless args. |
| `pi` | `pi` | `-` | `detection-only` | absent | detection-only (unverified) | Herdr `programs.json` has TUI run `["pi"]` only; ACP registry has a separate `pi-acp` wrapper/package, not verified for direct `pi`. |
| `pig` | `pig` | `-` | `detection-only` | absent | detection-only (unverified) | Herdr `programs.json` TUI run `["pig"]` only; no headless evidence. |
| `goose` | `goose` | `-` | `acp` | absent | registry-only (unverified) | ACP registry id `goose` binary `./goose` args `["acp"]`; Herdr TUI run `["goose"]` is not used as headless evidence. |
| `crush` | `crush` | `-` | `detection-only` | absent | detection-only (unverified) | Herdr `programs.json` TUI run `["crush"]` only; no headless evidence. |
| `gemini` | `gemini` | `-` | `acp` | absent | registry-only (unverified) | ACP registry id `gemini` package `@google/gemini-cli` args `["--acp"]`; Herdr TUI run `["gemini"]` is not used as headless evidence. |
| `mastracode` | `mastracode` | `-` | `missing` | absent | missing (unverified) | Herdr `programs.json` entry has no `run`; no ACP registry or local-source headless evidence found. |
| `muse` | `muse` | `muse-code` | `acp` | absent | registry-only (unverified) | ACP registry id `muse-code` binary `./muse` args `["acp"]`; Herdr entry has no `run` (no TUI evidence used). |
| `command-code` | `command-code` | `-` | `missing` | absent | missing (unverified) | Herdr `programs.json` entry has no `run`; no headless evidence found. |
| `prime-agent` | `prime-agent` | `prime` | `missing` | absent | missing (unverified) | Herdr `programs.json` entry has no `run`; no headless evidence found. |
| `ollama` | `ollama` | `-` | `detection-only` | found (`/usr/local/bin/ollama`, `0.40.19`) | detection-only (unverified) | Herdr `programs.json` entry has no `run`; local CLI exists but no ACP/native-SDK headless harness evidence was found. |
| `dsh-tui` | `dsh-tui` | `-` | `detection-only` | absent | detection-only (unverified) | Herdr TUI run `["dsh-tui"]` only; headless `dsh` is classified separately as `native_sdk`. |

## Local PATH scan evidence

Command run on 2026-12-16:

```sh
for c in claude codex dsh omp hermes vela devin opencode opencode-cli traecli \
  grok kimi cursor-agent qwen qodercli copilot amp kiro-cli kilo vibe-acp \
  deepseek aider agy reasonix codebuddy mimo atomcode pi pig goose crush \
  gemini mastracode muse command-code prime-agent ollama dsh-tui; do
  p=$(command -v "$c" 2>/dev/null || true); printf '%-14s %s\n' "$c" "${p:-ABSENT}"
done
```

Observed canonical commands present: `codex`, `dsh`, `omp`, `opencode`, `kimi`, `cursor-agent`, `qodercli`, `agy`, `ollama`. All remaining canonical commands were `ABSENT`. Alias `agent` resolves to the same target as `cursor-agent`; alias `qoder` was also present at `/Users/bibi/.qoder/entry/qoder`.

## Summary counts

- Total candidates: 38 (requirement: 30+).
- Transport totals: `native_sdk` 3; `acp` 19; `detection-only` 13; `missing` 3; `rpc` 0 as a primary label (omp's rpc path is recorded as a secondary verified route under `acp`).
- Local PATH matches: 9 canonical commands (plus `agent` and `qoder` aliases).
- Unverified protocol claims: every remaining `registry-only`, `detection-only`, and `missing` row is explicitly marked unverified; no live model/provider call or handshake was performed in Task 1. The three local ACP rows (`opencode`, `kimi`, `agy`) were later handshake-verified for `InitializeResponse` in Task 3 (see `cold-start-baseline.md` §3).
