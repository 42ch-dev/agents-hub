# Hosts and platforms

<!-- version-pin-exempt: observed-environment -->

`agents-hub` provides a Rust kernel crate (`agents-hub`) and an opaque Native Shell
boundary crate (`agents-hub-nshm`). This page lists version and feature facts, host
choices, platform support, CI triggers, development tooling, and workspace layout.

## Version and feature facts

| Fact | Value |
|---|---|
| Rust edition | `2024` |
| agents-hub MSRV (rust-version) | `1.89` |
| agents-hub-nshm MSRV (rust-version) | `1.97` |
| agents-hub default features | `all-drivers` |
| agents-hub features | `acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `omp-structured-shot`, `pi-rpc`, `all-drivers` |
| agents-hub-nshm default features | `none` |
| agents-hub-nshm features | `acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `omp-structured-shot`, `pi-rpc`, `all-drivers` |
| nsh-core | `0.11.0` |

Each crate declares its own `rust-version`, and CI checks each manifest separately.
`agents-hub` enables `all-drivers` by default. Pass `default-features = false` for a
kernel-only build and enable individual driver features as needed. `agents-hub-nshm`
uses an empty default feature set and forwards `all-drivers` or individual driver
features to `agents-hub`. No built-in driver carries an Experimental tier label;
`omp-structured-shot` reports its code-level support levels normally.

## Rust and Native Shell hosts

| Host | Crate | Surface |
|---|---|---|
| Rust | `agents-hub` | Kernel contracts, manifest, pure-Rust discovery, executable trust, opaque runtime handles, supervision and reclaim proofs, host traits, and feature-gated drivers. |
| Native Shell | `agents-hub-nshm` | Native Shell 0.11 module exposing only `AgentsHub` and `Session` over the kernel. Forwards individual driver features and `all-drivers`. |

Choose `agents-hub` for Rust services, CLIs, and applications that embed the kernel
in process. Choose `agents-hub-nshm` for Native Shell 0.11 apps that need a JavaScript
boundary that hides commands, paths, process handles, and environment details. Both
crates publish docs.rs metadata with `all-features` and `docsrs` doc-cfg annotations.

