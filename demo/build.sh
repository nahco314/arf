#!/bin/sh
# Build the wasm module and put it in demo/public
set -e
cd "$(dirname "$0")/.."
RUSTFLAGS="-C link-arg=-zstack-size=16777216 -C target-feature=+simd128,+bulk-memory" \
  cargo build --release --target wasm32-unknown-unknown -p arf-demo
cp target/wasm32-unknown-unknown/release/arf_demo.wasm demo/public/arf.wasm
