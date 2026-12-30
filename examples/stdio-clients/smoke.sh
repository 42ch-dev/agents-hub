#!/usr/bin/env bash
# Builds agents-hub when needed and runs both stdio clients end to end.
set -euo pipefail

DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$DIR/../.." && pwd)"

if [[ -z "${AGENTS_HUB_BIN:-}" ]]; then
  (cd "$ROOT" && cargo build --locked -p agents-hub --bin agents-hub)
  export AGENTS_HUB_BIN="$ROOT/target/debug/agents-hub"
fi
export MOCK_ACP="${MOCK_ACP:-$DIR/mock-acp}"

node "$DIR/client.mjs"
python3 "$DIR/client.py"
