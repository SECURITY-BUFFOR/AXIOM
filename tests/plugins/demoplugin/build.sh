#!/bin/sh
# Build the WebAssembly module into backend/plugin.wasm.
set -e
cd "$(dirname "$0")/backend"
# The module is for everybody: without the folders of this machine.
export RUSTFLAGS="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$PWD=/demoplugin"
cargo build --release --locked --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/demoplugin.wasm plugin.wasm
echo "built $(pwd)/plugin.wasm"
