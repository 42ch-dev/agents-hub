---
module: agents-hub-nshm
date: 2026-12-16
last_updated: 2026-12-27
problem_type: architecture_pattern
category: architecture-patterns
severity: high
applies_when:
  - bridging a native module's JS callbacks to async driver threads
  - reviewing whether a callback or future may cross a thread boundary
tags:
  - nshm
  - callbacks
  - thread-boundary
  - nsh-core
  - fail-closed
---

# Fail closed at engine-thread callback boundaries

## Context

A native module runtime may bind callbacks and promises to the engine thread that owns the JavaScript VM. In the `nsh-core` line pinned by `crates/agents-hub-nshm/Cargo.toml`, callback handles and `Answer` slots are `Rc<RefCell<...>>` values created and polled on the engine thread, and the public API does not expose a way for an external native module to enqueue an arbitrary non-`Send` callback onto that executor. Driver sessions, however, run on Tokio worker threads and require `Send + Sync` boundaries.

## Guidance

- Classify callback and answer values as engine-thread-only. Do not capture them in worker threads, do not send `Rc` across threads, and do not introduce unsafe thread-local or scheduler tricks to simulate a bridge.
- When a requested feature needs an engine-thread callback on a worker-owned driver session, refuse deterministically before starting external work. Name the runtime limitation in the refusal message and return a stable refusal code such as `UNSUPPORTED`.
- Keep any scripted fixture that exercises callback behavior entirely on the engine thread, and label it as scripted evidence rather than proof of real-driver callback support.
- Permission decisions need no arbitrary engine-thread callback: expose a closed `PermissionMode` enum (`DenyAll`, the default when the caller omits a mode; `AllowAll`; `Default`, accepted for every profile and driver; and `Interactive`, which requires `permission_policy`) rather than silently widening to `AllowAll`. Static modes never route to JavaScript: for `Default`, ACP fails closed by selecting reject or cancelling; Codex sets `approval_policy: Never` under `DenyAll` (pinning a read-only sandbox when no explicit `SandboxPolicy` is given) and `approval_policy: OnRequest` with `ApprovalsReviewer::User` under `Default`, `AllowAll`, and `Interactive`, accepting only `AllowAll` while `Default` declines or denies and `Interactive` asks the approval handler; drivers without permission routing preserve host/SDK default behavior. `Interactive` is the one approval callback path: `SessionOptions.approval_handler` (Rust `ApprovalHandler`) and NSHM `onApproval` are pumped on the engine thread through `Callback::call_async` concurrently with frames, and any missing handler, error, timeout, or `Cancel` fails closed.
- Add tests that assert deterministic refusal before spawning, zero callback invocations, honest permission-mode admission behavior, and zero non-`Send` values crossing the boundary. Revisit a callback path only when an upstream public API provides an engine-enqueue path with a guaranteed engine-thread poll and VM-shutdown cancellation.

## Dated note (2026-12-18; revised 2026-12-22; revised 2026-12-27)

The arbitrary permission callback path was removed: `PolicyCallback`, `PermissionRequestView`, `PermissionDecisionView`, `callback.rs` and the Rust `PermissionPolicy` closure escape hatch no longer exist. Static permission decisions cross NSHM only as the closed `PermissionMode` enum (`denyAll` | `allowAll` | `default` | `interactive`). For `default`, ACP fails closed by selecting reject or cancelling; Codex sets `approval_policy: Never` under `DenyAll` (pinning a read-only sandbox when no explicit `SandboxPolicy` is given) and `OnRequest` with `ApprovalsReviewer::User` under `Default`, `AllowAll`, and `Interactive`, accepting only `AllowAll` while `Default` declines or denies and `Interactive` asks the approval handler; drivers without permission routing preserve host/SDK default behavior. The boundary rule still applies to every callback: engine-thread-only callback and answer values must never cross a worker boundary, no unsafe thread-local bridge is allowed, and a callback that cannot be delivered on the engine thread must fail closed before spawning external work. The `onFrame` frame delivery channel remains an `nsh-core` callback posted from the turn loop. (Revised 2026-12-27: the v0.5.0 `Interactive` mode adds one narrow approval callback path — Rust `ApprovalHandler` and NSHM `onApproval` — pumped on the engine thread through `Callback::call_async` concurrently with frames; a missing active callback returns `CANCELLED` (`approval callback unavailable`), a timeout (session `timeoutMs` or a 300-second default) returns `TIMEOUT` (`approval callback timed out`), and every unavailable or error path fails closed.)

## Why This Matters

Sending a non-`Send` callback across threads is unsound unless the runtime explicitly schedules delivery on its owning thread. A best-effort bridge can run a callback on the wrong thread, leak VM references after shutdown, or silently substitute a permissive policy for a requested one. Failing closed with an honest capability value keeps the capability surface accurate and preserves process-safety guarantees.

## When to Apply

- Designing or changing streaming frame sinks, cancellation hooks, or any native-module event delivered to JavaScript.
- Reviewing a proposed worker-thread bridge that captures JS closures, promises, or callback objects.
- Adding a capability flag or contract that would depend on callback execution.

## Examples

### Before

```rust
// Unsound: moving an engine-owned callback to a Tokio worker.
let policy = move |request| {
    worker.spawn(async move { callback.call_now(request) });
};
```

### After

```rust
// Fail closed before spawning; static permission modes need no engine-thread callback.
if callback_requested {
    return Err(Refused::unsupported(
        "JS permission callbacks require the nsh-core engine thread; unsupported on worker-owned sessions",
    ));
}
let mode = PermissionMode::DenyAll;
```
