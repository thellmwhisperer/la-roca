#!/usr/bin/env bash
set -euo pipefail
apt-get install -y gcc-mingw-w64-x86-64
rustup target add x86_64-pc-windows-gnu
