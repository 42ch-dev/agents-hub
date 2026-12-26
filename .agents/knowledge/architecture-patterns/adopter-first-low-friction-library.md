---
module: agents-hub
date: 2026-12-21
last_updated: 2026-12-27
problem_type: architecture_pattern
category: architecture-patterns
severity: high
applies_when:
  - designing or changing public APIs of a library crate
  - deciding whether an internal test seam, defensive rule or Cargo feature belongs in a published package
  - reviewing a library change for adopter cost, MSRV, feature defaults or constructibility
tags:
  - adopter-experience
  - public-api
  - packaging
  - library-design
  - friction
---

# Minimize third-party library adopter friction

## Context

The first principle for this library is: **minimize third-party library adopter friction — never burden integrators for internal ceremony or speculative defensive rules.** Every rule a public contract keeps must be forced by a real failure or a genuine hard invariant; a rule that only protects an internal implementation detail, or guards against a state the boundary cannot produce, becomes an adopter trap.

Adopter friction compounds silently. A non-exhaustive request type without builders forces external crates into workarounds; discovery through several isolated login shells charges every integrator for internal shell mechanics; a default feature set that cannot open any driver makes the quickest path fail; a published test seam, fixture feature or debug-only branch becomes a contract someone depends on; and a defensive pattern filter turns valid model text, paths or JSON escapes into false failures. Each rule had a local justification, but together they made the library harder to adopt than the problem required.

## Guidance

- **Start from the adopter's call site.** Every public input or extension type that an external crate must build should be constructible through `::new()`/complete `with_*()` builders or remain a plain-data struct usable with a literal. An external crate should be able to construct every core request type and implement custom driver or manifest extensions without reaching into private modules.
- **Make the default path work.** Default features should enable a working driver set, a missing-driver refusal should name the exact Cargo feature that supplies it, and a `default-features = false` path should remain deliberately slim. Conveniences such as current-environment discovery, default working directories and closure/collection frame sinks should remove boilerplate without hiding a required invariant.
- **Keep internal ceremony out of published contracts.** Test seams, fixture hooks, debug-only branches and mock drivers belong in non-published (`publish = false`) crates or crate-private modules. They may reach the kernel only through public extension points a consumer could also use. Never add an off-by-default Cargo feature to a published crate just to carry test behavior, and never publish fixture or latency binaries.
- **Decouple measured toolchains.** A pure-Rust library should declare the lowest MSRV its own dependency tree needs, measured with a real toolchain, rather than inheriting a native-shell or platform floor. Each crate manifest owns its own floor, and CI tests each floor separately.
- **Discover from the caller environment in Rust first.** Scan the caller `PATH` directly and verify file trust relationships rather than spawning login shells by default. Keep a login-shell probe only as an explicit opt-in that runs the user shell under the real `HOME` (not an isolated temporary `HOME`), and keep the `fish` syntax and other shell dialects working.
- **Pass caller data through faithfully.** Model text, reasoning, structured payloads, tool output, tool names and tool inputs are caller data; opaque kernel metadata is the only thing that needs validation or sanitization. Do not filter data by content patterns, collapse tool names to a generic placeholder or strip ordinary path fields from tool inputs.
- **Never make the library a credential intermediary.** Let hosts authenticate from their own stored configuration or the inherited caller environment; the kernel observes host-owned probe, handshake and turn outcomes and reports a dedicated auth status plus a constant sanitized refusal. Do not read, map, select, inject, accept or log secrets. Disclose that driver children inherit the caller environment, that unrelated secrets are not isolated, and that callers own process-environment hygiene.
- **Prefer one authority and one channel over duplicated policy.** Keep one overall timeout field, one admission validator shared by every open path, one failure channel (`Err(Refused)`) and one reclaim proof path. Delete unenforced contracts, ignored inputs and competing bounds instead of documenting which duplicate wins.
- **Keep genuine hard invariants explicit.** Opaque runtime handles, no PTY, a closed permission mode whose only approval callback path is the fail-closed `Interactive` handler (`ApprovalHandler` / `onApproval`), a sealed pure-reasoning prelude, explicit close-with-proof reclaim plus a `Drop` safety net, trust-chain verification and bounded refusals are real invariants; each one must stay, and every other rule should be asked whether a real failure forced it.
- **Test from outside the crate.** When adding a public field, feature, enum variant or rule, compile a small external-style consumer or test that constructs the inputs and exercises the behavior. A public API that only internal tests can use is not constructible.

## Why This Matters

A library is adopted through its worst friction point, not its feature count. Constructible inputs, a working default, a measured MSRV, no published test seams, faithful payloads and one obvious timeout channel let a new integrator succeed on the first attempt. Removing speculative defensive rules also makes the remaining hard invariants easier to explain and trust, and keeps internal implementation changes from turning into breaking public contracts.

## When to Apply

- Designing or reviewing a public API, Cargo feature set, MSRV, manifest metadata or package contents.
- Deciding where a test seam, mock driver, fixture process or debug-only behavior should live.
- Reviewing discovery, authentication, payload conversion, timeout or failure handling for hidden adopter costs.
- Auditing documentation or bodies of knowledge that still describe internal ceremony as a caller obligation.

## Examples

### Before

```rust
#[non_exhaustive]
pub struct SessionOptions {
    pub profile: SessionProfile,
    pub cwd: PathBuf,
    // no constructor or builders: external crates cannot build this value
}

// Published crate: fixture behavior hidden behind a debug assertion and a feature.
#[cfg(any(test, debug_assertions))]
fn fixture_driver() -> Option<Driver> { ... }

// Kernel maps a provider slug to an environment key and injects it.
let key = std::env::var(provider_key_env_name(&provider)?)?;
command.env(provider_key_env_name(&provider)?, key);
```

### After

```rust
pub struct SessionOptions { /* ... */ }

impl SessionOptions {
    pub fn new(cwd: impl Into<PathBuf>) -> Self { /* defaults */ }
    pub fn with_timeout(mut self, timeout: Option<Duration>) -> Self { /* ... */ }
}

// Dev/mock drivers live in a non-published crate and use public extension points.
let hub = AgentsHub::with_drivers(vec![Arc::new(ScriptedDriver)], cwd);
hub.register_driver(Arc::new(LatencyDriver::new()));

// Driver children inherit the caller environment unchanged; auth is host-owned.
// The kernel reports host_auth evidence and returns a sanitized
// HOST_AUTH_UNAVAILABLE refusal when the host proves authentication unavailable.
```
