# Contributing to agents-hub

Thanks for helping improve `agents-hub`. This project is a capability-typed local
harness kernel in Rust with a Native Shell (NSHM) boundary. Contributions are
welcome as code, tests, fixtures, documentation, and real-world harness reports.

Before opening a pull request, read the [security posture](SECURITY.md) and the
[concepts and security reference](docs/concepts-and-security.md). The kernel
handles zero provider secrets: never include credentials, tokens, raw environment
values, or private file paths in commits, issues, logs, or fixtures.

## Development setup

Requirements:

- **Rust (edition 2024).** The workspace floor is Rust 1.97 because `nsh-core`
  requires 1.97; `agents-hub` itself declares a lower MSRV of 1.89 for the
  core-only build. CI checks the manifest-declared MSRV per crate.
- **Node.js.** Used for the documentation gates under `tooling/ci/`.
- **`cargo-nextest`.** Used for workspace tests.
- **Native Shell CLI (`nsh`).** Used for the `nsh check` / `nsh test` consumer
  fixtures. The pinned release and archive digest live in `.github/workflows/ci.yml`.

Build and check from the repository root:

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets \
  --features agents-hub/all-drivers,agents-hub-nshm/all-drivers -- -D warnings
cargo nextest run --locked --workspace \
  --features agents-hub/all-drivers,agents-hub-nshm/all-drivers
cargo test --locked --doc --workspace \
  --features agents-hub/all-drivers,agents-hub-nshm/all-drivers
