## Summary

<!-- What changed and why. Link any related issue or discussion. -->

## Validation

<!-- List the commands you ran and their results. -->

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --locked --workspace --all-targets --features agents-hub/all-drivers,agents-hub-nshm/all-drivers -- -D warnings`
- [ ] `cargo nextest run --locked --workspace --features agents-hub/all-drivers,agents-hub-nshm/all-drivers`
- [ ] `cargo test --locked --doc --workspace --features agents-hub/all-drivers,agents-hub-nshm/all-drivers`
- [ ] `node tooling/ci/docs-drift.mjs`
- [ ] `node tooling/ci/version-literals.mjs`
- [ ] `bash docs/check-rust-snippets.sh` (if Rust doc snippets changed)
- [ ] `cargo test -p agents-hub --test docs_matrix` (if driver/harness docs changed)
- [ ] `nsh check && nsh test` in the affected Native Shell fixture (if NSHM views or consumers changed)

Results:

```text
<paste validation output here>
```

## Compatibility and version hold

- [ ] No unintended version bumps in `Cargo.toml`, `Cargo.lock`, `nsh.json`, or `nsh.lock`
- [ ] The `nsh-core` dependency pin is unchanged (unless this PR is an explicit dependency update)
- [ ] Driver-owned sealed arguments and existing public contracts were preserved, or the change is documented
- [ ] Public documentation gates pass (`docs-drift`, `docs_matrix`, `version-literals`, Rust snippet check where applicable)
- [ ] `git diff --check` is clean

## Zero-secret and process-token check

- [ ] This diff, commit messages, PR title/body, tests, and fixtures contain no secrets, credentials, API keys, tokens, raw environment values, or private file paths
- [ ] This diff contains no private internal notes, identifiers, or local filesystem paths
- [ ] Any logs or reproduction steps are sanitized (refusal codes only, no child stderr/argv/environment values)
