# ADR: v0.5.0 orchestration kernel — interactive HITL approvals, multimodal turns, pragmatic foolproofing, Windows runtime and lossless streaming

Status: implemented — the kernel, NSHM boundary and Workbench now route interactive approvals through one fail-closed handler, carry multimodal content blocks and mid-turn steering, keep payloads lossless with actionable refusals, and run natively on Windows

Date: 2026-12-27

Supersedes: the closed-permission-mode, no-JS-permission-callback and roadmap static-sandbox portions of `2026-12-18-closed-permission-mode-and-symmetric-sessions.md`; the one-way resume/resume-token and fixed MCP transport portions of `2026-12-19-resume-and-mcp-injection.md`; the closed-`PermissionMode` / no-JS-permission-callback hard-invariant portion of `2026-12-21-release-010-root-cause-kernel.md`; the credential-shaped catalog-segment filtering portion of `2026-12-17-runtime-catalog-and-honest-adaptation.md`; and the catalog sanitizer credential/path/length rules of `2026-12-24-layered-model-discovery-and-host-managed-providers.md`. Their surviving decisions remain implemented and their historical bodies remain unchanged.

## Problem

1. **Static permission modes could not ask a human.** `PermissionMode` was closed to `DenyAll`, `AllowAll` and `Default`. A host that needed per-request approval had only blanket `AllowAll` or fail-closed `Default`. The earlier arbitrary JavaScript permission callback path had been removed because engine-thread-only callback values cannot safely cross a worker boundary, leaving no approval surface at all.

2. **Agentic turns could only carry text.** `TurnRequest::Agentic { prompt }` had no way to attach images or files, and the NSHM boundary had no content-block view.

3. **Resume was one-way and steering did not exist.** `SessionOptions.resume` / `ContractView.resume` accepted a token, but an open session could not report the native token needed to resume itself, so consumers had to guess or track harness-native IDs. There was no mid-turn `steer` input.

4. **The session contract lacked sandbox, instruction and turn-bound controls.** `SessionOptions` had no sandbox policy, agentic instructions or maximum turns. Codex under `DenyAll` did not pin a read-only sandbox when the host default was writable, so "reject approvals" could still leave a host write sandbox active.

5. **Streamed frames were lossy and silently truncated.** `ToolCallUpdate` carried only `output`; plan updates were flattened into status text; `Usage` had only input and output tokens. The NSHM frame path enforced silent 8192-frame and 256 KiB truncation limits that dropped frames or mutated payloads without telling the caller.

6. **Refusals and discovery diagnostics were too coarse.** Rate limiting, quota exhaustion, missing models and context overflow collapsed into generic protocol errors. Discovery exposed bucket membership without a stable sanitized reason category per failed entry.

7. **Foolproofing had grown into a pseudo-sandbox.** The catalog sanitizer rejected legitimate gateway paths (`/auth/v1`, `/token`, `/key`), percent-encoded model IDs such as `gemini%3Astream`, long model IDs and long descriptions, while the real invariants — zero kernel credential handling, no userinfo or fragments, no sensitive query keys, no host-detail disclosure — were already enforced elsewhere.

8. **Windows was compile-and-supervision only.** Executable trust and discovery failed closed with `UNTRUSTED_FILE`, there was no `PATHEXT`/`.cmd` resolution, and reclaim reported no real Win32 Job Object observations, so Windows runtime sessions were unusable.

## Decision

**1. Interactive HITL approvals are one fail-closed handler contract.**

