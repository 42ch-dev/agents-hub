# Quickstart: Rust (`agents-hub`)

This guide shows you how to run an agentic turn with `agents-hub` and then adapt discovery, profiles, permission modes, model selection, MCP servers, and custom ACP agents.

## Run your first agentic turn

Install the crate with `cargo add agents-hub`, or declare `agents-hub = "<version>"` with the version on crates.io. The default `all-drivers` feature enables all built-in drivers. You also need `tokio` with the `macros` and `rt-multi-thread` features, Rust edition 2024, and MSRV `1.89` or newer. Log in to an installed harness before running this example, because each harness authenticates itself.

```toml
[dependencies]
agents-hub = "<version>"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

The snippet below scans your `PATH` in pure Rust, opens the first verified runtime that admits `agentic`, sends one prompt, and closes the session with a reclaim proof.

```rust,no_run
use std::time::Duration;
use agents_hub::{AgentsHub, Discovered, SessionOptions, SessionProfile, TurnFrame, TurnRequest};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let hub = AgentsHub::new().with_cwd(std::env::current_dir()?);
    let report = hub.discover_default().await?;
    for (_, verdict) in report.candidates {
        let Discovered::Verified(runtime) = verdict else { continue };
        if !hub.supported_profiles(&runtime)?.contains(&SessionProfile::Agentic) { continue; }
        let options = SessionOptions::new(hub.cwd()).with_timeout(Some(Duration::from_secs(60)));
        let session = hub.open_session(&runtime, options).await?;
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

You should see one line with a stop reason, a frame count, and a reclaim class. `SessionOptions::new` defaults to `SessionProfile::Agentic` and `PermissionMode::DenyAll`, so routed permission prompts are rejected by default. If no installed harness verifies and admits `agentic`, the loop exits without printing a turn result.

## Select driver features

Use `default-features = false` when you want the slim kernel without built-in drivers, and list only the driver features your app calls.

| Feature | Effect |
|---|---|
| `default` | Enables `all-drivers`. |
| `acp` | ACP over stdio driver. |
| `claude` | Claude Code SDK driver. |
| `codex` | Codex app-server driver. |
| `dsh` | DeepSeek Harness SDK driver. |
| `omp-rpc` | `omp --mode rpc` PureReasoning driver. |
| `omp-structured-shot` | Experimental. `omp --mode json` StructuredShot driver over `headless`. |
| `pi-rpc` | Pi JSONL RPC driver. |
| `all-drivers` | Enables all seven drivers above. |

Opening a session for a profile whose driver feature is disabled returns `UNSUPPORTED` and names the Cargo feature you need. To see discovery, probing, open, and close without sending a prompt, run `cargo run -p agents-hub --example discover_and_run` from the repository root.

## Discover harnesses

`hub.discover_default()` is shorthand for `hub.discover(&ProbeEnv::current())`. Both scan the merged caller `PATH` in pure Rust with `PathEnrichment` and do not spawn a login shell. Heuristic `PathEnrichment` directories are appended after the caller's `PATH`; explicit `extra_dirs` are prepended before it. On Windows, bare command names resolve through case-insensitive `PATHEXT` extensions (`.exe` first), and `.cmd`/`.bat` programs are invoked through a validated batch path.

- `DiscoveryOptions::new()` is the default pure-Rust scan. Use `.with_login_shell(true)` or `.with_extra_dirs(vec![...])` with `hub.discover_with_options(options).await`; `discover` and `discover_default` keep their existing behavior.
- `PathEnrichment::detect(home, env)` adds home-managed tool directories, Nix profile directories (`~/.nix-profile/bin`, `~/.local/state/nix/profile/bin`, `/etc/profiles/per-user/$USER/bin`, `/nix/var/nix/profiles/default/bin`, `/run/current-system/sw/bin`), and on macOS `/etc/paths` plus sorted `/etc/paths.d/*` entries.
- `ProbeEnv::current()` captures the process uid, `HOME`, `SHELL`, `PATH`, `USER`, `VOLTA_HOME`, `NVM_DIR`, `XDG_STATE_HOME`, `NIX_PROFILES`, `CARGO_HOME`, `PNPM_HOME`, `BUN_INSTALL`, `FNM_DIR`, `MISE_DATA_DIR`, and `ASDF_DATA_DIR`. Build a custom environment with `ProbeEnv::new(shell, home, uid, deadline, env)` and `with_*` builders.
- `Discovery::builtin_manifest()` returns the embedded schema-v2 `Manifest`. Pass it with `ProbeEnv` and `hub.registry()` to `Discovery::run` for direct manifest scanning. Each `Entry` carries `id`, optional `display_name`, optional `command`, `aliases`, ordered `bindings`, and optional `catalog`; the former dead `probe` field is removed.
- `Discovery::run_with_login_shell(&manifest, &env, hub.registry())` is the explicit login-shell opt-in. It runs the user shell under the real `HOME` and probes the caller shell (`zsh`, `bash`, or `fish`, with `/bin/sh` fallback).
- `Discovered` variants in `report.candidates` are `Verified(RuntimeHandle)`, `NotInstalled`, `ProbeFailed(String)`, and `UntrustedFile(String)`. Only `Verified` values give you an opaque handle that `open_session` accepts. An unissued token returns `UNKNOWN_RUNTIME`.

Before opening a session, you can inspect `hub.supported_profiles(&runtime)?`, call `hub.inspect_profile(&runtime, profile)?` or `hub.inspect_profile_binding(&runtime, binding_id, profile)?` for one unified binding row (including `supports_model_selection`, `supports_model_provider`, `supports_reasoning_effort`, `supports_service_tier`, and `host_auth`), or run `hub.probe_for(&runtime, profile).await?` or `hub.probe_for_binding(&runtime, binding_id, profile).await?` to complete a handshake without sending a model prompt. For a one-shot turn that always closes the session, use `hub.run_once(&runtime, options, request, &mut sink).await?` to receive `(TurnOutcome, ReclaimProof)`. An empty `cwd` in `SessionOptions` resolves to `hub.cwd()`. A missing or non-directory `cwd` returns `INVALID_INPUT`.

On multi-binding hosts such as `dsh` (`agentic` over `native_sdk`, `acp` fallback with `--profile acp`), use `SessionOptions::with_binding(Some("acp".to_owned()))` to target a specific binding instead of the first runnable binding owning `profile`.

## Choose a profile and request

Profile admission resolves the verified host binding for the requested profile, finds a registered driver for its transport, and checks `supported_profiles()`. Any mismatch returns `UNSUPPORTED` before a process spawns.

| Profile | Built-in drivers | Request |
|---|---|---|
| `agentic` | `acp`, `claude`, `codex`, `dsh`, `pi-rpc` | `TurnRequest::Agentic { prompt }` |
| `pure_reasoning` | `omp-rpc` | `TurnRequest::PureReasoning(PureReasoning)` |
| `structured_shot` | `claude`, `codex`, `omp-structured-shot` (Experimental) | `TurnRequest::StructuredShot(StructuredShotTask)` |

### Run a PureReasoning turn

Pass an explicit consent destination and a non-blank prompt to `PureReasoning::new`. Plain-text prompts are supported. Whitespace-only prompts return `INVALID_INPUT`, and blank destination fields return `CONSENT_MISSING`. Add `serde_json = "1"` to your dependencies for the `json!` macro.

```rust,no_run
use agents_hub::{
    AgentsHub, Destination, PureReasoning, RuntimeHandle, SessionOptions, SessionProfile,
    TurnFrame, TurnRequest,
};

async fn pure_reasoning_example(
    hub: &AgentsHub,
    runtime: &RuntimeHandle,
    cwd: std::path::PathBuf,
) -> Result<(), Box<dyn std::error::Error>> {
    let destination = Destination::new("openai", "model-id", "responses", "https://api.example.com/v1");
    let task = PureReasoning::new(destination, "Return a short summary".to_owned(), serde_json::json!({
        "type": "object",
        "properties": { "summary": { "type": "string" } },
        "required": ["summary"]
    }))?;
    let options = SessionOptions::new(cwd).with_profile(SessionProfile::PureReasoning);
    let session = hub.open_session(runtime, options).await?;
    let mut frames = Vec::<TurnFrame>::new();
    let result = session.turn(TurnRequest::PureReasoning(task), &mut frames).await;
    let proof = session.close().await?;
    println!("stop={:?} reclaim={:?}", result?.stop, proof.class());
    Ok(())
}
```

`base_url` must be non-blank. Before the prompt is written, the 8-step prelude seal verifies zero tools, zero context, and an exact match between your `base_url` and the session's model base URL. A mismatch fails closed with zero prompt writes and zero frames. See [concepts and security](concepts-and-security.md) for the seal contract. `Destination::from_model_info` derives a destination from a catalog entry and requires `base_url` in `scheme://host` form. For caller-supplied pure-reasoning instructions, chain `.with_instructions(Some("Answer concisely".to_owned()))` on `PureReasoning` (mirrored by `TurnRequestView.instructions` in Native Shell): omitted or `None` sends an empty wire string. `agentic` turns reject instructions with `INVALID_INPUT`.

### Run a StructuredShot turn

Build a `StructuredShotTask::new(prompt, output_schema)` and pass `TurnRequest::StructuredShot(task)` on a `structured_shot` session. Chain `.with_instructions(Some("Answer in short JSON fields".to_owned()))` to add optional task-scoped instructions: `omp-structured-shot` and `claude` pass them as the sealed `--system-prompt` argument for each ephemeral process, and `codex` starts an ephemeral per-turn thread with `developer_instructions` so instructions never leak between turns or sessions. Only an outer `result.details.status` of `"success"` with terminal `details.data` completes the `omp-structured-shot` task. Returned data passes through verbatim. `omp-structured-shot` carries the Experimental label even though its `output_schema` support level is `Supported`.

Codex maps a JSON-RPC `-32602` (`InvalidParams`) structured-schema rejection to `INVALID_INPUT`. Keep `output_schema` values inside the portable strict-object JSON Schema subset accepted by all three drivers: `type: "object"`, `additionalProperties: false`, every declared property listed in `required`, nullable fields expressed as `["<type>", "null"]`, and no `oneOf` + `const` discriminator idioms. There are no per-keyword schema dialect capability flags.

## Set permission modes

`PermissionMode` has four variants: `DenyAll` (the default), `AllowAll`, `Default`, and `Interactive`. `DenyAll` and `Default` are accepted by every driver at open time; `AllowAll` and `Interactive` are accepted at open only for `acp`, `claude`, and `codex` on an `agentic` session, and other drivers return `UNSUPPORTED` before spawn. Behavior differs by driver family.

- `DenyAll` rejects every permission request the driver routes.
- `AllowAll` accepts permission requests the driver routes. On an `agentic` session, it requires `driver.declared().permission_policy` (`acp`, `claude`, and `codex` declare it) and otherwise returns `UNSUPPORTED` before spawn.
- `Interactive` routes every permission request to the session's `ApprovalHandler` (`SessionOptions.approval_handler`, built with `with_approval_handler`). `ApprovalHandler::approve(&self, request: ApprovalRequest) -> Result<ApprovalDecision, Refused>` receives `ApprovalRequest { id, kind, title, detail, options }` with `ApprovalKind` values `ToolCall`, `CommandExecution`, `FileChange`, `Permissions`, `UserInput`, and `Other`, and `ApprovalOption { id, label, decision }`, and returns `ApprovalDecision::{AllowOnce, AllowAlways, DenyOnce, DenyAlways, Cancel, UserInput { text }}`. Fail-closed: a missing handler, handler error, or `Cancel` denies or cancels the request.
- `Default` fails closed on ACP by selecting a reject option, or cancelling when no reject option is offered. Codex sets `AskForApproval::Never` under `DenyAll` (pinning a read-only sandbox when no explicit `SandboxPolicy` is given) and `AskForApproval::OnRequest` under `Default`, `AllowAll`, and `Interactive`, with `ApprovalsReviewer::User` on thread start, resume and structured-shot turns; only `AllowAll` accepts Codex approval requests, `Interactive` asks the approval handler, and `Default` declines or denies them. Claude routes tool permission requests and denies them under `DenyAll` and `Default` with the session permission policy reason; only `AllowAll` allows them, while `Interactive` asks the approval handler. Drivers without permission routing (`dsh`, `omp-rpc`, `omp-structured-shot`, and `pi-rpc`) preserve host or SDK defaults.

On non-agentic profiles, `AllowAll`, `Interactive`, `resume`, MCP servers, `instructions`, and `max_turns` return `INVALID_INPUT`, while `DenyAll` and `Default` are accepted. Static modes use no JavaScript permission callbacks; `Interactive` is the explicit per-request approval contract. Read the [permission mode rules](concepts-and-security.md#permission-modes) for details.

## Set timeouts and models

- `SessionOptions.timeout` is the sole overall turn deadline for hub, Native Shell, and direct `Driver::open` calls. Use `.with_timeout(Some(Duration::from_secs(120)))`. Zero or unrepresentable durations return `INVALID_INPUT`. Any positive `Duration` is accepted with no fixed upper cap. Drivers keep separate protocol-step budgets for handshake, cancel, and close. `StructuredShotTask` has no per-task deadline field.
- `SessionOptions.sandbox_policy` (`with_sandbox_policy`) takes `SandboxPolicy::{HostDefault, ReadOnly, WorkspaceWrite, FullAccess}`; `HostDefault` leaves host configuration untouched, and drivers map an explicit policy honestly onto native sandbox controls or refuse when they cannot enforce it. `SessionOptions.instructions` (`with_instructions`) and `SessionOptions.max_turns` (`with_max_turns`) are admitted only on `agentic` sessions. `SessionOptions.env` (`with_env`) overlays `(key, value)` environment variables on the inherited caller environment for the session and is admitted on any profile (admission does not restrict `env` to `agentic`; only `AllowAll`, `Interactive`, `instructions`, `max_turns`, `resume`, and `mcp_servers` are agentic-only), with values redacted from `Debug` output and never crossing back through views or refusals. `SessionOptions.approval_handler` (`with_approval_handler`) supplies the `Interactive` approval handler.
- `SessionOptions.model` is `Option<ModelSelection>`. Build one with `ModelSelection::new(model_id)`, `.with_provider(Some("catalog-provider".to_owned()))`, `.with_reasoning_effort(Some("high".to_owned()))`, and/or `.with_service_tier(Some("priority".to_owned()))`. An omitted provider selects the runtime default provider; omitted effort or tier selects the runtime default.
- Model selection is admitted on `agentic` and `structured_shot` and rejected with `INVALID_INPUT` on `pure_reasoning`. It requires `supports_model_selection()` (`supports_model_selection` on `ProfileBindingAdaptation`) to be true, which holds for `acp`, `claude`, `codex`, `dsh`, `omp-structured-shot`, and `pi-rpc`. A provider override also requires `supports_model_provider()` (`supports_model_provider` on the binding row), which holds only for `acp`, `codex`, `dsh`, `omp-structured-shot`, and `pi-rpc`; other drivers return `UNSUPPORTED`. `reasoning_effort` and `service_tier` are validated with `safe_catalog_name` (`INVALID_INPUT` when unsafe) and require `supports_reasoning_effort()` (`acp`, `claude`, `codex`, `dsh`, `omp-structured-shot`, `pi-rpc`) or `supports_service_tier()` (`codex` only), returning `UNSUPPORTED` otherwise; the same flags appear on `ProfileBindingAdaptation` as `supports_reasoning_effort` and `supports_service_tier`.
- Kernel admission of `provider` requires `supports_model_provider()` (already covered above) and a provider string accepted by `safe_catalog_name` validation, returning `INVALID_INPUT` for unsafe or malformed strings. The kernel does not require that provider ID to appear in the host catalog; unknown or other non-catalog provider IDs are adjudicated by the driver. Pass a real provider ID (`ProviderKind::Real` / `kind: "real"`) when you have one. Never pass the `"host_managed"` sentinel as `provider`: `host_managed` (`ProviderKind::HostManaged`) is the host account's fixed destination (`id: "host_managed"`, `can_edit: false`), not a caller-selectable provider; omit `provider` (`None`) when the catalog is `host_managed`-only or marks that provider `host_managed`.
- `provider` overrides do not depend on `ModelCatalog.customizable` or `catalog_available`: a loaded `catalog` or `default_only` catalog (`catalog_tier` `"catalog"` or `"default_only"`) with surviving `ProviderKind::Real` IDs can supply `provider`, including read-only catalogs (`customizable: false`, e.g. `codex`) and `dsh` `default_only`. With no catalog, a `session_advertised`/`unavailable` `catalog_tier`, or a catalog refusal, callers may still pass a typed provider ID (for example `ModelSelection::new(model_id).with_provider(Some(provider_id.to_owned()))`) for kernel/driver adjudication. Pass `ModelSelection::new(model_id)` (omit `provider`) when you want the runtime default provider or have no real provider ID (with `supports_model_selection()` true), or leave `model` as `None` for the runtime default model and provider. Codex catalogs query `modelProvider/list` and paginated `model/list`, falling back once to `config/read` on `-32601`; their provider IDs come from the host.

## Read model catalogs and session models

`hub.list_models(&runtime).await` reads the verified host catalog binding and never
the active execution profile. For catalog discovery state, call the public
`agents_hub::classify(&entry, &discovered, &hub)` helper (where `entry` is an `Entry`
from `hub.manifest()` and `discovered` is the matching `Discovered` candidate) to get
an `Adaptation` carrying `catalog_available`, `catalog_source`, `catalog_tier`, and
`catalog_reason`:

- `catalog_tier` (`CatalogTier`) is `Catalog` (`"catalog"`), `DefaultOnly` (`"default_only"`), `SessionAdvertised` (`"session_advertised"`), or `Unavailable` (`"unavailable"`), using the same strings from `CatalogTier::as_str()`.
- `catalog_reason` (`Option<CatalogReason>`) is `None` when a catalog source applies, or `NoRecipe` (`"no_recipe"`), `DriverNotRegistered` (`"driver_not_registered"`), `SourceUnsupported` (`"source_unsupported"`), `RuntimeUnverified` (`"runtime_unverified"`), or `ProtocolHasNoListing` (`"protocol_has_no_listing"`).
- `catalog_available` is `true` exactly when discovery is verified and `catalog_tier == CatalogTier::Catalog`. `cli_recipe` (and the other `CatalogSource::is_cli()` sources, `kimi_provider_list` and `opencode_models`) is executed by the hub without a driver, so it reaches `Catalog` and `catalog_available: true` regardless of driver `supports_catalog`. `pi` binds `pi_rpc_available_models` on `agentic` (accepted by `pi-rpc`, which returns a customizable catalog, with `--list-models` `recipes` fallback), and `dsh` binds `dsh_dump_config` on `agentic` (accepted by `dsh`, which returns a customizable default-destination catalog). Because `dsh_dump_config` maps to `CatalogTier::DefaultOnly`, its adaptation reports `catalog_tier: default_only`, `catalog_reason: None`, and `catalog_available: false` — yet `hub.list_models(&runtime)` still returns that default-destination catalog (`default_provider`/`default_model`) rather than skipping or refusing on tier; consumers load `list_models` for `catalog_available` or `catalog_tier == default_only` (the workbench does the same and renders the default destination without an `UNSUPPORTED` banner). See [supported harnesses](supported-harnesses.md#catalog-recipes-and-availability) for the full recipe table.

When `list_models` cannot serve a headless catalog it returns `Err(Refused)` with
`error.code == Refusal::Unsupported`, `error.source == None`, and a message of the
exact form `model catalog is <tier> (<reason>)` (for example,
`"model catalog is unavailable (no_recipe)"`,
`"model catalog is unavailable (driver_not_registered)"`,
`"model catalog is unavailable (source_unsupported)"`, or
`"model catalog is session_advertised (no_recipe)"`). Non-`UNSUPPORTED` driver or
CLI failures keep their deterministic refusal codes.

`Session::set_model(selection)` switches an open session in place. The trait default returns `UNSUPPORTED`; `acp` updates its advertised model config option (accepting `provider` as validated selection metadata without sending it on the wire, rejecting `service_tier` with `UNSUPPORTED`, requiring an advertised thought-level option for `reasoning_effort`, and rejecting a switch during an active turn with `INVALID_INPUT`), `codex` stores a mid-session model selection and applies it on the next `turn/start` (rejecting a switch during an active turn with `INVALID_INPUT`), and `pi-rpc` forwards `set_model` with an explicit `provider` (`INVALID_INPUT` when missing; applies `reasoning_effort` via `set_thinking_level` and rejects `service_tier` with `UNSUPPORTED`). `Session::id()` returns an opaque `ses_…` handle, `Session::capabilities()` returns the measured narrowed `Capabilities`, and `Session::resume_token()` returns `Option<String>`. `Session::advertised_models()` and `current_model()` return kernel-sanitized `ModelInfo` values; `set_model` validates `model_id` through `safe_catalog_model_id`, so `/`-containing advertised model IDs such as `"alibaba/deepseek-v4-flash-0731"` or `"openai/gpt-5"` are accepted as exact model identifiers, and validates `provider`, `reasoning_effort`, and `service_tier` through `safe_catalog_name`. `ModelInfo` carries an optional additive `provider` field (`Option<String>`, with builder `.with_provider(Some(provider.to_owned()))`) naming the provider that advertises the model when the runtime reports one: `pi-rpc` populates it on `advertised_models()` and `current_model()`, catalog sanitization clears it to `None` when unsafe or `"host_managed"`, and callers can pass an advertised model's provider back to `set_model` with `ModelSelection::new(model.model_id).with_provider(model.provider)`.

A returned `ModelCatalog` contains:

- `providers: Vec<ProviderInfo>` — each provider has `id`, `models`, `kind` (`ProviderKind::Real` or `ProviderKind::HostManaged`), `display_name`, `provider_type`, `base_url`, `is_default`, and `can_edit` (`can_edit` is true only for `Real` providers when `customizable` is true). Each `ModelInfo` carries `model_id`, optional `provider`, `api`, `base_url`, `display_name`, `description`, `is_default`, `context_window`, `max_output_tokens`, `capabilities`, `input_modalities`, `reasoning_efforts`, `default_reasoning_effort`, `service_tiers`, and `upgrade`.
- `source`, `customizable`, and `readonly_reason` (`Some("runtime_managed_destination")` or `Some("host_managed_destination")` when read-only).
- `harness_id` (the manifest entry ID, never a fake provider ID), `default_provider` (only a surviving `Real` provider ID or `None`, never a `host_managed` ID), and `default_model` (a surviving model ID or `None`).
- `dropped_count` — the count of providers/models removed by `ModelCatalog::sanitized`. Only this count is exposed; dropped names, credentials, and host paths never cross the API.

Handle `UNSUPPORTED` catalog refusals and `catalog_tier` without blocking sessions:

1. For `CatalogTier::SessionAdvertised` (or message `model catalog is session_advertised (no_recipe)`), open an admitted session and query `session.advertised_models()` and `session.current_model()`.
2. For manual overrides on an unbound catalog or read-only catalog, check `supports_model_selection()` / the binding row and pass `ModelSelection::new(model_id)` (omitting `provider` for the runtime default provider), or — when `supports_model_provider()` is true — add a typed real provider ID (not restricted to catalog entries, and never `"host_managed"`).

```rust,no_run
use agents_hub::{AgentsHub, ModelSelection, Refusal, RuntimeHandle, SessionOptions};

async fn model_selection_example(
    hub: &AgentsHub,
    runtime: &RuntimeHandle,
) -> Result<(), Box<dyn std::error::Error>> {
    let options = SessionOptions::new(hub.cwd())
        .with_timeout(Some(std::time::Duration::from_secs(60)))
        .with_model(Some(ModelSelection::new("my-model"))); // provider omitted -> runtime default
    let session = hub.open_session(runtime, options).await?;
    let advertised = session.advertised_models().await.unwrap_or_default();
    let current = session.current_model().await.ok().flatten();
    println!("session models={} current={:?}", advertised.len(), current.map(|m| m.model_id));
    // Switch an open session in place (ACP, Codex or PiRPC; other drivers return UNSUPPORTED).
    session.set_model(ModelSelection::new("my-model")).await?;
    let _proof = session.close().await?;

    if let Err(error) = hub.list_models(runtime).await {
        if error.code == Refusal::Unsupported {
            // error.message is "model catalog is <tier> (<reason>)"; fall back to
            // session.advertised_models() or a supports_model_selection() override.
            eprintln!("catalog tier refusal: {}", error.message);
        }
    }
    Ok(())
}
```

## Stream frames and handle refusals

`session.turn(&self, request, sink: &mut dyn FrameSink)` pushes ordered frames into any `FrameSink`. The trait requires `Send` but not `Sync` and is implemented for `()`, `Vec<TurnFrame>`, closures `FnMut(TurnFrame) -> Result<(), Refused> + Send`, `Mutex<Vec<TurnFrame>>`, and `Arc<Mutex<Vec<TurnFrame>>>`.

```rust,no_run
use agents_hub::{Refused, Session, TurnFrame, TurnRequest};

async fn frames_example(session: &dyn Session) -> Result<(), Box<dyn std::error::Error>> {
    let mut count = 0usize;
    let mut sink = |_frame: TurnFrame| -> Result<(), Refused> {
        count += 1;
        Ok(())
    };
    let outcome = session
        .turn(TurnRequest::Agentic { prompt: "Summarize the repository".to_owned() }, &mut sink)
        .await?;
    println!("stop={:?} visited={count}", outcome.stop);
    Ok(())
}
```

`TurnFrame` is `#[non_exhaustive]` with `Text { delta }`, `Thought { delta }`, `ToolCall { id, name, input }`, `ToolCallUpdate { id, output, status, is_error, exit_code, diff }`, `Status { message }`, and `Plan { text }` variants. `status` is an optional `ToolCallStatus` (`Pending`, `Running`, `Completed`, `Failed`). Model text and tool payloads pass through faithfully.

`TurnOutcome` carries `stop` (`EndTurn`, `MaxTurns`, or `Cancelled`) and optional `usage` (`input_tokens`, `output_tokens`, and optional `cache_read_tokens`, `cache_write_tokens`, `reasoning_tokens`, `cost_usd`, `context_window_used`, `context_window_size`). Failed turns return `Err(Refused)` and never resolve with a refused stop variant. `Refused` carries `code`, `message`, optional `source`, and `prompt_dispatched` (`true` only when prompt bytes were already written or sent, `false` for preflight/admission/seal/spawn refusals; set or read with `with_prompt_dispatched`). Read `error.code.as_str()` for stable codes such as `HOST_AUTH_UNAVAILABLE`, `HANDLE_CLOSED`, `TIMEOUT`, `UNSUPPORTED`, `INVALID_INPUT`, and `PROTOCOL_ERROR`, plus the actionable upstream codes `RATE_LIMITED`, `QUOTA_EXCEEDED`, `MODEL_NOT_FOUND`, and `CONTEXT_OVERFLOW` classified from a bounded sanitized error summary. `Refusal::ALL` and `Refusal::parse` expose the full vocabulary.

## Cancel and close sessions

Call `session.cancel().await` to request cooperative cancellation of an active turn. Always call `session.close().await` on every exit path and inspect the returned `ReclaimProof` (`reason`, `leader_exit`, `tree_exit`, `abort`, `cleanup`, and `class()`). `Cleanup` has `Done`, `Failed`, and `NotNeeded`: a lazy driver that never spawned a process (such as an idle `claude`, `omp-rpc`, or `omp-structured-shot` structured-shot session) reports `NotNeeded`, and its proof classifies as `Reclaimed`.

As a fallback, the kernel's process-tree `Drop` guard sends `killpg(pgid, SIGKILL)` or the platform equivalent if a tree was never reclaimed. That fallback covers early `?` returns and panics, but it does not return a `ReclaimProof`, so do not rely on it as your normal close path.

## Resume sessions and attach MCP servers

Use `.with_resume(Some(token))` and `.with_mcp_servers(servers)` on an `agentic` session to continue a runtime thread and attach MCP tools.

```rust,no_run
use agents_hub::{McpServer, McpTransport, SessionOptions, SessionProfile, validate_mcp_server};

fn mcp_example(cwd: std::path::PathBuf) -> Result<SessionOptions, Box<dyn std::error::Error>> {
    let files = McpServer::new(
        "files",
        McpTransport::Stdio {
            command: "mcp-server-files".to_owned(),
            args: vec!["--read-only".to_owned()],
            env_keys: vec!["MCP_WORKSPACE".to_owned()],
        },
    );
    validate_mcp_server(&files)?;

    let options = SessionOptions::new(cwd)
        .with_profile(SessionProfile::Agentic)
        .with_resume(Some("runtime-session-id".to_owned()))
        .with_mcp_servers(vec![
            files,
            McpServer::new(
                "docs",
                McpTransport::Http {
                    url: "http://127.0.0.1:8080/mcp".to_owned(),
                    header_env_keys: Vec::new(),
                },
            ),
        ]);
    Ok(options)
}
```

- `resume` takes 1 to 512 ASCII graphic bytes (`0x21..=0x7e`). It requires `support().resume == CapabilitySupport::Supported`, otherwise admission returns `UNSUPPORTED`. `acp`, `claude`, `codex`, `dsh`, and `pi-rpc` support resume, while `omp-rpc` and `omp-structured-shot` do not.
- `McpTransport` is `Stdio { command, args, env_keys }`, `Http { url, header_env_keys }`, or `Sse { url, header_env_keys }`. `env_keys` lists environment variable names only, and values are read from the hub process for that MCP child at spawn. `header_env_keys` names hub-process environment variables whose values are sent as HTTP headers at spawn (`_` becomes `-`), carrying names only.
- `validate_mcp_server` validates one server: a lowercase name matching `[a-z0-9][a-z0-9-_]*`, bounded `args` and `env_keys`, bare program names or trust-verified absolute paths, and `http` or `https` URLs without userinfo or fragments. Session admission (`validate_mcp_servers`) separately enforces at most 16 servers with unique names. Format violations return `INVALID_INPUT`, while an untrusted absolute `program` returns `UNTRUSTED_FILE`.
- Non-empty `mcp_servers` requires `support().mcp_injection == CapabilitySupport::Supported`, or admission returns `UNSUPPORTED`. Codex accepts stdio MCP only, and `dsh` does not support MCP injection.

## Interactive approvals, multimodal input and steering

- **Interactive approvals:** open an `agentic` session with `.with_permission_mode(PermissionMode::Interactive)` and `.with_approval_handler(Some(Arc::new(handler)))`. `ApprovalHandler::approve(&self, request: ApprovalRequest) -> Result<ApprovalDecision, Refused>` receives `ApprovalRequest { id, kind: ApprovalKind, title, detail, options: Vec<ApprovalOption> }` and returns `ApprovalDecision::{AllowOnce, AllowAlways, DenyOnce, DenyAlways, Cancel, UserInput { text }}`. A missing handler, handler error, or `Cancel` is fail-closed.
- **Multimodal turns:** send `TurnRequest::Multimodal { content: vec![ContentBlock::text("..."), ContentBlock::image_base64("image/png", "...")] }` (or `TurnRequest::multimodal(blocks)`) on an `agentic` session. `ContentBlock` variants are `Text { text }`, `ImageBase64 { media_type, data }`, `ImagePath { path }`, and `FileRef { path, mime_type }`; plain text uses `TurnRequest::Agentic { prompt }` or `TurnRequest::agentic(prompt)`.
- **Resume token and steering:** `Session::resume_token()` returns `Option<String>` with the native token for `SessionOptions.resume` after open and after each turn; `Session::steer(prompt)` delivers a mid-turn steering prompt (`codex`, `dsh`, and `pi-rpc` implement it; the trait default returns `UNSUPPORTED`).

## Register a custom ACP agent

Register a custom ACP executable at runtime without editing `harnesses.json`.

```rust,no_run
use agents_hub::discovery::ProbeEnv;
use agents_hub::{AcpAgentSpec, AgentsHub, ClientInfo, RuntimeHandle};

async fn register_acp_agent_example(
    hub: &AgentsHub,
) -> Result<RuntimeHandle, Box<dyn std::error::Error>> {
    let handle = hub
        .register_acp_agent(
            AcpAgentSpec::new("my-agent", "my-agent")
                .with_argv(vec!["acp".to_owned()])
                .with_client_info(Some(ClientInfo::new("my-app", "1.0.0"))),
            &ProbeEnv::current(),
        )
        .await?;
    Ok(handle)
}
```

`AcpAgentSpec::new(id, program)` takes a bare program name resolved on the caller `PATH` by pure-Rust discovery or a trust-chain-verified absolute path. It builds one `agentic` profile binding with `Transport::Acp` and returns an opaque `RuntimeHandle`. The child inherits the caller process environment like other driver children.

## Security and caller environment

Driver children inherit your process environment unchanged, so control which variables your process holds before launch. The kernel never reads credential files or logs provider secrets. Recognized authentication failures return `HOST_AUTH_UNAVAILABLE` with a constant per-host message, and `hub.host_auth_status_for` / `hub.host_auth_status_for_binding` report `HostAuthStatus`. Read [credentials and process environment](concepts-and-security.md#credentials-and-process-environment) for the full policy and auth classification tiers.

For the built-in host list and driver capability matrix, see [supported harnesses](supported-harnesses.md) and [hosts and platforms](hosts-and-platforms.md).
