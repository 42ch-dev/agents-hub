#!/usr/bin/env bash
# Idempotent crates.io upload for one workspace package.
#
# - Skips when <crate>@<workspace-version> is already on crates.io and its
#   published `.cargo_vcs_info.json` git SHA proves it was built from this
#   checkout (safe re-run after a partial publish job); a different source SHA
#   is refused so a changed source must use a new version.
# - Uploads with `--locked --no-verify`: the verification builds are
#   `preflight-publish.sh` and, for `agents-hub-nshm` and `agents-hub-cli`
#   after upload, the credential-free `verify-agents-hub-nshm` and
#   `verify-agents-hub-cli` real-registry dry-runs; `--no-verify` keeps this
#   credential-bearing job free of dependency build scripts.
# - Retries transient registry responses (502/503/504) at a fixed interval.
# - Treats the registry's duplicate-version answer as success only when the
#   published source matches this checkout too: cargo's `is already uploaded`
#   and the index's `already exists on crates.io`.
# - Waits for the version to appear in the sparse index after an upload: the
#   next crate resolves it there, and the crates.io API answers earlier.
#
# Usage (repo root, CARGO_REGISTRY_TOKEN set for the upload):
#   ./tooling/release/publish-crate.sh agents-hub
set -euo pipefail

if [[ $# -ne 1 ]]; then
  echo "usage: $0 <package-name>" >&2
  exit 2
fi

PKG="$1"
MAX_ATTEMPTS="${CARGO_PUBLISH_MAX_ATTEMPTS:-5}"
SLEEP_SECS="${CARGO_PUBLISH_RETRY_SLEEP_SECS:-30}"
INDEX_ATTEMPTS="${CARGO_INDEX_WAIT_ATTEMPTS:-30}"
INDEX_SLEEP_SECS="${CARGO_INDEX_WAIT_SLEEP_SECS:-10}"

# `set -e` would abort the script on a failed probe before the guard below runs,
# so the substitution is allowed to fail and the guard reports it.
set +e
VERSION="$(
  cargo metadata --no-deps --format-version 1 | python3 -c "
import json, sys
meta = json.load(sys.stdin)
name = sys.argv[1]
for p in meta['packages']:
    if p['name'] == name and p.get('source') is None:
        print(p['version'])
        break
else:
    raise SystemExit(f'workspace package not found: {name}')
" "${PKG}"
)"
set -e
if [[ -z "${VERSION}" ]]; then
  echo "failed to read workspace version for ${PKG}" >&2
  exit 1
fi
USER_AGENT="${CARGO_PUBLISH_USER_AGENT:-agents-hub-release/${VERSION} (github.com/42ch-dev/agents-hub)}"

SOURCE_VERIFY_ATTEMPTS="${CARGO_PUBLISH_SOURCE_VERIFY_ATTEMPTS:-5}"
SOURCE_VERIFY_SLEEP_SECS="${CARGO_PUBLISH_SOURCE_VERIFY_SLEEP_SECS:-10}"

EXPECTED_SOURCE_SHA="${RELEASE_SOURCE_SHA:-}"
if [[ -z "${EXPECTED_SOURCE_SHA}" ]]; then
  EXPECTED_SOURCE_SHA="$(git rev-parse HEAD 2>/dev/null || true)"
fi
if [[ -z "${EXPECTED_SOURCE_SHA}" ]]; then
  echo "error: cannot determine expected source SHA (set RELEASE_SOURCE_SHA or run in a git checkout)" >&2
  exit 1
fi

# An existing version is immutable on crates.io: only adopt it when the
# published archive proves it came from the same source commit.
verify_published_source() {
  local pkg="$1" version="$2"
  local attempt tmp member metadata published_sha=""
  tmp="$(mktemp)"
  for (( attempt = 1; attempt <= SOURCE_VERIFY_ATTEMPTS; attempt++ )); do
    rm -f "${tmp}"
    published_sha=""
    if curl -fsSL --max-time 30 -A "${USER_AGENT}" -o "${tmp}" \
        "https://crates.io/api/v1/crates/${pkg}/${version}/download" \
      && member="$(tar -tzf "${tmp}" 2>/dev/null | grep -E '^[^/]+/\.cargo_vcs_info\.json$' | head -n1)" \
      && [[ -n "${member}" ]] \
      && metadata="$(tar -xzf "${tmp}" -O "${member}" 2>/dev/null)" \
      && published_sha="$(python3 -c '
import json, sys
info = json.load(sys.stdin)
print(((info.get("git") or {}).get("sha1") or ""))
' <<<"${metadata}" 2>/dev/null || true)" \
      && [[ -n "${published_sha}" ]]; then
      break
    fi
    published_sha=""
    if (( attempt < SOURCE_VERIFY_ATTEMPTS )); then
      echo "waiting for published source metadata for ${pkg}@${version} (attempt ${attempt}/${SOURCE_VERIFY_ATTEMPTS})" >&2
      sleep "${SOURCE_VERIFY_SLEEP_SECS}"
    fi
  done
  rm -f "${tmp}"
  if [[ -z "${published_sha}" ]]; then
    echo "error: cannot verify published source for ${pkg}@${version}: .cargo_vcs_info.json git.sha1 unavailable after ${SOURCE_VERIFY_ATTEMPTS} attempts" >&2
    return 1
  fi
  if [[ "${published_sha}" != "${EXPECTED_SOURCE_SHA}" ]]; then
    echo "error: published ${pkg}@${version} source ${published_sha} does not match checkout ${EXPECTED_SOURCE_SHA}; refusing to adopt an existing upload — bump the version" >&2
    return 1
  fi
  echo "verified ${pkg}@${version} published source ${published_sha}"
}

crates_io_has_version() {
  local code
  code="$(
    curl -sS --max-time 10 -o /dev/null -w '%{http_code}' -A "${USER_AGENT}" \
      "https://crates.io/api/v1/crates/${PKG}/${VERSION}" || true
  )"
  [[ "${code}" == "200" ]]
}