- Rust: `PermissionMode` gains `Interactive` (`#[non_exhaustive]`). `SessionOptions.approval_handler: Option<Arc<dyn ApprovalHandler>>` (builder `with_approval_handler`) is used when the session opens with `Interactive`. `ApprovalHandler::approve(&self, request: ApprovalRequest) -> Result<ApprovalDecision, Refused>` runs from the driver turn loop.
- Shapes: `ApprovalRequest { id, kind: ApprovalKind, title, detail: Option<serde_json::Value>, options: Vec<ApprovalOption> }`; `ApprovalKind` is `ToolCall`, `CommandExecution`, `FileChange`, `Permissions`, `UserInput` or `Other`; `ApprovalOption { id, label, decision: ApprovalDecision }`; `ApprovalDecision` is `AllowOnce`, `AllowAlways`, `DenyOnce`, `DenyAlways`, `Cancel` or `UserInput { text }`.
- Fail-closed rule: a missing handler, a handler error, or `Cancel` denies or cancels the request and never allows it. `Interactive` requires declared `permission_policy` (`acp`, `claude`, `codex`); other drivers refuse `UNSUPPORTED` before spawning, and non-agentic profiles refuse `Interactive` with `INVALID_INPUT` like `AllowAll`.
- Native Shell: `session.turn(request, onFrame?, onApproval?)` and `hub.runOnce(runtime, contract, request, onFrame?, onApproval?)`, where `onApproval: (request: ApprovalRequestView) => ApprovalDecisionView | Promise<ApprovalDecisionView>`. Views are `ApprovalRequestView { id, kind, title, detail?, options }`, `ApprovalOptionView { id, label, decision }`, `ApprovalDecisionView` tagged on `kind` (`allow_once`, `allow_always`, `deny_once`, `deny_always`, `cancel`, `user_input { text }`) and `ApprovalKindView` (`tool_call`, `command_execution`, `file_change`, `permissions`, `user_input`, `other`). The NSHM `ApprovalBridge` pumps approval requests on the engine thread through `Callback::call_async` concurrently with frame delivery; a missing active callback returns `CANCELLED` (`approval callback unavailable`), a callback timeout (session `timeoutMs` when set, otherwise a 300-second default) returns `TIMEOUT` (`approval callback timed out`), and both fail closed.

**2. Multimodal agentic input rides the existing turn request.**

- Rust: `ContentBlock` is `Text { text }`, `ImageBase64 { media_type, data }`, `ImagePath { path }` or `FileRef { path, mime_type: Option<String> }`. `TurnRequest` adds `Multimodal { content: Vec<ContentBlock> }` alongside `Agentic { prompt }`, with `TurnRequest::agentic(prompt)` and `TurnRequest::multimodal(blocks)` builders.
- Native Shell: `TurnRequestView.attachments: ContentBlockView[]` accepts `{ type: "text", text }`, `{ type: "image_base64", mediaType, data }`, `{ type: "image_path", path }` and `{ type: "file_ref", path, mimeType? }`. Non-empty attachments on an `agentic` request become `TurnRequest::Multimodal` with the prompt prepended as a text block; non-agentic profiles reject attachments with `INVALID_INPUT`.

**3. Closed-loop resume, steering and session contract controls.**

- `Session::resume_token(&self) -> Option<String>` (NSHM `session.resumeToken(): string | null`) reports the native resume token after open and after each turn. `Session::steer(&self, prompt: String) -> Result<(), Refused>` (NSHM `session.steer(prompt): Promise<void>`) delivers a mid-turn steering prompt; the trait default returns `UNSUPPORTED`, and `codex`, `dsh` and `pi-rpc` implement it.
- `SessionOptions` adds `sandbox_policy: SandboxPolicy` (`HostDefault`, `ReadOnly`, `WorkspaceWrite`, `FullAccess`; builders `with_sandbox_policy`), `instructions: Option<String>` (`with_instructions`), `max_turns: Option<u32>` (`with_max_turns`) and `env: Vec<(String, String)>` (`with_env`, values redacted from `Debug`). Native Shell `ContractView` adds `sandboxPolicy` (`SandboxPolicyView`: `host_default`, `read_only`, `workspace_write`, `full_access`), `instructions`, `maxTurns` and `env` (`EnvVarView { key, value }`). `McpTransport::Http`/`Sse` and `McpServerView` carry `header_env_keys`/`headerEnvKeys` naming hub-process environment variables sent as HTTP headers at spawn (`_` becomes `-`); names only, never values.
- Drivers map `SandboxPolicy` honestly onto native sandbox controls or refuse when they cannot enforce it; `HostDefault` leaves host configuration untouched. Agentic `instructions` and `maxTurns` are rejected with `INVALID_INPUT` on non-agentic profiles, joining `AllowAll`, `Interactive`, `resume` and non-empty `mcpServers`.
- Codex sets `AskForApproval::Never` under `DenyAll` and pins a read-only sandbox when no explicit `SandboxPolicy` is given, and `AskForApproval::OnRequest` with `ApprovalsReviewer::User` under `Default`, `AllowAll` and `Interactive` on thread start, resume and ephemeral/structured-shot turn start. An explicit `SandboxPolicy` maps to Codex's read-only, workspace-write or danger-full-access sandbox.

