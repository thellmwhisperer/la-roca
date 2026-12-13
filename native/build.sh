#!/bin/sh
# Build for this host like plugins/vector/Makefile. scripts/dist selects the ARM64 baseline.
set -eu
src=$(cd "$1" && pwd -P)
test "$(git -C "$src" rev-parse HEAD)" = "$(cat native/revision)"
git -C "$src" diff --quiet HEAD --
out=$2
case "$CARGO_CFG_TARGET_OS" in
  macos)
    set -- -DGGML_METAL=ON -DGGML_METAL_EMBED_LIBRARY=ON -DGGML_BLAS=ON -DGGML_BLAS_VENDOR=Apple -DGGML_NATIVE="${ROCA_GGML_NATIVE:-ON}";;
  linux) set -- -DGGML_METAL=OFF -DGGML_BLAS=OFF -DGGML_NATIVE=OFF -DGGML_OPENMP=OFF;;
  *) exit 1;;
esac
build="$out/llama"
cmake -S "$src" -B "$build" -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=OFF \
  "$@" -DLLAMA_BUILD_TESTS=OFF -DLLAMA_BUILD_EXAMPLES=OFF -DLLAMA_BUILD_SERVER=OFF -DLLAMA_CURL=OFF
cmake --build "$build" --config Release --target llama -j"${LLAMA_JOBS:-2}"
"${CXX:-c++}" -std=c++17 -O3 -I"$src/include" -I"$src/ggml/include" -I"$src/src" -c native/wrapper.cpp -o "$out/wrapper.o"
