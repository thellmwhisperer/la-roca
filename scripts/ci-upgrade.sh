#!/usr/bin/env bash
set -euo pipefail
gh release download v1.96.4 --repo thellmwhisperer/la-roca --pattern "roca-v1.96.4-$1" --output .scratch/previous
chmod +x .scratch/previous
make upgrade-live ROCA_PUBLISHED_BIN=.scratch/previous VERSION=v1.96.5
