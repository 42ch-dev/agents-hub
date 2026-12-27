#!/usr/bin/env bash
# Compile-check the Rust snippets in the public docs through rustdoc doctests.
# Snippets use `rust,no_run` so they compile without executing harness discovery.
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
check_dir=$(mktemp -d)
trap 'rm -rf "$check_dir"' EXIT
mkdir -p "$check_dir/src"

cat > "$check_dir/Cargo.toml" <<EOF
[package]
name = "agents-hub-doc-check"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
agents-hub = { path = "$repo/crates/agents-hub", features = ["all-drivers"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
serde_json = "1"
EOF

cat > "$check_dir/src/lib.rs" <<EOF
#![doc = include_str!("$repo/README.md")]
#![doc = include_str!("$repo/README.zh-CN.md")]
#![doc = include_str!("$repo/crates/agents-hub/README.md")]
#![doc = include_str!("$repo/docs/quickstart-rust.md")]
EOF

cd "$check_dir"
cargo test --doc --offline
