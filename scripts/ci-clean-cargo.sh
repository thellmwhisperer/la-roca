#!/usr/bin/env bash
# Verify that a fresh checkout builds and installs core `roca` with plain Cargo
# before `make prepare` fetches llama.cpp.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p .scratch/tmp
export TMPDIR="$PWD/.scratch/tmp"
cargo build --locked
cargo install --path . --locked --root .scratch/clean-install
.scratch/clean-install/bin/roca --version
rm -rf .scratch/clean-install
