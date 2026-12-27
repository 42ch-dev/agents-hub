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
  - implementing engine-thread approval pumping for interactive sessions
tags:
  - nshm
  - callbacks
  - thread-boundary
  - nsh-core
  - fail-closed
---

# Fail closed at engine-thread callback boundaries

## Context

A native module runtime binds callbacks and promises to the engine thread that owns the JavaScript VM. In the `nsh-core` line pinned by `crates/agents-hub-nshm/Cargo.toml`, callback handles and `Answer` slots are `Rc<RefCell<...>>` values created and polled on the engine thread. Driver sessions run on Tokio worker threads and require `Send + Sync` boundaries.

Current v0.5 contracts keep callbacks engine-thread-only but do expose two narrow, fail-closed callbacks: `onFrame` and `onApproval` on `session.turn(request, onFrame?, onApproval?)` and `hub.runOnce(runtime, contract, request, onFrame?, onApproval?)`. `PermissionMode::Interactive` routes permission requests through the NSHM `ApprovalBridge` (`ApprovalHandler` on the worker side), which sends `Send` approval views to the engine thread; the engine thread invokes the JS callback with `Callback::call_async` while frames continue. The arbitrary JavaScript permission callback path and the Rust `PermissionPolicy` closure remain removed.

## Guidance

- Classify callback and answer values as engine-thread-only. Never move `Rc`, `Callback`, or engine-owned values into worker tasks or send them across channels.
- Marshal worker-initiated events as `Send` DTOs over a bounded/unbounded channel to an engine-thread pump, which invokes `Callback::call_async` and returns a `Send` decision DTO on a oneshot reply channel. Offload async hub work only through `nsh_core::element::background` with `Send` values.
- Keep `Interactive` as the single approval path: one fail-closed `ApprovalHandler` / `onApproval` callback rather than a general permission hook. Pump approval requests concurrently with frame delivery so a human decision does not stall frames.
- Fail closed everywhere: a missing active callback or send failure returns `CANCELLED` (`approval callback unavailable`), a timeout returns `TIMEOUT` (`approval callback timed out`), and a callback error returns a sanitized `approval callback failed: ...` denial/cancellation. The approval timeout defaults to 300 seconds independent of the session `timeoutMs` and can be overridden with `approvalTimeoutMs`. A `Cancel` decision or callback exception never allows the request.
- Clear the active bridge entry on turn end, refusal, cancel, close, or disposal so a late callback cannot settle a later turn. Settle each approval at most once.
- Keep scripted fixtures that exercise callbacks on the engine thread and label them as scripted evidence, not proof of real-driver callback support.
- Add tests that assert fail-closed outcomes (missing callback, timeout, callback throw, cancel), zero non-`Send` values crossing the boundary, and unchanged frame ordering while an approval is pending.

## Dated note (2026-12-18; revised 2026-12-22; revised 2026-12-27)

The arbitrary permission callback path was removed (`PolicyCallback`, `PermissionRequestView`, `PermissionDecisionView`, `callback.rs`, and the Rust `PermissionPolicy` closure no longer exist), while the closed `PermissionMode` is now `DenyAll` (default) | `AllowAll` | `Default` | `Interactive`. `Interactive` requires `permission_policy` (`acp`, `claude`, `codex`) on `agentic` sessions and routes every request through `SessionOptions.approval_handler` (Rust) or `onApproval` (Native Shell). The NSHM `ApprovalBridge` holds only engine-thread-free channels; it sends an `ApprovalRequestView` plus oneshot reply to the engine thread, which calls `Callback::call_async` and replies with a `Send` `ApprovalDecision`. `Default` still fails closed on ACP, Codex uses `AskForApproval::Never` under `DenyAll` (pinning a read-only sandbox when no explicit `SandboxPolicy` is given) and `OnRequest` with `ApprovalsReviewer::User` under `Default`, `AllowAll`, and `Interactive`, and drivers without permission routing preserve host/SDK defaults.

## Why This Matters

Sending a non-`Send` callback across threads is unsound unless the runtime explicitly schedules delivery on its owning thread. A best-effort bridge can run a callback on the wrong thread, leak VM references after shutdown, or silently substitute a permissive policy for a requested one. Keeping the pump on the engine thread with `Send` DTOs and fail-closed defaults preserves process safety, keeps frames responsive, and makes the approval surface narrow and testable.

## When to Apply

- Designing or changing streaming frame sinks, approval callbacks, cancellation hooks, or any native-module event delivered to JavaScript.
- Reviewing a proposed worker-thread bridge that captures JS closures, promises, or callback objects.
- Adding a capability or contract that depends on callback execution or human approval timing.

## Examples

### Before

```rust
// Unsound: moving an engine-owned callback to a Tokio worker.
let on_approval = move |request| {
    worker.spawn(async move { callback.call_now(request) });
};
```

### After

```rust
// Worker side: only Send approval views cross the channel.
async fn approve_via_bridge(
    active: &Mutex<Option<UnboundedSender<ApprovalJob>>>,
    request: ApprovalRequestView,
    timeout: Duration,
) -> Result<ApprovalDecision, Refused> {
    let Some(sender) = active.lock().unwrap().clone() else {
        return Err(Refused::new(Refusal::Cancelled, "approval callback unavailable"));
    };
    let (reply, receiver) = oneshot::channel();
    sender
        .send(ApprovalJob { request, reply })
        .map_err(|_| Refused::new(Refusal::Cancelled, "approval callback unavailable"))?;
    match tokio::time::timeout(timeout, receiver).await {
        Ok(Ok(decision)) => decision,
        Ok(Err(_)) => Err(Refused::new(Refusal::Cancelled, "approval callback unavailable")),
        Err(_) => Err(Refused::new(Refusal::Timeout, "approval callback timed out")),
    }
}

// Engine thread: pump `Callback::call_async(job.request)` where the callback lives,
// then send the Send `ApprovalDecision` back through `job.reply`. Any error,
// missing callback, timeout, or `Cancel` fails closed.
```
