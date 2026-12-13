#!/usr/bin/env bash
set -euo pipefail
export CARGO_TARGET_DIR="$PWD/target/coverage-build"
eval "$(cargo llvm-cov show-env --sh)"
cargo llvm-cov clean --workspace
cargo test --test unit --locked
WIREPIVOT="$CARGO_TARGET_DIR/debug/wirepivot" python3 tests/tunnels.py
cargo llvm-cov report --show-missing-lines --fail-under-lines 100 --fail-under-functions 100 "$@"
