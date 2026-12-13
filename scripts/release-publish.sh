#!/usr/bin/env bash
set -euo pipefail
gh release view "$VERSION" >/dev/null 2>&1 || \
  gh release create "$VERSION" --verify-tag \
    --title "roca $VERSION" --generate-notes
gh release upload "$VERSION" --clobber bin/roca-*
gh release upload "$VERSION" --clobber bin/checksums.txt
