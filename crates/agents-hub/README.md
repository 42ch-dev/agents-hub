# agents-hub

`agents-hub` is the local harness kernel for Rust. It discovers verified coding-agent harnesses on your `PATH`, opens bounded headless sessions, streams ordered frames, and proves process-tree reclaim on close.

Run `cargo add agents-hub` to install the crate with its default `all-drivers` feature set. You can also declare `agents-hub = "<version>"` with the version published on crates.io. The crate uses Rust edition 2024 and has MSRV `1.89`. For a slim kernel-only build, use `agents-hub = { version = "<version>", default-features = false }`.

## Minimal example

This example discovers installed harnesses, opens the first runtime that admits an `agentic` profile, runs one turn, and closes the session with a reclaim proof. Add `tokio` with the `macros` and `rt-multi-thread` features to your binary.

```rust,no_run
use std::time::Duration;

use agents_hub::{AgentsHub, Discovered, SessionOptions, TurnFrame, TurnRequest};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let hub = AgentsHub::new().with_cwd(std::env::current_dir()?);
    let report = hub.discover_default().await?;

    for (_, verdict) in report.candidates {
        let Discovered::Verified(runtime) = verdict else { continue };
        let options = SessionOptions::new(hub.cwd())
            .with_timeout(Some(Duration::from_secs(60)));
        let session = match hub.open_session(&runtime, options).await {
            Ok(session) => session,
            Err(error) => {
                eprintln!("open refused: {}", error.code.as_str());
                continue;
            }
        };
        let mut frames = Vec::<TurnFrame>::new();
        let result = session
            .turn(TurnRequest::Agentic { prompt: "Reply with OK".to_owned() }, &mut frames)
            .await;
        let proof = session.close().await?;
        let outcome = result?;
        println!("stop={:?} frames={} reclaim={:?}", outcome.stop, frames.len(), proof.class());
        break;
    }
    Ok(())
}
```

