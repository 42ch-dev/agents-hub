---
module: agents-hub-nshm
date: 2026-12-16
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
- When a caller supplies no policy, apply the kernel's explicit `DenyAll` policy rather than silently replacing a requested callback. Distinguish "no policy requested" from "policy requested but unsupported".
- Add a test that asserts refusal with zero spawned processes, zero callback invocations, normal no-policy behavior, and fixture-only callback success. Revisit the refusal only when an upstream public API provides an engine-enqueue path with a guaranteed engine-thread poll and VM-shutdown cancellation.

## Why This Matters

Sending a non-`Send` callback across threads is unsound unless the runtime explicitly schedules delivery on its owning thread. A best-effort bridge can run a callback on the wrong thread, leak VM references after shutdown, or silently substitute a permissive policy for a requested one. Failing closed with an honest capability value keeps the capability surface accurate and preserves process-safety guarantees.

## When to Apply

- Designing or changing permission callbacks, streaming frame sinks, cancellation hooks, or any native-module event delivered to JavaScript.
- Reviewing a proposed worker-thread bridge that captures JS closures, promises, or callback objects.
- Adding a capability flag such as `permission_policy` that depends on callback execution.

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
// Fail closed before spawning; fixture-only callback paths stay on the engine thread.
if callback_requested {
    return Err(Refused::unsupported(
        "JS permission callbacks require the nsh-core engine thread; unsupported on worker-owned sessions",
    ));
}
let policy = DenyAll::policy();
```
