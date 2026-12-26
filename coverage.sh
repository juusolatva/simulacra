#!/usr/bin/env bash
# Collects Rust coverage from the workspace tests and writes lcov.info at the
# repository root (the SonarQube job runs this; see AGENTS.md). Needs
# cargo-llvm-cov and the llvm-tools-preview component.
#
# Everything runs in this one shell: show-env prints shell-quoted variables
# (RUSTC_WRAPPER and friends) that must be sourced, not copied into
# $GITHUB_ENV, and every build uses the dev profile, since `report` reads the
# objects of one profile directory. The CLI integration tests run the binary
# Cargo builds for them, which is instrumented too; check_lcov.sh fails if
# its hits, or the shaders', are missing from the report.
set -euo pipefail

cd "$(dirname "$0")"

source <(cargo llvm-cov show-env --sh)
cargo llvm-cov clean --workspace

# The workspace, and the engine's portable fixtures (feature json).
cargo test --locked
cargo test --locked -p simulacra_engine --features json

cargo llvm-cov report --lcov --output-path lcov.info
cargo llvm-cov report --summary-only
sh check_lcov.sh lcov.info