**4. Lossless frames, rich usage and actionable refusals.**

- `TurnFrame::ToolCallUpdate` carries optional `status: ToolCallStatus` (`Pending`, `Running`, `Completed`, `Failed`), `is_error: Option<bool>`, `exit_code: Option<i32>` and `diff: Option<String>` alongside `id` and `output`. `TurnFrame::Plan { text }` is a first-class frame (NSHM `FrameView` `kind: "plan"` with `seq` and `text` bounded only to the 64 KiB metadata byte limit).
- `Usage` adds optional `cache_read_tokens`, `cache_write_tokens`, `reasoning_tokens`, `cost_usd`, `context_window_used` and `context_window_size`; NSHM `UsageView` exposes `cacheReadTokens`, `cacheWriteTokens`, `reasoningTokens`, `costUsd`, `contextWindowUsed` and `contextWindowSize`.
- NSHM frame delivery replaces the silent 8192-frame / 256 KiB truncation traps with one explicit per-turn memory guard (`MAX_BYTES_PER_TURN = 64 MiB`): exceeding it returns a clear `PROTOCOL_ERROR` refusal, and frames are never truncated or rewritten.
- `Refusal` adds `RATE_LIMITED`, `QUOTA_EXCEEDED`, `MODEL_NOT_FOUND` and `CONTEXT_OVERFLOW`. One bounded (`MAX_UPSTREAM_RAW_CHARS = 1024`) sanitized upstream classifier maps provider failure summaries onto these codes without echoing raw text, keeping the `prompt_dispatched` rule intact.
- `DiscoveryView` adds `probeFailedReasons` and `untrustedReasons` (`DiscoveryFailureView { entry, reason }`; `DiscoveryFailureReason` is `untrusted_executable`, `probe_batches_failed`, `probe_timeout`, `probe_exited`, `probe_output_limit`, `probe_spawn_failed` or `probe_failed`) parallel to the existing buckets, so consumers render a stable category without raw probe details.

**5. Pragmatic foolproofing boundary, not a pseudo-sandbox.**

Zero kernel credential handling, no userinfo or fragments, no sensitive query keys, credential-prefix refusal and host-detail stripping remain hard red lines and stay under test. Catalog sanitization accepts legitimate gateway URLs with `auth`/`token`/`key` path segments and percent-encoded model IDs (for example `gemini%3Astream`), model IDs up to 256 bytes and descriptions up to 512 bytes, and refuses only credential prefixes, userinfo, fragments, non-http schemes, traversal segments, sensitive query keys and long unbroken alphanumeric runs. Payloads pass through faithfully or fail loudly; no silent mutation remains.

**6. Windows runtime support.**

Windows is a supported runtime platform with the same public contracts.

