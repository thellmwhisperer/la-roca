#!/usr/bin/env bash
# OSS portability guard: production code cannot carry anybody's machine inside
# it. The roots are configuration, never constants.
#
# Fails the build when an absolute user, mounted-volume or specific-home path
# shows up in src/ or native/. The tests are left out on purpose: a fixture
# may name paths, a binary may not.
set -euo pipefail

cd "$(dirname "$0")/.."

patterns=(
  '/Users/[a-z]'
  '/home/[a-z]'
  '/Volumes/'
  '/private/tmp/'
)

failures=0
for pattern in "${patterns[@]}"; do
  found=$(grep -rnE --include='*.rs' --include='*.cpp' "$pattern" src native || true)
  if [ -n "$found" ]; then
    echo "portability guard: absolute machine path in production"
    echo "$found"
    failures=1
  fi
done

if [ "$failures" -ne 0 ]; then
  exit 1
fi
echo "portability guard: clean"