`SessionOptions::new` defaults to `SessionProfile::Agentic` and `PermissionMode::DenyAll`. An empty `cwd` passed to `open_session` uses `hub.cwd()`. `hub.discover_default()` and `hub.discover(&env)` scan the merged caller `PATH` in pure Rust with `PathEnrichment` (heuristic directories appended after the caller `PATH`, explicit `extra_dirs` prepended; Nix profile directories and macOS `/etc/paths` + `/etc/paths.d/*` included); use `DiscoveryOptions` with `hub.discover_with_options(options)` for `login_shell` (runs the user shell under the real `HOME`) or `extra_dirs`. On Windows, bare commands resolve through case-insensitive `PATHEXT` extensions (`.exe` first), and `.cmd`/`.bat` programs are invoked through a validated batch path. The former dead `Entry.probe` field is removed. See the [Rust quickstart](https://github.com/42ch-dev/agents-hub/blob/main/docs/quickstart-rust.md) for a walkthrough that checks `supported_profiles` and handles turn refusals explicitly.

## Features

`default` enables `all-drivers`. Use `default-features = false` to build only the kernel, then enable the drivers you need.

| Feature | Driver |
|---|---|
| `acp` | ACP over stdio. |
| `claude` | Claude Code SDK. |
| `codex` | Codex app-server. |
| `dsh` | DeepSeek Harness SDK. |
| `omp-rpc` | `omp --mode rpc` PureReasoning. |
| `omp-structured-shot` | Experimental. `omp --mode json` StructuredShot over the `headless` transport. |
| `pi-rpc` | Pi JSONL RPC. |
| `all-drivers` | Enables all seven drivers above. |

The embedded `harnesses.json` manifest uses schema version 2 and declares 26 hosts with 29 execution-profile bindings. Opening a profile whose driver feature is disabled returns `UNSUPPORTED`, and the refusal names the Cargo feature that supplies the driver.

## Session profiles and options

Sessions run under one of three profiles:

- `agentic`: multi-turn tool sessions on `acp`, `claude`, `codex`, `dsh`, and `pi-rpc`. Requests use `TurnRequest::Agentic { prompt }`.
- `pure_reasoning`: sealed single-turn reasoning on `omp-rpc`. Requests use `TurnRequest::PureReasoning(PureReasoning)` with an explicit consent `Destination` and output schema. A prelude seal checks the destination and session state before sending any prompt.
- `structured_shot`: structured-output tasks on `claude`, `codex`, and `omp-structured-shot` (Experimental). Requests use `TurnRequest::StructuredShot(StructuredShotTask::new(prompt, output_schema))`. Chain `.with_instructions(Some(...))` to add optional task-scoped instructions: `omp-structured-shot` and `claude` pass them as the sealed `--system-prompt` argument for each ephemeral process, and `codex` starts an ephemeral per-turn thread with `developer_instructions` so instructions never leak between turns or sessions. Codex maps a JSON-RPC `-32602` (`InvalidParams`) structured-schema rejection to `INVALID_INPUT`. Portable `output_schema` values stay in the strict-object JSON Schema subset: `type: "object"`, `additionalProperties: false`, all properties listed in `required`, nullable fields as `["<type>", "null"]`, and no `oneOf` + `const` discriminator idioms.

`SessionOptions.timeout` is the only overall turn deadline. Zero or unrepresentable values return `INVALID_INPUT`, and any positive `Duration` is accepted with no fixed upper cap. `SessionOptions.model` is admitted on `agentic` and `structured_shot` when the driver supports model selection, and is rejected with `INVALID_INPUT` on `pure_reasoning`. A `Some(provider)` model override additionally requires `supports_model_provider` (`acp`, `codex`, `dsh`, `omp-structured-shot`, and `pi-rpc`), returning `UNSUPPORTED` otherwise, and a provider string passing kernel `safe_catalog_name` rules, returning `INVALID_INPUT` when unsafe or malformed. Optional `reasoning_effort` and `service_tier` overrides (`with_reasoning_effort`, `with_service_tier`) require `supports_reasoning_effort` (`acp`, `claude`, `codex`, `dsh`, `omp-structured-shot`, `pi-rpc`) and `supports_service_tier` (`codex` only), returning `UNSUPPORTED` when unsupported and `INVALID_INPUT` when unsafe; both flags appear on `ProfileBindingAdaptation` and `ProfileBindingView`. Kernel admission does not require that provider ID to appear in the host catalog: callers should pass a real provider ID when they have one (a read-only `catalog` with `customizable: false` or a `default_only` catalog with a surviving `Real` provider can supply `provider`, independent of catalog `customizable` and `catalog_available`), and must never pass the `"host_managed"` sentinel. Omit `provider` (`None`) when the catalog is `host_managed`-only or marks that provider `host_managed` (`ProviderKind::HostManaged`, fixed `ProviderInfo.id = "host_managed"`, describes the host account's managed destination, not a provider override value). With no catalog (including `session_advertised`/`unavailable` tiers or a catalog refusal), callers may still pass a known typed provider ID — the reference Workbench forwards typed provider IDs, including unknown IDs — for the kernel and driver to adjudicate, or pass `model_id` alone (`provider: None`) under `supports_model_selection` to use the runtime default provider. `SessionOptions.binding` selects one named manifest binding when more than one binding owns the profile; a blank, unknown, or wrong-profile id returns `INVALID_INPUT`, and omitting it uses the first runnable binding in manifest order. `hub.probe_for_binding(runtime, binding_id, profile)` performs the prompt-free handshake for one named binding and records `host_auth` for that binding. `Session::set_model(selection)` switches an open session in place: the default returns `UNSUPPORTED`, `acp` updates its advertised model config option (accepting `provider` as validated selection metadata without sending it on the wire, rejecting `service_tier` with `UNSUPPORTED`, requiring an advertised thought-level option for `reasoning_effort`, and refusing during an active turn with `INVALID_INPUT`), `codex` stores a mid-session model selection and applies it on the next `turn/start` (refusing during an active turn with `INVALID_INPUT`), `pi-rpc` forwards `set_model` with an explicit `provider` (`INVALID_INPUT` when missing; applies `reasoning_effort` via `set_thinking_level` and rejects `service_tier` with `UNSUPPORTED`), and other built-in drivers return `UNSUPPORTED`. `Session::id()`, `Session::capabilities()`, and `Session::resume_token()` expose the opaque `ses_…` handle, measured narrowed capabilities, and the native resume token.

`AgentsHub::inspect_profile` and `AgentsHub::inspect_profile_binding` return one unified `ProfileBindingAdaptation` row for a verified runtime without spawning a driver, including `supports_model_provider`. `inspect_profile_binding` selects a named binding and returns `INVALID_INPUT` for a blank, unknown, or wrong-profile id. `AgentsHub::run_once` opens a session, runs one turn through the supplied `FrameSink`, and always closes the session, returning the turn outcome and reclaim proof.

`SessionOptions` also carries `approval_handler` (`with_approval_handler`), `sandbox_policy` (`with_sandbox_policy`, `SandboxPolicy::{HostDefault, ReadOnly, WorkspaceWrite, FullAccess}`), `instructions` (`with_instructions`), `max_turns` (`with_max_turns`), and `env` (`with_env`). `PermissionMode::Interactive` routes each permission request to `ApprovalHandler::approve(&self, ApprovalRequest) -> Result<ApprovalDecision, Refused>` and fails closed on a missing handler, handler error, or `Cancel`. `TurnRequest::Multimodal { content: Vec<ContentBlock> }` (or `TurnRequest::multimodal(blocks)`) carries `ContentBlock::{Text, ImageBase64, ImagePath, FileRef}` blocks on `agentic` sessions. `Session::resume_token()` returns the native token for `SessionOptions.resume`; `Session::steer(prompt)` delivers a mid-turn steering prompt (`codex`, `dsh`, and `pi-rpc` implement it; the default returns `UNSUPPORTED`).

## Model catalogs and session models

`AgentsHub::list_models(runtime)` reads only the verified host catalog binding (`Entry.catalog`), never the active execution profile:

- **Hub CLI sources:** sources with `CatalogSource::is_cli()` (`kimi_provider_list`, `opencode_models`, and `cli_recipe`) are executed by the hub without consulting a driver. `Manifest::validate` (run by `Manifest::parse`) rejects non-empty `recipes` on `kimi_provider_list` and `opencode_models` (`<source> does not accept declarative recipes`) and rejects an empty `cli_recipe` (`cli_recipe requires at least one recipe`). Thus `kimi_provider_list` and `opencode_models` always run their built-in commands, while `cli_recipe` runs its non-empty declared `CatalogBinding.recipes` in order until one yields models and reports `source: CliRecipe`.
- **Driver sources:** for non-CLI sources the hub uses a registered driver on the catalog binding transport that accepts `source` through `supports_catalog(source)`. If that driver is missing, rejects the source, or returns `UNSUPPORTED`, the hub falls back to non-empty declared `recipes` where the manifest declares fallback recipes (such as built-in `pi` `pi_rpc_available_models` with `--list-models` `pi_list_models` recipes; reporting `source: CliRecipe` on the result), else returns `UNSUPPORTED`.
- **Refusal message contract:** tier-based catalog refusals (including a missing catalog binding) return `Refusal::Unsupported` with `source: None` and message `model catalog is <tier> (<reason>)`, where `<tier>` and `<reason>` are the snake_case strings of `CatalogTier` and `CatalogReason` (for example `model catalog is unavailable (driver_not_registered)`, `model catalog is unavailable (source_unsupported)`, or `model catalog is session_advertised (no_recipe)`).

`agents_hub::classify(entry, discovered, &hub)` returns an `Adaptation` with `catalog_available`, `catalog_source`, `catalog_tier` (`CatalogTier`: `catalog`, `default_only`, `session_advertised`, or `unavailable`), and `catalog_reason` (`Option<CatalogReason>`: `no_recipe`, `driver_not_registered`, `source_unsupported`, `runtime_unverified`, or `protocol_has_no_listing`). `catalog_available` is `true` iff discovery is verified and `catalog_tier == CatalogTier::Catalog`, so driver-independent `cli_recipe` bindings are available without a driver while a `default_only` binding such as `dsh_dump_config` reports `catalog_available: false` (`catalog_reason: None` when its source is accepted or has `recipes`). `catalog_available: false` is not a `list_models` gate: `AgentsHub::list_models` still serves `default_only` bindings such as `dsh_dump_config`, so consumers should prefer checking `catalog_tier` (`Catalog` or `DefaultOnly`) or `catalog_source.is_some()` (`catalogSource != null`) over `catalog_available` alone, loading `list_models` for `catalog_tier == catalog` or `catalog_tier == default_only` (rendering `default_provider`/`default_model`) and skipping only `session_advertised`/`unavailable`. `pi` binds `pi_rpc_available_models` on `agentic` (`pi-rpc` accepts it through `supports_catalog` and returns a customizable catalog, with `--list-models` `recipes` fallback). `dsh` binds `dsh_dump_config` on `agentic` (`dsh` accepts it and returns a customizable default-destination catalog); `dsh_dump_config` (`DshDumpConfig`) maps to `default_only`, so adaptation reports `catalog_tier: default_only` and `catalog_available: false`.

A `ModelCatalog` carries `providers`, `source`, `customizable`, `readonly_reason` (`runtime_managed_destination` or `host_managed_destination` for kernel read-only catalogs), `harness_id` (manifest entry id, set by the hub), `default_provider`, `default_model`, and `dropped_count`:

- `ProviderInfo.kind` distinguishes `Real` (`"real"`, runtime-reported provider id) from `HostManaged` (`"host_managed"`, fixed id `"host_managed"`, `is_default: false`, `can_edit: false`). `host_managed` recipes (`provider_kind: "host_managed"`) return `customizable: false` with `readonly_reason: "host_managed_destination"`. Real providers get `can_edit = customizable`.
- `default_provider` only names a surviving `Real` provider (never a `host_managed` id, falling back to a `Real` provider with `is_default` or `None`), and `default_model` names a surviving model (or `None`).
- `dropped_count` is the count of providers and models removed by `ModelCatalog::sanitized` — a count only, with no dropped names, credentials, or host paths exposed. `ModelCatalog::sanitized()` is the single sanitize authority: drivers sanitize their own catalogs through it, so a direct `Driver::list_models` call returns a truthful `dropped_count`, and `AgentsHub::list_models` sets `harness_id` and sanitizes again idempotently. `ModelInfo` also carries optional `provider` plus rich metadata (`display_name`, `description`, `is_default`, `context_window`, `max_output_tokens`, `capabilities`, `input_modalities`, `reasoning_efforts`, `default_reasoning_effort`, `service_tiers`, and `upgrade`).

For hosts whose models appear only in a session (`catalog_tier: SessionAdvertised`) or after a catalog `UNSUPPORTED` refusal, open an admitted session and call `session.advertised_models().await` (`Result<Vec<ModelInfo>, Refused>`, default `Ok(vec![])`) and `session.current_model().await` (`Result<Option<ModelInfo>, Refused>`, default `Ok(None)`), or apply a `ModelSelection` with only `model_id` when the binding's `supports_model_selection` is true.

`Session::turn` accepts any `FrameSink`, including `()`, `Vec<TurnFrame>`, closures `FnMut(TurnFrame) -> Result<(), Refused> + Send`, and mutex-wrapped frame vectors. `TurnFrame::ToolCallUpdate` carries optional structured `status` (`ToolCallStatus`), `is_error`, `exit_code`, and `diff` alongside `output`, and `TurnFrame::Plan { text }` is a first-class frame. `TurnOutcome.usage` reports optional `cache_read_tokens`, `cache_write_tokens`, `reasoning_tokens`, `cost_usd`, `context_window_used`, and `context_window_size` alongside `input_tokens` and `output_tokens`. Failed turns return `Err(Refused)` and never use a special stop variant. `Refused` carries `prompt_dispatched` (`true` only after prompt bytes were written or sent; `false` for preflight, admission, seal and spawn refusals; `with_prompt_dispatched`), and `Refusal` includes the actionable upstream codes `RATE_LIMITED`, `QUOTA_EXCEEDED`, `MODEL_NOT_FOUND`, and `CONTEXT_OVERFLOW` classified from a bounded sanitized error summary. Always await `session.close()` and inspect its `ReclaimProof`; `Cleanup::NotNeeded` reports a lazy driver that never spawned a process and still classifies as `Reclaimed`. If an unreclaimed process tree is dropped, the kernel's `Drop` guard kills the process group as a fallback.

## Permission modes

`PermissionMode` is closed to four values:

- `DenyAll` (default) rejects every permission request the driver routes.
- `AllowAll` accepts permission requests the driver routes. On an `agentic` session, `AllowAll` requires `permission_policy` support (`acp`, `claude`, or `codex`) and otherwise returns `UNSUPPORTED` before spawn.
- `Interactive` routes every permission request to the session's `ApprovalHandler` (`SessionOptions.approval_handler` / `with_approval_handler`). `ApprovalHandler::approve(&self, ApprovalRequest) -> Result<ApprovalDecision, Refused>` returns `ApprovalDecision::{AllowOnce, AllowAlways, DenyOnce, DenyAlways, Cancel, UserInput { text }}`; a missing handler, handler error, or `Cancel` is fail-closed. It requires `permission_policy` support (`acp`, `claude`, or `codex`) on an `agentic` session and otherwise returns `UNSUPPORTED` before spawn.
- `Default` fails closed on ACP by selecting a reject option, or cancelling when no reject option is offered. Codex sets `AskForApproval::Never` under `DenyAll` (pinning a read-only sandbox when no explicit `SandboxPolicy` is given) and `AskForApproval::OnRequest` under `Default`, `AllowAll`, and `Interactive`, with `ApprovalsReviewer::User` on thread start, resume and structured-shot turns; only `AllowAll` accepts Codex approval requests, `Interactive` asks the approval handler, and `Default` declines or denies them. Claude routes tool permission requests and denies them under `DenyAll` and `Default` with the session permission policy reason; only `AllowAll` allows them, while `Interactive` asks the approval handler. Drivers without permission routing (`dsh`, `omp-rpc`, `omp-structured-shot`, and `pi-rpc`) preserve host or SDK defaults.

On non-agentic profiles, `AllowAll`, `Interactive`, `resume`, MCP servers, `instructions`, and `max_turns` return `INVALID_INPUT`. Read the [permission mode rules](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md#permission-modes) for the full policy.

## Security and credentials

- The kernel never reads, maps, injects, or logs provider credentials or credential files.
- Driver children inherit the caller process environment unchanged. You own environment hygiene before launching your process.
- Hosts own authentication through their stored login or inherited environment. Recognized authentication failures return `HOST_AUTH_UNAVAILABLE` with a constant per-host message and no child output in `Refused.message`. `AgentsHub::host_auth_status_for` reports the recorded `HostAuthStatus` for the first runnable binding owning the profile, and `AgentsHub::host_auth_status_for_binding` reports it for a named binding.

Read [credentials and process environment](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md#credentials-and-process-environment) for the authoritative security policy.

## Documentation

- [Repository README](https://github.com/42ch-dev/agents-hub/blob/main/README.md)
- [Rust quickstart](https://github.com/42ch-dev/agents-hub/blob/main/docs/quickstart-rust.md)
- [Supported harnesses and capability matrix](https://github.com/42ch-dev/agents-hub/blob/main/docs/supported-harnesses.md)
- [Concepts and security](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md)
- [Hosts and platforms](https://github.com/42ch-dev/agents-hub/blob/main/docs/hosts-and-platforms.md)
- [Native Shell crate](https://github.com/42ch-dev/agents-hub/tree/main/crates/agents-hub-nshm)

## License

Apache-2.0. See the repository [LICENSE](https://github.com/42ch-dev/agents-hub/blob/main/LICENSE) and [NOTICE](https://github.com/42ch-dev/agents-hub/blob/main/NOTICE).
