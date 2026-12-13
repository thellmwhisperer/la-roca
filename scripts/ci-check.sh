#!/usr/bin/env bash
set -euo pipefail
mkdir -p .scratch
find .scratch -type d -name 'roca-read-only-snapshot-*' | sort > before-snapshots.txt
make check
find .scratch -type d -name 'roca-read-only-snapshot-*' | sort > after-snapshots.txt
diff -u before-snapshots.txt after-snapshots.txt
