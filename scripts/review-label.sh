#!/bin/sh
# Fails while the PR carries review-required: its review swaps the label for
# review-completed. $1 is the PR's labels, comma-separated. Required on main, so manual merges stop too.
set -eu
if printf '%s\n' "${1:-}" | tr ',' '\n' | grep -qx review-required; then
  echo "review-required: review the no-mistakes commits, then swap the label for review-completed" >&2
  exit 1
fi