- Executable trust validates NTFS DACLs and SIDs: the file owner must be the current user, `SYSTEM`, `Administrators` or `TrustedInstaller`, and write-capable ACEs may name only those trusted SIDs. Windows verifies one canonical file and does not follow shebang lines.
- Discovery resolves bare commands through case-insensitive `PATHEXT` extensions (`.exe` first; default `.COM;.EXE;.BAT;.CMD`). `.cmd`/`.bat` programs are invoked through a validated batch path that rejects `cmd.exe` metacharacters and quoting hazards with `INVALID_INPUT` without echoing argv.
- Supervision uses a Win32 Job Object configured with kill-on-close; reclaim terminates the job (`TerminateJobObject`) and polls the job's PID list to report real observations. There is still no PowerShell or `cmd` login-shell probe.
- `.github/workflows/windows.yml` verifies `cargo clippy`, the `agents-hub-nshm` check and explicit Windows targets (`handles_windows`, `discovery_windows`, and the Windows reclaim library tests) on `windows-latest` for main pushes, the daily schedule and manual dispatch.

## Alternatives considered

- **Blanket `AllowAll` instead of `Interactive`.** Rejected: it silently widens permissions, gives the operator no per-request context and cannot express deny-once, deny-always or user-input responses.
- **Restoring a general JavaScript permission callback / `PermissionPolicy` closure.** Rejected: the original unsound engine-thread bridge problem remains. `Interactive` keeps one Rust `ApprovalHandler` trait and a narrow `onApproval` callback bridged through `Callback::call_async` with fail-closed default; it is not an allow-by-default hook.
- **Fail open when the approval handler is missing, errors or times out.** Rejected: a broken or absent UI would silently grant tool execution. Every unavailable path denies or cancels.
- **A separate multimodal profile or transport.** Rejected: attachments are agentic turn input, not a new session profile. `ContentBlock` rides the existing turn request and driver content mappings, so capability and admission tables do not grow.
- **Driver-specific sandbox flags instead of one `SandboxPolicy` enum.** Rejected: a closed enum mapped honestly per driver, with refusal when it cannot be enforced, keeps one contract across Rust, NSHM and Workbench.
- **Keeping the pseudo-sandbox catalog filter.** Rejected: rejecting gateway paths, percent-encoded model IDs, long model IDs and long descriptions turned valid hosts into false failures. The credential red lines remain; the incidental rejections are gone.
- **Keeping silent 8192-frame / 256 KiB truncation.** Rejected: dropping or mutating frames without telling the caller hides data loss. One explicit 64 MiB per-turn guard with a clear `PROTOCOL_ERROR` is honest and testable.
- **Leaving Windows compile-only with `UNTRUSTED_FILE` fail-closed.** Rejected: it made Windows runtime sessions unusable. NTFS DACL trust, `PATHEXT`/`.cmd` discovery and Job Object PID-list observation make the existing contracts real on Windows, verified by `windows-latest` CI.

## Consequences

