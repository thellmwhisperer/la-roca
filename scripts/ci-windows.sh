#!/usr/bin/env bash
set -euo pipefail
tar xzf release-linux-amd64.tar.gz
core=(./roca-*-windows-x64.exe)
"${core[0]}" --version
"${core[0]}" --help
tar xzf roca-vector-*-windows-x64.tar.gz
./roca-vector.exe --version
