# Security policy

## Supported versions

The `agents-hub` crate is supported on the current 0.7.x release line. Older minor
lines receive best-effort fixes only; upgrade to the current 0.7.x release before
reporting unless the issue reproduces there.

## Security posture

The [concepts and security reference](docs/concepts-and-security.md) is the
authoritative policy source. In summary:

- **Zero kernel secrets.** The kernel does not read, parse, map, select, inject,
  forward, accept through views, or log provider API keys or credential
  environment values. External harnesses own their credentials and login state.
- **Caller environment inheritance.** Driver children inherit the caller process
  environment unchanged, like ordinary OS processes; spawns do not call
  `env_clear()` or apply an allowlist scrub. You control isolation through the
  environment you launch with. In Native Shell apps, the `nsh.json` `process.env`
  allowlist governs JavaScript module access only, not driver children. MCP stdio
  `env_keys` is an explicit caller-named pass-through list; values never appear
  in specs, views, refusals, argv, or logs.
- **No credential reading or logging.** The kernel never reads credential files or
  host configuration to guess authentication, never copies child stderr, peer
  text, argv, environment values, or host paths into `Refused.message`, and never
  reclassifies `TIMEOUT` as authentication failure. Recognized authentication
  failures return sanitized `HOST_AUTH_UNAVAILABLE` with a constant per-host
  message.
- **Fail-closed permission modes.** `DenyAll` is the default in Rust, and an
  omitted Native Shell `permissionMode` also means `DenyAll`. `Interactive`
  routes requests to the caller's approval handler and denies/cancels on a
  missing handler, handler error, timeout, or `Cancel`. `Default` never widens
  what the harness allows. `AllowAll` and `Interactive` on `agentic` sessions
  require declared `permission_policy` support and refuse `UNSUPPORTED` before
  spawn otherwise. Codex sets `ApprovalsReviewer::User` and pins a read-only
  sandbox under `DenyAll` when no explicit sandbox policy is given.
- **Opaque NSHM boundary.** Runtimes and sessions are opaque handles/views;
  executable paths, environment values, and sanitized refusals/catalog values
  stay inside or are sanitized before crossing the boundary.
  `ModelCatalog::sanitized` filters unsafe catalog values and reports only a
  dropped count, never dropped names or values. Frames and tool payloads (`text`,
  `thought`, `plan`, tool inputs/outputs/diff) are payload-faithful and NOT
  semantically redacted, so callers must redact before display, telemetry,
  persistence, or off-box transmission.
- **Reclaim proofs.** Closing a session returns a `ReclaimProof` (and
  `AgentsHub::close_all` returns an aggregated proof with first-refusal
  semantics). Timed-out turns are cancelled and reclaimed before the `TIMEOUT`
  refusal is returned. A failed `PureReasoning` prelude seal writes zero prompt
  bytes, emits zero frames, and closing the session still returns a
  `ReclaimProof`.
- **Executable trust.** Discovery verifies canonical identity, owner and
  permissions, and a bounded shebang chain before issuing a runtime handle, and
  revalidates before launch. Failures return `UNTRUSTED_FILE` with structured
  trust reasons.

## Reporting a vulnerability

Please report vulnerabilities privately through GitHub Security Advisories for
this repository:

**https://github.com/42ch-dev/agents-hub/security/advisories/new**

Do not open a public issue, discussion, or pull request for a suspected
vulnerability. No email address is listed for security reports; GitHub Security
Advisories is the private channel.

### What to include

- Affected crate and version (for example `agents-hub` or `agents-hub-nshm` and
  the version from `Cargo.toml` / `Cargo.lock`).
- Runtime transport/driver and session profile involved (`acp`, `native_sdk`,
  `rpc`, `headless`; `agentic`, `pure_reasoning`, `structured_shot`).
- A sanitized reproduction: minimal commands or code, observed behavior, and any
  sanitized refusal codes (for example `HOST_AUTH_UNAVAILABLE`, `UNTRUSTED_FILE`,
  `INVALID_INPUT`).
- Host OS and architecture, and Rust/NSH versions.
- Impact assessment and, if available, a redacted proof of concept.

**Never include** credentials, API keys, tokens, raw environment values, private
file paths, or unredacted harness output in the report.

### Coordinated disclosure

We aim to acknowledge private reports within a few business days and to agree on
a disclosure timeline with the reporter. Please keep details private until a fix
is released or a coordinated disclosure date is agreed. Public credit is offered
if desired.
