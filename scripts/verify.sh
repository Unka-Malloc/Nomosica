#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release --bin nomosica
NOMOSICA_TEST_BIN="$(pwd)/target/release/nomosica" go -C sdk/go test -count=1 -v ./...
