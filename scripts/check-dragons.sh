#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
test "$#" -eq 0
exec ruby scripts/check-dragons.rb
