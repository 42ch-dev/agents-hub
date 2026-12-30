#!/usr/bin/env bash
# Publish pre-flight for every publishable workspace package.
#
# Dependency build scripts run during these builds, so this must run where no
# publish credential exists: the release workflow gives it its own job with
# `contents: read` and no `id-token`, and the script drops any inherited token
# before invoking Cargo. Uploads are publish-crate.sh in separate
# credential-bearing jobs with `--no-verify`.
#
# Each publishable package is compiled and packaged in local dependency order in
# the checked-out workspace, so dirty-tree checks stay meaningful. Packages with
# no local publishable workspace dependencies also get a full publish dry-run,
# including Cargo's unpacked-tarball verify. Packages that depend on unpublished
# workspace crates skip the dry-run; their real-registry gate is the post-upload
# `verify-agents-hub-nshm` and `verify-agents-hub-cli` jobs.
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

workspace_root="$(pwd -P)"
tmp_base="$(python3 -c 'import os, sys; print(os.path.realpath(sys.argv[1]))' "${TMPDIR:-/tmp}")"
case "${tmp_base}" in
  "${workspace_root}"|"${workspace_root}/"*)
    echo "error: TMPDIR must be outside the workspace: ${tmp_base}" >&2
    exit 2
    ;;
esac
mkdir -p "${tmp_base}"
tmp_dir="$(mktemp -d "${tmp_base}/agents-hub-preflight.XXXXXX")"
trap 'rm -rf "${tmp_dir}"' EXIT

cargo metadata --no-deps --format-version 1 > "${tmp_dir}/metadata.json"

python3 - "${tmp_dir}/metadata.json" "${tmp_dir}" <<'PY'
import heapq
import json
import os
import sys

metadata_path, tmp_dir = sys.argv[1], sys.argv[2]
with open(metadata_path, "r", encoding="utf-8") as handle:
    metadata = json.load(handle)

packages = {}
for package in metadata.get("packages", []):
    publish = package.get("publish")
    packages[package["name"]] = {
        "publishable": publish is None or len(publish) > 0,
    }

publishable = sorted(name for name, info in packages.items() if info["publishable"])
if not publishable:
    sys.stderr.write("error: no publishable workspace packages found\n")
    raise SystemExit(1)

dependencies = {name: set() for name in publishable}
dependents = {name: set() for name in publishable}
publishable_set = set(publishable)
for package in metadata.get("packages", []):
    name = package["name"]
    if name not in publishable_set:
        continue
    for dependency in package.get("dependencies", []):
        if dependency.get("kind") == "dev":
            continue
        dependency_name = dependency.get("name")
        if dependency_name in publishable_set:
            dependencies[name].add(dependency_name)
            dependents[dependency_name].add(name)

remaining = {name: len(dependencies[name]) for name in publishable}
ready = [name for name in publishable if remaining[name] == 0]
heapq.heapify(ready)
order = []
while ready:
    name = heapq.heappop(ready)
    order.append(name)
    for dependent in dependents[name]:
        remaining[dependent] -= 1
        if remaining[dependent] == 0:
            heapq.heappush(ready, dependent)

if len(order) != len(publishable):
    unresolved = ", ".join(sorted(name for name in publishable if remaining[name] > 0))
    sys.stderr.write(f"error: dependency cycle among publishable packages: {unresolved}\n")
    raise SystemExit(1)

with open(os.path.join(tmp_dir, "packages.txt"), "w", encoding="utf-8") as handle:
    for name in order:
        handle.write(name + "\n")
with open(os.path.join(tmp_dir, "dryrun.txt"), "w", encoding="utf-8") as handle:
    for name in order:
        if not dependencies[name]:
            handle.write(name + "\n")
PY

if [[ ! -s "${tmp_dir}/packages.txt" ]]; then
  echo "error: no publishable workspace packages found" >&2
  exit 1
fi

while IFS= read -r pkg; do
  if [[ -z "${pkg}" ]]; then
    continue
  fi
  echo "preflight: cargo check -p ${pkg} --locked"
  cargo check -p "${pkg}" --locked
  echo "preflight: cargo package -p ${pkg} --locked --list"
  cargo package -p "${pkg}" --locked --list
  if grep -Fxq "${pkg}" "${tmp_dir}/dryrun.txt"; then
    echo "preflight: cargo publish -p ${pkg} --locked --dry-run --registry crates-io"
    cargo publish -p "${pkg}" --locked --dry-run --registry crates-io
  fi
done < "${tmp_dir}/packages.txt"