```

Core-only build (no driver SDKs, used by the CI dependency gate):

```sh
cargo check --locked -p agents-hub --no-default-features --all-targets
```

Native Shell consumer fixture:

```sh
cd fixtures/agents-hub-consumer
nsh check && nsh test
```

Documentation gates:

```sh
node tooling/ci/docs-drift.mjs
node tooling/ci/version-literals.mjs
bash docs/check-rust-snippets.sh
cargo test -p agents-hub --test docs_matrix
```

## Workspace layout

| Path | Purpose |
|---|---|
| `crates/agents-hub` | The kernel crate: public contracts, discovery and executable trust, sessions, drivers, `harnesses.json` manifest |
| `crates/agents-hub-nshm` | Native Shell (NSHM) boundary: `AgentsHub` / `Session` views, events, and the opaque runtime handle |
| `crates/agents-hub-dev` | Non-published development mocks, loopback helpers, and test supervisors (`publish = false`) |
| `crates/agents-hub-fixtures` | Deterministic fixture tests and mock peer scripts shared by the driver suites |
| `crates/agents-hub-conformance` | Conformance tiers and real-binary test harnesses |
| `crates/agents-hub-loopback` | Loopback test support for local inference servers |
| `docs/` | Public guides: quickstarts, concepts and security, supported harnesses, hosts and platforms |
| `apps/workbench` | Native Shell reference workbench app |
| `fixtures/`, `examples/` | Native Shell consumer fixtures and example apps |
| `tooling/ci/` | Documentation drift, version-literal, and docs-only CI checks |
| `scripts/` | Repository release and maintenance scripts |

## Add or adapt one Agent CLI in 10 minutes, or submit a real-world report

You can contribute in two ways. Pick **Option A** to adapt or add a harness, or
**Option B** if you have run a real harness and want to report observed behavior.

### Option A — Add or adapt one Agent CLI (10-minute flow)

1. **Check whether the CLI speaks ACP over stdio.** If it does, no driver code is
   needed; the built-in `acp` driver handles ACP v1 peers. For a runtime-only
   integration, register the agent explicitly with `register_acp_agent` (Rust) or
   `hub.registerAcpAgent` (Native Shell) — see
   [Custom ACP agents](docs/supported-harnesses.md#custom-acp-agents) and the
   minimal `mock-acp` test double in the
   [Rust quickstart](docs/quickstart-rust.md#minimal-acp-test-double-mock-acp).
2. **Add or edit a manifest entry in `crates/agents-hub/harnesses.json`.** Schema
   version is `2`. A host entry declares `id`, optional `display_name`, `command`,
   `aliases`, and an ordered non-empty `bindings` list. Each binding carries a
   unique `id`, non-empty `profiles` (`agentic`, `pure_reasoning`, `structured_shot`),
   and a `transport`:
   - `{ "acp": { "args": [...] } }` for ACP stdio peers,
   - `{ "native_sdk": { "sdk": "..." } }` for in-process SDK adapters,
   - `{ "rpc": { "protocol": "..." } }` for versioned JSONL RPC,
   - `{ "headless": { "protocol": "..." } }` for one-process structured output.
   Optional `catalog: { "binding", "source", "recipes"? }` names one binding on the
   same host and a `CatalogSource` recipe. Driver-owned flags are sealed; binding
   `args` are appended extras and may not redefine a sealed option.
3. **Exercise it with deterministic fixture tests.** Add a fixture test under
   `crates/agents-hub-fixtures/tests/` using a mock peer script (a tiny ACP or
   RPC double) that covers handshake, a turn, cancellation, refusal mapping, and
   `ReclaimProof` on close. Do not require real harness binaries, credentials, or
   network access; CI executes fixture tests only.
4. **Update the documentation matrix and docs.** Add the host row to the built-in
   harnesses table in `docs/supported-harnesses.md` (generated shape checked by
   `node tooling/ci/docs-drift.mjs`, plus `docs_matrix` for driver capability
   tables). Note its verification tier honestly: a manifest declaration is not a
   live verification. If the change adds or alters API behavior, update the
   relevant guide under `docs/` or a crate README.
5. **Run the named docs gates and open a PR:**
   ```sh
   node tooling/ci/docs-drift.mjs
   node tooling/ci/version-literals.mjs
   bash docs/check-rust-snippets.sh
   cargo test -p agents-hub --test docs_matrix
   git diff --check
   ```
6. **Fill in the pull request template checklist** (summary, validation results,
   compatibility/version-hold checks, and the zero-secret check).

If your CLI needs a new runtime protocol rather than ACP, implement a `Driver`
(see the minimal `Driver` example in
[the Rust quickstart](docs/quickstart-rust.md#minimal-custom-driver)) and register
it with `AgentsHub::with_drivers` / `hub.register_driver`. Add a matching fixture
suite and docs change in the same PR.

### Option B — Submit a real-world harness report (10 minutes)

Run the harness on your machine and open a
[harness report](https://github.com/42ch-dev/agents-hub/issues/new/choose) with:

- harness name and version, and the command's `--version` output;
- transport/binding (`acp`, `native_sdk`, `rpc`, or `headless`) and profile
  (`agentic`, `pure_reasoning`, or `structured_shot`);
- host OS and architecture;
- what worked and what failed, including sanitized refusal codes (for example
  `HOST_AUTH_UNAVAILABLE`, `PROBE_FAILED`, `UNTRUSTED_FILE`) — never raw stderr,
  argv with secrets, or environment values;
- a minimal reproduction.

Useful evidence comes from `hub.discover` / `hub.inspect_profile` / `hub.probe_for`
in Rust or `hub.discover` / `hub.inspectProfile` / `hub.probeFor` in Native Shell.
Reports do not require a PR, and unverified community ACP declarations are
tracked separately from fixture-tested drivers.

## Pull request checklist

- Changes are focused and match the existing codebase conventions; no
  unrelated formatting or refactors.
- The validation commands above were run, and results are recorded in the PR
  description.
- No unintended version bumps: leave `Cargo.toml`, `Cargo.lock`, `nsh.json`,
  `nsh.lock`, and the `nsh-core` pin unchanged unless the PR is an explicit
  version change.
- Documentation gates pass when public docs change: `docs-drift`, `docs_matrix`,
  `version-literals`, and `check-rust-snippets.sh` when Rust snippets change.
- `git diff --check` is clean.
- No secrets, credentials, tokens, raw environment values, private paths, or
  process-internal notes appear in the diff, commit message, PR title/body, or
  tests.
- Commits use clear imperative messages; user-visible changes are reflected in
  the changelog generation conventions (see `cliff.toml`).
