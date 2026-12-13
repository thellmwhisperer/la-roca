#!/usr/bin/env bash
set -euo pipefail
mkdir -p bin
rm -f bin/roca bin/roca-vector
for archive in .tmp/release-lanes/release-*.tar.gz; do
  tar -C bin -xzf "$archive"
done