- **One approval contract across hosts.** Rust `ApprovalHandler` and NSHM `onApproval` share the same request/decision shapes and fail-closed rule; the Workbench renders `ApprovalRequestView` options and `user_input`, settles each callback at most once and clears pending state on decision, turn end, refusal, cancel, close or disposal. Approval bridge timeouts default to the session `timeoutMs` or 300 seconds, so a UI that needs longer human deliberation should set an explicit session timeout or respond before it expires.
- **Additive public surface.** New enum variants and fields live on `#[non_exhaustive]` enums and structs with defaults and builders, so existing struct literals keep compiling; exhaustive matches on `TurnFrame`, `Usage`, `RefusalCode`, `PermissionMode` and `DiscoveryView` must be updated.
- **Explicit frame budget.** Callers that relied on silent truncation now handle the 64 MiB per-turn guard's `PROTOCOL_ERROR` refusal; Plan text is bounded only to the 64 KiB metadata byte limit and model/tool payloads pass through verbatim.
- **Actionable refusals without disclosure.** Upstream failures map to `RATE_LIMITED`, `QUOTA_EXCEEDED`, `MODEL_NOT_FOUND` or `CONTEXT_OVERFLOW` from a bounded sanitized summary, and discovery failures map to seven stable `DiscoveryFailureReason` categories; raw peer text and probe details still never cross the boundary.
- **Wider catalog acceptance with the same red lines.** Gateway paths, percent-encoded model IDs, model IDs up to 256 bytes and descriptions up to 512 bytes are kept; credential prefixes, userinfo, fragments, sensitive query keys and long unbroken alphanumeric runs remain refused and covered by sanitizer tests.
- **Windows runtime cost.** `cfg(windows)` code depends on `windows_sys` for DACL inspection and Job Object control; the off-PR `windows.yml` workflow keeps it compiled and tested, and the PowerShell/cmd login-shell probe remains absent.
- **Shared development supervision sources.** The non-published `crates/agents-hub-dev` crate re-includes the kernel's `supervise/{reclaim,request,spawn,tree}.rs` (and `win32_job.rs` on Windows) through `#[path]` attributes, so development fixtures compile the same reclaim implementation instead of a copy; renaming or moving those kernel files requires updating `crates/agents-hub-dev/src/supervise/mod.rs`.
- **Unix reclaim stays process-group scoped.** A descendant that calls `setsid()` leaves the supervised process group and is not observed or signalled by the group-scoped reclaim ladder; `ReclaimProof` reports group state, not escaped descendants. Callers that run untrusted descendants on Unix should treat this as a known boundary rather than full containment.
- **Login-shell probe uses the real `HOME`.** `Discovery::run_with_login_shell` runs the user shell under the real `HOME`; it is an explicit opt-in for callers who need login-shell PATH semantics, not a sandboxed environment.

### Migration checklist

- [ ] Handle `PermissionMode::Interactive` in any match on permission modes; pass `SessionOptions.approval_handler` (Rust) or the third `onApproval` argument to `session.turn`/`hub.runOnce` (NSHM) when opening or running with `"interactive"`. Without a handler, approvals fail closed.
- [ ] Switch Rust multimodal turns to `TurnRequest::Multimodal { content }` or `TurnRequest::multimodal(blocks)` with `ContentBlock`; NSHM callers set `TurnRequestView.attachments` on `agentic` requests only and keep non-agentic requests attachment-free.
- [ ] Move session-level controls onto `SessionOptions`/`ContractView`: `sandbox_policy`/`sandboxPolicy`, `instructions`, `max_turns`/`maxTurns`, and optional `env` (`EnvVarView`); keep turn-level `instructions` for `pure_reasoning`/`structured_shot` only.
- [ ] Persist `Session::resume_token()` / `session.resumeToken()` and feed it back as `resume`; use `Session::steer()` / `session.steer()` for mid-turn steering and handle `UNSUPPORTED` from drivers that cannot steer.
- [ ] Update matches and renderers for `TurnFrame::Plan` / `FrameView` `"plan"`, structured `ToolCallUpdate` fields (`status`, `is_error`/`isError`, `exit_code`/`exitCode`, `diff`), the six optional usage fields, the four new refusal codes, and `DiscoveryView.probeFailedReasons` / `untrustedReasons`.
- [ ] Replace reliance on silent frame truncation with handling for the explicit per-turn frame memory guard (`PROTOCOL_ERROR`).
- [ ] Re-check custom catalog filters that rejected gateway paths, percent-encoded model IDs or long model IDs; kernel sanitization now keeps them while retaining credential red lines.
- [ ] On Windows, expect `PATHEXT`-based discovery, NTFS DACL executable trust and batch-argv validation for `.cmd`/`.bat` programs; keep `.cmd`/`.bat` arguments free of `cmd.exe` metacharacters and quoting hazards.
- [ ] Downstream consumers relying on the public contracts should re-read `docs/concepts-and-security.md`, `docs/quickstart-rust.md`, `docs/quickstart-nshm.md`, `docs/supported-harnesses.md`, `docs/hosts-and-platforms.md` and `.agents/specs/architecture/agents-hub-kernel.md` before upgrading.
