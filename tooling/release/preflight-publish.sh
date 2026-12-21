#!/usr/bin/env bash
# Workspace-wide crates.io publish pre-flight — `cargo publish --workspace --dry-run`.
#
# Dependency build scripts run during this build, so it must run where no
# publish credential exists: the release workflow gives it its own job with
# `contents: read` and no `id-token`, and the script drops any inherited token
# before invoking Cargo. Uploads are publish-crate.sh in separate
# credential-bearing jobs with `--no-verify`.
#
# `--registry crates-io` selects the registry a local source replacement might
# otherwise stand in for.
#
# Usage (repo root; no token needed):
#   ./tooling/release/preflight-publish.sh
set -euo pipefail

if [[ $# -ne 0 ]]; then
  echo "usage: $0" >&2
  exit 2
fi

unset CARGO_REGISTRY_TOKEN CARGO_REGISTRIES_CRATES_IO_TOKEN

cargo publish --workspace --dry-run --locked --registry crates-io
