#!/bin/sh
# Build the WebAssembly module into backend/plugin.wasm.
set -e
cd "$(dirname "$0")/backend"
cargo build --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/demoplugin.wasm plugin.wasm
echo "built $(pwd)/plugin.wasm"