# Sparse index layout: 1/<name>, 2/<name>, 3/<c>/<name>, <ab>/<cd>/<name>.
index_url() {
  local name="$1" path
  case "${#name}" in
    1) path="1/${name}" ;;
    2) path="2/${name}" ;;
    3) path="3/${name:0:1}/${name}" ;;
    *) path="${name:0:2}/${name:2:2}/${name}" ;;
  esac
  printf 'https://index.crates.io/%s' "${path}"
}

index_has_version() {
  local body
  # A missing crate answers 404 with an empty body, which simply has no match.
  body="$(curl -fsS --max-time 10 -A "${USER_AGENT}" "$(index_url "${PKG}")" 2>/dev/null || true)"
  grep -qF -- "\"vers\":\"${VERSION}\"" <<< "${body}"
}

wait_for_index() {
  local attempt
  for (( attempt = 1; attempt <= INDEX_ATTEMPTS; attempt++ )); do
    if index_has_version; then
      echo "${PKG}@${VERSION} is in the sparse index"
      return 0
    fi
    if (( attempt < INDEX_ATTEMPTS )); then
      echo "waiting for ${PKG}@${VERSION} in the sparse index (attempt ${attempt}/${INDEX_ATTEMPTS})"
      sleep "${INDEX_SLEEP_SECS}"
    fi
  done
  echo "error: ${PKG}@${VERSION} did not reach the sparse index after ${INDEX_ATTEMPTS} attempts" >&2
  return 1
}

if crates_io_has_version; then
  echo "${PKG}@${VERSION} already on crates.io — skip"
  # A resumed job still needs the index ready for the crate above this one; a
  # version already listed there returns on the first check.
  wait_for_index
  verify_published_source "${PKG}" "${VERSION}"
  exit 0
fi

attempt=1
while true; do
  echo "cargo publish -p ${PKG} --locked --no-verify --registry crates-io (attempt ${attempt}/${MAX_ATTEMPTS})"
  set +e
  out="$(cargo publish -p "${PKG}" --locked --no-verify --registry crates-io 2>&1)"
  status=$?
  set -e
  printf '%s\n' "${out}"

  if [[ "${status}" -eq 0 ]]; then
    wait_for_index
    exit 0
  fi

  # Cargo answers a duplicate version with `crate version ... is already uploaded`;
  # a racing client can also surface the index's `already exists on crates.io index`.
  if printf '%s\n' "${out}" | grep -qE 'is already uploaded|already exists on crates\.io'; then
    echo "${PKG}@${VERSION} already on crates.io (publish race) — verifying source"
    wait_for_index
    verify_published_source "${PKG}" "${VERSION}"
    exit 0
  fi

  if printf '%s\n' "${out}" | grep -Eqi '(^|[^0-9])50[234]([^0-9]|$)|service unavailable|bad gateway|gateway timeout|timed out|timeout|temporarily unavailable|connection reset|connection refused'; then
    if (( attempt >= MAX_ATTEMPTS )); then
      echo "exhausted ${MAX_ATTEMPTS} attempts after transient registry failure" >&2
      exit "${status}"
    fi
    echo "transient registry failure; sleeping ${SLEEP_SECS}s before retry"
    sleep "${SLEEP_SECS}"
    attempt=$((attempt + 1))
    continue
  fi

  exit "${status}"
done