Driver child processes on both hosts inherit your caller environment unchanged, and
the kernel handles no provider secrets. Read [Credentials and process
environment](concepts-and-security.md#credentials-and-process-environment) for the
authoritative credential, environment, and host-auth policy.

## OS, architecture, shells and CI

| Platform | Status | Details |
|---|---|---|
| Linux (`x86_64`, `aarch64`) | Supported in code | Unix process-group supervision and enumeration. Pull-request CI runs Linux jobs on `ubuntu-latest`. |
| macOS (`x86_64`, `aarch64`) | Supported in code | Unix process-group supervision and enumeration. A dedicated off-PR macOS workflow runs on the self-hosted macOS ARM64 runner (`[self-hosted, macOS, ARM64]`) for main pushes, the daily schedule, and manual dispatch. |
| Windows | Supported in code | NTFS DACL/SID executable trust, `PATHEXT`/`.cmd` discovery with validated batch invocation, and Win32 Job Object supervision with PID-list reclaim observation. A dedicated off-PR Windows workflow runs on `windows-latest` for main pushes, the daily schedule, and manual dispatch. |

Pull-request CI runs on Ubuntu Linux only. The dedicated `.github/workflows/macos.yml`,
`.github/workflows/windows.yml`, and `.github/workflows/nix.yml` workflows run off PR
on pushes to `main`, the daily `schedule`, and `workflow_dispatch`: macOS runs nextest
for `agents-hub`, `agents-hub-fixtures`, `agents-hub-nshm`, `agents-hub-conformance`,
and `agents-hub-dev` plus workspace doctests with `all-drivers` on the self-hosted
macOS ARM64 runner (`[self-hosted, macOS, ARM64]`), Windows runs clippy, checks
`agents-hub-nshm` and runs library plus explicit Windows integration tests
(`handles_windows`, `discovery_windows`, and the Windows reclaim tests) on
`windows-latest`, and Nix validates the locked flake and dev shell on `ubuntu-latest`.
The Windows lane covers NTFS DACL executable trust, `PATHEXT`/`.cmd` discovery and
Win32 Job Object supervision with PID-list reclaim observation.

Discovery scans the merged caller `PATH` (or an explicit `ProbeEnv` `PATH` override)
in pure Rust and applies cross-platform `PathEnrichment`: heuristic directories are
appended after the caller's `PATH`, while explicit `extra_dirs` are prepended before
it. Heuristic candidates include home-managed tool directories, `VOLTA_HOME` or
`NVM_DIR` paths, Nix profile directories (`~/.nix-profile/bin`,
`~/.local/state/nix/profile/bin`, `/etc/profiles/per-user/$USER/bin`,
`/nix/var/nix/profiles/default/bin`, `/run/current-system/sw/bin`), and on macOS
`/etc/paths` plus sorted `/etc/paths.d/*` entries. `DiscoveryOptions` (`login_shell`,
`extra_dirs`) and `AgentsHub::discover_with_options` (NSHM `hub.discover(options?)`)
carry explicit overrides. Login-shell probing through
`Discovery::run_with_login_shell` is an explicit opt-in. It probes `zsh`, `bash`, and
`fish` with `/bin/sh` fallback under the real `HOME` of the invoking user. Discovery
runs no login shell by default and has no PowerShell or `cmd` probe. On Windows,
bare command names resolve through case-insensitive `PATHEXT` extensions (`.exe`
first; default `.COM;.EXE;.BAT;.CMD`), `.cmd`/`.bat` programs are invoked through a
validated batch path that rejects `cmd.exe` metacharacters and quoting hazards with
`INVALID_INPUT` without echoing argv, and executable trust validates the file's NTFS
owner and DACL instead of Unix mode bits: the owner must be the current user,
`SYSTEM`, `Administrators`, or `TrustedInstaller`, and write-capable ACEs may name
only those trusted SIDs; one canonical file is verified without following shebang
lines.

### Optional Nix container-mode tooling

`flake.nix` pins a fenix Rust `1.97.0` toolchain source and commits a `flake.lock`
that locks its inputs. Its devShell provides that Rust toolchain, Node, and basic
POSIX/build tools (`bash`, `jq`, `pkg-config`, `openssl`, `coreutils`, `gnugrep`,
`findutils`, `curl`, `gnutar`, `gzip`, `xz`) for the fixed Rust/Node development
environment; it does **not** preinstall the 26 harness CLIs. The dedicated off-PR
`.github/workflows/nix.yml` workflow runs on pushes to `main`, the daily `schedule`,
and `workflow_dispatch`; on `ubuntu-latest` it validates
`nix flake metadata --no-update-lock-file --no-write-lock-file --json`
(with `git diff --exit-code flake.lock`), `nix flake check --no-build`, and
the locked `nix develop` shell (`rustc --version && node --version`). The
`container` mode of the real-binary matrix requires `nix develop` and discovers
host/Nix-profile harness binaries through the runner's private symlink `HOME`; it
remains optional tooling outside PR CI.

## Verification evidence

Dated installed-host and workspace verification records are kept in
[CHANGELOG.md](../CHANGELOG.md). PR CI verifies formatting, clippy across feature sets,
tests, MSRVs, rustdoc, Native Shell consumers, and docs on every Ubuntu Linux run; the
dedicated off-PR workflows cover macOS, Windows, and Nix. Driver behavior
in the support matrix is backed by deterministic fixture tests, not by assuming every
built-in host binary is installed; live evidence tiers, including the single-host,
single-version `omp 19.8.14` round, are recorded in [supported
harnesses](supported-harnesses.md#verification-tiers). For two-tier host-auth
classification and installed-host auth limits, see [Host-owned authentication and
sanitized refusal](concepts-and-security.md#host-owned-authentication-and-sanitized-refusal).

## Desktop workbench

[`apps/workbench`](../apps/workbench/README.md) is the Native Shell 0.11 desktop
acceptance app `dev.42ch.agents-hub.workbench` (manifest name `agents-hub-workbench`).
It discovers runtimes, inspects profile bindings, probes runtimes, and runs Agentic,
PureReasoning, and StructuredShot sessions with streaming frames, refusal views, and
reclaim proofs. Its manifest enables `agents-hub-nshm` with `all-drivers` and includes
the non-published `agents-hub-dev` crate for development Mock and fixture behavior.

In **Real (default)** mode, the workbench forwards the effective `model` (catalog
selection or manual override) to both `agentic` and `structured_shot` sessions when
the matched `ProfileBindingView.supportsModelSelection` is `true`, and includes
`provider` only when `supportsModelProvider` is `true`. Manual `modelId` override
is decoupled from `ModelCatalogView.customizable`, `catalogAvailable`, and catalog
refusals: it stays editable per `destinationFieldEditable("modelId")` (Real mode,
`agentic`/`structured_shot`, no open/opening/closing session, and binding
`supportsModelSelection`) even with no catalog (`catalogAvailable === false`), a
read-only catalog, or an `UNSUPPORTED` catalog refusal. Manual `provider` override
in the workbench additionally requires `supportsModelProvider` and, when a catalog
is loaded, at least one surviving `kind === "real"` provider row — independent of
`customizable`, `catalogAvailable`/`catalogTier`, and `catalogRefusal`. Read-only
`catalog` catalogs (such as `codex`) and `default_only` catalogs (such as `dsh`)
with real providers allow provider override, and so do absent,
`session_advertised`/`unavailable`, or refused catalogs where no catalog is loaded;
a loaded `host_managed`-only catalog does not. `effectiveProviderOverride` forwards
any trimmed non-blank typed provider id other than `"host_managed"` — including
unknown ids or `harnessId` when typed — without requiring catalog membership, and
omits `provider` for `"host_managed"` or a `host_managed`-only catalog. Callers
should pass a real provider id when they have one, never pass `"host_managed"`, and
omit `provider` when the catalog is `host_managed`-only or marks that provider
`host_managed`; kernel admission requires `supports_model_provider` and a
`safe_catalog_name`-valid provider id rather than catalog membership, and the
driver adjudicates the model/provider pair. `api` and `baseUrl` inputs still
require `customizable && customize()`. It displays a
binding selector when more than one binding owns the active profile, per-binding
`hostAuth` badges, the `PermissionMode` selector (`none` / `denyAll` default /
`default` / `allowAll` / `interactive`), HITL approval prompts, multimodal
attachments, resume token + Resume, `SandboxPolicy`/`instructions`/`maxTurns`,
mid-turn `steer()`, `Plan`/structured `tool_call_update`/rich `UsageView` rendering,
sanitized discovery failure reasons, and `outcome.usage` summaries. Sessions pass an
explicit `timeoutMs` of `30_000` and have no request-level deadline field.
Inspection resolves a binding row via `bindingForProfile` for the profile: an
explicitly selected binding is used only when it is among the profile's binding
candidates (a non-null selected binding not among them resolves to no row), and
the default binding candidate (the first `ready` candidate or the first candidate
overall) applies only when no binding is selected. Inspection calls
`hub.inspectProfileBinding(runtime, binding, profile)` with that binding when a
row resolves and falls back to `hub.inspectProfile(runtime, profile)` only when
no row resolves (the profile has no binding candidates, or a non-null selected
binding is not among them) for
capabilities, support levels, `supportsModelSelection`, `supportsModelProvider`,
`supportsReasoningEffort`, `supportsServiceTier`, and `hostAuth`, and refreshes when
the selected binding or profile changes. In Real `pure_reasoning` mode with a
customizable catalog, Customize enables the `provider` and `modelId` overrides (Loopback
stays locked); `agentic`/`structured_shot` provider override uses
`effectiveProviderOverride`/`providerOverridePermitted` (independent of catalog tier
and refusal, unknown ids and `harnessId` pass through, `"host_managed"` is omitted).
The Provider & Models card does not fabricate an `UNSUPPORTED` refusal for skipped
`session_advertised`/`unavailable` tiers (amber tier label; red only for a real
`listModels` refusal), preserves observed `sessionAdvertisedModels`/`sessionCurrentModel`
across session close (cleared only on host/runtime/mode switch or the Discovery-panel
Refresh (`discover()`), not the Provider & Models catalog Refresh), and makes
advertised models clickable: a click fills the `modelId` override and, when
`model.provider` is non-blank, also syncs `override.provider` to its trimmed value;
unless a turn is sending, an open `acp` session also calls
`session.setModel({ modelId })`, and an open `pi-rpc` session also calls
`session.setModel({ provider, modelId })` preferring the trimmed `model.provider`
over the trimmed `effectiveConsent().provider` when that provider is non-blank and
not `"host_managed"` (PiRPC requires an explicit provider; otherwise the click fills
the override only). A successful `setModel` updates the observed current model and
clears `turnRefusal`. The Console adds editable `outputSchema` (must be a JSON object)
and optional `instructions` inputs (non-object or invalid schema JSON is refused
before send with `console.invalidOutputSchema`), renders `FrameView::Plan` frames, shows
`promptDispatched` on refusals, and keeps `close-session` clickable while a turn is
sending. `closeSession()` resets `turnToken`/`sending`/`cancelling` only after
`close()` succeeds (leaving them unchanged on a close refusal, and `cancelTurn()` is
a no-op while `closing()`).

The Provider & Models card consumes `AdaptationView.catalogTier` (`catalog`,
`default_only`, `session_advertised`, `unavailable`) and `catalogReason` for its
localized tier and reason labels rather than treating every non-catalog host as a
generic failure. `ModelCatalogView` supplies `providers` (`ProviderView` with `kind`
`"real"` or `"host_managed"`, `displayName`, `isDefault`, and `canEdit`), `source`,
`customizable`, `readonlyReason`, `harnessId`, `defaultProvider`, `defaultModel`,
and `droppedCount` (sanitized omission count only). `host_managed` rows are shown
explicitly as host-managed destinations and are never disguised as real providers
or given `provider.id = harness_id`. `loadCatalog` calls `hub.listModels` for
`catalogAvailable === true` and for `catalogTier === "default_only"` (such as `dsh`),
rendering the loaded `defaultProvider`/`defaultModel` destination under amber
`Default model only` status without an `UNSUPPORTED` banner; only other
`catalogAvailable === false` tiers skip `listModels`. The source label uses
customizable source copy for `customizable: true` catalogs and read-only source copy
otherwise. After opening a session, the workbench loads
`session.advertisedModels()` and `session.currentModel()` best-effort and the
Inspector shows the catalog tier, default model, and session models when available.

The workbench grants only `${dataDir}` filesystem writes plus the optional development
environment variables `AGENTS_HUB_LOOPBACK_BASE_URL`, `AGENTS_HUB_LOOPBACK_MODEL`, and
`AGENTS_HUB_LOOPBACK_PROGRAM`. Its **Loopback / Mock** mode uses the non-published
`crates/agents-hub-dev` crate and the `127.0.0.1`-only helper
`apps/workbench/scripts/loopback-server.ts`. Neither is linked into a published
kernel or boundary crate. Production drivers have no loopback URL inference or
isolated-`HOME` rewriting, so local inference servers are ordinary host-configured
destinations reached through your caller environment.

Key paths:

- `apps/workbench/nsh.json`: app manifest with features, capabilities, and locales.
- `apps/workbench/App.tsx`: app entry point.
- `apps/workbench/src/workbench.tsx`: workbench component and session flows.
- `apps/workbench/scripts/loopback-server.ts`: development loopback helper.

Run `nsh check`, `nsh test` (the headless debug suite used in CI with
`CARGO_PROFILE_DEV_DEBUG=0` and `CARGO_PROFILE_TEST_DEBUG=0`), `nsh test --release`,
or `nsh dev` from `apps/workbench`. CI also keeps Native Shell consumer build caches
warm across runs (`nsh` target directories and `~/.cache/nsh`) keyed by toolchain and
`nsh` version.

## Workspace crate map

| Crate | Publishable | Role |
|---|---|---|
| `crates/agents-hub` | yes | Kernel contracts, manifest, pure-Rust discovery, trust verification, supervision, reclaim proofs, drivers, and examples. |
| `crates/agents-hub-nshm` | yes | Opaque Native Shell 0.11 boundary over `agents-hub`. |
| `crates/agents-hub-dev` | no (`publish = false`) | Development-only `DevAgentsHub` and `DevSession`, Mock fixtures, and optional loopback wrapping. Its `supervise` module re-includes `crates/agents-hub/src/supervise/{reclaim,request,spawn,tree}.rs` (and `win32_job.rs` on Windows) through `#[path]` attributes. |
| `crates/agents-hub-fixtures` | no (`publish = false`) | Deterministic fixture binaries and fixture-driven driver tests. |
| `crates/agents-hub-conformance` | no (`publish = false`) | Black-box conformance suite and real-binary matrix runner. |
| `crates/agents-hub-loopback` | no (`publish = false`) | Test-only deterministic OpenAI and Anthropic loopback fixture crate. |

Published packages contain no test-only Cargo feature, fixture binary, or mock
driver. `crates/agents-hub/Cargo.toml` uses an explicit `include` allowlist for the
published package, so `examples/readonly_catalog.rs` (a QA-only example) and other
untracked examples are excluded from the crate package while
`examples/discover_and_run.rs` is included. Development crates reach the kernel only
through public extension points such as `Driver`, `AgentsHub::with_drivers`,
`AgentsHub::register_driver`, manifest types, and `VerifiedRuntime::verify`.

## Examples and fixtures

- `crates/agents-hub/examples/discover_and_run.rs`: minimal Rust discovery, profile support, probe, session, and reclaim example. Run `cargo run -p agents-hub --example discover_and_run --features all-drivers`.
- [`examples/mind-viewer-pure-reasoning`](../examples/mind-viewer-pure-reasoning/README.md): Native Shell PureReasoning prototype.
- [`examples/mstar-factory-desktop`](../examples/mstar-factory-desktop/README.md): Native Shell probe, session, `mcpServers` wiring, and reclaim prototype.
- `fixtures/agents-hub-consumer`: Native Shell boundary consumer tests.
- [`apps/workbench`](../apps/workbench/README.md): Native Shell 0.11 desktop workbench.

## Known limitations and roadmap

- **Local-only testing crate:** Native Shell testing helpers live in the non-published workspace crate `crates/agents-hub-dev` (`publish = false`); no standalone testing crate is published to crates.io. Its `supervise` module re-includes `crates/agents-hub/src/supervise/{reclaim,request,spawn,tree}.rs` (and `win32_job.rs` on Windows) through `#[path]` attributes.
- **Optional Nix container tooling:** `flake.lock` is committed and the off-PR `nix.yml` workflow validates it; `nix develop` provides pinned Rust/Node development tooling (not the harness CLIs) and remains optional tooling outside PR CI. This does not affect crate publishing.
- **Windows runtime:** supported in code and verified off-PR on `windows-latest` (NTFS DACL/SID executable trust, `PATHEXT`/`.cmd` discovery with validated batch invocation, and Win32 Job Object supervision with PID-list reclaim observation). There is no PowerShell or `cmd` login-shell probe.
- **Unix process-group scope:** reclaim observes and signals the supervised process group; a descendant that calls `setsid()` escapes that group and is not observed by the group-scoped ladder.
- **Dated verification:** installed-host observations and limits are recorded per date in [CHANGELOG.md](../CHANGELOG.md) rather than generalized as current guarantees.
- **Terminal UI:** There is no PTY or TUI transport.
