#!/usr/bin/env bash
# Publish pre-flight for every publishable workspace package.
#
# Dependency build scripts run during these builds, so this must run where no
# publish credential exists: the release workflow gives it its own job with
# `contents: read` and no `id-token`, and the script drops any inherited token
# before invoking Cargo. Uploads are publish-crate.sh in separate
# credential-bearing jobs with `--no-verify`.
#
# Each publishable package is dry-run in local dependency order with an
# external temporary `[patch.crates-io]` config that points workspace package
# names at their real package directories, so unpublished workspace
# dependencies resolve without touching the tracked workspace or lockfile.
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

tmp_dir="$(mktemp -d "${TMPDIR:-/tmp}/agents-hub-preflight.XXXXXX")"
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
        "path": os.path.realpath(os.path.dirname(package["manifest_path"])),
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

config_lines = ["[patch.crates-io]"]
for name in sorted(publishable_set):
    config_lines.append(
        f"{json.dumps(name)} = {{ path = {json.dumps(packages[name]['path'])} }}"
    )
with open(os.path.join(tmp_dir, "config.toml"), "w", encoding="utf-8") as handle:
    handle.write("\n".join(config_lines) + "\n")
with open(os.path.join(tmp_dir, "packages.txt"), "w", encoding="utf-8") as handle:
    for name in order:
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
  echo "preflight: cargo publish -p ${pkg} --locked --dry-run --registry crates-io"
  cargo --config "${tmp_dir}/config.toml" publish -p "${pkg}" --locked --dry-run --registry crates-io
done < "${tmp_dir}/packages.txt"
