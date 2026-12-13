#!/usr/bin/env bash
set -euo pipefail
cd bin
for platform in linux-x64 linux-arm64 darwin-arm64 windows-x64; do
  suffix=""
  if [ "$platform" = windows-x64 ]; then suffix=.exe; fi
  test -s "roca-$VERSION-$platform$suffix"
  test -s "roca-vector-$VERSION-$platform.tar.gz"
done
sha256sum roca-* > checksums.txt
cat checksums.txt
